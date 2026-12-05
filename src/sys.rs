// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

#![allow(unsafe_code)]

//! Safe wrappers over the libc calls that run a process group: `killpg` and
//! `waitid`. Outside `src/app/`, this is the only module allowed `unsafe`.

use std::io;

/// A signal that ends a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// SIGTERM: asks the process to stop.
    Term,
    /// SIGKILL: stops the process.
    Kill,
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
    let signal = match signal {
        Signal::Term => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    // SAFETY: killpg takes two integers and reads or writes no memory.
    let rc = unsafe { libc::killpg(pgid, signal) };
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
