// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Real FSEvents, through `watch`, on a temporary folder laid out as a
//! Homebrew prefix. The folder is under `$TMPDIR`, which macOS reaches
//! through a symlink (`/var` is `/private/var`), so the prefix's real path is
//! not the path the test made it at.
//!
//! FSEvents delivers a stream's events in order. A test makes a file the
//! filter must drop and then one it must pass, and receives, blocking with
//! no timeout, until the second arrives: anything the filter wrongly passed
//! arrives before it.

use brew_manager::config::Config;
use brew_manager::relations::Relations;
use brew_manager::watch::{self, Change, Follower, Watch};
use brew_manager::worker::{Found, Input, Outcome};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

/// A temporary folder laid out as a Homebrew prefix.
struct Prefix {
    _dir: tempfile::TempDir,
    /// The path the test made it at.
    made: PathBuf,
    /// Its real path, as `watch::prefix` gives it.
    real: PathBuf,
}

impl Prefix {
    /// A prefix with `bin/` and each of `dirs` made under it.
    fn new(dirs: &[&str]) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let made = dir.path().join("prefix");
        for sub in ["bin"].iter().chain(dirs) {
            std::fs::create_dir_all(made.join(sub)).expect("mkdir");
        }
        let real = watch::prefix(&made.join("bin/brew")).expect("a prefix");
        assert_ne!(
            real,
            made,
            "$TMPDIR ({}) is not reached through a symlink, so these tests \
             would not see FSEvents' real paths",
            dir.path().display()
        );
        Self {
            _dir: dir,
            made,
            real,
        }
    }

    /// A brew in the prefix, reached through the path the test made it at.
    fn brew(&self) -> PathBuf {
        self.made.join("bin/brew")
    }
}

/// A watch on `prefix` that sends each change to the receiver it returns.
fn watch(prefix: &Prefix) -> (Watch, mpsc::Receiver<Change>) {
    let (sender, changes) = mpsc::channel();
    let watch = Watch::new(prefix.real.clone(), move |change| {
        // Fails only once the test has stopped listening.
        let _ = sender.send(change);
    })
    .expect("the watch starts");
    (watch, changes)
}

/// Receives changes until the one at `path`; returns those before it.
fn until(changes: &mpsc::Receiver<Change>, path: &Path) -> Vec<Change> {
    let mut before = Vec::new();
    loop {
        let change = changes.recv().expect("the watch is running");
        if change == Change::Path(path.to_path_buf()) {
            return before;
        }
        before.push(change);
    }
}

fn touch(path: &Path) {
    std::fs::write(path, b"").expect("write a file");
}

#[test]
fn a_lock_file_is_dropped_and_a_cellar_file_passes() {
    let prefix = Prefix::new(&["Cellar", "var/homebrew/locks"]);
    let (watch, changes) = watch(&prefix);
    assert_eq!(
        watch.watched(),
        [prefix.real.join("Cellar"), prefix.real.join("var/homebrew")],
        "with no Caskroom/ the others are watched"
    );
    touch(&prefix.made.join("var/homebrew/locks/update"));
    touch(&prefix.made.join("Cellar/wget"));
    let before = until(&changes, &prefix.real.join("Cellar/wget"));
    let locks = prefix.real.join("var/homebrew/locks");
    assert!(
        !before
            .iter()
            .any(|change| matches!(change, Change::Path(path) if path.starts_with(&locks))),
        "{before:?}"
    );
}

#[test]
fn pycache_writes_are_dropped_and_a_cellar_file_passes() {
    let json = "Cellar/python@3.14/3.14.11/lib/python3.14/json";
    let prefix = Prefix::new(&[json]);
    let (_watch, changes) = watch(&prefix);
    // As Python does on a first import: a temporary file, then a rename.
    let cache = prefix.made.join(json).join("__pycache__");
    std::fs::create_dir(&cache).expect("mkdir __pycache__");
    touch(&cache.join("decoder.cpython-314.pyc.1"));
    std::fs::rename(
        cache.join("decoder.cpython-314.pyc.1"),
        cache.join("decoder.cpython-314.pyc"),
    )
    .expect("rename");
    touch(&prefix.made.join("Cellar/wget"));
    let before = until(&changes, &prefix.real.join("Cellar/wget"));
    let cache = prefix.real.join(json).join("__pycache__");
    assert!(
        !before
            .iter()
            .any(|change| matches!(change, Change::Path(path) if path.starts_with(&cache))),
        "{before:?}"
    );
}

#[test]
fn a_first_pin_is_delivered() {
    let prefix = Prefix::new(&["Cellar/wget/1.25.0", "var/homebrew"]);
    let (_watch, changes) = watch(&prefix);
    // As `brew pin wget` does: the first pin makes `pinned/`.
    let pinned = prefix.made.join("var/homebrew/pinned");
    std::fs::create_dir(&pinned).expect("mkdir pinned");
    std::os::unix::fs::symlink("../../../Cellar/wget/1.25.0", pinned.join("wget"))
        .expect("symlink");
    until(&changes, &prefix.real.join("var/homebrew/pinned/wget"));
}

#[test]
fn a_caskroom_made_later_is_watched_once_the_folders_are_found_again() {
    let prefix = Prefix::new(&["Cellar", "var/homebrew"]);
    let (mut watch, changes) = watch(&prefix);
    assert!(!watch.refresh().expect("refresh"), "nothing new to watch");
    std::fs::create_dir(prefix.made.join("Caskroom")).expect("mkdir Caskroom");
    assert!(watch.refresh().expect("refresh"), "Caskroom/ is new");
    assert_eq!(
        watch.watched(),
        [
            prefix.real.join("Cellar"),
            prefix.real.join("Caskroom"),
            prefix.real.join("var/homebrew"),
        ]
    );
    touch(&prefix.made.join("Caskroom/firefox"));
    until(&changes, &prefix.real.join("Caskroom/firefox"));
}

/// What a check that ran `brew` gives the follower.
fn checked(brew: Option<PathBuf>) -> Outcome {
    Outcome {
        config: Ok(Config::default()),
        brew,
        refresh: None,
        result: Ok(Found {
            packages: Vec::new(),
            relations: Ok(Relations::default()),
        }),
    }
}

#[test]
fn the_follower_watches_the_prefix_of_the_brew_each_check_ran() {
    let prefix = Prefix::new(&["Cellar"]);
    let (sender, inputs) = mpsc::channel();
    let mut follower = Follower::new(sender);
    assert_eq!(follower.checked(&checked(None)), None, "no brew, no watch");
    assert!(follower.watched().is_empty());
    assert_eq!(
        follower.checked(&checked(Some(prefix.brew()))),
        Some(format!("watching {}: Cellar", prefix.real.display()))
    );
    assert_eq!(
        follower.checked(&checked(Some(prefix.brew()))),
        None,
        "the same folders"
    );
    touch(&prefix.made.join("Cellar/wget"));
    let input = inputs.recv().expect("the watch is running");
    assert!(matches!(input, Input::HomebrewChanged(_)), "{input:?}");
}

#[test]
fn the_follower_moves_with_the_brew_and_names_a_brew_it_cannot_follow() {
    let first = Prefix::new(&["Cellar"]);
    let second = Prefix::new(&["Cellar", "Caskroom"]);
    let (sender, _inputs) = mpsc::channel();
    let mut follower = Follower::new(sender);
    follower.checked(&checked(Some(first.brew())));
    assert_eq!(
        follower.checked(&checked(Some(second.brew()))),
        Some(format!(
            "watching {}: Cellar, Caskroom",
            second.real.display()
        ))
    );
    assert_eq!(follower.prefix(), Some(second.real.as_path()));

    let missing = PathBuf::from("/nonexistent/bin/brew");
    let line = follower
        .checked(&checked(Some(missing)))
        .expect("a line for the log");
    assert!(
        line.starts_with("cannot watch Homebrew for /nonexistent/bin/brew: "),
        "{line}"
    );
    assert_eq!(
        follower.prefix(),
        Some(second.real.as_path()),
        "the watch stays as it was"
    );
}

#[test]
fn a_prefix_with_none_of_the_folders_says_so() {
    let prefix = Prefix::new(&[]);
    let (sender, _inputs) = mpsc::channel();
    let mut follower = Follower::new(sender);
    assert_eq!(
        follower.checked(&checked(Some(prefix.brew()))),
        Some(format!(
            "watching nothing: {} has none of Cellar, Caskroom, var/homebrew",
            prefix.real.display()
        ))
    );
}
