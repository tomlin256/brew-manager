// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The `brew-manager` binary's command line, run as a real process.

use std::process::{Command, Output, Stdio};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_brew-manager"))
        .args(args)
        .output()
        .expect("brew-manager runs")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("output is UTF-8")
}

#[test]
fn version_prints_the_cargo_version() {
    let out = run(&["--version"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        text(&out.stdout),
        format!("brew-manager {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn help_lists_every_option() {
    let out = run(&["--help"]);
    assert_eq!(out.status.code(), Some(0));
    let help = text(&out.stdout);
    for option in ["--check-once", "--config", "--brew", "--help", "--version"] {
        assert!(help.contains(option), "--help lacks {option}:\n{help}");
    }
}

#[test]
fn unknown_option_exits_2_naming_it() {
    let out = run(&["--frobnicate"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let err = text(&out.stderr);
    assert!(
        err.starts_with("brew-manager: unknown option `--frobnicate`\n"),
        "stderr: {err}"
    );
}

fn fixtures() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// `--check-once` with the stand-in brew, a config file at `config` (absent
/// unless the test writes it), and the stand-in's settings in `env`.
fn check_once(config: &std::path::Path, env: &[(&str, std::ffi::OsString)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_brew-manager"))
        .arg("--check-once")
        .arg("--config")
        .arg(config)
        .arg("--brew")
        .arg(fixtures().join("fake-brew"))
        .envs(env.iter().map(|(key, value)| (key, value)))
        .output()
        .expect("brew-manager runs")
}

fn json(name: &str) -> (&'static str, std::ffi::OsString) {
    ("FAKE_BREW_JSON", fixtures().join(name).into_os_string())
}

#[test]
fn check_once_up_to_date_prints_up_to_date_and_exits_0() {
    let dir = tempfile::tempdir().expect("temp dir");
    let out = check_once(
        &dir.path().join("config.toml"),
        &[json("outdated-empty.json")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{stdout}");
    assert_eq!(lines[0], "Up to date");
    assert!(lines[1].starts_with("Checked "), "{stdout}");
}

#[test]
fn check_once_outdated_prints_the_header_and_every_row_and_exits_0() {
    let dir = tempfile::tempdir().expect("temp dir");
    let out = check_once(
        &dir.path().join("config.toml"),
        &[json("outdated-mac.json")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[0], "76 updates available");
    assert!(lines[1].starts_with("Checked "), "{stdout}");
    assert_eq!(lines[2], "Formulae (73)");
    assert!(lines.contains(&"  ada-url 4.0.0_1 → 4.1.1_1"), "{stdout}");
    assert!(lines.contains(&"Casks (3)"), "{stdout}");
    assert!(
        lines.contains(&"  claude 1.9659.2 → 18.35363.2"),
        "{stdout}"
    );
    let fixture = std::fs::read_to_string(fixtures().join("outdated-mac.json")).expect("fixture");
    let packages = brew_manager::brew::parse(&fixture).expect("fixture parses");
    for package in &packages {
        let row = format!("  {} ", package.name);
        assert!(
            lines.iter().any(|line| line.starts_with(&row)),
            "no row for {}",
            package.name
        );
    }
    assert_eq!(lines.len(), 2 + 2 + packages.len(), "{stdout}");
}

#[test]
fn check_once_with_a_failing_brew_prints_check_failed_and_exits_1() {
    let dir = tempfile::tempdir().expect("temp dir");
    let out = check_once(
        &dir.path().join("config.toml"),
        &[
            ("FAKE_BREW_EXIT", "1".into()),
            ("FAKE_BREW_STDERR", "Error: no network".into()),
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        text(&out.stdout),
        "Check failed: brew exited with status 1\nError: no network\n"
    );
}

#[test]
fn check_once_with_a_bad_config_exits_1_naming_the_key() {
    let dir = tempfile::tempdir().expect("temp dir");
    let config = dir.path().join("config.toml");
    std::fs::write(&config, "check_interval_hours = 0\n").expect("write config");
    let out = check_once(&config, &[json("outdated-empty.json")]);
    assert_eq!(out.status.code(), Some(1));
    // The message wraps onto more lines; where depends on the temp path.
    let stdout = text(&out.stdout);
    let expected = format!(
        "Check failed: {}: check_interval_hours must be a whole number of hours from 1 to 24, not 0",
        config.display()
    );
    let unspaced = |text: &str| text.split_whitespace().collect::<String>();
    assert_eq!(unspaced(&stdout), unspaced(&expected), "{stdout}");
    assert!(stdout.starts_with("Check failed:"), "{stdout}");
    for line in stdout.lines() {
        assert!(
            line.chars().count() <= brew_manager::menu_model::LINE_WIDTH,
            "{line}"
        );
    }
}

/// The app as the bare binary, which has no bundle identifier and so cannot
/// post: its log says notifications are off before the first check's line.
#[test]
fn the_bare_app_logs_that_notifications_are_off() {
    use std::io::{BufRead as _, BufReader};
    let dir = tempfile::tempdir().expect("temp dir");
    let mut app = Command::new(env!("CARGO_BIN_EXE_brew-manager"))
        .arg("--config")
        .arg(dir.path().join("config.toml"))
        .arg("--brew")
        .arg(fixtures().join("fake-brew"))
        .envs([json("outdated-pinned.json")])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("brew-manager starts");
    let off = format!(" {}", brew_manager::app::notifications::NO_BUNDLE);
    // The first check logs a line once it ends, so reading stops by then.
    let found = BufReader::new(app.stderr.take().expect("stderr is piped"))
        .lines()
        .map(|line| line.expect("the log is UTF-8"))
        .find(|line| line.ends_with(&off) || line.contains(" check ("));
    app.kill().expect("the app is stopped");
    app.wait().expect("the app ends");
    let line = found.expect("a log line before the app ended");
    let stamp = line.strip_suffix(&off).unwrap_or_else(|| panic!("{line}"));
    assert_eq!(stamp.len(), "2026-12-05T14:43:40Z".len(), "{line}");
    assert!(stamp.ends_with('Z'), "{line}");
}
