// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Homebrew's `brew`: finding it, running it in a session of its own, and
//! parsing what `brew outdated --json=v2` prints.

use crate::sys::{self, Signal};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// Where Homebrew installs `brew`, in the order they are tried: the Apple
/// silicon prefix, then the Intel one.
pub const BREW_PATHS: [&str; 2] = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"];

/// How many of the last lines of brew's stderr a failure carries; for a run
/// whose output comes as lines, the last lines of that output.
pub const STDERR_LINES: usize = 5;

/// The most of brew's stdout that is read; a run that prints more fails.
const STDOUT_LIMIT: u64 = 64 << 20;

/// How much of the end of brew's stderr is kept, for its last lines.
const STDERR_KEPT: usize = 64 << 10;

/// The longest line, in bytes, of a run whose output comes as lines: a
/// longer one is cut into lines of this length.
pub const LINE_LIMIT: usize = 64 << 10;

/// Whether a package is a formula or a cask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Formula,
    Cask,
}

impl Kind {
    /// `--formula` or `--cask`: the option that names the kind to brew.
    pub fn option(self) -> &'static str {
        match self {
            Self::Formula => "--formula",
            Self::Cask => "--cask",
        }
    }
}

/// One outdated package, as `brew outdated --json=v2` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub kind: Kind,
    /// The newest installed version: the last of brew's `installed_versions`.
    pub installed_version: String,
    /// The version brew would upgrade to.
    pub current_version: String,
    /// A pinned package is not upgraded by `brew upgrade`.
    pub pinned: bool,
}

#[derive(Deserialize)]
struct Outdated {
    formulae: Vec<Entry>,
    casks: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    name: String,
    installed_versions: Vec<String>,
    current_version: String,
    pinned: bool,
}

impl Entry {
    fn into_package(self, kind: Kind) -> Result<Package, String> {
        let Some(installed_version) = self.installed_versions.last().cloned() else {
            return Err(format!("`installed_versions` of {} is empty", self.name));
        };
        Ok(Package {
            name: self.name,
            kind,
            installed_version,
            current_version: self.current_version,
            pinned: self.pinned,
        })
    }
}

/// Parses what `brew outdated --json=v2` prints: formulae, then casks, in
/// brew's order. Unknown fields are ignored; a missing one is an error that
/// names it, with serde's line and column.
pub fn parse(json: &str) -> Result<Vec<Package>, String> {
    let outdated: Outdated = serde_json::from_str(json).map_err(|error| error.to_string())?;
    let formulae = outdated
        .formulae
        .into_iter()
        .map(|entry| entry.into_package(Kind::Formula));
    let casks = outdated
        .casks
        .into_iter()
        .map(|entry| entry.into_package(Kind::Cask));
    formulae.chain(casks).collect()
}

/// What a run of `brew` printed on stdout, as text.
pub fn utf8(stdout: Vec<u8>) -> Result<String, RunError> {
    String::from_utf8(stdout).map_err(|error| RunError::Output(format!("not UTF-8: {error}")))
}

/// The packages in what `brew outdated --json=v2` printed on stdout.
pub fn packages(stdout: Vec<u8>) -> Result<Vec<Package>, RunError> {
    parse(&utf8(stdout)?).map_err(RunError::Output)
}

/// Why a run of `brew` failed.
#[derive(Debug)]
pub enum RunError {
    /// No `brew` was configured and none exists at the paths tried.
    NotFound {
        tried: Vec<PathBuf>,
        config: PathBuf,
    },
    /// `brew` could not be started.
    Start { brew: PathBuf, error: io::Error },
    /// `brew` exited unsuccessfully; `stderr` holds its last lines.
    Exit {
        status: ExitStatus,
        stderr: Vec<String>,
    },
    /// `brew` succeeded, but what it printed is not what was expected.
    Output(String),
    /// `brew` ran past the time limit `limit` and its process group was
    /// signalled. `status` is how brew ended, or `None` when its pipes stayed
    /// open past the last grace period and the run stopped waiting.
    TimedOut {
        limit: Duration,
        status: Option<ExitStatus>,
    },
    /// The run was cancelled through its [`Group`]; brew ended this way.
    Cancelled(ExitStatus),
    /// Reading brew's output or waiting for it failed.
    Io(io::Error),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { tried, config } => {
                let tried: Vec<String> = tried.iter().map(|p| p.display().to_string()).collect();
                write!(
                    f,
                    "brew not found at {}; set brew_path in {}",
                    or_list(&tried),
                    config.display()
                )
            }
            Self::Start { brew, error } => write!(f, "cannot run {}: {error}", brew.display()),
            Self::Exit { status, stderr } => {
                write!(f, "brew {}", ended(*status))?;
                stderr.iter().try_for_each(|line| write!(f, "\n{line}"))
            }
            Self::Output(error) => write!(f, "brew printed output that does not parse: {error}"),
            Self::TimedOut { limit, .. } => {
                write!(f, "timed out after {}", duration_text(*limit))
            }
            Self::Cancelled(status) => write!(f, "cancelled; brew {}", ended(*status)),
            Self::Io(error) => write!(f, "reading brew's output failed: {error}"),
        }
    }
}

impl std::error::Error for RunError {}

/// "a", "a or b", "a, b or c".
fn or_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [init @ .., last] => format!("{} or {last}", init.join(", ")),
    }
}

/// How a process ended, as "exited with status 1" or "was ended by signal 9".
fn ended(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exited with status {code}"),
        (None, Some(signal)) => format!("was ended by signal {signal}"),
        (None, None) => format!("ended with {status}"),
    }
}

/// "5 min" for whole minutes, else seconds: "90 s".
fn duration_text(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs >= 60 && secs.is_multiple_of(60) {
        format!("{} min", secs / 60)
    } else {
        format!("{secs} s")
    }
}

/// The `brew` to run: `configured` when given, else the first of
/// `candidates` that is a file. The error names every candidate and the
/// config file whose `brew_path` would say where brew is.
pub fn find(
    configured: Option<&Path>,
    candidates: &[PathBuf],
    config_file: &Path,
) -> Result<PathBuf, RunError> {
    if let Some(path) = configured {
        return Ok(path.to_path_buf());
    }
    candidates
        .iter()
        .find(|path| path.is_file())
        .cloned()
        .ok_or_else(|| RunError::NotFound {
            tried: candidates.to_vec(),
            config: config_file.to_path_buf(),
        })
}

/// The standard places to look for `brew`, for [`find`].
pub fn standard_paths() -> Vec<PathBuf> {
    BREW_PATHS.iter().map(PathBuf::from).collect()
}

/// `<brew> outdated --json=v2`, ready for [`Run::start`].
pub fn outdated_command(brew: &Path) -> Command {
    let mut command = Command::new(brew);
    command.args(["outdated", "--json=v2"]);
    command
}

/// `<brew> update`, ready for [`Run::start`]: fetches Homebrew and its taps.
/// It exits 1 when a tap cannot be fetched, having updated the rest;
/// `brew update --auto-update`, which `brew outdated` runs by itself, hides
/// that.
pub fn update_command(brew: &Path) -> Command {
    let mut command = Command::new(brew);
    command.arg("update");
    command
}

/// How long a run may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    /// From the start of [`Run::wait`] until brew's process group gets SIGTERM.
    pub run: Duration,
    /// From SIGTERM until SIGKILL.
    pub after_term: Duration,
    /// From SIGKILL until the run stops waiting for brew's pipes to close.
    pub after_kill: Duration,
}

impl Timeouts {
    /// 5 min to run, then 10 s after each of SIGTERM and SIGKILL.
    pub const DEFAULT: Self = Self {
        run: Duration::from_secs(5 * 60),
        after_term: Duration::from_secs(10),
        after_kill: Duration::from_secs(10),
    };

    /// No time limit, for an upgrade, which takes as long as its downloads:
    /// a deadline past the end of [`Instant`]'s range is no deadline.
    pub const NONE: Self = Self {
        run: Duration::MAX,
        after_term: Duration::MAX,
        after_kill: Duration::MAX,
    };
}

/// Why brew's process group was signalled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    TimedOut,
    Cancelled,
}

#[derive(Debug)]
struct GroupState {
    pgid: u32,
    /// Once brew is reaped its pid, the group's id, may be reused: no signal
    /// is sent after that.
    reaped: bool,
    /// Why the group was first signalled, if it was.
    signalled: Option<Reason>,
}

/// A handle on a run's process group: brew and everything it started.
#[derive(Debug, Clone)]
pub struct Group(Arc<Mutex<GroupState>>);

impl Group {
    /// Sends SIGINT to the group, as Control-C does in a terminal, cancelling
    /// the run: brew stops as it does there. Does nothing once the run has
    /// finished.
    pub fn interrupt(&self) {
        self.signal(Signal::Int, Reason::Cancelled);
    }

    /// Sends SIGTERM to the group, cancelling the run. Does nothing once the
    /// run has finished.
    pub fn terminate(&self) {
        self.signal(Signal::Term, Reason::Cancelled);
    }

    /// Sends SIGKILL to the group, cancelling the run. Does nothing once the
    /// run has finished.
    pub fn kill(&self) {
        self.signal(Signal::Kill, Reason::Cancelled);
    }

    fn signal(&self, signal: Signal, reason: Reason) {
        let mut state = self.lock();
        if state.reaped {
            return;
        }
        state.signalled.get_or_insert(reason);
        // Fails only with ESRCH, when every process in the group has exited.
        let _ = sys::kill_group(state.pgid, signal);
    }

    fn signalled(&self) -> Option<Reason> {
        self.lock().signalled
    }

    /// Marks brew reaped, so no signal follows, and reaps it with `wait`.
    fn reap(&self, wait: impl FnOnce() -> io::Result<ExitStatus>) -> io::Result<ExitStatus> {
        let mut state = self.lock();
        state.reaped = true;
        wait()
    }

    /// Sends no more signals, as if brew were already reaped.
    fn stop_signalling(&self) {
        self.lock().reaped = true;
    }

    fn lock(&self) -> MutexGuard<'_, GroupState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

enum Event {
    Stdout(io::Result<Vec<u8>>),
    Stderr(io::Result<Vec<String>>),
    /// A line of output, from a run started with [`Run::start_lines`].
    Line(String),
    /// brew has exited, or waiting for it failed; it is not reaped yet.
    Exited(io::Result<()>),
    Reaped(io::Result<ExitStatus>),
}

/// A brew just started, before the threads that watch it.
struct Started {
    child: Child,
    events: Sender<Event>,
    /// Hears when the run lets go of brew, so the waiter thread may reap it.
    reap: mpsc::Receiver<()>,
}

/// A running `brew`, in a session of its own (see [`sys::new_session`]),
/// with stdin empty. Its output is read on threads of its own, so a full
/// pipe never stalls it.
///
/// Dropping a `Run` before it has been waited for kills its process group.
pub struct Run {
    group: Group,
    events: mpsc::Receiver<Event>,
    /// Sending on, or dropping, this lets the waiter thread reap brew.
    reap: Option<mpsc::Sender<()>>,
}

impl Run {
    /// Starts `command` with stdout and stderr piped apart, for
    /// [`Run::wait`].
    pub fn start(mut command: Command) -> Result<Self, RunError> {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let (run, mut started) = Self::spawn(command)?;
        let stdout = started.child.stdout.take().expect("stdout is piped");
        let tx = started.events.clone();
        thread::spawn(move || {
            let _ = tx.send(Event::Stdout(read_limited(stdout, STDOUT_LIMIT)));
        });
        let stderr = started.child.stderr.take().expect("stderr is piped");
        let tx = started.events.clone();
        thread::spawn(move || {
            let _ = tx.send(Event::Stderr(read_tail(stderr)));
        });
        run.await_exit(started);
        Ok(run)
    }

    /// Starts `command` with stdout and stderr through one pipe, so its
    /// output keeps the order brew wrote it in, for [`Run::wait_lines`].
    pub fn start_lines(mut command: Command) -> Result<Self, RunError> {
        let start_error = |error| RunError::Start {
            brew: PathBuf::from(command.get_program()),
            error,
        };
        let (output, writer) = io::pipe().map_err(start_error)?;
        let writer_for_stderr = writer.try_clone().map_err(start_error)?;
        command.stdout(writer).stderr(writer_for_stderr);
        // `spawn` drops the command, and with it this process's copies of
        // the pipe's write end, so the reader sees the end of the output
        // once brew and everything it started have closed theirs.
        let (run, started) = Self::spawn(command)?;
        let tx = started.events.clone();
        thread::spawn(move || {
            let tail = read_lines(output, |line| {
                let _ = tx.send(Event::Line(line));
            });
            let _ = tx.send(Event::Stdout(Ok(Vec::new())));
            let _ = tx.send(Event::Stderr(tail));
        });
        run.await_exit(started);
        Ok(run)
    }

    /// Starts `command`, whose stdout and stderr are set, with stdin empty
    /// and in a session of its own, then drops the command.
    fn spawn(mut command: Command) -> Result<(Self, Started), RunError> {
        let brew = PathBuf::from(command.get_program());
        command.stdin(Stdio::null());
        sys::new_session(&mut command);
        let child = command
            .spawn()
            .map_err(|error| RunError::Start { brew, error })?;
        drop(command);
        let group = Group(Arc::new(Mutex::new(GroupState {
            pgid: child.id(),
            reaped: false,
            signalled: None,
        })));
        let (events_tx, events) = mpsc::channel();
        let (reap, reap_rx) = mpsc::channel::<()>();
        let run = Self {
            group,
            events,
            reap: Some(reap),
        };
        let started = Started {
            child,
            events: events_tx,
            reap: reap_rx,
        };
        Ok((run, started))
    }

    /// Starts the thread that waits for brew to exit, reports it, and reaps
    /// brew once the run lets go.
    fn await_exit(&self, started: Started) {
        let Started {
            mut child,
            events,
            reap,
        } = started;
        let group = self.group.clone();
        thread::spawn(move || {
            let exited = sys::wait_exit_unreaped(child.id());
            let known = exited.is_ok();
            let _ = events.send(Event::Exited(exited));
            let status = if known {
                // Until the run lets go, the unreaped brew keeps the group's
                // id from being reused, so signals stay safe.
                let _ = reap.recv();
                group.reap(|| child.wait())
            } else {
                // Nothing is known about brew: stop signalling, then reap
                // without holding the group's lock.
                group.stop_signalling();
                child.wait()
            };
            let _ = events.send(Event::Reaped(status));
        });
    }

    /// A handle that can cancel this run.
    pub fn group(&self) -> Group {
        self.group.clone()
    }

    /// Waits for a run started with [`Run::start`] until brew has exited and
    /// its stdout and stderr have closed, and returns its stdout. Past
    /// `timeouts.run` the process group gets SIGTERM, then SIGKILL after
    /// `timeouts.after_term`; if the pipes are still open `timeouts.after_kill`
    /// after that, the run stops waiting and the threads reading them are
    /// left to end when the pipes close.
    pub fn wait(self, timeouts: Timeouts) -> Result<Vec<u8>, RunError> {
        self.finish(timeouts, &mut |_| {})?.succeeded()
    }

    /// Waits for a run started with [`Run::start`] as [`Run::wait`] does, but
    /// a status other than 0 is no failure: returns how brew exited, with
    /// what it printed. It fails only as [`Run::wait`] fails for a run that
    /// timed out, was cancelled, or could not be read.
    pub fn wait_exited(self, timeouts: Timeouts) -> Result<Exited, RunError> {
        let Finished {
            status,
            stdout,
            stderr,
        } = self.finish(timeouts, &mut |_| {})?;
        Ok(Exited {
            status,
            stdout: stdout.map_err(RunError::Io)?,
            stderr,
        })
    }

    /// Waits for a run started with [`Run::start_lines`] as [`Run::wait`]
    /// does, handing `line` each line of brew's output as it comes: a line
    /// ends at `\n`, `\r` or `\r\n`, text that is not UTF-8 is replaced, and
    /// a line longer than [`LINE_LIMIT`] bytes is cut there. A failure
    /// carries the output's last non-blank lines.
    pub fn wait_lines(
        self,
        timeouts: Timeouts,
        mut line: impl FnMut(&str),
    ) -> Result<(), RunError> {
        self.finish(timeouts, &mut line)?.succeeded().map(|_| ())
    }

    /// Waits as [`Run::wait`] says, to brew's end.
    fn finish(
        mut self,
        timeouts: Timeouts,
        line: &mut dyn FnMut(&str),
    ) -> Result<Finished, RunError> {
        let mut stdout = None;
        let mut stderr = None;
        let mut exited = None;
        let mut reaped = None;
        let mut escalation = [
            (Signal::Term, timeouts.after_term),
            (Signal::Kill, timeouts.after_kill),
        ]
        .into_iter();
        let mut deadline = Instant::now().checked_add(timeouts.run);
        while exited.is_none() || stdout.is_none() || stderr.is_none() {
            let event = match deadline {
                Some(deadline) => self
                    .events
                    .recv_timeout(deadline.saturating_duration_since(Instant::now())),
                None => self
                    .events
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected),
            };
            match event {
                Ok(Event::Stdout(result)) => stdout = Some(result),
                Ok(Event::Stderr(result)) => stderr = Some(result),
                Ok(Event::Line(text)) => line(&text),
                Ok(Event::Exited(result)) => exited = Some(result),
                Ok(Event::Reaped(status)) => reaped = Some(status),
                Err(RecvTimeoutError::Timeout) => match escalation.next() {
                    Some((signal, grace)) => {
                        self.group.signal(signal, Reason::TimedOut);
                        deadline = Instant::now().checked_add(grace);
                    }
                    None => {
                        self.reap.take();
                        return Err(RunError::TimedOut {
                            limit: timeouts.run,
                            status: None,
                        });
                    }
                },
                Err(RecvTimeoutError::Disconnected) => {
                    self.reap.take();
                    return Err(RunError::Io(io::Error::other(
                        "a thread watching brew ended without reporting",
                    )));
                }
            }
        }
        self.reap.take();
        let status = match reaped {
            Some(status) => status,
            None => match self.events.recv() {
                Ok(Event::Reaped(status)) => status,
                Ok(_) | Err(_) => Err(io::Error::other(
                    "the thread waiting for brew ended without its exit status",
                )),
            },
        };
        let status = status.map_err(RunError::Io)?;
        if let Some(Err(error)) = exited {
            return Err(RunError::Io(error));
        }
        match self.group.signalled() {
            Some(Reason::TimedOut) => {
                return Err(RunError::TimedOut {
                    limit: timeouts.run,
                    status: Some(status),
                });
            }
            Some(Reason::Cancelled) => return Err(RunError::Cancelled(status)),
            None => {}
        }
        let stderr = stderr
            .unwrap_or_else(|| Ok(Vec::new()))
            .map_err(RunError::Io)?;
        Ok(Finished {
            status,
            stdout: stdout.unwrap_or_else(|| Ok(Vec::new())),
            stderr,
        })
    }
}

/// A run waited for to its end: brew's exit status, its stdout as read, and
/// its stderr's last lines.
struct Finished {
    status: ExitStatus,
    stdout: io::Result<Vec<u8>>,
    stderr: Vec<String>,
}

impl Finished {
    /// The stdout if brew exited 0; otherwise the failure, with the stderr.
    fn succeeded(self) -> Result<Vec<u8>, RunError> {
        if !self.status.success() {
            return Err(RunError::Exit {
                status: self.status,
                stderr: self.stderr,
            });
        }
        self.stdout.map_err(RunError::Io)
    }
}

/// How brew exited by itself: its status, what it printed on stdout, and
/// the last lines it wrote on stderr.
#[derive(Debug)]
pub struct Exited {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<String>,
}

impl Drop for Run {
    fn drop(&mut self) {
        if self.reap.is_some() {
            self.group.signal(Signal::Kill, Reason::Cancelled);
        }
    }
}

/// Reads `pipe` to its end, keeping at most `limit` bytes; past that it keeps
/// reading, so the writer never blocks, and fails.
fn read_limited(pipe: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut limited = pipe.take(limit.saturating_add(1));
    limited.read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        let _ = io::copy(&mut limited.into_inner(), &mut io::sink());
        return Err(io::Error::other(format!(
            "stdout is longer than {limit} bytes"
        )));
    }
    Ok(bytes)
}

/// Reads `pipe` to its end and returns its last [`STDERR_LINES`] non-blank
/// lines, keeping only the last [`STDERR_KEPT`] bytes while reading.
fn read_tail(mut pipe: impl Read) -> io::Result<Vec<String>> {
    let mut kept = VecDeque::new();
    let mut buffer = [0_u8; 8192];
    loop {
        let count = match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        kept.extend(&buffer[..count]);
        if kept.len() > STDERR_KEPT {
            kept.drain(..kept.len() - STDERR_KEPT);
        }
    }
    Ok(last_lines(kept.make_contiguous(), STDERR_LINES))
}

/// Reads `pipe` to its end, handing `line` each line as it comes: a line ends
/// at `\n`, `\r` or `\r\n`, its text is UTF-8 with anything else replaced, and
/// a line longer than [`LINE_LIMIT`] bytes is cut there. Returns the last
/// [`STDERR_LINES`] non-blank lines, trailing spaces removed.
fn read_lines(mut pipe: impl Read, mut line: impl FnMut(String)) -> io::Result<Vec<String>> {
    let mut tail = VecDeque::with_capacity(STDERR_LINES + 1);
    let mut current = Vec::new();
    let mut after_cr = false;
    let mut emit = |bytes: &mut Vec<u8>| {
        let text = String::from_utf8_lossy(bytes).into_owned();
        bytes.clear();
        let kept = text.trim_end();
        if !kept.is_empty() {
            tail.push_back(kept.to_owned());
            if tail.len() > STDERR_LINES {
                tail.pop_front();
            }
        }
        line(text);
    };
    let mut buffer = [0_u8; 8192];
    loop {
        let count = match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        for &byte in &buffer[..count] {
            match byte {
                // The second half of `\r\n`: its line has gone already.
                b'\n' if after_cr => after_cr = false,
                b'\n' | b'\r' => {
                    after_cr = byte == b'\r';
                    emit(&mut current);
                }
                _ => {
                    after_cr = false;
                    if current.len() == LINE_LIMIT {
                        emit(&mut current);
                    }
                    current.push(byte);
                }
            }
        }
    }
    if !current.is_empty() {
        emit(&mut current);
    }
    Ok(tail.into())
}

/// The last `count` non-blank lines of `bytes`, trailing spaces removed.
fn last_lines(bytes: &[u8], count: usize) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    lines[lines.len().saturating_sub(count)..]
        .iter()
        .map(|line| (*line).to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_has_the_option_that_names_it_to_brew() {
        assert_eq!(Kind::Formula.option(), "--formula");
        assert_eq!(Kind::Cask.option(), "--cask");
    }

    fn fixture(name: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn package(name: &str, kind: Kind, installed: &str, current: &str, pinned: bool) -> Package {
        Package {
            name: name.to_owned(),
            kind,
            installed_version: installed.to_owned(),
            current_version: current.to_owned(),
            pinned,
        }
    }

    #[test]
    fn this_macs_output_parses() {
        let packages = parse(&fixture("outdated-mac.json")).expect("parses");
        assert_eq!(packages.len(), 76);
        let formulae = packages.iter().filter(|p| p.kind == Kind::Formula).count();
        assert_eq!(formulae, 73);
        assert_eq!(
            packages[0],
            package("ada-url", Kind::Formula, "4.0.0_1", "4.1.1_1", false)
        );
        assert_eq!(
            packages[73],
            package(
                "claude",
                Kind::Cask,
                "1.9659.2,390d6ca38de808ca81aeccd2945d9c8be800f47d",
                "18.35363.2,46c892d3651cef29a7cebafbbdd8b13e91f4be30",
                false
            )
        );
        assert!(packages.iter().all(|p| !p.pinned));
    }

    #[test]
    fn empty_lists_give_no_packages() {
        assert_eq!(parse(&fixture("outdated-empty.json")), Ok(Vec::new()));
    }

    #[test]
    fn pinned_formula_is_marked() {
        assert_eq!(
            parse(&fixture("outdated-pinned.json")),
            Ok(vec![
                package("node", Kind::Formula, "24.1.0", "24.2.0", false),
                package("wget", Kind::Formula, "1.24.5", "1.25.0", true),
            ])
        );
    }

    #[test]
    fn installed_version_is_the_last_listed() {
        assert_eq!(
            parse(&fixture("outdated-two-versions.json")),
            Ok(vec![package(
                "ada-url",
                Kind::Formula,
                "4.0.0_1",
                "4.1.1_1",
                false
            )])
        );
    }

    #[test]
    fn cask_versions_keep_their_build() {
        assert_eq!(
            parse(&fixture("outdated-cask-build.json")),
            Ok(vec![package(
                "docker-desktop",
                Kind::Cask,
                "4.83.0,234302",
                "4.101.0,247714",
                false
            )])
        );
    }

    #[test]
    fn unknown_fields_are_ignored() {
        assert_eq!(
            parse(&fixture("outdated-extra-field.json")),
            Ok(vec![package(
                "wget",
                Kind::Formula,
                "1.24.5",
                "1.25.0",
                false
            )])
        );
    }

    #[test]
    fn missing_field_is_named() {
        let error = parse(&fixture("outdated-missing-current.json")).expect_err("fails");
        assert!(
            error.starts_with("missing field `current_version` at line "),
            "{error}"
        );
    }

    #[test]
    fn empty_installed_versions_is_named() {
        let json = r#"{"formulae": [{"name": "wget", "installed_versions": [],
            "current_version": "1.25.0", "pinned": false}], "casks": []}"#;
        assert_eq!(
            parse(json),
            Err("`installed_versions` of wget is empty".to_owned())
        );
    }

    #[test]
    fn non_json_fails_with_line_and_column() {
        assert_eq!(
            parse(&fixture("not-json.txt")),
            Err("expected value at line 1 column 1".to_owned())
        );
    }

    #[test]
    fn configured_brew_wins() {
        let dir = tempfile::tempdir().expect("temp dir");
        let existing = dir.path().join("brew");
        std::fs::write(&existing, "").expect("write");
        let configured = Path::new("/somewhere/else/brew");
        let found = find(Some(configured), &[existing], Path::new("/c.toml")).expect("found");
        assert_eq!(found, configured);
    }

    #[test]
    fn first_existing_candidate_is_found() {
        let dir = tempfile::tempdir().expect("temp dir");
        let missing = dir.path().join("missing/brew");
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        for path in [&first, &second] {
            std::fs::write(path, "").expect("write");
        }
        let candidates = [missing, first.clone(), second];
        let found = find(None, &candidates, Path::new("/c.toml")).expect("found");
        assert_eq!(found, first);
    }

    #[test]
    fn a_folder_is_not_brew() {
        let dir = tempfile::tempdir().expect("temp dir");
        let candidates = [dir.path().to_path_buf()];
        assert!(find(None, &candidates, Path::new("/c.toml")).is_err());
    }

    #[test]
    fn no_brew_names_every_path_and_the_config_key() {
        let error = find(
            None,
            &standard_paths_in("/nowhere"),
            Path::new("/c/config.toml"),
        )
        .expect_err("not found");
        assert_eq!(
            error.to_string(),
            "brew not found at /nowhere/opt/homebrew/bin/brew or /nowhere/usr/local/bin/brew; \
             set brew_path in /c/config.toml"
        );
    }

    /// The standard paths moved under `root`, which does not exist.
    fn standard_paths_in(root: &str) -> Vec<PathBuf> {
        BREW_PATHS
            .iter()
            .map(|path| PathBuf::from(format!("{root}{path}")))
            .collect()
    }

    #[test]
    fn standard_paths_are_apple_silicon_then_intel() {
        assert_eq!(
            standard_paths(),
            [
                PathBuf::from("/opt/homebrew/bin/brew"),
                PathBuf::from("/usr/local/bin/brew")
            ]
        );
    }

    #[test]
    fn the_command_is_outdated_json_v2() {
        let command = outdated_command(Path::new("/opt/homebrew/bin/brew"));
        assert_eq!(command.get_program(), "/opt/homebrew/bin/brew");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, ["outdated", "--json=v2"]);
    }

    #[test]
    fn errors_read_as_sentences() {
        let exit = RunError::Exit {
            status: ExitStatus::from_raw(1 << 8),
            stderr: vec!["Error: one".to_owned(), "Error: two".to_owned()],
        };
        assert_eq!(
            exit.to_string(),
            "brew exited with status 1\nError: one\nError: two"
        );
        let killed = RunError::Cancelled(ExitStatus::from_raw(libc::SIGKILL));
        assert_eq!(killed.to_string(), "cancelled; brew was ended by signal 9");
        let timed_out = |limit| RunError::TimedOut {
            limit,
            status: None,
        };
        assert_eq!(
            timed_out(Timeouts::DEFAULT.run).to_string(),
            "timed out after 5 min"
        );
        assert_eq!(
            timed_out(Duration::from_secs(90)).to_string(),
            "timed out after 90 s"
        );
        assert_eq!(
            RunError::Output("expected value at line 1 column 1".to_owned()).to_string(),
            "brew printed output that does not parse: expected value at line 1 column 1"
        );
    }

    #[test]
    fn or_list_joins_with_commas_and_or() {
        let items = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(or_list(&items(&[])), "");
        assert_eq!(or_list(&items(&["a"])), "a");
        assert_eq!(or_list(&items(&["a", "b"])), "a or b");
        assert_eq!(or_list(&items(&["a", "b", "c"])), "a, b or c");
    }

    #[test]
    fn last_lines_keeps_the_last_non_blank_lines() {
        let text = b"one\n\ntwo  \nthree\nfour\nfive\nsix\n\n";
        assert_eq!(last_lines(text, 5), ["two", "three", "four", "five", "six"]);
        assert_eq!(last_lines(b"only", 5), ["only"]);
        assert!(last_lines(b"", 5).is_empty());
    }

    #[test]
    fn read_tail_keeps_the_end_of_long_output() {
        let mut text = "x".repeat(STDERR_KEPT * 3);
        text.push_str("\nError: the last line\n");
        let lines = read_tail(text.as_bytes()).expect("reads");
        assert_eq!(
            lines.last().map(String::as_str),
            Some("Error: the last line")
        );
        assert!(lines.iter().map(String::len).sum::<usize>() <= STDERR_KEPT);
    }

    #[test]
    fn read_limited_reads_to_the_end_and_fails_past_the_limit() {
        assert_eq!(read_limited(&b"12345"[..], 5).expect("reads"), b"12345");
        let mut source = &b"123456789"[..];
        let error = read_limited(&mut source, 5).expect_err("too long");
        assert_eq!(error.to_string(), "stdout is longer than 5 bytes");
        assert!(source.is_empty(), "the rest is drained");
    }

    /// The lines `read_lines` hands over for `bytes`, read in chunks of
    /// `chunk` bytes, and the tail it returns.
    fn lines_of(bytes: &[u8], chunk: usize) -> (Vec<String>, Vec<String>) {
        /// Gives at most `chunk` bytes a read, as a pipe can.
        struct Chunked<'a>(&'a [u8], usize);
        impl Read for Chunked<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let count = self.0.len().min(self.1).min(buffer.len());
                buffer[..count].copy_from_slice(&self.0[..count]);
                self.0 = &self.0[count..];
                Ok(count)
            }
        }
        let mut lines = Vec::new();
        let tail = read_lines(Chunked(bytes, chunk), |line| lines.push(line)).expect("reads");
        (lines, tail)
    }

    #[test]
    fn lines_end_at_newline_carriage_return_or_both() {
        for chunk in [1, 2, 8192] {
            let (lines, _) = lines_of(b"one\ntwo\rthree\r\nfour\n\nfive", chunk);
            assert_eq!(
                lines,
                ["one", "two", "three", "four", "", "five"],
                "read {chunk} bytes at a time"
            );
        }
    }

    #[test]
    fn text_that_is_not_utf8_is_replaced() {
        let (lines, _) = lines_of(b"caf\xc3\xa9 \xff!\n", 1);
        assert_eq!(lines, ["café \u{fffd}!"]);
    }

    #[test]
    fn a_line_past_the_limit_is_cut() {
        for (length, cut) in [
            (LINE_LIMIT - 1, vec![LINE_LIMIT - 1]),
            (LINE_LIMIT, vec![LINE_LIMIT]),
            (LINE_LIMIT + 3, vec![LINE_LIMIT, 3]),
        ] {
            let mut bytes = vec![b'x'; length];
            bytes.push(b'\n');
            let (lines, _) = lines_of(&bytes, 8192);
            let lengths: Vec<usize> = lines.iter().map(String::len).collect();
            assert_eq!(lengths, cut, "a line of {length} bytes");
        }
    }

    #[test]
    fn the_tail_is_the_last_5_non_blank_lines() {
        let (_, tail) = lines_of(b"1\n2\n3  \n\n4\n5\n6\n  \n7", 8192);
        assert_eq!(tail, ["3", "4", "5", "6", "7"]);
        let (lines, tail) = lines_of(b"", 8192);
        assert!(lines.is_empty() && tail.is_empty());
    }

    #[test]
    fn stdout_that_is_not_utf8_is_an_output_error() {
        let error = utf8(vec![b'{', 0xff]).expect_err("not UTF-8");
        assert!(
            error
                .to_string()
                .starts_with("brew printed output that does not parse: not UTF-8: "),
            "{error}"
        );
        assert_eq!(utf8(b"{}".to_vec()).expect("UTF-8"), "{}");
    }

    #[test]
    fn packages_parse_outdated_stdout() {
        let stdout = fixture("outdated-pinned.json").into_bytes();
        let names: Vec<_> = packages(stdout)
            .expect("parses")
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["node", "wget"]);
        let error = packages(br#"{"formulae": []}"#.to_vec()).expect_err("no casks");
        assert!(
            error
                .to_string()
                .starts_with("brew printed output that does not parse: missing field `casks`"),
            "{error}"
        );
    }

    #[test]
    fn no_time_limit_gives_no_deadline() {
        assert_eq!(Instant::now().checked_add(Timeouts::NONE.run), None);
    }

    #[test]
    fn brew_leads_a_session_of_its_own() {
        for start in [Run::start, Run::start_lines] {
            let mut command = Command::new("/bin/sleep");
            command.arg("86400");
            let run = start(command).expect("sleep starts");
            let pid = run.group().lock().pgid;
            let session = sys::session_of(pid);
            // By pid, so sleep ends even if it leads no group.
            let killed = Command::new("/bin/kill")
                .args(["-KILL", &pid.to_string()])
                .status();
            let result = run.wait(Timeouts::DEFAULT);
            assert!(killed.expect("kill runs").success());
            assert!(result.is_err(), "sleep was killed");
            assert_eq!(session.expect("getsid succeeds"), pid);
        }
    }
}
