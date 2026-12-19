// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Which outdated packages are new to report, the notification's text, and
//! `state.json`, the record of the packages already reported, beside the
//! config file.
//!
//! A package is reported once at each version it is outdated at, unless it
//! is pinned or ignored. A good check records each reportable package, and keeps
//! the record of each suppressed one already reported at its current version, so
//! unpinning a package reports it only at a version not reported before.
//! Every other record drops out, so the file stays the size of the list.

use crate::brew::{Kind, Package};
use crate::config::Rules;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// The state file's name; it lives beside the config file.
pub const STATE_FILE: &str = "state.json";

/// How many names a notification lists before "and N more".
pub const NAMES_SHOWN: usize = 3;

/// A package at the version it was reported outdated at.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Reported {
    pub kind: Kind,
    pub name: String,
    /// The version brew would upgrade to.
    pub version: String,
}

impl Reported {
    fn of(package: &Package) -> Self {
        Self {
            kind: package.kind,
            name: package.name.clone(),
            version: package.current_version.clone(),
        }
    }
}

/// The packages reported so far.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub reported: BTreeSet<Reported>,
}

/// The state file for the config file at `config_file`.
pub fn state_path(config_file: &Path) -> PathBuf {
    config_file.with_file_name(STATE_FILE)
}

/// Those of `packages` to report: unpinned, not ignored and not reported at their
/// current version, in the order given.
pub fn new_packages<'a>(state: &State, packages: &'a [Package], rules: &Rules) -> Vec<&'a Package> {
    packages
        .iter()
        .filter(|package| {
            !package.pinned
                && !rules.ignores(package)
                && !state.reported.contains(&Reported::of(package))
        })
        .collect()
}

/// The state after a good check that found `packages`, following `state`,
/// once its new ones are reported. Keep previously reported versions even
/// while pinned or ignored.
pub fn next_state(state: &State, packages: &[Package], rules: &Rules) -> State {
    State {
        reported: packages
            .iter()
            .map(|package| {
                (
                    package.pinned || rules.ignores(package),
                    Reported::of(package),
                )
            })
            .filter(|(suppressed, reported)| !suppressed || state.reported.contains(reported))
            .map(|(_, reported)| reported)
            .collect(),
    }
}

/// The notification for `packages`, at least one: "3 Homebrew updates:
/// wget, node, firefox", naming the first [`NAMES_SHOWN`], then "and N
/// more".
pub fn text(packages: &[&Package]) -> String {
    let count = packages.len();
    let noun = if count == 1 { "update" } else { "updates" };
    let names: Vec<_> = packages
        .iter()
        .take(NAMES_SHOWN)
        .map(|package| package.name.as_str())
        .collect();
    let mut text = format!("{count} Homebrew {noun}: {}", names.join(", "));
    if count > NAMES_SHOWN {
        text.push_str(&format!(" and {} more", count - NAMES_SHOWN));
    }
    text
}

/// Reads the state file at `path`. No file is an empty state.
pub fn load(path: &Path) -> Result<State, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(State::default()),
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    serde_json::from_slice(&bytes).map_err(|error| {
        format!(
            "{} is not a state file brew-manager wrote ({error}); remove it, and the next \
             check reports every outdated package again",
            path.display()
        )
    })
}

/// Writes `state` to `path` through a temporary file beside it, flushed to
/// disk and renamed over `path`, so `path` holds the old state or the new,
/// never part of either. Makes the folder if it is missing.
pub fn save(path: &Path, state: &State) -> Result<(), String> {
    save_json(path, state)
}

pub(crate) fn save_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    save_with(path, value, |from, to| std::fs::rename(from, to))
}

/// [`save`], renaming with `rename`.
fn save_with(
    path: &Path,
    state: &impl Serialize,
    rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<(), String> {
    let temp = path.with_added_extension("tmp");
    let json = serde_json::to_vec_pretty(state).expect("a state of strings serializes");
    let write = || -> io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&json)?;
        file.sync_all()
    };
    write().map_err(|error| format!("cannot write {}: {error}", temp.display()))?;
    rename(&temp, path).map_err(|error| {
        // The old file is whole; the temporary one is of no use.
        let _ = std::fs::remove_file(&temp);
        format!("cannot replace {}: {error}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, version: &str) -> Package {
        Package {
            name: name.to_owned(),
            kind: Kind::Formula,
            installed_version: "1.0".to_owned(),
            current_version: version.to_owned(),
            pinned: false,
        }
    }

    fn pinned(name: &str, version: &str) -> Package {
        Package {
            pinned: true,
            ..package(name, version)
        }
    }

    fn names(packages: &[&Package]) -> Vec<String> {
        packages
            .iter()
            .map(|package| package.name.clone())
            .collect()
    }

    /// The new packages of a check that found `packages` after `state`, and
    /// the state after it.
    fn check(state: &State, packages: &[Package]) -> (Vec<String>, State) {
        (
            names(&new_packages(state, packages, &Rules::default())),
            next_state(state, packages, &Rules::default()),
        )
    }

    #[test]
    fn three_packages_on_the_first_check_are_all_new() {
        let found = [
            package("wget", "2.0"),
            package("node", "2.0"),
            package("tree", "2.0"),
        ];
        let (new, _) = check(&State::default(), &found);
        assert_eq!(new, ["wget", "node", "tree"]);
    }

    #[test]
    fn the_same_three_again_are_not() {
        let found = [
            package("wget", "2.0"),
            package("node", "2.0"),
            package("tree", "2.0"),
        ];
        let (_, state) = check(&State::default(), &found);
        let (new, again) = check(&state, &found);
        assert!(new.is_empty(), "{new:?}");
        assert_eq!(again, state);
    }

    #[test]
    fn one_at_a_newer_version_is_new() {
        let (_, state) = check(
            &State::default(),
            &[package("wget", "2.0"), package("node", "2.0")],
        );
        let (new, _) = check(&state, &[package("wget", "2.1"), package("node", "2.0")]);
        assert_eq!(new, ["wget"]);
    }

    #[test]
    fn one_upgraded_then_outdated_again_is_new() {
        let (_, state) = check(&State::default(), &[package("wget", "2.0")]);
        let (new, state) = check(&state, &[]);
        assert!(new.is_empty());
        assert_eq!(state, State::default(), "the upgraded one drops out");
        let (new, _) = check(&state, &[package("wget", "3.0")]);
        assert_eq!(new, ["wget"]);
    }

    #[test]
    fn a_pinned_package_is_never_new() {
        let found = [pinned("wget", "2.0"), package("node", "2.0")];
        let (new, state) = check(&State::default(), &found);
        assert_eq!(new, ["node"]);
        assert_eq!(
            state
                .reported
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["node"]
        );
        let (new, _) = check(&state, &[pinned("wget", "2.1"), package("node", "2.0")]);
        assert!(new.is_empty(), "{new:?}");
    }

    #[test]
    fn a_package_reported_then_pinned_is_not_new_when_unpinned() {
        let found = [package("wget", "2.0"), package("node", "2.0")];
        let (_, state) = check(&State::default(), &found);
        let (new, pinned_state) = check(&state, &[pinned("wget", "2.0"), package("node", "2.0")]);
        assert!(new.is_empty(), "{new:?}");
        assert_eq!(pinned_state, state, "the pinned one keeps its record");
        let (new, _) = check(&pinned_state, &found);
        assert!(new.is_empty(), "{new:?}");
    }

    #[test]
    fn a_package_pinned_before_it_was_reported_is_new_when_unpinned() {
        let (_, state) = check(&State::default(), &[pinned("wget", "2.0")]);
        assert_eq!(state, State::default());
        let (new, _) = check(&state, &[package("wget", "2.0")]);
        assert_eq!(new, ["wget"]);
    }

    #[test]
    fn a_package_that_moved_on_while_pinned_is_new_when_unpinned() {
        let (_, state) = check(&State::default(), &[package("wget", "2.0")]);
        let (new, state) = check(&state, &[pinned("wget", "2.1")]);
        assert!(new.is_empty(), "{new:?}");
        assert_eq!(state, State::default(), "2.1 was never reported");
        let (new, _) = check(&state, &[package("wget", "2.1")]);
        assert_eq!(new, ["wget"]);
    }

    #[test]
    fn a_formula_and_a_cask_of_one_name_are_two_packages() {
        let cask = Package {
            kind: Kind::Cask,
            ..package("docker", "2.0")
        };
        let (_, state) = check(&State::default(), &[package("docker", "2.0")]);
        let (new, _) = check(&state, &[package("docker", "2.0"), cask]);
        assert_eq!(new, ["docker"]);
    }

    #[test]
    fn the_text_names_up_to_three() {
        let one = [package("wget", "2.0")];
        assert_eq!(
            text(&one.iter().collect::<Vec<_>>()),
            "1 Homebrew update: wget"
        );
        let three = [
            package("wget", "2.0"),
            package("node", "2.0"),
            package("firefox", "2.0"),
        ];
        assert_eq!(
            text(&three.iter().collect::<Vec<_>>()),
            "3 Homebrew updates: wget, node, firefox"
        );
        let many: Vec<_> = (0..76)
            .map(|index| package(&format!("p{index}"), "2.0"))
            .collect();
        assert_eq!(
            text(&many.iter().collect::<Vec<_>>()),
            "76 Homebrew updates: p0, p1, p2 and 73 more"
        );
    }

    #[test]
    fn the_state_lives_beside_the_config() {
        assert_eq!(
            state_path(Path::new("/s/brew-manager/config.toml")),
            Path::new("/s/brew-manager/state.json")
        );
    }

    #[test]
    fn a_state_round_trips() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("brew-manager/state.json");
        let state = next_state(
            &State::default(),
            &[
                package("wget", "2.0"),
                Package {
                    kind: Kind::Cask,
                    ..package("firefox", "134.0,2")
                },
            ],
            &Rules::default(),
        );
        save(&path, &state).expect("save makes the folder and writes");
        assert_eq!(load(&path), Ok(state));
        assert!(
            !dir.path().join("brew-manager/state.json.tmp").exists(),
            "the temporary file is renamed"
        );
        let json = std::fs::read_to_string(&path).expect("read");
        assert!(json.contains("\"kind\": \"cask\""), "{json}");
    }

    #[test]
    fn a_missing_state_is_empty() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert_eq!(load(&dir.path().join("state.json")), Ok(State::default()));
    }

    #[test]
    fn a_corrupt_state_fails_naming_the_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("state.json");
        std::fs::write(&path, "{\"reported\": [").expect("write");
        let error = load(&path).expect_err("corrupt");
        assert!(
            error.starts_with(&format!(
                "{} is not a state file brew-manager wrote (",
                path.display()
            )),
            "{error}"
        );
        assert!(
            error
                .ends_with("); remove it, and the next check reports every outdated package again"),
            "{error}"
        );
    }

    #[test]
    fn an_unreadable_state_fails_naming_the_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let error = load(dir.path()).expect_err("a folder is not a file");
        assert!(
            error.starts_with(&format!("cannot read {}: ", dir.path().display())),
            "{error}"
        );
    }

    #[test]
    fn a_failed_rename_leaves_the_old_file_whole() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("state.json");
        let old = next_state(
            &State::default(),
            &[package("wget", "2.0")],
            &Rules::default(),
        );
        save(&path, &old).expect("the old state");
        let new = next_state(
            &State::default(),
            &[package("node", "2.0")],
            &Rules::default(),
        );
        let error = save_with(&path, &new, |_, _| Err(io::Error::other("disk full")))
            .expect_err("the rename fails");
        assert_eq!(
            error,
            format!("cannot replace {}: disk full", path.display())
        );
        assert_eq!(load(&path), Ok(old));
        assert!(!dir.path().join("state.json.tmp").exists());
    }

    #[test]
    fn a_failed_write_names_the_temporary_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("state.json");
        // A folder where the temporary file goes.
        std::fs::create_dir(dir.path().join("state.json.tmp")).expect("mkdir");
        let error = save(&path, &State::default()).expect_err("the write fails");
        assert!(
            error.starts_with(&format!(
                "cannot write {}: ",
                dir.path().join("state.json.tmp").display()
            )),
            "{error}"
        );
        assert!(!path.exists());
    }
}
