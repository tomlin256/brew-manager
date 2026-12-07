// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The sudo helper, `resources/askpass`, checked without running it: a run
//! would show its dialog. sh parses the script, and `osacompile` compiles
//! the AppleScript it hands `osascript`.

use std::path::Path;
use std::process::Command;

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/resources/askpass");

/// The AppleScript the script hands `osascript`: the lines of its here
/// document, between `<<'APPLESCRIPT'` and the line `APPLESCRIPT`.
fn applescript() -> String {
    let script = std::fs::read_to_string(SCRIPT).expect("the helper");
    let lines: Vec<_> = script
        .lines()
        .skip_while(|line| !line.ends_with("<<'APPLESCRIPT'"))
        .skip(1)
        .take_while(|line| *line != "APPLESCRIPT")
        .collect();
    assert!(!lines.is_empty(), "no here document in {SCRIPT}");
    lines.join("\n") + "\n"
}

#[test]
fn sh_parses_the_script() {
    let output = Command::new("/bin/sh")
        .arg("-n")
        .arg(SCRIPT)
        .output()
        .expect("sh runs");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn the_applescript_compiles() {
    let dir = tempfile::tempdir().expect("temp dir");
    let source = dir.path().join("askpass.applescript");
    std::fs::write(&source, applescript()).expect("the source");
    let compiled = dir.path().join("askpass.scpt");
    let output = Command::new("/usr/bin/osacompile")
        .arg("-o")
        .arg(&compiled)
        .arg(&source)
        .output()
        .expect("osacompile runs");
    assert!(output.status.success(), "{output:?}");
    assert!(Path::new(&compiled).is_file());
}

#[test]
fn the_applescript_asks_in_a_hidden_field_titled_brew_manager() {
    let applescript = applescript();
    assert!(applescript.starts_with("on run argv\n"), "{applescript}");
    for words in [
        "with title \"Brew Manager\"",
        "default answer \"\" with hidden answer",
        "cancel button \"Cancel\"",
        "return text returned of answer",
    ] {
        assert!(applescript.contains(words), "no {words:?} in {applescript}");
    }
}
