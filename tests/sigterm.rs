// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! `sys::catch_term`, in a test process of its own, as it changes how the
//! whole process takes SIGTERM.

use brew_manager::sys;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Command;

/// Once SIGTERM is caught, the process lives through one, and a program it
/// starts gets SIGTERM's default action back: the shell here ends by the
/// SIGTERM it sends itself, before it can say it lived.
#[test]
fn a_caught_sigterm_leaves_the_process_running_and_its_programs_ending_by_it() {
    sys::catch_term().expect("SIGTERM is caught");
    let sent = Command::new("/bin/kill")
        .arg("-TERM")
        .arg(std::process::id().to_string())
        .status()
        .expect("kill runs");
    assert!(sent.success(), "kill: {sent}");
    let program = Command::new("/bin/sh")
        .arg("-c")
        .arg("kill -TERM $$; echo lived")
        .output()
        .expect("sh runs");
    assert_eq!(program.status.signal(), Some(libc::SIGTERM));
    assert_eq!(String::from_utf8_lossy(&program.stdout), "");
}
