// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The two tests that run the real Homebrew. `HOMEBREW_NO_AUTO_UPDATE=1`
//! keeps them from updating Homebrew or refreshing its API data;
//! `outdated`, `search` and `info` change nothing else.

use brew_manager::brew::{self, Run, Timeouts};
use brew_manager::relations;
use brew_manager::search::Query;
use brew_manager::worker;
use std::path::Path;
use std::process::Command;

/// What `command` printed on stdout, run with `HOMEBREW_NO_AUTO_UPDATE=1`.
fn stdout(mut command: Command) -> Vec<u8> {
    command.env("HOMEBREW_NO_AUTO_UPDATE", "1");
    let run = Run::start(command).unwrap_or_else(|e| panic!("{e}"));
    run.wait(Timeouts::DEFAULT)
        .unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn real_brew_outdated_and_info_exit_0_and_parse() {
    let brew = Path::new(brew::BREW_PATHS[0]);
    assert!(
        brew.is_file(),
        "this test runs the real Homebrew at {}, which is missing",
        brew.display()
    );
    let packages =
        brew::packages(stdout(brew::outdated_command(brew))).unwrap_or_else(|e| panic!("{e}"));
    for package in &packages {
        assert!(!package.name.is_empty(), "{package:?}");
        assert!(!package.installed_version.is_empty(), "{package:?}");
        assert!(!package.current_version.is_empty(), "{package:?}");
    }
    // Every outdated package must be listed, or this fails naming it.
    let json = brew::utf8(stdout(relations::info_command(brew))).unwrap_or_else(|e| panic!("{e}"));
    relations::parse(&json, &packages).unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn real_brew_search_and_info_exit_0_and_parse() {
    let brew = Path::new(brew::BREW_PATHS[0]);
    assert!(
        brew.is_file(),
        "this test runs the real Homebrew at {}, which is missing",
        brew.display()
    );
    // Each of the search's runs sets HOMEBREW_NO_AUTO_UPDATE=1 itself.
    let query = Query::new("wget").expect("a query");
    let results =
        worker::search(brew, &query, Timeouts::DEFAULT, |_| {}).unwrap_or_else(|e| panic!("{e}"));
    let first = results.formulae.packages.first().expect("a formula");
    assert_eq!(first.name, "wget", "{results:#?}");
    assert!(!first.version.is_empty(), "{first:?}");
    assert!(!first.description.is_empty(), "{first:?}");
    assert!(results.formulae.count >= results.formulae.packages.len());
}
