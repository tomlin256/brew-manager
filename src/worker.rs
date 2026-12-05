// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Running checks: one check as the app and `--check-once` both run it, and
//! the worker thread that runs them when [`Schedule`] says.
//!
//! The thread reads its inputs from a channel and runs each check itself,
//! so inputs sent during a check wait for it to end. Each input carries the
//! wall clock time it was sent at, which is what the schedule goes by.

use crate::alerts;
use crate::brew::{self, Group, Package, Run, Timeouts};
use crate::config::{self, Config};
use crate::relations::{self, Relations};
use crate::schedule::{Schedule, Trigger};
use crate::status::Status;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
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
    /// The config the check read, if it could; its interval and `notify`
    /// apply from this check on.
    pub config: Option<Config>,
    /// The brew the check ran, if one was found.
    pub brew: Option<PathBuf>,
    /// What the check found, or why it failed.
    pub result: Result<Found, String>,
}

/// One check: reads the config at `config_file`, finds brew (`brew_override`,
/// else the config's `brew_path`, else Homebrew's standard paths), and runs
/// `brew outdated --json=v2` under `timeouts`. When that finds anything,
/// `brew info --json=v2 --installed` follows, for the relations among the
/// packages; its failure leaves the check good. `started` gets each run's
/// process group as soon as brew starts, so the caller can cancel it.
pub fn check(
    config_file: &Path,
    brew_override: Option<&Path>,
    timeouts: Timeouts,
    mut started: impl FnMut(brew::Group),
) -> Outcome {
    let config = match config::load(config_file) {
        Ok(config) => config,
        Err(error) => {
            return Outcome {
                config: None,
                brew: None,
                result: Err(error),
            };
        }
    };
    let configured = brew_override.or(config.brew_path.as_deref());
    let brew = match brew::find(configured, &brew::standard_paths(), config_file) {
        Ok(brew) => brew,
        Err(error) => {
            return Outcome {
                config: Some(config),
                brew: None,
                result: Err(error.to_string()),
            };
        }
    };
    let result = Run::start(brew::outdated_command(&brew))
        .and_then(|run| {
            started(run.group());
            run.wait(timeouts)
        })
        .and_then(brew::packages)
        .map_err(|error| error.to_string());
    let result = result.map(|packages| {
        let relations = if packages.is_empty() {
            Ok(Relations::default())
        } else {
            relations_of(&brew, &packages, timeouts, &mut started)
        };
        Found {
            packages,
            relations,
        }
    });
    Outcome {
        config: Some(config),
        brew: Some(brew),
        result,
    }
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

/// An input to the worker thread, with the wall clock time it happened at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// Look at the clock. Only tests send ticks: with [`Clock::Wall`] the
    /// thread looks by itself.
    Tick(SystemTime),
    /// Check Now was chosen.
    CheckNow(SystemTime),
    /// Something changed under Homebrew's prefix.
    HomebrewChanged(SystemTime),
    /// The observer can post alerts from this time on: macOS has just
    /// allowed notifications.
    AlertsAllowed(SystemTime),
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
    pub timeouts: Timeouts,
    pub clock: Clock,
}

/// Hears from the worker thread, on that thread.
pub trait Observer: Send + 'static {
    /// The status changed: a check started or finished.
    fn status(&mut self, status: &Status);

    /// A check finished; called before [`Observer::status`] hears its
    /// result.
    fn checked(&mut self, _outcome: &Outcome) {}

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
}

/// The worker thread.
pub struct Worker {
    thread: JoinHandle<()>,
    running: Arc<Mutex<Option<Group>>>,
}

impl Worker {
    /// Starts the thread. Its first check starts at once; it ends once every
    /// sender of `inputs` has been dropped and any running check has ended.
    pub fn spawn(settings: Settings, inputs: Receiver<Input>, observer: impl Observer) -> Self {
        let running = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&running);
        let thread = thread::Builder::new()
            .name("brew-manager worker".to_owned())
            .spawn(move || run(&settings, &inputs, observer, &shared))
            .expect("the worker thread starts");
        Self { thread, running }
    }

    /// A handle that stops the running check, if there is one, as Quit does.
    pub fn canceller(&self) -> Canceller {
        Canceller(Arc::clone(&self.running))
    }

    /// Waits for the thread to end.
    pub fn join(self) -> thread::Result<()> {
        self.thread.join()
    }
}

/// Stops the worker's running check. The default stops nothing.
#[derive(Debug, Clone, Default)]
pub struct Canceller(Arc<Mutex<Option<Group>>>);

impl Canceller {
    /// Sends SIGTERM to the running check's brew, if a check is running.
    pub fn cancel(&self) {
        let running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(group) = running.as_ref() {
            group.terminate();
        }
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
    loop {
        let now = match settings.clock {
            Clock::Wall => SystemTime::now(),
            Clock::Inputs(_) => input_time,
        };
        if let Some(trigger) = schedule.start_due(now) {
            status.started();
            observer.status(&status);
            let mut outcome = run_check(settings, running);
            // The check ends before its alerts are decided, so alerts allowed
            // while they are come at or after the end, and get a check of
            // their own (see `Schedule::alerts_allowed`).
            let finished = match settings.clock {
                Clock::Wall => SystemTime::now(),
                Clock::Inputs(_) => now,
            };
            alert(settings, &mut outcome, &mut observer);
            eprintln!("{}", log_line(finished, trigger, &outcome.result));
            if let Some(config) = &outcome.config {
                schedule.set_interval(config.check_interval);
            }
            schedule.finished(outcome.result.is_ok(), finished);
            observer.checked(&outcome);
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
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// One check, its brew's process group in `running` while it runs.
fn run_check(settings: &Settings, running: &Mutex<Option<Group>>) -> Outcome {
    let set = |group| *running.lock().unwrap_or_else(PoisonError::into_inner) = group;
    let outcome = match &settings.config_file {
        Ok(config_file) => check(
            config_file,
            settings.brew_override.as_deref(),
            settings.timeouts,
            |group| set(Some(group)),
        ),
        Err(error) => Outcome {
            config: None,
            brew: None,
            result: Err(error.clone()),
        },
    };
    set(None);
    outcome
}

/// After a good check, while the config's `notify` is on and the observer
/// can post: posts the packages newly outdated, and records what is
/// reported in the state file beside the config. A state file that cannot
/// be read or written fails the check, so the menu names it, and nothing is
/// posted until it is fixed or removed.
fn alert(settings: &Settings, outcome: &mut Outcome, observer: &mut impl Observer) {
    let (Ok(config_file), Some(config), Ok(Found { packages, .. })) =
        (&settings.config_file, &outcome.config, &outcome.result)
    else {
        return;
    };
    if !config.notify || !observer.alerts_on() {
        return;
    }
    let path = alerts::state_path(config_file);
    let recorded = alerts::load(&path).and_then(|state| {
        let new = alerts::new_packages(&state, packages);
        if !new.is_empty() {
            observer.alert(&alerts::text(&new));
        }
        let next = alerts::next_state(&state, packages);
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

/// The log line for a check: when it finished (UTC), why it ran, and what it
/// found, with why its relations are unknown if they are.
fn log_line(at: SystemTime, trigger: Trigger, result: &Result<Found, String>) -> String {
    let one_line = |reason: &str| reason.replace('\n', " | ");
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

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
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
    }

    #[test]
    fn a_missing_config_file_fails_every_check_with_its_reason() {
        let settings = Settings {
            config_file: Err("HOME is not set; set HOME to your home folder".to_owned()),
            brew_override: None,
            timeouts: Timeouts::DEFAULT,
            clock: Clock::Inputs(at(0)),
        };
        let running = Mutex::new(None);
        let outcome = run_check(&settings, &running);
        assert!(outcome.config.is_none());
        assert_eq!(
            outcome.result,
            Err("HOME is not set; set HOME to your home folder".to_owned())
        );
    }

    #[test]
    fn cancelling_with_no_check_running_does_nothing() {
        Canceller(Arc::new(Mutex::new(None))).cancel();
    }
}
