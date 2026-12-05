// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The worker with the stand-in `brew` (`tests/fixtures/fake-brew`) as a real
//! process.

use brew_manager::brew::Timeouts;
use brew_manager::worker;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// A folder holding a stand-in brew that prints `json`: a copy of the
/// stand-in with its settings in the script, since a test cannot set the
/// environment of the process it runs in.
fn brew_printing(dir: &Path, json: &str) -> PathBuf {
    let brew = dir.join("brew");
    let script = format!(
        "#!/bin/sh\nFAKE_BREW_JSON='{}' exec '{}' \"$@\"\n",
        fixtures().join(json).display(),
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

#[test]
fn check_reads_the_config_runs_brew_and_hands_over_its_group() {
    let dir = tempfile::tempdir().expect("temp dir");
    let brew = brew_printing(dir.path(), "outdated-pinned.json");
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
    let brew = brew_printing(dir.path(), "outdated-empty.json");
    let config = dir.path().join("config.toml");
    std::fs::write(&config, format!("brew_path = \"{}\"\n", brew.display())).expect("write");
    let outcome = worker::check(&config, None, Timeouts::DEFAULT, |_| {});
    assert_eq!(outcome.result, Ok(Vec::new()));
}

#[test]
fn check_with_a_bad_config_runs_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let config = dir.path().join("config.toml");
    std::fs::write(&config, "notify = \"yes\"\n").expect("write config");
    let missing = Path::new("/nonexistent/brew");
    let outcome = worker::check(&config, Some(missing), Timeouts::DEFAULT, |_| {
        panic!("brew started despite the bad config")
    });
    assert!(outcome.config.is_none());
    let error = outcome.result.expect_err("the check fails");
    assert_eq!(
        error,
        format!(
            "{}: notify must be true or false, not \"yes\"",
            config.display()
        )
    );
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
