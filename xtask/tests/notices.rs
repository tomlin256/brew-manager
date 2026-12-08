// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The license notices of the real workspace, gathered by the real `cargo
//! tree` and `cargo metadata`, and the command runner they use.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use xtask::{FROM_REPOSITORY, RULE};

/// The workspace, above `xtask/`.
fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask/ is inside the workspace")
        .to_path_buf()
}

fn cargo() -> PathBuf {
    PathBuf::from(env!("CARGO"))
}

/// A crate's part of the notices: the line naming it, its license and
/// repository lines, and its notices, each a heading and its text.
#[derive(Debug)]
struct Block {
    crate_line: String,
    repository: String,
    notices: Vec<(String, String)>,
}

/// The notices' parts, in order, after the opening lines.
fn blocks(text: &str) -> Vec<Block> {
    let rule = format!("\n{RULE}\n");
    let mut parts = text.split(&rule);
    parts.next().expect("the opening lines");
    parts
        .map(|part| {
            let (head, body) = part.split_once("\n\n--- ").expect("a crate with a notice");
            let lines: Vec<&str> = head.lines().collect();
            assert_eq!(lines.len(), 3, "{head}");
            assert!(lines[1].starts_with("License: "), "{head}");
            let repository = lines[2]
                .strip_prefix("Repository: ")
                .unwrap_or_else(|| panic!("{head}"));
            let notices = format!("\n\n--- {body}")
                .split("\n\n--- ")
                .skip(1)
                .map(|notice| {
                    let (heading, text) = notice.split_once(" ---\n").expect("a heading");
                    (heading.to_owned(), text.to_owned())
                })
                .collect();
            Block {
                crate_line: lines[0].to_owned(),
                repository: repository.to_owned(),
                notices,
            }
        })
        .collect()
}

#[test]
fn the_notices_hold_every_crate_in_the_binary() {
    let triple = xtask::target_triple(std::env::consts::ARCH).expect("a Mac");
    let tree = xtask::output_of(
        &cargo(),
        &xtask::tree_args(&workspace().join("Cargo.toml"), &triple),
    )
    .expect("cargo tree");
    let crates = xtask::tree_crates(&tree).expect("the crates");
    let text = xtask::gather_notices(&cargo(), &workspace()).expect("the notices");
    let blocks = blocks(&text);

    let named: Vec<String> = blocks
        .iter()
        .map(|block| block.crate_line.clone())
        .collect();
    let app = crates
        .iter()
        .find(|id| id.name == xtask::EXECUTABLE)
        .expect("the app");
    let mut expected = vec![format!("{} {}", app.name, app.version)];
    expected.extend(
        crates
            .iter()
            .filter(|id| id.name != xtask::EXECUTABLE)
            .map(|id| format!("{} {}", id.name, id.version)),
    );
    assert_eq!(named, expected);

    let license = std::fs::read_to_string(workspace().join("LICENSE")).expect("LICENSE");
    assert_eq!(blocks[0].notices, [("LICENSE".to_owned(), license)]);
    for block in &blocks {
        assert!(!block.notices.is_empty(), "{block:?}");
        for (heading, text) in &block.notices {
            assert!(!text.trim().is_empty(), "{}: {heading}", block.crate_line);
        }
    }
}

#[test]
fn the_objc2_crates_take_their_repositorys_vendored_notice() {
    let text = xtask::gather_notices(&cargo(), &workspace()).expect("the notices");
    let vendored = std::fs::read_to_string(workspace().join("resources/licenses/objc2.txt"))
        .expect("objc2.txt");
    let from_repository: Vec<Block> = blocks(&text)
        .into_iter()
        .filter(|block| {
            block
                .notices
                .iter()
                .any(|(heading, _)| heading == FROM_REPOSITORY)
        })
        .collect();
    assert!(
        from_repository
            .iter()
            .any(|block| block.crate_line.starts_with("objc2 ")),
        "{from_repository:?}"
    );
    for block in &from_repository {
        assert_eq!(
            block.repository, "https://github.com/madsmtm/objc2",
            "{block:?}"
        );
        assert_eq!(
            block.notices,
            [(FROM_REPOSITORY.to_owned(), vendored.clone())],
            "{}",
            block.crate_line
        );
    }
}

#[test]
fn output_is_what_the_command_printed() {
    assert_eq!(
        xtask::output_of(Path::new("/bin/echo"), &[OsString::from("a b")]),
        Ok("a b\n".to_owned())
    );
}

#[test]
fn a_command_that_fails_is_named() {
    assert_eq!(
        xtask::output_of(Path::new("/usr/bin/false"), &[]),
        Err("`/usr/bin/false` ended with exit status: 1".to_owned())
    );
    let error = xtask::output_of(Path::new("/nonexistent/program"), &[OsString::from("x")])
        .expect_err("no such program");
    assert!(
        error.starts_with("cannot run `/nonexistent/program x`: "),
        "{error}"
    );
    assert_eq!(
        xtask::output_of(Path::new("/usr/bin/printf"), &[OsString::from("\\377")]),
        Err("`/usr/bin/printf \\377` printed text that is not UTF-8".to_owned())
    );
}
