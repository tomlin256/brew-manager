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
fn check_once_with_a_failed_refresh_says_why_on_stderr_and_exits_0() {
    let dir = tempfile::tempdir().expect("temp dir");
    let out = check_once(
        &dir.path().join("config.toml"),
        &[
            json("outdated-empty.json"),
            ("FAKE_BREW_UPDATE_EXIT", "1".into()),
            ("FAKE_BREW_UPDATE_STDERR", "Error: no network".into()),
        ],
    );
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).starts_with("Up to date\n"));
    assert_eq!(
        text(&out.stderr),
        "brew-manager: brew update failed: brew exited with status 1\nError: no network\n"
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

/// The app as the bare binary.
fn app() -> Command {
    Command::new(env!("CARGO_BIN_EXE_brew-manager"))
}

/// The app as the bare binary, run by `/bin/sh` under a file size limit of 0
/// with SIGXFSZ ignored, so each write to a file fails with EFBIG and writes
/// nothing, as a write to a full disk does.
fn app_with_no_room() -> Command {
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg("trap '' XFSZ; ulimit -f 0; exec \"$0\" \"$@\"")
        .arg(env!("CARGO_BIN_EXE_brew-manager"));
    command
}

/// `command`, which runs the app, with its config file in `dir`, the
/// stand-in brew with the stand-in's settings in `env`, `home` as HOME, or
/// none, and stdout on the null device.
fn as_tested(
    mut command: Command,
    dir: &std::path::Path,
    home: Option<&std::path::Path>,
    env: &[(&str, std::ffi::OsString)],
) -> Command {
    command
        .env("TMPDIR", dir)
        .arg("--config")
        .arg(dir.join("config.toml"))
        .arg("--brew")
        .arg(fixtures().join("fake-brew"))
        .envs([json("outdated-pinned.json")])
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdout(Stdio::null());
    match home {
        Some(home) => command.env("HOME", home),
        None => command.env_remove("HOME"),
    };
    command
}

/// The app as the bare binary, with `home` as HOME, stderr to `stderr`, and
/// the stand-in's settings in `env`.
fn bare_app(
    home: &std::path::Path,
    stderr: Stdio,
    env: &[(&str, std::ffi::OsString)],
) -> std::process::Child {
    as_tested(app(), home, Some(home), env)
        .stderr(stderr)
        .spawn()
        .expect("brew-manager starts")
}

/// Makes a FIFO at `path`.
fn mkfifo(path: &std::path::Path) {
    let made = Command::new("/usr/bin/mkfifo")
        .arg(path)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "mkfifo {}", path.display());
}

/// The first of `lines` that says notifications are off, is a check's line,
/// or says the log was made again. The bare binary logs that notifications
/// are off at start, and the first check's line once that check ends, so the
/// reading stops by then.
fn first_line_of_note(lines: impl Iterator<Item = std::io::Result<String>>) -> Option<String> {
    let off = format!(" {}", brew_manager::app::notifications::NO_BUNDLE);
    let made_again = format!(" {}", brew_manager::log_file::MADE_AGAIN);
    lines
        .map(|line| line.expect("the log is UTF-8"))
        .find(|line| {
            line.ends_with(&off) || line.contains(" check (") || line.ends_with(&made_again)
        })
}

/// `found` is `text` after a time stamp and a space.
fn assert_stamped(found: Option<String>, text: &str) {
    let line = found.expect("a log line before the app ended");
    let stamp = line
        .strip_suffix(text)
        .and_then(|stamp| stamp.strip_suffix(' '))
        .unwrap_or_else(|| panic!("{line}"));
    assert_eq!(stamp.len(), "2026-12-05T14:43:40Z".len(), "{line}");
    assert!(stamp.ends_with('Z'), "{line}");
}

/// `found` says notifications are off, after a time stamp.
fn assert_notifications_off(found: Option<String>) {
    assert_stamped(found, brew_manager::app::notifications::NO_BUNDLE);
}

/// The app as the bare binary, which has no bundle identifier and so cannot
/// post: its log, on stderr, says notifications are off before the first
/// check's line. With stderr a pipe, it makes no log file.
#[test]
fn the_bare_app_logs_that_notifications_are_off() {
    use std::io::{BufRead as _, BufReader};
    let dir = tempfile::tempdir().expect("temp dir");
    let mut app = bare_app(dir.path(), Stdio::piped(), &[]);
    let found =
        first_line_of_note(BufReader::new(app.stderr.take().expect("stderr is piped")).lines());
    app.kill().expect("the app is stopped");
    app.wait().expect("the app ends");
    assert_notifications_off(found);
    let log = brew_manager::log_file::path(dir.path());
    assert!(!log.exists(), "{} was made", log.display());
}

/// The app started as Finder starts it, with stderr on the null device,
/// writes its log to the log file under HOME, and finds it there: no line
/// says it was made again. The file is a FIFO, so the test reads each line
/// as it comes, and nothing polls.
#[test]
fn the_app_started_with_stderr_on_the_null_device_logs_to_its_file() {
    use std::io::{BufRead as _, BufReader};
    let dir = tempfile::tempdir().expect("temp dir");
    let log = brew_manager::log_file::path(dir.path());
    std::fs::create_dir_all(log.parent().expect("the log is in a folder")).expect("its folder");
    mkfifo(&log);
    let mut app = bare_app(dir.path(), Stdio::null(), &[]);
    // Opening the FIFO waits until the app opens it to write. The reading
    // end stays open until the app has ended, so no write of its fails.
    let read = std::fs::File::open(&log).map(|fifo| {
        let mut lines = BufReader::new(fifo).lines();
        (first_line_of_note(lines.by_ref()), lines)
    });
    app.kill().expect("the app is stopped");
    app.wait().expect("the app ends");
    let (found, lines) = read.expect("open the FIFO");
    drop(lines);
    assert_notifications_off(found);
}

/// A running app, stopped when dropped, so a test that fails part way
/// leaves none running.
struct Running(std::process::Child);

impl Drop for Running {
    fn drop(&mut self) {
        // Both fail only once the app has ended and been reaped.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_second_app_exits_cleanly_and_a_new_one_can_start_after_a_crash() {
    use std::io::{BufRead as _, BufReader};
    let dir = tempfile::tempdir().expect("temp dir");
    let start = || {
        let mut app = Running(bare_app(dir.path(), Stdio::piped(), &[]));
        let lines = BufReader::new(app.0.stderr.take().expect("piped stderr")).lines();
        assert_notifications_off(first_line_of_note(lines));
        app
    };
    let first = start();
    let mut second = Running(bare_app(dir.path(), Stdio::piped(), &[]));
    let mut lines = BufReader::new(second.0.stderr.take().expect("piped stderr")).lines();
    assert_stamped(
        lines.next().transpose().expect("log line"),
        "Brew Manager is already running",
    );
    assert_eq!(second.0.wait().expect("second app exits").code(), Some(0));
    drop(first);
    drop(start());
}

/// The pid of the stand-in brew, as it writes it to the FIFO at `pids` once
/// a check waits in it (`FAKE_BREW_BLOCK`).
fn stand_in_pid(pids: &std::path::Path) -> u32 {
    let written = std::fs::read_to_string(pids).expect("read the stand-in's pids");
    written
        .split_whitespace()
        .next()
        .and_then(|pid| pid.parse().ok())
        .unwrap_or_else(|| panic!("the stand-in wrote {written:?}"))
}

/// The app started as Finder starts it keeps its log at the log file's path:
/// when the log is replaced while the first check waits in the stand-in
/// brew, the check's line goes to a log made again at the path, after a line
/// that says so, and no line of note goes to the log before. Each log is a
/// FIFO, and the stand-in writes its pids to one once the check waits in it,
/// so the test reads each line as it comes, and nothing polls.
#[test]
fn a_log_replaced_while_the_app_runs_is_made_again() {
    use brew_manager::sys::{self, Signal};
    use std::fs::{File, OpenOptions};
    use std::io::{BufRead as _, BufReader};
    use std::os::unix::fs::OpenOptionsExt as _;
    let dir = tempfile::tempdir().expect("temp dir");
    let log = brew_manager::log_file::path(dir.path());
    std::fs::create_dir_all(log.parent().expect("the log is in a folder")).expect("its folder");
    mkfifo(&log);
    let pids = dir.path().join("pids");
    mkfifo(&pids);
    let app = Running(bare_app(
        dir.path(),
        Stdio::null(),
        &[("FAKE_BREW_BLOCK", pids.clone().into_os_string())],
    ));
    // Each log stays open for reading until the app has ended, so no write
    // of its fails. Opening the first waits until the app opens it to write.
    let mut before = BufReader::new(File::open(&log).expect("open the first log")).lines();
    assert_notifications_off(first_line_of_note(before.by_ref()));
    let brew = stand_in_pid(&pids);
    std::fs::remove_file(&log).expect("the first log is removed");
    mkfifo(&log);
    // Opened without waiting for a writer, so the app's opening it to write
    // does not wait for a reader either.
    let _waiting = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&log)
        .expect("open the second log");
    // Interrupted, the stand-in exits, and the check, failed, logs its line.
    sys::kill_group(brew, Signal::Int).expect("the stand-in is interrupted");
    // The first log ends once the app has moved stderr off it.
    assert_eq!(
        first_line_of_note(before.by_ref()),
        None,
        "a line of note went to the log before"
    );
    // The app has the second log open to write, so opening it does not wait.
    let mut after = BufReader::new(File::open(&log).expect("open the second log")).lines();
    let first = after.next().map(|line| line.expect("the log is UTF-8"));
    assert_stamped(first, brew_manager::log_file::MADE_AGAIN);
    let checked = first_line_of_note(after.by_ref()).expect("the check's line");
    assert!(checked.contains(" check (Start): failed: "), "{checked}");
    drop(app);
}

/// The writing end of a pipe whose reading end is closed, so each write to it
/// fails with EPIPE, as when a terminal's `| head -1` has exited. The pipe is
/// a FIFO at `path`: each end is opened with close-on-exec set, so no process
/// another test starts meanwhile holds the reading end open.
fn pipe_nothing_reads(path: &std::path::Path) -> std::fs::File {
    use std::fs::OpenOptions;
    use std::os::unix::fs::OpenOptionsExt as _;
    mkfifo(path);
    // Opened without waiting for a writer, so the writing end opens at once.
    let reader = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .expect("open the FIFO to read");
    let writer = OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open the FIFO to write");
    drop(reader);
    writer
}

/// Takes `app`, which can write none of its log lines, through two checks,
/// each waiting in the stand-in brew, which writes its pids to the FIFO at
/// `pids` once it does, then stops it. The main thread logs at start that
/// notifications and sudo prompts are off, before the first check starts.
/// A config that changes the interval is written while that check waits,
/// and the stand-in interrupted: the check fails, and logs its line. The
/// worker, past that line, finds the config changed and starts a check of
/// its own, which waits in the stand-in too.
fn checks_go_on_past_lines_not_written(
    app: Running,
    dir: &std::path::Path,
    pids: &std::path::Path,
) {
    use brew_manager::sys::{self, Signal};
    let first = stand_in_pid(pids);
    std::fs::write(dir.join("config.toml"), "check_interval_hours = 3\n")
        .expect("write the config");
    sys::kill_group(first, Signal::Int).expect("the first check's stand-in is interrupted");
    let second = stand_in_pid(pids);
    // SIGTERM to its group ends the stand-in and its child at once, so
    // neither outlives the app.
    sys::kill_group(second, Signal::Term).expect("the second check's stand-in is stopped");
    drop(app);
}

/// The app, with stderr on a pipe nothing reads, and HOME set if `home`
/// says so, through [`checks_go_on_past_lines_not_written`].
fn logging_to_a_pipe_nothing_reads(home: bool) {
    let dir = tempfile::tempdir().expect("temp dir");
    let pids = dir.path().join("pids");
    mkfifo(&pids);
    let stderr = pipe_nothing_reads(&dir.path().join("stderr"));
    let env = [("FAKE_BREW_BLOCK", pids.clone().into_os_string())];
    let app = Running(
        as_tested(app(), dir.path(), home.then_some(dir.path()), &env)
            .stderr(stderr)
            .spawn()
            .expect("brew-manager starts"),
    );
    checks_go_on_past_lines_not_written(app, dir.path(), &pids);
}

/// The app with stderr on a pipe nothing reads, and HOME set: each line it
/// logs fails with EPIPE, and is dropped, and the app goes on.
#[test]
fn a_log_line_that_cannot_be_written_is_dropped_and_the_app_goes_on() {
    logging_to_a_pipe_nothing_reads(true);
}

/// As above, with HOME unset.
#[test]
fn a_log_line_that_cannot_be_written_is_dropped_with_home_unset_too() {
    logging_to_a_pipe_nothing_reads(false);
}

/// The app started as Finder starts it, with stderr on the null device, logs
/// to its file under HOME, which takes none of its lines under a file size
/// limit of 0, as a full disk takes none: each line is dropped, and the app
/// goes on.
#[test]
fn a_line_the_log_file_cannot_take_is_dropped_and_the_app_goes_on() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pids = dir.path().join("pids");
    mkfifo(&pids);
    let env = [("FAKE_BREW_BLOCK", pids.clone().into_os_string())];
    let app = Running(
        as_tested(app_with_no_room(), dir.path(), Some(dir.path()), &env)
            .stderr(Stdio::null())
            .spawn()
            .expect("brew-manager starts"),
    );
    checks_go_on_past_lines_not_written(app, dir.path(), &pids);
    let log = brew_manager::log_file::path(dir.path());
    let written = std::fs::read_to_string(&log).expect("the app made its log");
    assert_eq!(written, "", "{} took a line", log.display());
}

/// SIGTERM, as `kill` and Quit in Activity Monitor send it, is a quit: with
/// no upgrade or install running, the app quits at once, cancelling the
/// check that waits in the stand-in brew, and exits 0, so launchd leaves it
/// stopped. The stand-in writes its pids to a FIFO once the check waits, so
/// nothing polls.
#[test]
fn sigterm_with_no_run_quits_the_app_and_exits_0() {
    use std::os::unix::process::ExitStatusExt as _;
    let dir = tempfile::tempdir().expect("temp dir");
    let pids = dir.path().join("pids");
    mkfifo(&pids);
    let mut app = Running(bare_app(
        dir.path(),
        Stdio::null(),
        &[("FAKE_BREW_BLOCK", pids.clone().into_os_string())],
    ));
    // Opening the FIFO waits until the check waits in the stand-in, by when
    // the app catches SIGTERM.
    stand_in_pid(&pids);
    let sent = Command::new("/bin/kill")
        .arg("-TERM")
        .arg(app.0.id().to_string())
        .status()
        .expect("kill runs");
    assert!(sent.success(), "kill: {sent}");
    let ended = app.0.wait().expect("the app ends");
    assert_eq!((ended.code(), ended.signal()), (Some(0), None), "{ended}");
}
