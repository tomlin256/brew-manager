// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

#![allow(unsafe_code)]

//! Safe wrappers over libc calls: `setsid`, `killpg` and `waitid`, which run
//! brew in a session of its own; `dup2`, which sends stderr to the log file;
//! and `sigaction`, which keeps SIGTERM from ending the app. Outside
//! `src/app/`, this is the only module allowed `unsafe`.

use std::io;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::process::CommandExt;
use std::process::Command;

/// A signal that ends a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// SIGINT: what Control-C sends in a terminal.
    Int,
    /// SIGTERM: asks the process to stop.
    Term,
    /// SIGKILL: stops the process.
    Kill,
}

impl Signal {
    /// The signal's number, as `kill` and a dispatch source take it.
    pub fn number(self) -> libc::c_int {
        match self {
            Self::Int => libc::SIGINT,
            Self::Term => libc::SIGTERM,
            Self::Kill => libc::SIGKILL,
        }
    }
}

/// Has `command` start its process in a session of its own: the leader of a
/// new session and of a new process group, whose ids are its pid, with no
/// controlling terminal. Nothing it starts can then wait on a terminal this
/// process may have, as sudo would to ask for a password.
pub fn new_session(command: &mut Command) {
    // SAFETY: the closure runs in the child between fork and exec, where only
    // async-signal-safe calls are allowed. It calls setsid, which is one, and
    // on failure builds an io::Error from errno, which allocates nothing.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
}

/// Sends `signal` to every process in the process group `pgid`.
///
/// `pgid` must name a group that cannot have been reused, such as the group
/// of a child that has not been reaped. Groups 0 and 1 are refused: 0 means
/// the caller's own group and 1 is launchd's.
pub fn kill_group(pgid: u32, signal: Signal) -> io::Result<()> {
    let pgid = libc::pid_t::try_from(pgid)
        .ok()
        .filter(|&pgid| pgid > 1)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no such process group"))?;
    // SAFETY: killpg takes two integers and reads or writes no memory.
    let rc = unsafe { libc::killpg(pgid, signal.number()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Blocks until `pid`, a child of this process, has exited, and leaves it
/// unreaped: until `std::process::Child::wait` reaps it, its pid, and with it
/// the id of the process group it leads, cannot be reused.
pub fn wait_exit_unreaped(pid: u32) -> io::Result<()> {
    let id = libc::id_t::from(pid);
    loop {
        let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
        // SAFETY: `info` is a writable siginfo_t that outlives the call, and
        // waitid writes at most one siginfo_t to it. WNOWAIT leaves the child
        // waitable, so the later Child::wait still reaps it.
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                id,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Points `target`'s descriptor at what `source` is open on, as `dup2` does:
/// whatever is written to that descriptor from then on, through `target` or
/// by its number, as std's stderr writes to 2, goes to `source`'s file.
/// `source` can be closed after.
pub fn redirect(source: &impl AsFd, target: &impl AsFd) -> io::Result<()> {
    let from = source.as_fd().as_raw_fd();
    let onto = target.as_fd().as_raw_fd();
    loop {
        // SAFETY: dup2 takes two descriptors and reads or writes no memory.
        // Both stay open for the call, being borrowed. It replaces `onto` in
        // one step, so `target`, and anything else that writes to `onto` by
        // number, holds an open descriptor throughout.
        let rc = unsafe { libc::dup2(from, onto) };
        if rc != -1 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Catches SIGTERM with a handler that does nothing, so that from here on
/// the signal does not end this process, and a dispatch source for SIGTERM
/// still hears each one. A program this process starts gets SIGTERM's
/// default action back at `exec`, as it does for any caught signal, so it
/// still ends on SIGTERM; an ignored signal (`SIG_IGN`) would stay ignored
/// there, and brew could not be cancelled.
pub fn catch_term() -> io::Result<()> {
    extern "C" fn nothing(_signal: libc::c_int) {}
    let action = libc::sigaction {
        sa_sigaction: nothing as extern "C" fn(libc::c_int) as libc::sighandler_t,
        sa_mask: 0,
        // A call the handler interrupts goes on, rather than fail with EINTR.
        sa_flags: libc::SA_RESTART,
    };
    // SAFETY: sigaction reads `action`, which outlives the call, and, as the
    // pointer for the old action is null, writes nothing. The handler does
    // nothing, which is async-signal-safe.
    let rc = unsafe { libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The id of the session `pid` is in: its leader's pid.
#[cfg(test)]
pub(crate) fn session_of(pid: u32) -> io::Result<u32> {
    let pid =
        libc::pid_t::try_from(pid).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: getsid takes an integer and reads or writes no memory.
    let session = unsafe { libc::getsid(pid) };
    u32::try_from(session).map_err(|_| io::Error::last_os_error())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Command, Stdio};

    fn sleeper_in_own_group() -> std::process::Child {
        Command::new("/bin/sleep")
            .arg("86400")
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("sleep starts")
    }

    #[test]
    fn kill_group_ends_the_group_and_leaves_its_leader_to_reap() {
        let mut child = sleeper_in_own_group();
        kill_group(child.id(), Signal::Kill).expect("killpg succeeds");
        wait_exit_unreaped(child.id()).expect("waitid succeeds");
        let status = child.wait().expect("the child is still there to reap");
        assert_eq!(status.signal(), Some(libc::SIGKILL));
    }

    #[test]
    fn term_ends_a_process_that_does_not_handle_it() {
        let mut child = sleeper_in_own_group();
        kill_group(child.id(), Signal::Term).expect("killpg succeeds");
        assert_eq!(child.wait().expect("wait").signal(), Some(libc::SIGTERM));
    }

    #[test]
    fn int_ends_a_process_that_does_not_handle_it() {
        let mut child = sleeper_in_own_group();
        kill_group(child.id(), Signal::Int).expect("killpg succeeds");
        assert_eq!(child.wait().expect("wait").signal(), Some(libc::SIGINT));
    }

    #[test]
    fn a_new_session_leads_its_own_group_with_no_terminal() {
        let mut command = Command::new("/bin/sleep");
        command
            .arg("86400")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        new_session(&mut command);
        let mut child = command.spawn().expect("sleep starts");
        let pid = libc::pid_t::try_from(child.id()).expect("a pid fits pid_t");
        let session = session_of(child.id());
        // SAFETY: getpgid takes an integer and reads or writes no memory.
        let group = unsafe { libc::getpgid(pid) };
        let tty = Command::new("/bin/ps")
            .args(["-o", "tty=", "-p", &child.id().to_string()])
            .output()
            .expect("ps runs");
        // By pid, so the sleeper ends even if it leads no group.
        child.kill().expect("kill succeeds");
        child.wait().expect("wait");
        assert_eq!(
            session.expect("getsid succeeds"),
            child.id(),
            "the session's id"
        );
        assert_eq!(group, pid, "the process group's id");
        assert_eq!(String::from_utf8_lossy(&tty.stdout).trim(), "??");
    }

    #[test]
    fn a_redirected_descriptor_writes_to_the_source() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().expect("temp dir");
        let source = std::fs::File::create(dir.path().join("source")).expect("a file");
        let mut target = std::fs::File::create(dir.path().join("target")).expect("a file");
        redirect(&source, &target).expect("dup2 succeeds");
        drop(source);
        target.write_all(b"line\n").expect("the write succeeds");
        drop(target);
        let read = |name: &str| std::fs::read(dir.path().join(name)).expect("read");
        assert_eq!(read("source"), b"line\n");
        assert_eq!(read("target"), b"");
    }

    #[test]
    fn groups_0_and_1_are_refused() {
        for pgid in [0, 1] {
            let error = kill_group(pgid, Signal::Term).expect_err("refused");
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn a_pid_too_large_for_pid_t_is_refused() {
        let error = kill_group(u32::MAX, Signal::Term).expect_err("refused");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn waiting_for_a_non_child_fails() {
        // launchd (pid 1) is never this process's child.
        let error = wait_exit_unreaped(1).expect_err("not our child");
        assert_eq!(error.raw_os_error(), Some(libc::ECHILD));
    }
}
