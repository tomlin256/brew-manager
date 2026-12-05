// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The one test that runs the real Homebrew. `HOMEBREW_NO_AUTO_UPDATE=1`
//! keeps it from updating Homebrew or refreshing its API data; `outdated`
//! changes nothing else.

use brew_manager::brew::{self, Run, Timeouts};
use std::path::Path;

#[test]
fn real_brew_outdated_exits_0_and_parses() {
    let brew = Path::new(brew::BREW_PATHS[0]);
    assert!(
        brew.is_file(),
        "this test runs the real Homebrew at {}, which is missing",
        brew.display()
    );
    let mut command = brew::outdated_command(brew);
    command.env("HOMEBREW_NO_AUTO_UPDATE", "1");
    let run = Run::start(command).unwrap_or_else(|e| panic!("{e}"));
    let packages = run
        .wait(Timeouts::DEFAULT)
        .and_then(brew::packages)
        .unwrap_or_else(|e| panic!("{e}"));
    for package in &packages {
        assert!(!package.name.is_empty(), "{package:?}");
        assert!(!package.installed_version.is_empty(), "{package:?}");
        assert!(!package.current_version.is_empty(), "{package:?}");
    }
}
