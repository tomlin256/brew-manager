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

use brew_manager::brew::Timeouts;
use brew_manager::status::Status;
use brew_manager::worker::{self, Clock, Input};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// What a stand-in brew does when run.
struct Stand<'a> {
    json: &'a str,
    exit: u8,
    stderr: &'a str,
}

const EMPTY: Stand<'static> = Stand {
    json: "outdated-empty.json",
    exit: 0,
    stderr: "",
};

/// A script in `dir` that runs the stand-in as `stand` says, logging each
/// run to `<dir>/runs`. The settings live in the script, since a test cannot
/// set the environment of the process it runs in.
fn stand_in(dir: &Path, stand: &Stand) -> PathBuf {
    let brew = dir.join("brew");
    let script = format!(
        "#!/bin/sh\nFAKE_BREW_JSON='{}' FAKE_BREW_EXIT={} FAKE_BREW_STDERR='{}' \
         FAKE_BREW_LOG='{}' exec '{}' \"$@\"\n",
        fixtures().join(stand.json).display(),
        stand.exit,
        stand.stderr,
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

/// How many times the stand-in in `dir` ran.
fn runs(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("runs")).map_or(0, |log| log.lines().count())
}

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
    assert_eq!(outcome.result, Ok(Vec::new()));
    assert_eq!(runs(dir.path()), 1);
}

#[test]
fn check_with_a_bad_config_runs_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let config = dir.path().join("config.toml");
    std::fs::write(&config, "notify = \"yes\"\n").expect("write config");
    let outcome = worker::check(&config, Some(&brew), Timeouts::DEFAULT, |_| {});
    assert!(outcome.config.is_none());
    assert_eq!(
        outcome.result,
        Err(format!(
            "{}: notify must be true or false, not \"yes\"",
            config.display()
        ))
    );
    assert_eq!(runs(dir.path()), 0);
}

#[test]
fn check_with_a_missing_brew_fails_naming_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let config = dir.path().join("config.toml");
    let missing = Path::new("/nonexistent/brew");
    let outcome = worker::check(&config, Some(missing), Timeouts::DEFAULT, |_| {});
    assert!(outcome.config.is_some(), "no file gives the defaults");
    let error = outcome.result.expect_err("the check fails");
    assert!(
        error.starts_with("cannot run /nonexistent/brew: "),
        "{error}"
    );
}

/// Sends each status to a channel.
struct Record(mpsc::Sender<Status>);

impl worker::Observer for Record {
    fn status(&mut self, status: &Status) {
        self.0.send(status.clone()).expect("the test is listening");
    }
}

/// `secs` after the input clock's start.
fn after(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + secs)
}

/// The worker's whole run with the stand-in in `dir` and the config file
/// `<dir>/config.toml`: starts it at `after(0)`, sends `inputs`, drops the
/// sender and joins the thread. Returns every status it published.
fn run_worker(dir: &Path, brew: &Path, inputs: &[Input]) -> Vec<Status> {
    let (status_tx, statuses) = mpsc::channel();
    let (input_tx, input_rx) = mpsc::channel();
    let settings = worker::Settings {
        config_file: Ok(dir.join("config.toml")),
        brew_override: Some(brew.to_path_buf()),
        timeouts: Timeouts::DEFAULT,
        clock: Clock::Inputs(after(0)),
    };
    let worker = worker::Worker::spawn(settings, input_rx, Record(status_tx));
    for input in inputs {
        input_tx.send(*input).expect("the worker is listening");
    }
    drop(input_tx);
    worker.join().expect("the worker thread ends cleanly");
    statuses.try_iter().collect()
}

/// Checks that `statuses` are `count` checks' worth: each a running status,
/// then its result.
fn assert_checks(statuses: &[Status], count: usize) {
    assert_eq!(statuses.len(), 2 * count, "{statuses:#?}");
    for pair in statuses.chunks(2) {
        assert!(pair[0].running, "{:?}", pair[0]);
        assert!(!pair[1].running, "{:?}", pair[1]);
    }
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
    let statuses = run_worker(
        dir.path(),
        &brew,
        &[
            Input::Tick(after(interval - 1)),
            Input::Tick(after(interval)),
        ],
    );
    assert_eq!(runs(dir.path()), 2, "the start's check and the due one");
    assert_checks(&statuses, 2);
    let last = statuses.last().expect("a status");
    let good = last.last_good.as_ref().expect("a good check");
    assert_eq!(good.at, after(interval));
    assert_eq!(good.packages.len(), 2);
    assert_eq!(last.failure, None);
}

#[test]
fn check_now_gives_a_check() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    let statuses = run_worker(dir.path(), &brew, &[Input::CheckNow(after(10))]);
    assert_eq!(runs(dir.path()), 2, "the start's check and Check Now's");
    assert_checks(&statuses, 2);
}

#[test]
fn check_now_pressed_during_a_check_gives_no_second_check() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    // On the input clock a check takes no time: the start's check ran at
    // after(0), which is when this press happened.
    let statuses = run_worker(dir.path(), &brew, &[Input::CheckNow(after(0))]);
    assert_eq!(runs(dir.path()), 1);
    assert_checks(&statuses, 1);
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
    let statuses = run_worker(dir.path(), &brew, &[]);
    assert_eq!(runs(dir.path()), 1);
    assert_checks(&statuses, 1);
    assert_eq!(
        statuses[1].failure.as_deref(),
        Some("brew exited with status 1\nError: no network")
    );
    assert_eq!(statuses[1].last_good, None);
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
    let statuses = run_worker(dir.path(), &brew, &ticks);
    assert_eq!(
        runs(dir.path()),
        3,
        "the start, then retries at 1 and 3 min"
    );
    assert_checks(&statuses, 3);
}

#[test]
fn the_config_interval_applies_from_the_check_that_read_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    std::fs::write(dir.path().join("config.toml"), "check_interval_hours = 1\n").expect("write");
    let ticks = [3599, 3600].map(|secs| Input::Tick(after(secs)));
    let statuses = run_worker(dir.path(), &brew, &ticks);
    assert_eq!(
        runs(dir.path()),
        2,
        "the start's check and one an hour later"
    );
    assert_checks(&statuses, 2);
}

#[test]
fn a_bad_config_fails_the_check_without_running_brew() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = stand_in(dir.path(), &EMPTY);
    std::fs::write(dir.path().join("config.toml"), "check_interval_hours = 0\n").expect("write");
    let statuses = run_worker(dir.path(), &brew, &[]);
    assert_eq!(runs(dir.path()), 0);
    assert_checks(&statuses, 1);
    let failure = statuses[1].failure.as_deref().expect("a failure");
    assert!(
        failure.contains("check_interval_hours must be"),
        "{failure}"
    );
}
