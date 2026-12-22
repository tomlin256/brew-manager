// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! One check, and the worker thread, with the stand-in `brew`
//! (`tests/fixtures/fake-brew`) as a real process.
//!
//! The thread runs on its input clock: it acts only on the inputs a test
//! sends, which carry their own times. A test sends its inputs, drops the
//! sender, and joins the thread, so every status it published is in hand and
//! nothing waits on a timer.

use brew_manager::brew::{Kind, RunError, Timeouts};
use brew_manager::config::Config;
use brew_manager::relations::Key;
use brew_manager::request::{Ended, Plan, Ran, Request, Verb};
use brew_manager::schedule::Trigger;
use brew_manager::search::{Listed, Query, Search};
use brew_manager::status::Status;
use brew_manager::worker::{self, Clock, Input, Stopper};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// What a stand-in brew does when run: `json`, `exit` and `stderr` for
/// `brew outdated`, `update_exit`, `update_stderr` and `update_block` the same
/// for `brew update`, and `block`, a FIFO that a blocked `brew outdated`
/// writes its pids to (`""` for none); `info` (a fixture, or `""` for no
/// output) and
/// `info_exit` for `brew info`; `dry_run_exit` for `brew upgrade --dry-run`
/// and `brew install --dry-run`; and for `brew upgrade --yes` and
/// `brew install --yes`, `fail`, the kind option (`--formula` or `--cask`)
/// whose run fails, and `run_block`, a FIFO that a blocked run writes its
/// pids to (`""` for none); for `brew search -- TEXT` and
/// `brew search --formula -- TEXT`, `search` and `search_formula`, the
/// fixtures they print (`""` for none: nothing found), and `search_block`, a
/// FIFO that a blocked search writes its pids to; and for `brew info` with
/// names, `found`, the fixture it prints, and `found_exit`.
struct Stand<'a> {
    json: &'a str,
    exit: u8,
    stderr: &'a str,
    update_exit: u8,
    update_stderr: &'a str,
    update_block: &'a str,
    block: &'a str,
    info: &'a str,
    info_exit: u8,
    dry_run_exit: u8,
    fail: &'a str,
    run_block: &'a str,
    search: &'a str,
    search_formula: &'a str,
    search_block: &'a str,
    found: &'a str,
    found_exit: u8,
}

const EMPTY: Stand<'static> = Stand {
    json: "outdated-empty.json",
    exit: 0,
    stderr: "",
    update_exit: 0,
    update_stderr: "",
    update_block: "",
    block: "",
    info: "info-installed.json",
    info_exit: 0,
    dry_run_exit: 0,
    fail: "",
    run_block: "",
    search: "",
    search_formula: "",
    search_block: "",
    found: "",
    found_exit: 0,
};

/// Outdated packages that `info-installed.json` lists, some needing others.
const RELATED: Stand<'static> = Stand {
    json: "outdated-related.json",
    ..EMPTY
};

/// A script in `dir` that runs the stand-in as `stand` says, logging each
/// run to `<dir>/runs`. The settings live in the script, since a test cannot
/// set the environment of the process it runs in.
fn stand_in(dir: &Path, stand: &Stand) -> PathBuf {
    let brew = dir.join("brew");
    let fixture = |name: &str| {
        if name.is_empty() {
            String::new()
        } else {
            fixtures().join(name).display().to_string()
        }
    };
    let (info, search) = (fixture(stand.info), fixture(stand.search));
    let (search_formula, found) = (fixture(stand.search_formula), fixture(stand.found));
    let script = format!(
        "#!/bin/sh\nFAKE_BREW_JSON='{}' FAKE_BREW_EXIT={} FAKE_BREW_STDERR='{}' \
         FAKE_BREW_UPDATE_EXIT={} FAKE_BREW_UPDATE_STDERR='{}' \
         FAKE_BREW_UPDATE_BLOCK='{}' \
         FAKE_BREW_BLOCK='{}' FAKE_BREW_INFO_JSON='{info}' FAKE_BREW_INFO_EXIT={} \
         FAKE_BREW_DRY_RUN_EXIT={} FAKE_BREW_FAIL='{}' FAKE_BREW_RUN_BLOCK='{}' \
         FAKE_BREW_SEARCH='{search}' FAKE_BREW_SEARCH_FORMULA='{search_formula}' \
         FAKE_BREW_SEARCH_BLOCK='{}' FAKE_BREW_INFO_FOUND='{found}' \
         FAKE_BREW_INFO_FOUND_EXIT={} FAKE_BREW_LOG='{}' exec '{}' \"$@\"\n",
        fixtures().join(stand.json).display(),
        stand.exit,
        stand.stderr,
        stand.update_exit,
        stand.update_stderr,
        stand.update_block,
        stand.block,
        stand.info_exit,
        stand.dry_run_exit,
        stand.fail,
        stand.run_block,
        stand.search_block,
        stand.found_exit,
        dir.join("runs").display(),
        fixtures().join("fake-brew").display()
    );
    std::fs::write(&brew, script).expect("write the stand-in");
    let made = std::process::Command::new("/bin/chmod")
        .arg("+x")
        .arg(&brew)
        .status()
        .expect("chmod runs");
    assert!(made.success());
    brew
}

/// The arguments of each run of the stand-in in `dir`, in order.
fn log(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("runs")).map_or_else(
        |_| Vec::new(),
        |log| log.lines().map(str::to_owned).collect(),
    )
}

/// How many checks ran the stand-in in `dir`: its runs of `brew outdated`.
fn runs(dir: &Path) -> usize {
    log(dir)
        .iter()
        .filter(|run| *run == "outdated --json=v2")
        .count()
}

/// How many times the stand-in in `dir` ran `brew update`.
fn updates(dir: &Path) -> usize {
    log(dir).iter().filter(|run| *run == "update").count()
}

/// A `brew update` that could not fetch a tap.
const UNFETCHED: Stand<'static> = Stand {
    update_exit: 1,
    update_stderr: "Error: Fetching /t failed!",
    ..RELATED
};

#[test]
fn check_reads_the_config_runs_brew_and_hands_over_its_group() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(
        dir.path(),
        &Stand {
            json: "outdated-pinned.json",
            ..EMPTY
        },
    );
    let config = dir.path().join("config.toml");
    std::fs::write(&config, "check_interval_hours = 2\n").expect("write config");
    let mut handed_over = false;
    let outcome = worker::check(&config, Some(&brew), Timeouts::DEFAULT, |_group| {
        handed_over = true;
    });
    assert!(handed_over, "the run's group was not handed over");
    let config = outcome.config.expect("the config was read");
    assert_eq!(config.check_interval, Duration::from_secs(2 * 3600));
    let names: Vec<_> = outcome
        .result
        .expect("the check succeeds")
        .packages
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(names, ["node", "wget"]);
}

#[test]
fn check_runs_the_configured_brew_when_there_is_no_override() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let config = dir.path().join("config.toml");
    std::fs::write(&config, format!("brew_path = \"{}\"\n", brew.display())).expect("write");
    let outcome = worker::check(&config, None, Timeouts::DEFAULT, |_| {});
    assert_eq!(outcome.result.map(|found| found.packages), Ok(Vec::new()));
    assert_eq!(runs(dir.path()), 1);
}

#[test]
fn check_with_a_bad_config_runs_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let config = dir.path().join("config.toml");
    std::fs::write(&config, "notify = \"yes\"\n").expect("write config");
    let outcome = worker::check(&config, Some(&brew), Timeouts::DEFAULT, |_| {});
    let reason = format!(
        "{}: notify must be true or false, not \"yes\"",
        config.display()
    );
    assert_eq!(outcome.config, Err(reason.clone()));
    assert_eq!(outcome.result, Err(reason));
    assert_eq!(runs(dir.path()), 0);
}

#[test]
fn check_with_a_missing_brew_fails_naming_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let config = dir.path().join("config.toml");
    let missing = Path::new("/nonexistent/brew");
    let outcome = worker::check(&config, Some(missing), Timeouts::DEFAULT, |_| {});
    assert_eq!(
        outcome.config,
        Ok(Config::default()),
        "no file gives the defaults"
    );
    let error = outcome.result.expect_err("the check fails");
    assert!(
        error.starts_with("cannot run /nonexistent/brew: "),
        "{error}"
    );
}

/// One check with the stand-in in `dir` doing as `stand` says, with no
/// config file; also returns how many runs' groups were handed over.
fn check_with(dir: &Path, stand: &Stand) -> (worker::Outcome, usize) {
    let brew = stand_in(dir, stand);
    let mut groups = 0;
    let config = dir.join("config.toml");
    let outcome = worker::check(&config, Some(&brew), Timeouts::DEFAULT, |_| groups += 1);
    (outcome, groups)
}

/// Makes a FIFO in `dir`.
fn fifo(dir: &Path) -> PathBuf {
    let fifo = dir.join("pids");
    let made = std::process::Command::new("/usr/bin/mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "mkfifo {}", fifo.display());
    fifo
}

#[test]
fn a_failed_refresh_leaves_the_check_good_and_carries_why() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (outcome, _) = check_with(dir.path(), &UNFETCHED);
    assert_eq!(
        outcome.refresh,
        Some(Err(
            "brew exited with status 1\nError: Fetching /t failed!".to_owned()
        ))
    );
    assert_eq!(
        outcome.result.expect("the check succeeds").packages.len(),
        5
    );
}

/// With no time to run at all, a refresh that would never end times out: a
/// failure that, not being a cancel, a check goes on from.
#[test]
fn a_refresh_past_its_time_limit_times_out() {
    let dir = tempfile::tempdir().expect("temp dir");
    let fifo = fifo(dir.path());
    let brew = stand_in(
        dir.path(),
        &Stand {
            update_block: fifo.to_str().expect("a UTF-8 path"),
            ..EMPTY
        },
    );
    let timeouts = Timeouts {
        run: Duration::ZERO,
        ..Timeouts::DEFAULT
    };
    let error = worker::refresh(&brew, timeouts, |_| {}).expect_err("it times out");
    assert!(matches!(error, RunError::TimedOut { .. }), "{error}");
}

fn formula(name: &str) -> Key {
    Key::new(Kind::Formula, name)
}

fn cask(name: &str) -> Key {
    Key::new(Kind::Cask, name)
}

#[test]
fn a_check_that_finds_packages_reads_their_relations() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (outcome, groups) = check_with(dir.path(), &RELATED);
    assert_eq!(
        log(dir.path()),
        ["update", "outdated --json=v2", "info --json=v2 --installed"]
    );
    assert_eq!(groups, 3, "each run's group is handed over");
    let found = outcome.result.expect("the check succeeds");
    assert_eq!(found.packages.len(), 5);
    let relations = found.relations.expect("the relations were read");
    assert_eq!(
        relations.needs(&formula("zstd")),
        [&formula("lz4"), &formula("xz")]
    );
    assert_eq!(
        relations.needs(&cask("wine-stable")),
        [&cask("gstreamer-runtime")]
    );
    assert_eq!(relations.used_by(&formula("lz4")), [&formula("zstd")]);
}

#[test]
fn a_check_that_finds_nothing_still_loads_show_all() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (outcome, groups) = check_with(dir.path(), &EMPTY);
    assert_eq!(
        log(dir.path()),
        ["update", "outdated --json=v2", "info --json=v2 --installed"]
    );
    assert_eq!(groups, 3);
    let found = outcome.result.expect("the check succeeds");
    assert!(found.packages.is_empty());
    assert!(
        found
            .relations
            .unwrap()
            .current
            .contains_key(&formula("lz4"))
    );
}

#[test]
fn a_failed_info_leaves_the_packages_and_carries_why() {
    let cases = [
        (
            Stand {
                info_exit: 1,
                ..RELATED
            },
            "brew info failed: brew exited with status 1",
        ),
        (
            Stand {
                info: "not-json.txt",
                ..RELATED
            },
            "brew info printed output that does not parse: expected value at line 1 column 1",
        ),
        (
            Stand {
                info: "",
                ..RELATED
            },
            "brew info printed output that does not parse: EOF while parsing a value at line 1 \
             column 0",
        ),
        (
            Stand {
                info: "outdated-empty.json",
                ..RELATED
            },
            "brew info does not list the formula lz4, which brew outdated lists",
        ),
    ];
    for (stand, reason) in cases {
        let dir = tempfile::tempdir().expect("temp dir");
        let (outcome, _) = check_with(dir.path(), &stand);
        let found = outcome.result.expect("the check succeeds");
        assert_eq!(found.packages.len(), 5, "{reason}");
        assert_eq!(found.relations, Err(reason.to_owned()));
    }
}

/// What an observer heard from the worker, in order.
#[derive(Debug)]
enum Heard {
    Status(Status),
    /// A check, which the trigger started, finished, having run this brew.
    Checked(Trigger, Option<PathBuf>),
    /// A notification was posted with this text.
    Alert(String),
    /// A search ended.
    Searched(Search),
    /// A plan's dry-runs ended.
    Planned(Plan),
    /// A line of an upgrade's or install's output.
    Output(String),
    /// An upgrade or install ended.
    Ran(Ran),
}

/// Sends what it hears to a channel. It can post alerts from the check
/// numbered `alerts_from` on, counting from 0.
struct Record {
    heard: mpsc::Sender<Heard>,
    alerts_from: usize,
    /// The checks finished so far.
    checks: usize,
    /// Runs as each check ends, with how many have ended, counting from 1:
    /// on the worker's thread, so before the worker looks at the config
    /// again.
    edit: Box<dyn FnMut(usize) + Send>,
}

/// An `alerts_from` for an observer that never posts.
const NEVER: usize = usize::MAX;

impl Record {
    /// An observer that sends what it hears to `heard`, can post alerts from
    /// the check numbered `alerts_from` on, and edits nothing.
    fn new(heard: mpsc::Sender<Heard>, alerts_from: usize) -> Self {
        Self {
            heard,
            alerts_from,
            checks: 0,
            edit: Box::new(|_| {}),
        }
    }
}

impl worker::Observer for Record {
    fn status(&mut self, status: &Status) {
        self.heard
            .send(Heard::Status(status.clone()))
            .expect("the test is listening");
    }

    fn checked(&mut self, trigger: Trigger, outcome: &worker::Outcome) {
        self.checks += 1;
        (self.edit)(self.checks);
        self.heard
            .send(Heard::Checked(trigger, outcome.brew.clone()))
            .expect("the test is listening");
    }

    fn alerts_on(&self) -> bool {
        self.checks >= self.alerts_from
    }

    fn alert(&mut self, text: &str) {
        self.heard
            .send(Heard::Alert(text.to_owned()))
            .expect("the test is listening");
    }

    fn searched(&mut self, search: &Search) {
        self.heard
            .send(Heard::Searched(search.clone()))
            .expect("the test is listening");
    }

    fn planned(&mut self, plan: &Plan) {
        self.heard
            .send(Heard::Planned(plan.clone()))
            .expect("the test is listening");
    }

    fn run_output(&mut self, line: &str) {
        self.heard
            .send(Heard::Output(line.to_owned()))
            .expect("the test is listening");
    }

    fn ran(&mut self, ran: &Ran) {
        self.heard
            .send(Heard::Ran(ran.clone()))
            .expect("the test is listening");
    }
}

/// `secs` after the input clock's start.
fn after(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + secs)
}

/// The worker's whole run with the stand-in in `dir` and the config file
/// `<dir>/config.toml`: starts it at `after(0)`, sends `inputs`, drops the
/// sender and joins the thread. Returns everything the observer heard.
fn run_worker(dir: &Path, brew: &Path, inputs: &[Input]) -> Vec<Heard> {
    run_worker_alerting(dir, brew, inputs, NEVER)
}

/// [`run_worker`] with an observer that can post alerts from the check
/// numbered `alerts_from` on, counting from 0.
fn run_worker_alerting(
    dir: &Path,
    brew: &Path,
    inputs: &[Input],
    alerts_from: usize,
) -> Vec<Heard> {
    run_worker_with(settings(dir, brew), inputs, alerts_from)
}

/// The settings for the stand-in in `dir` and the config file
/// `<dir>/config.toml`, on the input clock from `after(0)`, with no sudo
/// helper.
fn settings(dir: &Path, brew: &Path) -> worker::Settings {
    worker::Settings {
        config_file: Ok(dir.join("config.toml")),
        brew_override: Some(brew.to_path_buf()),
        timeouts: Timeouts::DEFAULT,
        clock: Clock::Inputs(after(0)),
        askpass: None,
    }
}

/// The worker's whole run with `settings`: sends `inputs`, drops the sender
/// and joins the thread. Its observer can post alerts from the check
/// numbered `alerts_from` on. Returns everything the observer heard.
fn run_worker_with(settings: worker::Settings, inputs: &[Input], alerts_from: usize) -> Vec<Heard> {
    run_worker_editing_with(settings, inputs, alerts_from, |_| {})
}

/// [`run_worker`] with an observer that runs `edit` as each check ends
/// (see [`Record`]).
fn run_worker_editing(
    dir: &Path,
    brew: &Path,
    inputs: &[Input],
    edit: impl FnMut(usize) + Send + 'static,
) -> Vec<Heard> {
    run_worker_editing_with(settings(dir, brew), inputs, NEVER, edit)
}

/// [`run_worker_with`] with an observer that runs `edit` as each check ends
/// (see [`Record`]).
fn run_worker_editing_with(
    settings: worker::Settings,
    inputs: &[Input],
    alerts_from: usize,
    edit: impl FnMut(usize) + Send + 'static,
) -> Vec<Heard> {
    let (heard_tx, heard) = mpsc::channel();
    let (input_tx, input_rx) = mpsc::channel();
    let observer = Record {
        edit: Box::new(edit),
        ..Record::new(heard_tx, alerts_from)
    };
    let worker = worker::Worker::spawn(settings, input_rx, observer);
    for input in inputs {
        input_tx
            .send(input.clone())
            .expect("the worker is listening");
    }
    drop(input_tx);
    worker.join().expect("the worker thread ends cleanly");
    heard.try_iter().collect()
}

/// Checks that `heard` is `count` checks' worth, each a running status, the
/// check's brew, then its result, with any alerts left out; returns the
/// results.
fn assert_checks(heard: &[Heard], count: usize) -> Vec<&Status> {
    let checks: Vec<_> = heard
        .iter()
        .filter(|heard| !matches!(heard, Heard::Alert(_)))
        .collect();
    assert_eq!(checks.len(), 3 * count, "{heard:#?}");
    checks
        .chunks(3)
        .map(|check| match check {
            [
                Heard::Status(start),
                Heard::Checked(..),
                Heard::Status(result),
            ] => {
                assert!(start.running, "{start:?}");
                assert!(!result.running, "{result:?}");
                result
            }
            other => panic!("not a check: {other:#?}"),
        })
        .collect()
}

/// The brew each check ran.
fn brews(heard: &[Heard]) -> Vec<Option<PathBuf>> {
    heard
        .iter()
        .filter_map(|heard| match heard {
            Heard::Checked(_, brew) => Some(brew.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_due_tick_gives_one_check_and_a_tick_before_it_none() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(
        dir.path(),
        &Stand {
            json: "outdated-pinned.json",
            ..EMPTY
        },
    );
    let interval = 6 * 3600;
    let ticks = [interval - 1, interval].map(|secs| Input::Tick(after(secs)));
    let heard = run_worker(dir.path(), &brew, &ticks);
    assert_eq!(runs(dir.path()), 2, "the start's check and the due one");
    let results = assert_checks(&heard, 2);
    let good = results[1].last_good.as_ref().expect("a good check");
    assert_eq!(good.at, after(interval));
    assert_eq!(good.packages.len(), 2);
    assert_eq!(results[1].failure, None);
}

#[test]
fn the_status_of_a_good_check_carries_its_relations() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &RELATED);
    let heard = run_worker(dir.path(), &brew, &[]);
    let results = assert_checks(&heard, 1);
    let good = results[0].last_good.as_ref().expect("a good check");
    let relations = good.relations.as_ref().expect("the relations were read");
    assert_eq!(
        relations.needs(&formula("zstd")),
        [&formula("lz4"), &formula("xz")]
    );
}

#[test]
fn the_observer_hears_the_brew_each_check_ran() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let heard = run_worker(dir.path(), &brew, &[Input::CheckNow(after(10))]);
    assert_eq!(brews(&heard), [Some(brew.clone()), Some(brew)]);
}

#[test]
fn check_now_gives_a_check() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let heard = run_worker(dir.path(), &brew, &[Input::CheckNow(after(10))]);
    assert_eq!(runs(dir.path()), 2, "the start's check and Check Now's");
    let results = assert_checks(&heard, 2);
    let good = results[1].last_good.as_ref().expect("a good check");
    assert_eq!(good.at, after(10));
}

#[test]
fn check_now_pressed_during_a_check_gives_no_second_check() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    // On the input clock a check takes no time: the start's check ran at
    // after(0), which is when this press happened.
    let heard = run_worker(dir.path(), &brew, &[Input::CheckNow(after(0))]);
    assert_eq!(runs(dir.path()), 1);
    assert_checks(&heard, 1);
}

#[test]
fn homebrew_changes_give_one_check_once_they_are_30_s_quiet() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    // The second change restarts the quiet time: the check is due at 140 s.
    let inputs = [
        Input::HomebrewChanged(after(100)),
        Input::HomebrewChanged(after(110)),
        Input::Tick(after(139)),
        Input::Tick(after(140)),
    ];
    let heard = run_worker(dir.path(), &brew, &inputs);
    assert_eq!(runs(dir.path()), 2, "the start's check and the change's");
    let results = assert_checks(&heard, 2);
    let good = results[1].last_good.as_ref().expect("a good check");
    assert_eq!(good.at, after(140));
}

#[test]
fn homebrew_changes_from_before_a_check_give_no_check_and_later_ones_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    // On the input clock the upgrade takes no time, and its check starts at
    // after(100). The changes it made were stamped before that, and queued
    // in the inputs while it ran: its check saw them (#11).
    let mut inputs = vec![
        Input::Tick(after(100)),
        Input::Run(request(&[formula("zstd")]), Stopper::default()),
    ];
    inputs.extend((60..65).map(|secs| Input::HomebrewChanged(after(secs))));
    inputs.extend([
        Input::HomebrewChanged(after(99)),
        Input::Tick(after(200)),
        Input::HomebrewChanged(after(300)),
        Input::Tick(after(329)),
        Input::Tick(after(330)),
    ]);
    let heard = run_worker(dir.path(), &brew, &inputs);
    assert_eq!(
        triggers(&heard),
        [Trigger::Start, Trigger::Upgraded, Trigger::HomebrewChanged]
    );
    assert_eq!(runs(dir.path()), 3);
    let Some(Heard::Status(last)) = heard.last() else {
        panic!("not a status last: {heard:#?}");
    };
    let good = last.last_good.as_ref().expect("a good check");
    assert_eq!(good.at, after(330));
}

#[test]
fn a_failing_brew_gives_a_status_carrying_the_failure() {
    let dir = tempfile::tempdir().expect("temp dir");
    let failing = Stand {
        exit: 1,
        stderr: "Error: no network",
        ..EMPTY
    };
    let brew = stand_in(dir.path(), &failing);
    let heard = run_worker(dir.path(), &brew, &[]);
    assert_eq!(runs(dir.path()), 1);
    let results = assert_checks(&heard, 1);
    assert_eq!(
        results[0].failure.as_deref(),
        Some("brew exited with status 1\nError: no network")
    );
    assert_eq!(results[0].last_good, None);
    assert_eq!(brews(&heard), [Some(brew)], "the failed check ran it");
}

#[test]
fn failed_checks_are_retried_after_1_then_2_min() {
    let dir = tempfile::tempdir().expect("temp dir");
    let failing = Stand {
        exit: 1,
        stderr: "Error: no network",
        ..EMPTY
    };
    let brew = stand_in(dir.path(), &failing);
    let ticks = [59, 60, 179, 180].map(|secs| Input::Tick(after(secs)));
    let heard = run_worker(dir.path(), &brew, &ticks);
    assert_eq!(
        runs(dir.path()),
        3,
        "the start, then retries at 1 and 3 min"
    );
    assert_checks(&heard, 3);
}

#[test]
fn the_config_interval_applies_from_the_check_that_read_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    std::fs::write(dir.path().join("config.toml"), "check_interval_hours = 1\n").expect("write");
    let ticks = [3599, 3600].map(|secs| Input::Tick(after(secs)));
    let heard = run_worker(dir.path(), &brew, &ticks);
    assert_eq!(
        runs(dir.path()),
        2,
        "the start's check and one an hour later"
    );
    assert_checks(&heard, 2);
}

#[test]
fn by_default_every_check_refreshes() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let inputs = [Input::CheckNow(after(1)), Input::Tick(after(1 + 6 * 3600))];
    let heard = run_worker(dir.path(), &brew, &inputs);
    assert_checks(&heard, 3);
    assert_eq!(updates(dir.path()), 3);
}

#[test]
fn a_refresh_waits_for_its_interval() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    write_config(dir.path(), "refresh_interval_hours = 6\n");
    let inputs = [3600, 6 * 3600].map(|secs| Input::CheckNow(after(secs)));
    let heard = run_worker(dir.path(), &brew, &inputs);
    assert_checks(&heard, 3);
    let check = ["outdated --json=v2", "info --json=v2 --installed"];
    let refreshed = ["update", check[0], check[1]];
    assert_eq!(
        log(dir.path()),
        [&refreshed[..], &check[..], &refreshed[..]].concat(),
        "the start, 1 h later, and 6 h after the start"
    );
}

#[test]
fn a_failed_refresh_is_tried_again_at_the_next_check() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &UNFETCHED);
    write_config(dir.path(), "refresh_interval_hours = 6\n");
    let heard = run_worker(dir.path(), &brew, &[Input::CheckNow(after(60))]);
    for result in assert_checks(&heard, 2) {
        assert_eq!(result.failure, None);
    }
    assert_eq!(updates(dir.path()), 2);
}

#[test]
fn a_cancelled_refresh_fails_the_check_and_runs_nothing_more() {
    let dir = tempfile::tempdir().expect("temp dir");
    let fifo = fifo(dir.path());
    let brew = stand_in(
        dir.path(),
        &Stand {
            update_block: fifo.to_str().expect("a UTF-8 path"),
            ..EMPTY
        },
    );
    let (heard_tx, heard) = mpsc::channel();
    let (input_tx, input_rx) = mpsc::channel::<Input>();
    let observer = Record::new(heard_tx, NEVER);
    let worker = worker::Worker::spawn(settings(dir.path(), &brew), input_rx, observer);
    // Opening the FIFO waits for the refresh to block.
    let pids = std::fs::read_to_string(&fifo).expect("read the FIFO");
    assert_eq!(pids.split_whitespace().count(), 2, "{pids:?}");
    worker.canceller().cancel();
    drop(input_tx);
    worker.join().expect("the worker thread ends cleanly");
    let heard: Vec<Heard> = heard.try_iter().collect();
    assert_eq!(
        assert_checks(&heard, 1)[0].failure.as_deref(),
        Some("cancelled; brew was ended by signal 15")
    );
    assert_eq!(log(dir.path()), ["update"]);
}

#[test]
fn a_bad_config_fails_the_check_without_running_brew() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    std::fs::write(dir.path().join("config.toml"), "check_interval_hours = 0\n").expect("write");
    let heard = run_worker(dir.path(), &brew, &[]);
    assert_eq!(runs(dir.path()), 0);
    let results = assert_checks(&heard, 1);
    let failure = results[0].failure.as_deref().expect("a failure");
    assert!(
        failure.contains("check_interval_hours must be"),
        "{failure}"
    );
    assert_eq!(brews(&heard), [None], "no brew was run");
}

/// Why each check ran.
fn triggers(heard: &[Heard]) -> Vec<Trigger> {
    heard
        .iter()
        .filter_map(|heard| match heard {
            Heard::Checked(trigger, _) => Some(*trigger),
            _ => None,
        })
        .collect()
}

/// Writes `text` as the config file in `dir`.
fn write_config(dir: &Path, text: &str) {
    std::fs::write(dir.join("config.toml"), text).expect("write the config");
}

/// An edit that writes `text` as the config file in `dir` as the check
/// numbered `check` ends, counting from 1.
fn writes(dir: &Path, check: usize, text: &'static str) -> impl FnMut(usize) + Send + 'static {
    let dir = dir.to_path_buf();
    move |checks| {
        if checks == check {
            write_config(&dir, text);
        }
    }
}

#[test]
fn a_config_changed_after_a_check_gets_a_check_and_applies_from_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let ticks = [3599, 3600].map(|secs| Input::Tick(after(secs)));
    let heard = run_worker_editing(
        dir.path(),
        &brew,
        &ticks,
        writes(dir.path(), 1, "check_interval_hours = 1\n"),
    );
    assert_eq!(
        triggers(&heard),
        [Trigger::Start, Trigger::ConfigChanged, Trigger::Schedule],
        "the config's check, then one an hour after it"
    );
    assert_checks(&heard, 3);
    assert_eq!(runs(dir.path()), 3);
}

#[test]
fn a_mistake_saved_after_a_check_fails_a_check_and_its_fix_passes_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let config = dir.path().to_path_buf();
    let heard = run_worker_editing(dir.path(), &brew, &[], move |checks| match checks {
        1 => write_config(&config, "notify = \"yes\"\n"),
        2 => write_config(&config, "notify = false\n"),
        _ => {}
    });
    assert_eq!(
        triggers(&heard),
        [
            Trigger::Start,
            Trigger::ConfigChanged,
            Trigger::ConfigChanged
        ]
    );
    let results = assert_checks(&heard, 3);
    assert_eq!(results[0].failure, None);
    let failure = results[1]
        .failure
        .as_deref()
        .expect("the mistake fails its check");
    assert!(
        failure.contains("notify must be true or false"),
        "{failure}"
    );
    assert_eq!(results[2].failure, None, "the fix's check is good");
    assert_eq!(runs(dir.path()), 2, "the mistake's check ran no brew");
}

#[test]
fn comments_alone_get_no_check() {
    let tick = [Input::Tick(after(6 * 3600 - 1))];
    // A file of comments where there was none says what no file says.
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let comments = writes(dir.path(), 1, "# nothing set\n");
    let heard = run_worker_editing(dir.path(), &brew, &tick, comments);
    assert_eq!(triggers(&heard), [Trigger::Start], "a file of comments");
    // A comment added to a config leaves what it says as it was.
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    write_config(dir.path(), "notify = false\n");
    let comment = writes(dir.path(), 1, "# posts nothing\nnotify = false\n");
    let heard = run_worker_editing(dir.path(), &brew, &tick, comment);
    assert_eq!(triggers(&heard), [Trigger::Start], "a comment added");
}

#[test]
fn a_config_removed_after_a_check_gets_a_check() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    write_config(dir.path(), "notify = false\n");
    let config = dir.path().join("config.toml");
    let heard = run_worker_editing(dir.path(), &brew, &[], move |checks| {
        if checks == 1 {
            std::fs::remove_file(&config).expect("remove the config");
        }
    });
    assert_eq!(triggers(&heard), [Trigger::Start, Trigger::ConfigChanged]);
}

/// A config saved while a check's brew runs gets a check after that one:
/// the check read the config as it started, before its brew ran. The
/// stand-in waits in the first check until the test interrupts it.
#[test]
fn a_config_saved_while_a_check_runs_gets_a_check_after_it() {
    use brew_manager::sys::{self, Signal};
    let dir = tempfile::tempdir().expect("temp dir");
    let fifo = dir.path().join("pids");
    let made = std::process::Command::new("/usr/bin/mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "mkfifo {}", fifo.display());
    let blocking = Stand {
        block: fifo.to_str().expect("a UTF-8 path"),
        ..EMPTY
    };
    let brew = stand_in(dir.path(), &blocking);
    let (heard_tx, heard) = mpsc::channel();
    let (input_tx, input_rx) = mpsc::channel::<Input>();
    let observer = Record::new(heard_tx, NEVER);
    let worker = worker::Worker::spawn(settings(dir.path(), &brew), input_rx, observer);
    // Opening the FIFO waits for the first check's brew to block, by which
    // time the check has read the config.
    let pids = std::fs::read_to_string(&fifo).expect("read the FIFO");
    let pid: u32 = pids
        .split_whitespace()
        .next()
        .and_then(|pid| pid.parse().ok())
        .unwrap_or_else(|| panic!("the stand-in wrote {pids:?}"));
    write_config(dir.path(), "check_interval_hours = 1\n");
    // The next check's brew does not block.
    stand_in(dir.path(), &EMPTY);
    sys::kill_group(pid, Signal::Int).expect("the stand-in is interrupted");
    drop(input_tx);
    worker.join().expect("the worker thread ends cleanly");
    let heard: Vec<Heard> = heard.try_iter().collect();
    assert_eq!(triggers(&heard), [Trigger::Start, Trigger::ConfigChanged]);
    assert_eq!(runs(dir.path()), 2);
}

/// The text of each notification posted.
fn alerts(heard: &[Heard]) -> Vec<&str> {
    heard
        .iter()
        .filter_map(|heard| match heard {
            Heard::Alert(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// The state file beside the config in `dir`, if there is one.
fn state(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join("state.json")).ok()
}

const PINNED: Stand<'static> = Stand {
    json: "outdated-pinned.json",
    ..EMPTY
};

/// [`PINNED`]'s packages with wget unpinned.
const UNPINNED: Stand<'static> = Stand {
    json: "outdated-unpinned.json",
    ..EMPTY
};

#[test]
fn new_packages_are_posted_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &PINNED);
    let heard = run_worker_alerting(dir.path(), &brew, &[Input::CheckNow(after(10))], 0);
    assert_checks(&heard, 2);
    assert_eq!(
        alerts(&heard),
        ["1 Homebrew update: node"],
        "wget is pinned"
    );
    let state = state(dir.path()).expect("a state file");
    assert!(state.contains("\"node\""), "{state}");
    assert!(!state.contains("\"wget\""), "{state}");
}

#[test]
fn a_restart_posts_nothing_new() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &PINNED);
    let first = run_worker_alerting(dir.path(), &brew, &[], 0);
    assert_eq!(alerts(&first).len(), 1);
    let second = run_worker_alerting(dir.path(), &brew, &[], 0);
    assert_checks(&second, 1);
    assert!(alerts(&second).is_empty(), "{second:#?}");
}

#[test]
fn a_package_no_longer_outdated_drops_out_of_the_state() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &PINNED);
    run_worker_alerting(dir.path(), &brew, &[], 0);
    let brew = stand_in(dir.path(), &EMPTY);
    let heard = run_worker_alerting(dir.path(), &brew, &[], 0);
    assert!(alerts(&heard).is_empty());
    let state = state(dir.path()).expect("a state file");
    assert!(!state.contains("\"node\""), "{state}");
}

#[test]
fn a_package_reported_then_pinned_is_not_posted_again_when_unpinned() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &UNPINNED);
    let heard = run_worker_alerting(dir.path(), &brew, &[], 0);
    assert_eq!(alerts(&heard), ["2 Homebrew updates: node, wget"]);
    let brew = stand_in(dir.path(), &PINNED);
    let heard = run_worker_alerting(dir.path(), &brew, &[], 0);
    assert!(alerts(&heard).is_empty(), "{heard:#?}");
    let state = state(dir.path()).expect("a state file");
    assert!(state.contains("\"wget\""), "{state}");
    let brew = stand_in(dir.path(), &UNPINNED);
    let heard = run_worker_alerting(dir.path(), &brew, &[], 0);
    assert_checks(&heard, 1);
    assert!(alerts(&heard).is_empty(), "{heard:#?}");
}

#[test]
fn a_failed_check_drops_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &PINNED);
    run_worker_alerting(dir.path(), &brew, &[], 0);
    let before = state(dir.path()).expect("a state file");
    let failing = Stand {
        exit: 1,
        stderr: "Error: no network",
        ..EMPTY
    };
    let brew = stand_in(dir.path(), &failing);
    let heard = run_worker_alerting(dir.path(), &brew, &[], 0);
    assert!(assert_checks(&heard, 1)[0].failure.is_some());
    assert_eq!(state(dir.path()), Some(before));
}

#[test]
fn ignored_formula_is_not_reported_and_only_opted_in_names_run() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &UNPINNED);
    let mut rules = brew_manager::config::Rules::default();
    rules.ignored.insert(formula("wget"));
    rules.automatic.insert(formula("node"));
    rules
        .save(&dir.path().join("config.toml"))
        .expect("save rules");
    let automatic = |key| Input::Automatic(request(&[key]), Stopper::default(), after(0));
    let heard = run_worker_alerting(
        dir.path(),
        &brew,
        &[
            automatic(formula("wget")),
            automatic(cask("node")),
            automatic(formula("node")),
        ],
        0,
    );
    assert_eq!(alerts(&heard), ["1 Homebrew update: node"]);
    assert!(!state(dir.path()).expect("state").contains("wget"));
    let calls = change_runs(dir.path());
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "upgrade --yes --formula node");
}

#[test]
fn notify_off_posts_and_records_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &PINNED);
    std::fs::write(dir.path().join("config.toml"), "notify = false\n").expect("write");
    let heard = run_worker_alerting(dir.path(), &brew, &[], 0);
    assert_checks(&heard, 1);
    assert!(alerts(&heard).is_empty());
    assert_eq!(state(dir.path()), None);
}

#[test]
fn an_observer_that_cannot_post_records_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &PINNED);
    let heard = run_worker(dir.path(), &brew, &[]);
    assert!(alerts(&heard).is_empty());
    assert_eq!(state(dir.path()), None, "so a later app still reports them");
    let heard = run_worker_alerting(dir.path(), &brew, &[], 0);
    assert_eq!(alerts(&heard), ["1 Homebrew update: node"]);
}

#[test]
fn a_corrupt_state_fails_the_check_and_posts_nothing_until_removed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &PINNED);
    let path = dir.path().join("state.json");
    std::fs::write(&path, "{").expect("write");
    let heard = run_worker_alerting(dir.path(), &brew, &[], 0);
    let failure = assert_checks(&heard, 1)[0]
        .failure
        .clone()
        .expect("the check fails");
    assert!(
        failure.starts_with(&format!(
            "{} is not a state file brew-manager wrote (",
            path.display()
        )),
        "{failure}"
    );
    assert!(alerts(&heard).is_empty());
    assert_eq!(state(dir.path()).as_deref(), Some("{"), "left as it was");

    std::fs::remove_file(&path).expect("remove");
    let heard = run_worker_alerting(dir.path(), &brew, &[], 0);
    assert_eq!(assert_checks(&heard, 1)[0].failure, None);
    assert_eq!(alerts(&heard), ["1 Homebrew update: node"]);
}

#[test]
fn alerts_allowed_as_a_check_ends_give_a_check_that_posts() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &PINNED);
    // The observer can post from the second check on: macOS allowed
    // notifications at after(0), the instant the start's check ended, too
    // late for that check's alerts.
    let inputs = [Input::AlertsAllowed(after(0))];
    let heard = run_worker_alerting(dir.path(), &brew, &inputs, 1);
    assert_checks(&heard, 2);
    assert_eq!(alerts(&heard), ["1 Homebrew update: node"]);
}

#[test]
fn alerts_allowed_before_a_check_ends_are_known_to_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &PINNED);
    // The start's check runs and ends at after(0), on the input clock.
    let inputs = [Input::AlertsAllowed(after(0) - Duration::from_secs(1))];
    let heard = run_worker_alerting(dir.path(), &brew, &inputs, 0);
    assert_checks(&heard, 1);
    assert_eq!(alerts(&heard), ["1 Homebrew update: node"]);
}

#[test]
fn the_same_list_leaves_the_state_file_alone() {
    use std::os::unix::fs::MetadataExt as _;
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &PINNED);
    let inode = || {
        std::fs::metadata(dir.path().join("state.json"))
            .expect("a state file")
            .ino()
    };
    run_worker_alerting(dir.path(), &brew, &[], 0);
    let first = inode();
    run_worker_alerting(dir.path(), &brew, &[], 0);
    // Each save renames a new file over the old one, so a new inode.
    assert_eq!(inode(), first);
}

/// The runs of `brew upgrade` and `brew install` in the log of the stand-in
/// in `dir`: each one's arguments and, apart, the variables it logged.
fn change_runs(dir: &Path) -> Vec<(String, String)> {
    log(dir)
        .into_iter()
        .filter(|run| run.starts_with("upgrade ") || run.starts_with("install "))
        .map(|run| {
            let (args, env) = run
                .split_once(" | ")
                .unwrap_or_else(|| panic!("no variables in {run:?}"));
            (args.to_owned(), env.to_owned())
        })
        .collect()
}

/// The arguments of each run of `brew upgrade` or `brew install` in the log
/// in `dir`.
fn change_args(dir: &Path) -> Vec<String> {
    change_runs(dir).into_iter().map(|(args, _)| args).collect()
}

/// Checks that the stand-in in `dir` refused no run: none had arguments
/// brew-manager never gives, such as `upgrade` with no names.
fn assert_none_refused(dir: &Path) {
    let refused: Vec<_> = log(dir)
        .into_iter()
        .filter(|run| run.starts_with("refused"))
        .collect();
    assert!(refused.is_empty(), "{refused:?}");
}

/// A request to upgrade `keys`.
fn request(keys: &[Key]) -> Request {
    Request::new(Verb::Upgrade, keys.iter().cloned()).expect("a request")
}

/// A request to install `keys`.
fn install(keys: &[Key]) -> Request {
    Request::new(Verb::Install, keys.iter().cloned()).expect("a request")
}

fn plans(heard: &[Heard]) -> Vec<&Plan> {
    heard
        .iter()
        .filter_map(|heard| match heard {
            Heard::Planned(plan) => Some(plan),
            _ => None,
        })
        .collect()
}

/// How each upgrade or install ended, in order.
fn ends(heard: &[Heard]) -> Vec<&Ran> {
    heard
        .iter()
        .filter_map(|heard| match heard {
            Heard::Ran(ran) => Some(ran),
            _ => None,
        })
        .collect()
}

fn lines(heard: &[Heard]) -> Vec<&str> {
    heard
        .iter()
        .filter_map(|heard| match heard {
            Heard::Output(line) => Some(line.as_str()),
            _ => None,
        })
        .collect()
}

/// Plans `request` with the stand-in, and checks that the observer hears the
/// dry-runs' `texts`, each a line; that the dry-runs had `args`, each with
/// `HOMEBREW_NO_ENV_HINTS=1`; that no check followed; and that the stand-in
/// refused nothing.
fn assert_a_plan(request: Request, texts: &[&str], args: &[&str]) {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let heard = run_worker(dir.path(), &brew, &[Input::Plan(request.clone())]);
    let texts = texts.iter().map(|text| format!("{text}\n")).collect();
    assert_eq!(
        plans(&heard),
        [&Plan {
            request,
            result: Ok(texts),
        }]
    );
    let dry_runs = change_runs(dir.path());
    let ran: Vec<_> = dry_runs.iter().map(|(args, _)| args.as_str()).collect();
    assert_eq!(ran, args);
    for (_, env) in &dry_runs {
        assert!(env.contains("HOMEBREW_NO_ENV_HINTS=1"), "{env}");
    }
    assert_eq!(
        runs(dir.path()),
        1,
        "the start's check, and none for a plan"
    );
    assert_none_refused(dir.path());
}

#[test]
fn a_plan_runs_a_dry_run_for_each_kind_formulae_first() {
    assert_a_plan(
        request(&[cask("claude"), formula("zstd"), formula("lz4")]),
        &[
            "Would upgrade --formula zstd lz4",
            "Would upgrade --cask claude",
        ],
        &[
            "upgrade --dry-run --formula zstd lz4",
            "upgrade --dry-run --cask claude",
        ],
    );
}

#[test]
fn an_install_plan_runs_a_dry_run_for_each_kind_formulae_first() {
    assert_a_plan(
        install(&[cask("firefox"), formula("hello")]),
        &[
            "Would install --formula hello",
            "Would install --cask firefox",
        ],
        &[
            "install --dry-run --formula hello",
            "install --dry-run --cask firefox",
        ],
    );
}

#[test]
fn a_failing_dry_run_gives_its_reason_and_the_next_does_not_run() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(
        dir.path(),
        &Stand {
            dry_run_exit: 1,
            ..EMPTY
        },
    );
    let request = request(&[formula("zstd"), cask("claude")]);
    let heard = run_worker(dir.path(), &brew, &[Input::Plan(request.clone())]);
    assert_eq!(
        plans(&heard),
        [&Plan {
            request,
            result: Err("brew upgrade --dry-run --formula zstd failed: \
                 brew exited with status 1\nError: the dry-run failed"
                .to_owned()),
        }]
    );
    assert_eq!(
        change_args(dir.path()),
        ["upgrade --dry-run --formula zstd"]
    );
}

#[test]
fn a_failing_install_dry_run_names_its_command() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(
        dir.path(),
        &Stand {
            dry_run_exit: 1,
            ..EMPTY
        },
    );
    let request = install(&[formula("hello"), cask("firefox")]);
    let heard = run_worker(dir.path(), &brew, &[Input::Plan(request.clone())]);
    assert_eq!(
        plans(&heard),
        [&Plan {
            request,
            result: Err("brew install --dry-run --formula hello failed: \
                 brew exited with status 1\nError: the dry-run failed"
                .to_owned()),
        }]
    );
    assert_eq!(
        change_args(dir.path()),
        ["install --dry-run --formula hello"]
    );
}

/// Runs `request`, of formulae and casks, with the stand-in and a sudo
/// helper, and checks what the observer hears, in order: the start's check;
/// a status with the request's verb running and no check; brew's
/// `expected_lines` and nothing else; the run's end, each kind finished; a
/// status with nothing running; then a check, which `trigger` started.
/// Checks too that the runs had `args`, each with the helper,
/// `HOMEBREW_NO_AUTO_UPDATE=1` and `HOMEBREW_NO_ENV_HINTS=1`, and that the
/// stand-in refused nothing.
fn assert_a_run_then_a_check(
    request: Request,
    expected_lines: &[&str],
    args: &[&str],
    trigger: Trigger,
) {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let askpass = dir.path().join("askpass");
    let settings = worker::Settings {
        askpass: Some(askpass.clone()),
        ..settings(dir.path(), &brew)
    };
    let heard = run_worker_with(
        settings,
        &[Input::Run(request.clone(), Stopper::default())],
        NEVER,
    );
    let [
        Heard::Status(_),
        Heard::Checked(Trigger::Start, _),
        Heard::Status(_),
        Heard::Status(running),
        output @ ..,
        Heard::Ran(ran),
        Heard::Status(done),
        Heard::Status(start),
        Heard::Checked(after, _),
        Heard::Status(result),
    ] = &heard[..]
    else {
        panic!("not the start's check, a run and a check: {heard:#?}");
    };
    assert_eq!(running.changing, Some(request.verb()), "{running:?}");
    assert!(!running.running, "{running:?}");
    assert_eq!(done.changing, None, "{done:?}");
    assert!(start.running && !result.running, "{start:?} {result:?}");
    assert_eq!(*after, trigger);
    assert_eq!(lines(output), expected_lines);
    assert_eq!(lines(output).len(), output.len(), "only lines: {output:#?}");
    assert_eq!(
        ran,
        &Ran {
            request,
            runs: vec![
                (Kind::Formula, Ended::Finished),
                (Kind::Cask, Ended::Finished)
            ],
        }
    );
    let env = format!(
        "SUDO_ASKPASS={} HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ENV_HINTS=1",
        askpass.display()
    );
    let expected: Vec<_> = args
        .iter()
        .map(|args| ((*args).to_owned(), env.clone()))
        .collect();
    assert_eq!(change_runs(dir.path()), expected);
    assert_eq!(runs(dir.path()), 2, "the start's check and the run's");
    assert_none_refused(dir.path());
}

#[test]
fn an_upgrade_hands_over_its_lines_and_its_end_then_a_check_follows() {
    assert_a_run_then_a_check(
        request(&[formula("zstd"), formula("lz4"), cask("claude")]),
        &[
            "==> Upgrading --formula zstd lz4",
            "Warning: a stand-in upgrades nothing",
            "==> Upgraded --formula",
            "==> Upgrading --cask claude",
            "Warning: a stand-in upgrades nothing",
            "==> Upgraded --cask",
        ],
        &[
            "upgrade --yes --formula zstd lz4",
            "upgrade --yes --cask claude",
        ],
        Trigger::Upgraded,
    );
}

#[test]
fn an_install_hands_over_its_lines_and_its_end_then_a_check_follows() {
    assert_a_run_then_a_check(
        install(&[cask("firefox"), formula("hello")]),
        &[
            "==> Installing --formula hello",
            "Warning: a stand-in installs nothing",
            "==> Installed --formula",
            "==> Installing --cask firefox",
            "Warning: a stand-in installs nothing",
            "==> Installed --cask",
        ],
        &[
            "install --yes --formula hello",
            "install --yes --cask firefox",
        ],
        Trigger::Installed,
    );
}

#[test]
fn without_the_helper_brew_gets_no_sudo_askpass() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let request = request(&[cask("claude")]);
    run_worker(
        dir.path(),
        &brew,
        &[Input::Run(request, Stopper::default())],
    );
    assert_eq!(
        change_runs(dir.path()),
        [(
            "upgrade --yes --cask claude".to_owned(),
            "SUDO_ASKPASS=- HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ENV_HINTS=1".to_owned()
        )]
    );
    assert_none_refused(dir.path());
}

/// Runs `request`, of formulae and casks, with the stand-in failing the
/// formulae's run, and checks that the casks' run still ran: the end is the
/// formulae's run `failed`, then the casks' finished; the runs had `args`;
/// a check followed; and the stand-in refused nothing.
fn assert_the_casks_run_after_the_formulae_fail(request: Request, failed: &str, args: &[&str]) {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(
        dir.path(),
        &Stand {
            fail: "--formula",
            ..EMPTY
        },
    );
    let heard = run_worker(
        dir.path(),
        &brew,
        &[Input::Run(request.clone(), Stopper::default())],
    );
    assert_eq!(
        ends(&heard),
        [&Ran {
            request,
            runs: vec![
                (Kind::Formula, Ended::Failed(failed.to_owned())),
                (Kind::Cask, Ended::Finished),
            ],
        }]
    );
    assert_eq!(change_args(dir.path()), args);
    assert_eq!(runs(dir.path()), 2, "the start's check and the run's");
    assert_none_refused(dir.path());
}

#[test]
fn a_failing_formulae_run_still_runs_the_casks() {
    assert_the_casks_run_after_the_formulae_fail(
        request(&[formula("zstd"), cask("claude")]),
        "brew exited with status 1\n==> Upgrading --formula zstd\n\
         Warning: a stand-in upgrades nothing\nError: the upgrade failed",
        &[
            "upgrade --yes --formula zstd",
            "upgrade --yes --cask claude",
        ],
    );
}

#[test]
fn a_failing_formulae_install_still_installs_the_casks() {
    assert_the_casks_run_after_the_formulae_fail(
        install(&[formula("hello"), cask("firefox")]),
        "brew exited with status 1\n==> Installing --formula hello\n\
         Warning: a stand-in installs nothing\nError: the install failed",
        &[
            "install --yes --formula hello",
            "install --yes --cask firefox",
        ],
    );
}

/// Runs `request`, of formulae and casks, with the stand-in blocking; then
/// cancels, as Quit does, and stops the run, as Stop does. Checks that brew
/// stopped as on Control-C: its only line is the stand-in's "Interrupted",
/// both kinds' runs ended stopped, only the formulae's run, `started`,
/// started, a check followed, and the stand-in refused nothing.
fn assert_stop_ends_a_run_as_control_c_does(request: Request, started: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let fifo = dir.path().join("pids");
    let made = std::process::Command::new("/usr/bin/mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "mkfifo {}", fifo.display());
    let brew = stand_in(
        dir.path(),
        &Stand {
            run_block: fifo.to_str().expect("a UTF-8 path"),
            ..EMPTY
        },
    );
    let (heard_tx, heard) = mpsc::channel();
    let (input_tx, input_rx) = mpsc::channel();
    let observer = Record::new(heard_tx, NEVER);
    let worker = worker::Worker::spawn(settings(dir.path(), &brew), input_rx, observer);
    let stopper = Stopper::default();
    input_tx
        .send(Input::Run(request.clone(), stopper.clone()))
        .expect("the worker is listening");
    // Opening the FIFO waits for the formulae's run to block.
    let pids = std::fs::read_to_string(&fifo).expect("read the FIFO");
    assert_eq!(
        pids.split_whitespace().count(),
        2,
        "the stand-in wrote {pids:?}"
    );
    // Quit's cancel is for a check or a plan: a run's brew is left to its
    // stopper. SIGTERM would end the stand-in without the "Interrupted" it
    // prints on SIGINT.
    worker.canceller().cancel();
    stopper.stop();
    drop(input_tx);
    worker.join().expect("the worker thread ends cleanly");
    let heard: Vec<Heard> = heard.try_iter().collect();
    assert_eq!(lines(&heard), ["Interrupted"]);
    assert_eq!(
        ends(&heard),
        [&Ran {
            request,
            runs: vec![
                (Kind::Formula, Ended::Stopped),
                (Kind::Cask, Ended::Stopped)
            ],
        }]
    );
    assert_eq!(
        change_args(dir.path()),
        [started],
        "the casks' run never started"
    );
    assert_eq!(runs(dir.path()), 2, "the start's check and the run's");
    assert_none_refused(dir.path());
}

#[test]
fn stop_ends_an_upgrade_as_control_c_does_and_the_check_follows() {
    assert_stop_ends_a_run_as_control_c_does(
        request(&[formula("zstd"), cask("claude")]),
        "upgrade --yes --formula zstd",
    );
}

#[test]
fn stop_ends_an_install_as_control_c_does_and_the_check_follows() {
    assert_stop_ends_a_run_as_control_c_does(
        install(&[formula("hello"), cask("firefox")]),
        "install --yes --formula hello",
    );
}

/// Stop chosen while an upgrade waits behind a check, before the worker
/// reads it: none of its runs starts, and the next upgrade, with a stopper
/// of its own, runs.
#[test]
fn a_stop_chosen_before_an_upgrade_starts_holds_for_it_alone() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let stopped = Stopper::default();
    stopped.stop();
    let first = request(&[formula("zstd"), cask("claude")]);
    let second = request(&[formula("lz4")]);
    let heard = run_worker(
        dir.path(),
        &brew,
        &[
            Input::Run(first.clone(), stopped),
            Input::Run(second.clone(), Stopper::default()),
        ],
    );
    assert_eq!(
        ends(&heard),
        [
            &Ran {
                request: first,
                runs: vec![
                    (Kind::Formula, Ended::Stopped),
                    (Kind::Cask, Ended::Stopped)
                ],
            },
            &Ran {
                request: second,
                runs: vec![(Kind::Formula, Ended::Finished)],
            },
        ]
    );
    assert_eq!(change_args(dir.path()), ["upgrade --yes --formula lz4"]);
    assert_eq!(
        runs(dir.path()),
        3,
        "the start's check and one after each upgrade"
    );
    assert_none_refused(dir.path());
}

fn query(text: &str) -> Query {
    Query::new(text).expect("a query")
}

/// The runs of `brew search`, and of `brew info` with names, in the log of
/// the stand-in in `dir`, each with its `HOMEBREW_NO_AUTO_UPDATE`.
fn search_runs(dir: &Path) -> Vec<String> {
    log(dir)
        .into_iter()
        .filter(|run| {
            run.starts_with("search ")
                || run.starts_with("info --json=v2 --formula ")
                || run.starts_with("info --json=v2 --cask ")
        })
        .collect()
}

fn searches(heard: &[Heard]) -> Vec<&Search> {
    heard
        .iter()
        .filter_map(|heard| match heard {
            Heard::Searched(search) => Some(search),
            _ => None,
        })
        .collect()
}

/// What the one search in `heard`, for `text`, listed of each kind: how
/// many `brew search` listed, and the names of the packages described.
fn found_by<'a>(heard: &'a [Heard], text: &str) -> [(usize, Vec<&'a str>); 2] {
    let [search] = searches(heard)[..] else {
        panic!("not one search: {heard:#?}");
    };
    assert_eq!(search.query, query(text));
    let results = search
        .result
        .as_ref()
        .unwrap_or_else(|reason| panic!("the search failed: {reason}"));
    let names = |listed: &'a Listed| {
        let names = listed.packages.iter().map(|p| p.name.as_str()).collect();
        (listed.count, names)
    };
    [names(&results.formulae), names(&results.casks)]
}

/// Why the one search in `heard` failed.
fn failure(heard: &[Heard]) -> &str {
    let [search] = searches(heard)[..] else {
        panic!("not one search: {heard:#?}");
    };
    search
        .result
        .as_ref()
        .err()
        .unwrap_or_else(|| panic!("the search did not fail: {search:#?}"))
}

/// The formulae and casks of `info-found.json`, in its order.
const FORMULAE_FOUND: [&str; 3] = ["arrayfire", "gh", "go"];
const CASKS_FOUND: [&str; 5] = [
    "firefox",
    "firefox@nightly",
    "claude",
    "firebase-admin",
    "firefly-shimmer",
];

/// `info --json=v2 KIND NAMES | HOMEBREW_NO_AUTO_UPDATE=1`, as the stand-in
/// logs it.
fn info_run(kind: &str, names: &str) -> String {
    format!("info --json=v2 {kind} {names} | HOMEBREW_NO_AUTO_UPDATE=1")
}

#[test]
fn a_search_runs_brew_search_then_brew_info_for_each_kind() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(
        dir.path(),
        &Stand {
            search: "search-fire.txt",
            found: "info-found.json",
            ..EMPTY
        },
    );
    let heard = run_worker(dir.path(), &brew, &[Input::Search(query(" fire "))]);
    assert_eq!(
        found_by(&heard, "fire"),
        [(6, FORMULAE_FOUND.to_vec()), (16, CASKS_FOUND.to_vec())]
    );
    assert_eq!(
        search_runs(dir.path()),
        [
            "search -- fire | HOMEBREW_NO_AUTO_UPDATE=1".to_owned(),
            info_run(
                "--formula",
                "arrayfire firebase-cli firefly firefoxpwa fuego-firestore nifi-registry"
            ),
            info_run(
                "--cask",
                "firealpaca firebase-admin firebird-emu firecamp firefly-iota-desktop \
                 firefly-shimmer firefox firefox@beta firefox@developer-edition firefox@esr \
                 firefox@nightly firestorm fireworks firezone font-palemonasmufi-regular \
                 spitfire-audio"
            ),
        ]
    );
    assert_eq!(
        runs(dir.path()),
        1,
        "the start's check, and none for a search"
    );
    assert_none_refused(dir.path());
}

#[test]
fn a_search_describes_100_of_each_kind_the_named_one_first_and_counts_all() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(
        dir.path(),
        &Stand {
            search: "search-go.txt",
            found: "info-found.json",
            ..EMPTY
        },
    );
    let heard = run_worker(dir.path(), &brew, &[Input::Search(query("go"))]);
    assert_eq!(
        found_by(&heard, "go"),
        [(248, FORMULAE_FOUND.to_vec()), (167, CASKS_FOUND.to_vec())]
    );
    let runs = search_runs(dir.path());
    let names = |run: &str, kind: &str| -> Vec<String> {
        let start = format!("info --json=v2 {kind} ");
        let names = run
            .strip_prefix(&start)
            .and_then(|run| run.strip_suffix(" | HOMEBREW_NO_AUTO_UPDATE=1"))
            .unwrap_or_else(|| panic!("not a {kind} info run: {run}"));
        names.split(' ').map(str::to_owned).collect()
    };
    let [_, formulae, casks] = &runs[..] else {
        panic!("not a search and two info runs: {runs:?}");
    };
    let formulae = names(formulae, "--formula");
    assert_eq!(formulae.len(), 100);
    assert_eq!(formulae[0], "go", "go, 81st in brew's list, comes first");
    assert_eq!(names(casks, "--cask").len(), 100);
    assert_none_refused(dir.path());
}

#[test]
fn one_group_with_the_same_names_from_brew_search_formula_is_formulae() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(
        dir.path(),
        &Stand {
            search: "search-wget.txt",
            search_formula: "search-wget.txt",
            found: "info-found.json",
            ..EMPTY
        },
    );
    let heard = run_worker(dir.path(), &brew, &[Input::Search(query("wget"))]);
    assert_eq!(
        found_by(&heard, "wget"),
        [(3, FORMULAE_FOUND.to_vec()), (0, Vec::new())]
    );
    assert_eq!(
        search_runs(dir.path()),
        [
            "search -- wget | HOMEBREW_NO_AUTO_UPDATE=1".to_owned(),
            "search --formula -- wget | HOMEBREW_NO_AUTO_UPDATE=1".to_owned(),
            info_run("--formula", "wget wget2 wgetpaste"),
        ]
    );
    assert_none_refused(dir.path());
}

#[test]
fn one_group_that_brew_search_formula_finds_nothing_of_is_casks() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(
        dir.path(),
        &Stand {
            search: "search-wget.txt",
            found: "info-found.json",
            ..EMPTY
        },
    );
    let heard = run_worker(dir.path(), &brew, &[Input::Search(query("wget"))]);
    assert_eq!(
        found_by(&heard, "wget"),
        [(0, Vec::new()), (3, CASKS_FOUND.to_vec())]
    );
    assert_eq!(
        search_runs(dir.path()),
        [
            "search -- wget | HOMEBREW_NO_AUTO_UPDATE=1".to_owned(),
            "search --formula -- wget | HOMEBREW_NO_AUTO_UPDATE=1".to_owned(),
            info_run("--cask", "wget wget2 wgetpaste"),
        ]
    );
    assert_none_refused(dir.path());
}

#[test]
fn one_group_that_brew_search_formula_lists_otherwise_fails_the_search() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(
        dir.path(),
        &Stand {
            search: "search-wget.txt",
            search_formula: "search-fire.txt",
            found: "info-found.json",
            ..EMPTY
        },
    );
    let heard = run_worker(dir.path(), &brew, &[Input::Search(query("wget"))]);
    assert_eq!(
        failure(&heard),
        "brew search --formula -- wget does not list wget, so the kind of what it found is \
         unknown"
    );
    assert_eq!(search_runs(dir.path()).len(), 2, "no brew info runs");
}

#[test]
fn a_search_that_finds_nothing_gives_brews_error_and_runs_nothing_more() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let heard = run_worker(dir.path(), &brew, &[Input::Search(query("zzqqxx"))]);
    assert_eq!(
        failure(&heard),
        "brew exited with status 1\nError: No formulae or casks found for \"zzqqxx\"."
    );
    assert_eq!(
        search_runs(dir.path()),
        ["search -- zzqqxx | HOMEBREW_NO_AUTO_UPDATE=1"]
    );
    assert_none_refused(dir.path());
}

#[test]
fn search_output_that_does_not_parse_fails_naming_its_line() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(
        dir.path(),
        &Stand {
            search: "not-json.txt",
            ..EMPTY
        },
    );
    let heard = run_worker(dir.path(), &brew, &[Input::Search(query("outdatd"))]);
    assert_eq!(
        failure(&heard),
        "brew printed output that does not parse: line 1: \"Error: Unknown command: \
         outdatd\" is not a package name"
    );
    assert_eq!(search_runs(dir.path()).len(), 1, "nothing more runs");
}

#[test]
fn a_failing_brew_info_fails_the_search() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(
        dir.path(),
        &Stand {
            search: "search-fire.txt",
            found: "info-found.json",
            found_exit: 1,
            ..EMPTY
        },
    );
    let heard = run_worker(dir.path(), &brew, &[Input::Search(query("fire"))]);
    assert_eq!(
        failure(&heard),
        "brew info failed: brew exited with status 1\nError: the info failed"
    );
    assert_eq!(
        search_runs(dir.path()).len(),
        2,
        "the casks' brew info does not run"
    );
}

#[test]
fn brew_info_output_that_does_not_parse_fails_the_search() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(
        dir.path(),
        &Stand {
            search: "search-fire.txt",
            found: "not-json.txt",
            ..EMPTY
        },
    );
    let heard = run_worker(dir.path(), &brew, &[Input::Search(query("fire"))]);
    assert_eq!(
        failure(&heard),
        "brew info failed: brew printed output that does not parse: expected value at line 1 \
         column 1"
    );
}

#[test]
fn cancel_ends_a_blocked_search_as_cancelled() {
    let dir = tempfile::tempdir().expect("temp dir");
    let fifo = dir.path().join("pids");
    let made = std::process::Command::new("/usr/bin/mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "mkfifo {}", fifo.display());
    let brew = stand_in(
        dir.path(),
        &Stand {
            search: "search-fire.txt",
            search_block: fifo.to_str().expect("a UTF-8 path"),
            ..EMPTY
        },
    );
    let (heard_tx, heard) = mpsc::channel();
    let (input_tx, input_rx) = mpsc::channel();
    let observer = Record::new(heard_tx, NEVER);
    let worker = worker::Worker::spawn(settings(dir.path(), &brew), input_rx, observer);
    input_tx
        .send(Input::Search(query("fire")))
        .expect("the worker is listening");
    // Opening the FIFO waits for the search to block.
    let pids = std::fs::read_to_string(&fifo).expect("read the FIFO");
    assert_eq!(
        pids.split_whitespace().count(),
        2,
        "the stand-in wrote {pids:?}"
    );
    worker.canceller().cancel();
    drop(input_tx);
    worker.join().expect("the worker thread ends cleanly");
    let heard: Vec<Heard> = heard.try_iter().collect();
    assert_eq!(failure(&heard), "cancelled; brew was ended by signal 15");
    assert_eq!(search_runs(dir.path()).len(), 1, "nothing more runs");
    assert_none_refused(dir.path());
}
