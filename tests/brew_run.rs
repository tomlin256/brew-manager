// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! `brew::Run` with the stand-in `brew` (`tests/fixtures/fake-brew`) as a real
//! process: exit statuses, output apart and as lines, how brew exited whatever
//! its status, the time limits, cancelling its group, and the session it runs
//! in.
//!
//! A blocked stand-in writes its pids to a FIFO once its child has started,
//! so a test knows the run is under way without sleeping or polling.

use brew_manager::brew::{self, Kind, Run, RunError, Timeouts};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

const HOUR: Duration = Duration::from_secs(3600);

/// Limits that never act within a test: the test sends the signals.
const NEVER: Timeouts = Timeouts {
    run: HOUR,
    after_term: HOUR,
    after_kill: HOUR,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fake_brew() -> Command {
    brew::outdated_command(&fixtures().join("fake-brew"))
}

fn run(command: Command) -> Result<Vec<brew::Package>, RunError> {
    match Run::start(command) {
        Ok(run) => run.wait(NEVER).and_then(brew::packages),
        Err(error) => panic!("the stand-in did not start: {error}"),
    }
}

/// A stand-in blocked until signalled, with the pids of the shell and of the
/// child it started. The FIFO lives in the returned folder.
struct Blocked {
    run: Run,
    child_pid: u32,
    _dir: tempfile::TempDir,
}

fn start_blocked(env: &[(&str, &str)]) -> Blocked {
    start_blocked_with(Run::start, env)
}

/// A stand-in blocked as for [`start_blocked`], its output read as lines.
fn start_blocked_lines(env: &[(&str, &str)]) -> Blocked {
    start_blocked_with(Run::start_lines, env)
}

fn start_blocked_with(
    start: fn(Command) -> Result<Run, RunError>,
    env: &[(&str, &str)],
) -> Blocked {
    let dir = tempfile::tempdir().expect("temp dir");
    let fifo = dir.path().join("pids");
    let made = Command::new("/usr/bin/mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "mkfifo {}", fifo.display());
    let mut command = fake_brew();
    command
        .env("FAKE_BREW_BLOCK", &fifo)
        .envs(env.iter().copied());
    let run = start(command).unwrap_or_else(|e| panic!("the stand-in did not start: {e}"));
    // Opening the FIFO waits for the stand-in to open it for writing.
    let pids = std::fs::read_to_string(&fifo).expect("read the FIFO");
    let pids: Vec<u32> = pids
        .split_whitespace()
        .map(|pid| {
            pid.parse()
                .unwrap_or_else(|_| panic!("the stand-in wrote {pids:?}"))
        })
        .collect();
    let [shell_pid, child_pid] = pids[..] else {
        panic!("the stand-in wrote {pids:?}, not two pids");
    };
    assert_ne!(shell_pid, child_pid);
    Blocked {
        run,
        child_pid,
        _dir: dir,
    }
}

#[test]
fn exit_0_parses_stdout() {
    let mut command = fake_brew();
    command.env("FAKE_BREW_JSON", fixtures().join("outdated-pinned.json"));
    let packages = run(command).expect("the check succeeds");
    let names: Vec<_> = packages
        .iter()
        .map(|p| (p.name.as_str(), p.kind, p.pinned))
        .collect();
    assert_eq!(
        names,
        [
            ("node", Kind::Formula, false),
            ("wget", Kind::Formula, true)
        ]
    );
}

#[test]
fn stderr_does_not_disturb_a_good_check() {
    let mut command = fake_brew();
    command
        .env("FAKE_BREW_JSON", fixtures().join("outdated-empty.json"))
        .env("FAKE_BREW_STDERR", "==> Auto-updating Homebrew...");
    assert_eq!(run(command).expect("the check succeeds"), []);
}

#[test]
fn exit_1_fails_with_the_status_and_the_last_5_stderr_lines() {
    let mut command = fake_brew();
    command.env("FAKE_BREW_EXIT", "1").env(
        "FAKE_BREW_STDERR",
        "one\ntwo\nthree\nfour\nfive\nsix\nseven",
    );
    let error = run(command).expect_err("the check fails");
    let RunError::Exit { status, stderr } = &error else {
        panic!("not an exit failure: {error:?}");
    };
    assert_eq!(status.code(), Some(1));
    assert_eq!(stderr, &["three", "four", "five", "six", "seven"]);
    assert_eq!(
        error.to_string(),
        "brew exited with status 1\nthree\nfour\nfive\nsix\nseven"
    );
}

#[test]
fn wait_exited_gives_a_failing_brews_status_stdout_and_stderr() {
    let json = fixtures().join("outdated-empty.json");
    let mut command = fake_brew();
    command
        .env("FAKE_BREW_JSON", &json)
        .env("FAKE_BREW_STDERR", "Error: one\nError: two")
        .env("FAKE_BREW_EXIT", "1");
    let run = Run::start(command).unwrap_or_else(|e| panic!("the stand-in did not start: {e}"));
    let exited = run.wait_exited(NEVER).expect("brew exited by itself");
    assert_eq!(exited.status.code(), Some(1));
    assert_eq!(
        exited.stdout,
        std::fs::read(&json).expect("read the fixture")
    );
    assert_eq!(exited.stderr, ["Error: one", "Error: two"]);
}

#[test]
fn wait_exited_still_fails_a_cancelled_run() {
    let blocked = start_blocked(&[]);
    let group = blocked.run.group();
    let waiting = thread::spawn(move || blocked.run.wait_exited(NEVER));
    group.terminate();
    let result = waiting.join().expect("the run's thread");
    let Err(RunError::Cancelled(status)) = result else {
        panic!("not cancelled: {result:?}");
    };
    assert_eq!(status.signal(), Some(libc::SIGTERM));
}

#[test]
fn non_json_stdout_fails() {
    let mut command = fake_brew();
    command.env("FAKE_BREW_JSON", fixtures().join("not-json.txt"));
    let error = run(command).expect_err("the check fails");
    assert_eq!(
        error.to_string(),
        "brew printed output that does not parse: expected value at line 1 column 1"
    );
}

#[test]
fn wrong_arguments_reach_the_stand_in_as_a_failure() {
    let mut command = Command::new(fixtures().join("fake-brew"));
    command.arg("upgrade");
    let error = run(command).expect_err("the stand-in refuses");
    assert!(
        error
            .to_string()
            .starts_with("brew exited with status 64\nfake-brew: unexpected arguments: upgrade"),
        "{error}"
    );
}

#[test]
fn a_brew_that_does_not_exist_fails_naming_it() {
    let missing = Path::new("/nonexistent/bin/brew");
    let Err(error) = Run::start(brew::outdated_command(missing)) else {
        panic!("a missing brew started");
    };
    assert!(
        error
            .to_string()
            .starts_with("cannot run /nonexistent/bin/brew: No such file or directory"),
        "{error}"
    );
}

#[test]
fn terminate_stops_the_group_and_the_run_returns_once_the_pipes_close() {
    // The child holds stdout and stderr, so the run returning means the
    // child has gone too.
    let blocked = start_blocked(&[]);
    let group = blocked.run.group();
    let waiting = thread::spawn(move || blocked.run.wait(NEVER));
    group.terminate();
    let result = waiting.join().expect("the run's thread");
    let Err(RunError::Cancelled(status)) = result else {
        panic!("not cancelled: {result:?}");
    };
    assert_eq!(status.signal(), Some(libc::SIGTERM));
}

#[test]
fn kill_stops_a_group_that_ignores_term() {
    let blocked = start_blocked(&[("FAKE_BREW_IGNORE_TERM", "1")]);
    let group = blocked.run.group();
    let waiting = thread::spawn(move || blocked.run.wait(NEVER));
    group.terminate();
    group.kill();
    let result = waiting.join().expect("the run's thread");
    let Err(RunError::Cancelled(status)) = result else {
        panic!("not cancelled: {result:?}");
    };
    // Ended by SIGKILL: SIGTERM was ignored.
    assert_eq!(status.signal(), Some(libc::SIGKILL));
}

#[test]
fn past_the_time_limit_the_group_gets_term() {
    let blocked = start_blocked(&[]);
    let result = blocked.run.wait(Timeouts {
        run: Duration::ZERO,
        ..NEVER
    });
    let Err(RunError::TimedOut { limit, status }) = result else {
        panic!("not timed out: {result:?}");
    };
    assert_eq!(limit, Duration::ZERO);
    assert_eq!(status.and_then(|s| s.signal()), Some(libc::SIGTERM));
}

#[test]
fn kill_follows_term_after_its_grace_period() {
    let blocked = start_blocked(&[("FAKE_BREW_IGNORE_TERM", "1")]);
    let result = blocked.run.wait(Timeouts {
        run: Duration::ZERO,
        after_term: Duration::ZERO,
        after_kill: HOUR,
    });
    let Err(RunError::TimedOut { status, .. }) = result else {
        panic!("not timed out: {result:?}");
    };
    assert_eq!(status.and_then(|s| s.signal()), Some(libc::SIGKILL));
}

#[test]
fn the_run_stops_waiting_when_the_pipes_outlive_kill() {
    // The child escapes brew's process group and keeps the pipes open.
    let blocked = start_blocked(&[("FAKE_BREW_ESCAPE", "1")]);
    let child_pid = blocked.child_pid;
    let result = blocked.run.wait(Timeouts {
        run: Duration::ZERO,
        after_term: Duration::ZERO,
        after_kill: Duration::ZERO,
    });
    let killed = Command::new("/bin/kill")
        .args(["-KILL", &child_pid.to_string()])
        .status()
        .expect("kill runs");
    assert!(
        killed.success(),
        "the escaped child {child_pid} was still there"
    );
    let Err(RunError::TimedOut { limit, status }) = result else {
        panic!("not timed out: {result:?}");
    };
    assert_eq!(limit, Duration::ZERO);
    assert!(status.is_none(), "{status:?}");
}

#[test]
fn signals_after_the_run_has_finished_do_nothing() {
    let mut command = fake_brew();
    command.env("FAKE_BREW_JSON", fixtures().join("outdated-empty.json"));
    let run = Run::start(command).unwrap_or_else(|e| panic!("start: {e}"));
    let group = run.group();
    let packages = run.wait(NEVER).and_then(brew::packages);
    assert_eq!(packages.expect("succeeds"), []);
    // The stand-in is reaped and its pid may be reused: nothing is sent.
    group.terminate();
    group.kill();
}

/// Runs the stand-in with its output as lines, writing `lines` (`out:` and
/// `err:` lines) through `FAKE_BREW_LINES`, and returns what it handed over.
fn run_lines(lines: &[u8], env: &[(&str, &str)]) -> (Result<(), RunError>, Vec<String>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("lines");
    std::fs::write(&file, lines).expect("write the lines");
    let mut command = fake_brew();
    command
        .env("FAKE_BREW_LINES", &file)
        .envs(env.iter().copied());
    let run =
        Run::start_lines(command).unwrap_or_else(|e| panic!("the stand-in did not start: {e}"));
    let mut seen = Vec::new();
    let result = run.wait_lines(NEVER, |line| seen.push(line.to_owned()));
    (result, seen)
}

#[test]
fn lines_keep_the_order_brew_wrote_them_in() {
    let (result, lines) = run_lines(
        b"out:==> Upgrading 1 outdated package:\nerr:Warning: one\nout:wget 1.24.5 -> 1.25.0\n\
          err:Warning: two\nout:==> Summary\n",
        &[],
    );
    result.expect("the run succeeds");
    assert_eq!(
        lines,
        [
            "==> Upgrading 1 outdated package:",
            "Warning: one",
            "wget 1.24.5 -> 1.25.0",
            "Warning: two",
            "==> Summary"
        ]
    );
}

#[test]
fn carriage_returns_and_bad_utf8_arrive_as_lines() {
    let (result, lines) = run_lines(b"out:50%\r100%\nerr:caf\xff\n", &[]);
    result.expect("the run succeeds");
    assert_eq!(lines, ["50%", "100%", "caf\u{fffd}"]);
}

#[test]
fn a_failing_run_of_lines_carries_its_last_lines() {
    let (result, lines) = run_lines(
        b"out:1\nerr:2\nout:3\nerr:4\nout:5\nerr:6\nout:7\n",
        &[("FAKE_BREW_EXIT", "1")],
    );
    assert_eq!(lines, ["1", "2", "3", "4", "5", "6", "7"]);
    let Err(RunError::Exit { status, stderr }) = result else {
        panic!("not an exit failure: {result:?}");
    };
    assert_eq!(status.code(), Some(1));
    assert_eq!(stderr, ["3", "4", "5", "6", "7"]);
}

#[test]
fn interrupt_stops_a_run_as_control_c_would() {
    let blocked = start_blocked_lines(&[]);
    let group = blocked.run.group();
    let waiting = thread::spawn(move || {
        let mut lines = Vec::new();
        let result = blocked
            .run
            .wait_lines(NEVER, |line| lines.push(line.to_owned()));
        (result, lines)
    });
    group.interrupt();
    let (result, lines) = waiting.join().expect("the run's thread");
    assert_eq!(lines, ["Interrupted"]);
    let Err(RunError::Cancelled(status)) = result else {
        panic!("not cancelled: {result:?}");
    };
    assert_eq!(status.code(), Some(130));
}

/// Run from a terminal, this shows brew does not get it as its controlling
/// terminal; without one there is nothing to lose, and the session brew leads
/// is pinned by the unit test `brew_leads_a_session_of_its_own`.
#[test]
fn brew_runs_with_no_controlling_terminal() {
    let dir = tempfile::tempdir().expect("temp dir");
    let tty = dir.path().join("tty");
    let mut command = fake_brew();
    command
        .env("FAKE_BREW_JSON", fixtures().join("outdated-empty.json"))
        .env("FAKE_BREW_TTY", &tty);
    assert_eq!(run(command).expect("the check succeeds"), []);
    let tty = std::fs::read_to_string(&tty).expect("the stand-in wrote its terminal");
    assert_eq!(tty.trim(), "??");
}
