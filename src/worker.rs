// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Running brew: one check as the app and `--check-once` both run it, one
//! search, and the worker thread that runs checks when [`Schedule`] says,
//! and searches, plans, upgrades and installs when asked.
//!
//! The thread reads its inputs from a channel and runs each check, search,
//! plan, upgrade and install itself, one at a time, so an upgrade or install
//! never meets a check and inputs sent while brew runs wait for it to end.
//! Each input about checks carries the wall clock time it was sent at, which
//! is what the schedule goes by. Each time it looks, between checks, it
//! reads the config again: one that says something other than what the last
//! check read gets a check of its own.

use crate::alerts;
use crate::brew::{self, Group, Kind, Package, Run, RunError, Timeouts};
use crate::config::{self, Config};
use crate::log_file;
use crate::relations::{self, Relations};
use crate::request::{Batch, Ended, Plan, Ran, Request};
use crate::schedule::{self, Schedule, Trigger};
use crate::search::{self, Listed, Names, Query, Results, Search};
use crate::status::Status;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

/// What a good check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Every outdated package, pinned ones included.
    pub packages: Vec<Package>,
    /// Which of them need which, or why `brew info` could not say.
    pub relations: Result<Relations, String>,
}

/// What one check found.
#[derive(Debug)]
pub struct Outcome {
    /// The config the check read, or why it could not read one; its
    /// interval and `notify` apply from this check on.
    pub config: Result<Config, String>,
    /// The brew the check ran, if one was found.
    pub brew: Option<PathBuf>,
    /// How the check's `brew update` ended, or `None` when none ran or it was
    /// cancelled. A failure leaves the check to go on with the data Homebrew
    /// has.
    pub refresh: Option<Result<(), String>>,
    /// What the check found, or why it failed.
    pub result: Result<Found, String>,
}

/// One check: reads the config at `config_file`, finds brew (`brew_override`,
/// else the config's `brew_path`, else Homebrew's standard paths), refreshes
/// Homebrew's taps ([`refresh`]) whatever the config's `refresh_interval`, as
/// it knows of no earlier refresh, and runs `brew outdated --json=v2`, each run
/// under `timeouts`. `brew info --json=v2 --installed` follows for Show All and the relations among outdated packages; its
/// failure leaves the check good. `started` gets each run's
/// process group as soon as brew starts, so the caller can cancel it.
pub fn check(
    config_file: &Path,
    brew_override: Option<&Path>,
    timeouts: Timeouts,
    started: impl FnMut(brew::Group),
) -> Outcome {
    check_with_config(
        config_file,
        brew_override,
        timeouts,
        started,
        |_| {},
        |_| true,
    )
}

fn check_with_config(
    config_file: &Path,
    brew_override: Option<&Path>,
    timeouts: Timeouts,
    mut started: impl FnMut(brew::Group),
    configured: impl FnOnce(&Config),
    refresh_due: impl FnOnce(&Config) -> bool,
) -> Outcome {
    let config = match config::load(config_file) {
        Ok(config) => config,
        Err(error) => {
            return Outcome {
                config: Err(error.clone()),
                brew: None,
                refresh: None,
                result: Err(error),
            };
        }
    };
    configured(&config);
    let brew = match find_brew(&config, config_file, brew_override) {
        Ok(brew) => brew,
        Err(error) => {
            return Outcome {
                config: Ok(config),
                brew: None,
                refresh: None,
                result: Err(error.to_string()),
            };
        }
    };
    let mut refreshed = None;
    if refresh_due(&config) {
        match refresh(&brew, timeouts, &mut started) {
            Err(RunError::Cancelled(status)) => {
                return Outcome {
                    config: Ok(config),
                    brew: Some(brew),
                    refresh: None,
                    result: Err(RunError::Cancelled(status).to_string()),
                };
            }
            ended => refreshed = Some(ended.map_err(|error| error.to_string())),
        }
    }
    let result = Run::start(brew::outdated_command(&brew))
        .and_then(|run| {
            started(run.group());
            run.wait(timeouts)
        })
        .and_then(brew::packages)
        .map_err(|error| error.to_string());
    let result = result.map(|packages| {
        let relations = relations_of(&brew, &packages, timeouts, &mut started);
        Found {
            packages,
            relations,
        }
    });
    Outcome {
        config: Ok(config),
        brew: Some(brew),
        refresh: refreshed,
        result,
    }
}

/// Refreshes Homebrew's data, its third-party taps included: `brew update`
/// under `timeouts`. `started` gets its process group as soon as brew starts,
/// so the caller can cancel it.
pub fn refresh(
    brew: &Path,
    timeouts: Timeouts,
    mut started: impl FnMut(Group),
) -> Result<(), RunError> {
    start(brew::update_command(brew), &mut started)?
        .wait(timeouts)
        .map(|_| ())
}

/// The brew to run: `brew_override`, else the config's `brew_path`, else
/// Homebrew's standard paths.
fn find_brew(
    config: &Config,
    config_file: &Path,
    brew_override: Option<&Path>,
) -> Result<PathBuf, RunError> {
    let configured = brew_override.or(config.brew_path.as_deref());
    brew::find(configured, &brew::standard_paths(), config_file)
}

/// The brew a plan or an upgrade runs, found as a check finds it, from the
/// config as it reads now.
fn brew_for(settings: &Settings) -> Result<PathBuf, String> {
    let config_file = settings.config_file.as_ref().map_err(Clone::clone)?;
    let config = config::load(config_file)?;
    find_brew(&config, config_file, settings.brew_override.as_deref())
        .map_err(|error| error.to_string())
}

/// One search for `query` with `brew`, each run under `timeouts`:
/// `brew search -- TEXT`; when that prints one group of names,
/// `brew search --formula -- TEXT`, which tells their kind; then
/// `brew info --json=v2` for the names of each kind that [`search::kept`]
/// keeps. `started` gets each run's process group as soon as brew starts, so
/// the caller can cancel it.
pub fn search(
    brew: &Path,
    query: &Query,
    timeouts: Timeouts,
    mut started: impl FnMut(Group),
) -> Result<Results, String> {
    let stdout = start(search::search_command(brew, query), &mut started)
        .and_then(|run| run.wait(timeouts))
        .and_then(brew::utf8)
        .map_err(|error| error.to_string())?;
    let names =
        search::parse_names(&stdout).map_err(|error| RunError::Output(error).to_string())?;
    let (formulae, casks) = match names {
        Names::Both { formulae, casks } => (formulae, casks),
        Names::OneKind(names) => {
            let exited = start(search::kind_command(brew, query), &mut started)
                .and_then(|run| run.wait_exited(timeouts))
                .map_err(|error| error.to_string())?;
            match search::kind_of(&names, query, &exited)? {
                Kind::Formula => (names, Vec::new()),
                Kind::Cask => (Vec::new(), names),
            }
        }
    };
    Ok(Results {
        formulae: listed(brew, query, Kind::Formula, formulae, timeouts, &mut started)?,
        casks: listed(brew, query, Kind::Cask, casks, timeouts, &mut started)?,
    })
}

/// What a search for `query` found of `kind`: the count of all `names`, and
/// the ones [`search::kept`], as `brew info --json=v2` describes them. No
/// `brew info` runs when there are none.
fn listed(
    brew: &Path,
    query: &Query,
    kind: Kind,
    names: Vec<String>,
    timeouts: Timeouts,
    started: &mut impl FnMut(Group),
) -> Result<Listed, String> {
    let (kept, count) = search::kept(names, query);
    if kept.is_empty() {
        return Ok(Listed {
            count,
            packages: Vec::new(),
        });
    }
    let failed = |error: RunError| format!("brew info failed: {error}");
    let json = start(search::info_command(brew, kind, &kept), started)
        .and_then(|run| run.wait(timeouts))
        .and_then(brew::utf8)
        .map_err(failed)?;
    let packages =
        search::parse_info(&json, kind).map_err(|error| failed(RunError::Output(error)))?;
    Ok(Listed { count, packages })
}

/// Starts `command`, handing `started` its process group as soon as brew
/// starts.
fn start(command: Command, started: &mut impl FnMut(Group)) -> Result<Run, RunError> {
    let run = Run::start(command)?;
    started(run.group());
    Ok(run)
}

/// The relations among `packages`, from `brew info --json=v2 --installed`
/// under `timeouts`, or why there are none.
fn relations_of(
    brew: &Path,
    packages: &[Package],
    timeouts: Timeouts,
    started: &mut impl FnMut(brew::Group),
) -> Result<Relations, String> {
    let json = Run::start(relations::info_command(brew))
        .and_then(|run| {
            started(run.group());
            run.wait(timeouts)
        })
        .and_then(brew::utf8)
        .map_err(|error| format!("brew info failed: {error}"))?;
    relations::parse(&json, packages)
}

/// An input to the worker thread; one about checks carries the wall clock
/// time it happened at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// Look at the clock. Only tests send ticks: with [`Clock::Wall`] the
    /// thread looks by itself.
    Tick(SystemTime),
    /// Refresh the menu without scheduling a check.
    ShowIgnored(bool),
    /// Check Now was chosen.
    CheckNow(SystemTime),
    /// Something changed under Homebrew's prefix.
    HomebrewChanged(SystemTime),
    /// The observer can post alerts from this time on: macOS has just
    /// allowed notifications.
    AlertsAllowed(SystemTime),
    /// Search Homebrew: [`search`]. [`Observer::searched`] hears what it
    /// found.
    Search(Query),
    /// Ask Homebrew what this request would do: `brew upgrade --dry-run` or
    /// `brew install --dry-run` for each kind. [`Observer::planned`] hears
    /// the answer.
    Plan(Request),
    /// Do this request: `brew upgrade --yes` or `brew install --yes` for each
    /// kind, then a check. [`Observer::run_output`] hears each line of brew's
    /// output, and [`Observer::ran`] how each run ended. The [`Stopper`]
    /// stops this request alone, from when it is sent: while it waits behind
    /// a check too.
    Run(Request, Stopper),
    /// A standing opt-in, only valid for the check that selected the names.
    Automatic(Request, Stopper, SystemTime),
}

/// Where the worker thread's idea of the time comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    /// The wall clock. The thread also wakes by itself at the schedule's
    /// deadlines, and at least once a minute.
    Wall,
    /// The inputs: the time starts at the given time and moves to each
    /// input's. The thread acts only on inputs, and a check takes no time.
    Inputs(SystemTime),
}

/// What the worker thread needs to run checks.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The config file, or why there is none to read.
    pub config_file: Result<PathBuf, String>,
    /// The brew to run whatever the config says (`--brew`).
    pub brew_override: Option<PathBuf>,
    /// The limits on a check's runs of brew, and a plan's.
    pub timeouts: Timeouts,
    pub clock: Clock,
    /// The sudo helper an upgrade or install gives brew as `SUDO_ASKPASS`;
    /// with none, brew gets no `SUDO_ASKPASS`.
    pub askpass: Option<PathBuf>,
}

/// Hears from the worker thread, on that thread.
pub trait Observer: Send + 'static {
    /// The status changed: a check, an upgrade or an install started or
    /// finished.
    fn status(&mut self, status: &Status);

    /// A check, which `trigger` started, finished; called before
    /// [`Observer::status`] hears its result.
    fn checked(&mut self, _trigger: Trigger, _outcome: &Outcome) {}

    /// Whether alerts can be posted now: the app runs from its bundle and
    /// macOS allows its notifications. While they cannot, the worker neither
    /// posts nor records any package as reported. The default is no. When
    /// they become possible, the observer sends [`Input::AlertsAllowed`], so
    /// the list need not wait for the next check.
    fn alerts_on(&self) -> bool {
        false
    }

    /// Posts `text` as a notification. Called only while
    /// [`Observer::alerts_on`].
    fn alert(&mut self, _text: &str) {}

    /// A search ended: what it found, or why it failed.
    fn searched(&mut self, _search: &Search) {}

    /// The dry-runs of an [`Input::Plan`] ended.
    fn planned(&mut self, _plan: &Plan) {}

    /// A line of the running upgrade's or install's output, stdout and
    /// stderr merged.
    fn run_output(&mut self, _line: &str) {}

    /// An upgrade or install ended; called before [`Observer::status`] hears
    /// that it has, and before the check that follows it.
    fn ran(&mut self, _ran: &Ran) {}
}

/// Locks `mutex`, even if a thread panicked while holding it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The worker thread.
pub struct Worker {
    thread: JoinHandle<()>,
    /// The process group of the running check's or plan's brew, if one is
    /// running.
    running: Arc<Mutex<Option<Group>>>,
}

impl Worker {
    /// Starts the thread. Its first check starts at once; it ends once every
    /// sender of `inputs` has been dropped and whatever brew was running has
    /// ended.
    pub fn spawn(settings: Settings, inputs: Receiver<Input>, observer: impl Observer) -> Self {
        let running = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&running);
        let thread = thread::Builder::new()
            .name("brew-manager worker".to_owned())
            .spawn(move || run(&settings, &inputs, observer, &shared))
            .expect("the worker thread starts");
        Self { thread, running }
    }

    /// A handle that stops the running check, search or plan, if there is
    /// one, as Quit does.
    pub fn canceller(&self) -> Canceller {
        Canceller(Arc::clone(&self.running))
    }

    /// Waits for the thread to end.
    pub fn join(self) -> thread::Result<()> {
        self.thread.join()
    }
}

/// Stops the worker's running check, search or plan. The default stops
/// nothing.
#[derive(Debug, Clone, Default)]
pub struct Canceller(Arc<Mutex<Option<Group>>>);

impl Canceller {
    /// Sends SIGTERM to the brew of the running check, search or plan, if one
    /// is running: what Quit does. An upgrade's or install's brew is left to
    /// its [`Stopper`].
    pub fn cancel(&self) {
        if let Some(group) = lock(&self.0).as_ref() {
            group.terminate();
        }
    }
}

/// Stops one upgrade or install: the one it is sent with in [`Input::Run`].
/// A stop holds from when it is chosen, so one chosen while the request
/// waits behind a check keeps its brew from starting. A stopper equals only
/// its clones, which stop the same request.
#[derive(Debug, Clone, Default)]
pub struct Stopper(Arc<Mutex<Stopping>>);

#[derive(Debug, Default)]
struct Stopping {
    /// Whether Stop was chosen.
    stopped: bool,
    /// The process group of the request's running brew, if one is running.
    group: Option<Group>,
}

impl Stopper {
    /// Stops the request: its running brew, if one is, gets SIGINT, as
    /// Control-C sends in a terminal, so brew puts back what it was
    /// replacing, and no further run of it starts.
    pub fn stop(&self) {
        let mut stopping = lock(&self.0);
        stopping.stopped = true;
        if let Some(group) = &stopping.group {
            group.interrupt();
        }
    }

    /// Whether Stop was chosen.
    pub fn stopped(&self) -> bool {
        lock(&self.0).stopped
    }
}

impl PartialEq for Stopper {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Stopper {}

/// The time on `clock`: the wall clock's, or `inputs`, the input clock's.
fn time_on(clock: Clock, inputs: SystemTime) -> SystemTime {
    match clock {
        Clock::Wall => SystemTime::now(),
        Clock::Inputs(_) => inputs,
    }
}

fn run(
    settings: &Settings,
    inputs: &Receiver<Input>,
    mut observer: impl Observer,
    running: &Mutex<Option<Group>>,
) {
    let mut schedule = Schedule::new(Config::default().check_interval);
    let mut status = Status::default();
    let mut input_time = match settings.clock {
        Clock::Wall => SystemTime::now(),
        Clock::Inputs(start) => start,
    };
    // What the config said when the last check read it: none before the
    // first check.
    let mut read: Option<Result<Config, String>> = None;
    // The start of the last check whose refresh succeeded.
    let mut refreshed: Option<SystemTime> = None;
    loop {
        let now = time_on(settings.clock, input_time);
        // The config is read again at each look: after each check, at each
        // input, and at each wake on the wall clock.
        if let (Ok(config_file), Some(read)) = (&settings.config_file, &read)
            && config::load(config_file) != *read
        {
            schedule.config_changed();
        }
        if let Some(trigger) = schedule.start_due(now) {
            status.started();
            observer.status(&status);
            let mut outcome = run_check(settings, running, |config| {
                schedule::refresh_due(refreshed, config.refresh_interval, now)
            });
            read = Some(outcome.config.clone());
            // The check ends before its alerts are decided, so alerts allowed
            // while they are come at or after the end, and get a check of
            // their own (see `Schedule::alerts_allowed`).
            let finished = time_on(settings.clock, now);
            alert(settings, &mut outcome, &mut observer);
            match &outcome.refresh {
                Some(Ok(())) => refreshed = Some(now),
                Some(Err(reason)) => log_file::write(&refresh_log_line(finished, reason)),
                None => {}
            }
            log_file::write(&log_line(finished, trigger, &outcome.result));
            if let Ok(config) = &outcome.config {
                status.rules.clone_from(&config.rules);
                schedule.set_interval(config.check_interval);
            }
            schedule.finished(outcome.result.is_ok(), finished);
            observer.checked(trigger, &outcome);
            match outcome.result {
                Ok(found) => status.succeeded(found.packages, found.relations, finished),
                Err(reason) => status.failed(reason),
            }
            observer.status(&status);
            continue;
        }
        let received = match settings.clock {
            Clock::Wall => inputs.recv_timeout(schedule.next_wake(now)),
            Clock::Inputs(_) => inputs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match received {
            Ok(Input::Tick(at)) => input_time = at,
            Ok(Input::ShowIgnored(show)) => {
                status.rules.show_ignored = show;
                observer.status(&status);
            }
            Ok(Input::CheckNow(at)) => {
                schedule.check_now(at);
                input_time = input_time.max(at);
            }
            Ok(Input::HomebrewChanged(at)) => {
                schedule.homebrew_changed(at);
                input_time = input_time.max(at);
            }
            Ok(Input::AlertsAllowed(at)) => {
                schedule.alerts_allowed(at);
                input_time = input_time.max(at);
            }
            Ok(Input::Search(query)) => {
                let search = run_search(settings, query, running, now);
                observer.searched(&search);
            }
            Ok(Input::Plan(request)) => {
                let plan = run_plan(settings, request, running, now);
                observer.planned(&plan);
            }
            Ok(input @ (Input::Run(..) | Input::Automatic(..))) => {
                let (request, stopper, brew) = match input {
                    Input::Run(request, stopper) => (request, stopper, brew_for(settings)),
                    Input::Automatic(request, stopper, at) => {
                        let brew = automatic_brew(settings, &status, &request, at, read.as_ref());
                        (request, stopper, brew)
                    }
                    _ => unreachable!(),
                };
                let verb = request.verb();
                status.changing = Some(verb);
                observer.status(&status);
                let ran = run_request(settings, brew, request, &stopper, &mut observer, now);
                status.changing = None;
                schedule.ran(verb);
                observer.ran(&ran);
                observer.status(&status);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// One check, each brew's process group in `running` while it runs. It
/// refreshes Homebrew's taps if `refresh_due` says so for its config.
fn run_check(
    settings: &Settings,
    running: &Mutex<Option<Group>>,
    refresh_due: impl FnOnce(&Config) -> bool,
) -> Outcome {
    let set = |group| *lock(running) = group;
    let outcome = match &settings.config_file {
        Ok(config_file) => check_with_config(
            config_file,
            settings.brew_override.as_deref(),
            settings.timeouts,
            |group| set(Some(group)),
            log_file::configure,
            refresh_due,
        ),
        Err(error) => Outcome {
            config: Err(error.clone()),
            brew: None,
            refresh: None,
            result: Err(error.clone()),
        },
    };
    set(None);
    outcome
}

/// A search for `query` with the brew a check would run, under the check's
/// time limits, each brew's process group in `running` while it runs; logs
/// how it ended. `now` is the time on the input clock.
fn run_search(
    settings: &Settings,
    query: Query,
    running: &Mutex<Option<Group>>,
    now: SystemTime,
) -> Search {
    let set = |group| *lock(running) = group;
    let result = brew_for(settings)
        .and_then(|brew| search(&brew, &query, settings.timeouts, |group| set(Some(group))));
    set(None);
    let search = Search { query, result };
    log_file::write(&search_log_line(time_on(settings.clock, now), &search));
    search
}

/// The log line for `search`, which ended at `at` (UTC): what it ran, then
/// how many of each kind it found, or why it failed.
fn search_log_line(at: SystemTime, search: &Search) -> String {
    let ended = match &search.result {
        Ok(results) => results.summary(),
        Err(reason) => format!("failed: {}", one_line(reason)),
    };
    run_log_line(at, &search.query.search_text(), &ended)
}

/// The dry-runs for `request`, formulae first, under the check's time
/// limits, each brew's process group in `running` while it runs. None runs
/// after one fails. `now` is the time on the input clock.
fn run_plan(
    settings: &Settings,
    request: Request,
    running: &Mutex<Option<Group>>,
    now: SystemTime,
) -> Plan {
    let result = brew_for(settings).and_then(|brew| {
        request
            .batches()
            .into_iter()
            .map(|batch| dry_run(settings, &brew, batch, running, now))
            .collect()
    });
    Plan { request, result }
}

/// What `brew upgrade --dry-run` or `brew install --dry-run` printed for
/// `batch`, or why it failed; logs how it ended.
fn dry_run(
    settings: &Settings,
    brew: &Path,
    batch: Batch<'_>,
    running: &Mutex<Option<Group>>,
    now: SystemTime,
) -> Result<String, String> {
    let set = |group| *lock(running) = group;
    let command = batch.dry_run_text();
    let result = Run::start(batch.dry_run_command(brew))
        .and_then(|run| {
            set(Some(run.group()));
            run.wait(settings.timeouts)
        })
        .and_then(brew::utf8)
        .map_err(|error| error.to_string());
    set(None);
    let ended = match &result {
        Ok(_) => "ok".to_owned(),
        Err(reason) => format!("failed: {}", one_line(reason)),
    };
    log_file::write(&run_log_line(
        time_on(settings.clock, now),
        &command,
        &ended,
    ));
    result.map_err(|reason| format!("{command} failed: {reason}"))
}

fn automatic_brew(
    settings: &Settings,
    status: &Status,
    request: &Request,
    at: SystemTime,
    checked: Option<&Result<Config, String>>,
) -> Result<PathBuf, String> {
    let path = settings.config_file.as_ref().map_err(Clone::clone)?;
    let config = config::load(path)?;
    if request.verb() != crate::request::Verb::Upgrade
        || status.failure.is_some()
        || status.last_good.as_ref().map(|good| good.at) != Some(at)
        || checked.and_then(|result| result.as_ref().ok()) != Some(&config)
        || !request.keys().iter().all(|key| {
            config.rules.automatic.contains(key)
                && status
                    .upgradable()
                    .any(|p| crate::relations::Key::of(p) == *key)
        })
    {
        return Err("automatic upgrade cancelled: check or settings changed".to_owned());
    }
    find_brew(&config, path, settings.brew_override.as_deref()).map_err(|error| error.to_string())
}

/// The upgrade or install of `request`: `brew upgrade --yes` or
/// `brew install --yes` for each kind, formulae first, with no time limit,
/// handing `observer` each line of brew's output. A run that fails does not
/// keep the next from starting; `stopper` ends the running one and keeps any
/// other from starting. Logs how each ended. `now` is the time on the input
/// clock.
fn run_request(
    settings: &Settings,
    brew: Result<PathBuf, String>,
    request: Request,
    stopper: &Stopper,
    observer: &mut impl Observer,
    now: SystemTime,
) -> Ran {
    let runs = request
        .batches()
        .into_iter()
        .map(|batch| {
            let ended = match &brew {
                Ok(brew) => run_batch(settings, brew, batch, stopper, observer),
                Err(reason) => Ended::Failed(reason.clone()),
            };
            let at = time_on(settings.clock, now);
            log_file::write(&run_log_line(at, &batch.run_text(), &ended_text(&ended)));
            (batch.kind(), ended)
        })
        .collect();
    Ran { request, runs }
}

/// One `brew upgrade --yes` or `brew install --yes` run, unless the request
/// was stopped first. brew starts with `stopper` locked, so a stop either
/// comes first, and keeps it from starting, or finds it running, and
/// interrupts it.
fn run_batch(
    settings: &Settings,
    brew: &Path,
    batch: Batch<'_>,
    stopper: &Stopper,
    observer: &mut impl Observer,
) -> Ended {
    let run = {
        let mut stopping = lock(&stopper.0);
        if stopping.stopped {
            return Ended::Stopped;
        }
        let command = batch.run_command(brew, settings.askpass.as_deref());
        match Run::start_lines(command) {
            Ok(run) => {
                stopping.group = Some(run.group());
                run
            }
            Err(error) => return Ended::Failed(error.to_string()),
        }
    };
    let result = run.wait_lines(Timeouts::NONE, |line| observer.run_output(line));
    lock(&stopper.0).group = None;
    match result {
        Ok(()) => Ended::Finished,
        Err(RunError::Cancelled(_)) => Ended::Stopped,
        Err(error) => Ended::Failed(error.to_string()),
    }
}

/// How a run ended, for the log.
fn ended_text(ended: &Ended) -> String {
    match ended {
        Ended::Finished => "finished".to_owned(),
        Ended::Failed(reason) => format!("failed: {}", one_line(reason)),
        Ended::Stopped => "stopped".to_owned(),
    }
}

/// The log line for a run of `command` that `ended` as it says, at `at`
/// (UTC).
fn run_log_line(at: SystemTime, command: &str, ended: &str) -> String {
    format!("{} {command}: {ended}", utc(at))
}

/// `text` on one line: its line breaks as " | ".
fn one_line(text: &str) -> String {
    text.replace('\n', " | ")
}

/// After a good check, while the config's `notify` is on and the observer
/// can post: posts the packages newly outdated, and records what is
/// reported in the state file beside the config. A state file that cannot
/// be read or written fails the check, so the menu names it, and nothing is
/// posted until it is fixed or removed.
fn alert(settings: &Settings, outcome: &mut Outcome, observer: &mut impl Observer) {
    let (Ok(config_file), Ok(config), Ok(Found { packages, .. })) =
        (&settings.config_file, &outcome.config, &outcome.result)
    else {
        return;
    };
    if !config.notify || !observer.alerts_on() {
        return;
    }
    let path = alerts::state_path(config_file);
    let recorded = alerts::load(&path).and_then(|state| {
        // A choice made while brew ran applies before the notification.
        let rules = config::Rules::load(config_file)?;
        let new = alerts::new_packages(&state, packages, &rules);
        if !new.is_empty() {
            observer.alert(&alerts::text(&new));
        }
        let next = alerts::next_state(&state, packages, &rules);
        if next == state {
            Ok(())
        } else {
            alerts::save(&path, &next)
        }
    });
    if let Err(error) = recorded {
        outcome.result = Err(error);
    }
}

/// The log line for a check's `brew update` that failed for `reason`, in a
/// check that finished at `at` (UTC).
fn refresh_log_line(at: SystemTime, reason: &str) -> String {
    run_log_line(at, "brew update", &format!("failed: {}", one_line(reason)))
}

/// The log line for a check: when it finished (UTC), why it ran, and what it
/// found, with why its relations are unknown if they are.
fn log_line(at: SystemTime, trigger: Trigger, result: &Result<Found, String>) -> String {
    let found = match result {
        Ok(Found {
            packages,
            relations,
        }) => {
            let pinned = packages.iter().filter(|p| p.pinned).count();
            let unknown = match relations {
                Ok(_) => String::new(),
                Err(reason) => format!("; dependencies unknown: {}", one_line(reason)),
            };
            format!(
                "{} outdated, {pinned} of them pinned{unknown}",
                packages.len()
            )
        }
        Err(reason) => format!("failed: {}", one_line(reason)),
    };
    format!("{} check ({trigger:?}): {found}", utc(at))
}

/// `time` as "2026-12-05T14:03:12Z", as each log line starts.
pub fn utc(time: SystemTime) -> String {
    let secs = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    let (days, secs) = (secs / 86_400, secs % 86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// The Gregorian date `days` after 1970-01-01 (Howard Hinnant's
/// `civil_from_days`, for days on or after the epoch).
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brew::Kind;
    use crate::relations::Key;
    use crate::request::Verb;
    use std::os::unix::process::ExitStatusExt;

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn a_check_applies_log_settings_before_finding_brew() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.toml");
        for (text, expected) in [
            ("log_max_size_mb = 1\nlog_keep = 0\n", Some((1, 0))),
            ("log_max_size_mb = 2\nlog_keep = 4\n", Some((2, 4))),
            ("log_keep = 21\n", None),
        ] {
            std::fs::write(&path, text).expect("write config");
            let mut applied = None;
            let outcome = check_with_config(
                &path,
                Some(&dir.path().join("missing-brew")),
                Timeouts::DEFAULT,
                |_| panic!("brew must not run"),
                |config| applied = Some((config.log_max_size_mb, config.log_keep)),
                |_| true,
            );
            assert!(outcome.result.is_err());
            assert_eq!(applied, expected);
        }
    }

    #[test]
    fn utc_formats_dates_across_leap_years() {
        assert_eq!(utc(at(0)), "1970-01-01T00:00:00Z");
        assert_eq!(utc(at(951_782_400)), "2000-02-29T00:00:00Z");
        assert_eq!(utc(at(1_764_943_392)), "2025-12-05T14:03:12Z");
        assert_eq!(utc(at(4_107_542_399)), "2100-02-28T23:59:59Z");
        assert_eq!(utc(at(4_107_542_400)), "2100-03-01T00:00:00Z");
        assert_eq!(
            utc(SystemTime::UNIX_EPOCH - Duration::from_secs(1)),
            "1970-01-01T00:00:00Z"
        );
    }

    #[test]
    fn log_lines_say_why_and_what() {
        let package = |pinned| Package {
            name: "wget".to_owned(),
            kind: Kind::Formula,
            installed_version: "1".to_owned(),
            current_version: "2".to_owned(),
            pinned,
        };
        let found = |relations| {
            Ok(Found {
                packages: vec![package(false), package(true)],
                relations,
            })
        };
        assert_eq!(
            log_line(at(0), Trigger::Start, &found(Ok(Relations::default()))),
            "1970-01-01T00:00:00Z check (Start): 2 outdated, 1 of them pinned"
        );
        let failed = "brew info failed: brew exited with status 1\nError: y".to_owned();
        assert_eq!(
            log_line(at(0), Trigger::Schedule, &found(Err(failed))),
            "1970-01-01T00:00:00Z check (Schedule): 2 outdated, 1 of them pinned; \
             dependencies unknown: brew info failed: brew exited with status 1 | Error: y"
        );
        assert_eq!(
            log_line(
                at(0),
                Trigger::Retry,
                &Err("brew exited with status 1\nError: x".to_owned())
            ),
            "1970-01-01T00:00:00Z check (Retry): failed: brew exited with status 1 | Error: x"
        );
        assert_eq!(
            log_line(
                at(0),
                Trigger::ConfigChanged,
                &found(Ok(Relations::default()))
            ),
            "1970-01-01T00:00:00Z check (ConfigChanged): 2 outdated, 1 of them pinned"
        );
    }

    #[test]
    fn a_failed_refresh_is_logged_on_one_line() {
        assert_eq!(
            refresh_log_line(
                at(0),
                "brew exited with status 1\nError: Fetching /t failed!"
            ),
            "1970-01-01T00:00:00Z brew update: failed: brew exited with status 1 | \
             Error: Fetching /t failed!"
        );
    }

    #[test]
    fn run_log_lines_say_what_ran_and_how_it_ended() {
        assert_eq!(
            run_log_line(
                at(0),
                "brew upgrade --yes --formula zstd lz4",
                &ended_text(&Ended::Finished)
            ),
            "1970-01-01T00:00:00Z brew upgrade --yes --formula zstd lz4: finished"
        );
        assert_eq!(ended_text(&Ended::Stopped), "stopped");
        assert_eq!(
            ended_text(&Ended::Failed(
                "brew exited with status 1\nError: x".to_owned()
            )),
            "failed: brew exited with status 1 | Error: x"
        );
    }

    #[test]
    fn search_log_lines_say_what_ran_and_what_it_found() {
        let query = Query::new("fire").expect("a query");
        let mut results = Results::default();
        results.formulae.count = 6;
        results.casks.count = 16;
        let found = Search {
            query: query.clone(),
            result: Ok(results),
        };
        assert_eq!(
            search_log_line(at(0), &found),
            "1970-01-01T00:00:00Z brew search -- fire: 6 formulae, 16 casks"
        );
        let failed = Search {
            query,
            result: Err("brew info failed: brew exited with status 1\nError: x".to_owned()),
        };
        assert_eq!(
            search_log_line(at(0), &failed),
            "1970-01-01T00:00:00Z brew search -- fire: failed: brew info failed: brew exited \
             with status 1 | Error: x"
        );
    }

    const NO_HOME: &str = "HOME is not set; set HOME to your home folder";

    /// Settings with no config file to read, on the input clock.
    fn no_config() -> Settings {
        Settings {
            config_file: Err(NO_HOME.to_owned()),
            brew_override: None,
            timeouts: Timeouts::DEFAULT,
            clock: Clock::Inputs(at(0)),
            askpass: None,
        }
    }

    #[test]
    fn a_missing_config_file_fails_every_check_with_its_reason() {
        let running = Mutex::new(None);
        let outcome = run_check(&no_config(), &running, |_| true);
        assert_eq!(outcome.config, Err(NO_HOME.to_owned()));
        assert_eq!(outcome.result, Err(NO_HOME.to_owned()));
    }

    /// Hears nothing.
    struct Deaf;

    impl Observer for Deaf {
        fn status(&mut self, _status: &Status) {}
    }

    #[test]
    fn ignore_chosen_during_a_check_suppresses_its_notification() {
        struct Listening;
        impl Observer for Listening {
            fn status(&mut self, _: &Status) {}
            fn alerts_on(&self) -> bool {
                true
            }
            fn alert(&mut self, text: &str) {
                panic!("unexpected alert: {text}")
            }
        }
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.toml");
        let mut outcome = Outcome {
            config: config::load(&path),
            brew: None,
            refresh: None,
            result: Ok(Found {
                packages: vec![Package {
                    kind: Kind::Cask,
                    name: "claude".to_owned(),
                    installed_version: "1".to_owned(),
                    current_version: "2".to_owned(),
                    pinned: false,
                }],
                relations: Ok(Relations::default()),
            }),
        };
        let mut rules = config::Rules::default();
        rules.ignored.insert(Key::new(Kind::Cask, "claude"));
        rules.save(&path).expect("save");
        let settings = Settings {
            config_file: Ok(path.clone()),
            ..no_config()
        };
        alert(&settings, &mut outcome, &mut Listening);
        assert!(outcome.result.is_ok());
        assert!(!alerts::state_path(&path).exists());
    }

    #[test]
    fn a_missing_config_file_fails_plans_and_upgrades_with_its_reason() {
        let running = Mutex::new(None);
        let request = Request::new(
            Verb::Upgrade,
            [
                Key::new(Kind::Formula, "zstd"),
                Key::new(Kind::Cask, "claude"),
            ],
        )
        .expect("a request");
        let plan = run_plan(&no_config(), request.clone(), &running, at(0));
        assert_eq!(plan.result, Err(NO_HOME.to_owned()));
        let ran = run_request(
            &no_config(),
            brew_for(&no_config()),
            request,
            &Stopper::default(),
            &mut Deaf,
            at(0),
        );
        let failed = Ended::Failed(NO_HOME.to_owned());
        assert_eq!(
            ran.runs,
            [(Kind::Formula, failed.clone()), (Kind::Cask, failed)]
        );
    }

    #[test]
    fn cancelling_with_nothing_running_does_nothing() {
        Canceller::default().cancel();
    }

    #[test]
    fn a_stop_with_no_brew_running_holds_for_the_next_run() {
        let stopper = Stopper::default();
        stopper.stop();
        assert!(stopper.stopped());
    }

    #[test]
    fn a_stop_sends_the_running_brew_sigint() {
        let mut command = std::process::Command::new("/bin/sleep");
        command.arg("86400");
        let run = Run::start(command).expect("sleep starts");
        let stopper = Stopper::default();
        lock(&stopper.0).group = Some(run.group());
        stopper.stop();
        let Err(RunError::Cancelled(status)) = run.wait(Timeouts::DEFAULT) else {
            panic!("sleep was not cancelled");
        };
        assert_eq!(status.signal(), Some(libc::SIGINT));
    }

    #[test]
    fn a_stopper_equals_only_its_clones() {
        let stopper = Stopper::default();
        assert_eq!(stopper, stopper.clone());
        assert_ne!(stopper, Stopper::default());
    }
}
