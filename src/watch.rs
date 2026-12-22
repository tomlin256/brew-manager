// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Watching Homebrew for changes through FSEvents (the `notify` crate), on
//! the parts of its prefix that change when a package is installed,
//! upgraded, removed, pinned or unpinned:
//!
//! - `Cellar/`: formulae.
//! - `Caskroom/`: casks. A first cask install makes it, so the folders to
//!   watch are found again after each check.
//! - `var/homebrew/pinned/`: pins. A first pin makes it, so it is watched
//!   through `var/homebrew/`, and the rest of that folder (`locks/` changes
//!   on every `brew update`) is filtered out.
//!
//! Anything under a `__pycache__` folder is filtered out too: Homebrew's
//! Python writes its compiled modules into its own `Cellar/` folder the first
//! time each is imported.
//!
//! The whole prefix is not watched: a service writing under `var/` (a
//! database) would wake the app on every write.

use crate::log_file;
use crate::worker::{Input, Outcome, utc};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher as _};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::SystemTime;

/// The folders under the prefix that are watched, when they exist.
pub const WATCHED: [&str; 3] = ["Cellar", "Caskroom", "var/homebrew"];

/// The folders under the prefix whose changes are worth a check.
pub const RELEVANT: [&str; 3] = ["Cellar", "Caskroom", "var/homebrew/pinned"];

/// A change worth a check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Something changed at this path.
    Path(PathBuf),
    /// FSEvents dropped events: anything may have changed.
    Rescan,
    /// The watch reported an error: anything may have changed.
    Error(String),
}

/// Homebrew's prefix for the `brew` at `brew`: the folder above the one that
/// holds it, with symlinks resolved, as Homebrew's own `bin/brew` computes
/// it. Only the folder is resolved, so `brew` itself may be a symlink.
pub fn prefix(brew: &Path) -> io::Result<PathBuf> {
    let no_prefix = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} has no folder above its own", brew.display()),
        )
    };
    let folder = brew
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .ok_or_else(no_prefix)?;
    let folder = std::fs::canonicalize(folder)?;
    folder.parent().map(Path::to_path_buf).ok_or_else(no_prefix)
}

/// Those of the [`WATCHED`] folders that exist under `prefix`, in that order.
pub fn watched_dirs(prefix: &Path) -> Vec<PathBuf> {
    WATCHED
        .iter()
        .map(|dir| prefix.join(dir))
        .filter(|dir| dir.is_dir())
        .collect()
}

/// The folder Python caches compiled modules in, beside their sources.
const PYTHON_CACHE: &str = "__pycache__";

/// Whether a change at `path` is worth a check: a [`RELEVANT`] folder under
/// `prefix`, or anything in one except a `__pycache__` folder and what is in
/// it.
pub fn is_relevant(prefix: &Path, path: &Path) -> bool {
    path.strip_prefix(prefix).is_ok_and(|relative| {
        RELEVANT.iter().any(|dir| relative.starts_with(dir))
            && !relative.iter().any(|part| part == PYTHON_CACHE)
    })
}

/// What an event from `notify` means for Homebrew at `prefix`, if anything.
pub fn change(prefix: &Path, event: notify::Result<Event>) -> Option<Change> {
    match event {
        Err(error) => Some(Change::Error(error.to_string())),
        Ok(event) if event.need_rescan() => Some(Change::Rescan),
        Ok(event) => event
            .paths
            .into_iter()
            .find(|path| is_relevant(prefix, path))
            .map(Change::Path),
    }
}

/// The log line for `change`, if it gets one. Only an error does: an
/// upgrade changes thousands of files.
pub fn log_line(change: &Change) -> Option<String> {
    match change {
        Change::Error(error) => Some(format!("the watch on Homebrew reported: {error}")),
        Change::Path(_) | Change::Rescan => None,
    }
}

/// The log line for a watch on `prefix` that covers `watched`.
pub fn describe(prefix: &Path, watched: &[PathBuf]) -> String {
    if watched.is_empty() {
        return format!(
            "watching nothing: {} has none of {}",
            prefix.display(),
            WATCHED.join(", ")
        );
    }
    let names: Vec<_> = watched
        .iter()
        .map(|dir| {
            dir.strip_prefix(prefix)
                .unwrap_or(dir)
                .display()
                .to_string()
        })
        .collect();
    format!("watching {}: {}", prefix.display(), names.join(", "))
}

/// A watch on Homebrew at one prefix.
pub struct Watch {
    watcher: RecommendedWatcher,
    prefix: PathBuf,
    watched: Vec<PathBuf>,
}

impl Watch {
    /// Watches Homebrew at `prefix`, a path with symlinks resolved (see
    /// [`prefix`]), and tells `on_change` about each change worth a check,
    /// on a thread of `notify`'s, in the order FSEvents delivers them.
    pub fn new(
        prefix: PathBuf,
        on_change: impl Fn(Change) + Send + 'static,
    ) -> notify::Result<Self> {
        let filter_prefix = prefix.clone();
        let watcher = notify::recommended_watcher(move |event| {
            if let Some(change) = change(&filter_prefix, event) {
                on_change(change);
            }
        })?;
        let mut watch = Self {
            watcher,
            prefix,
            watched: Vec::new(),
        };
        watch.refresh()?;
        Ok(watch)
    }

    /// Watches whichever of the [`WATCHED`] folders exist now, and no longer
    /// watches those that have gone. Returns whether the folders watched
    /// changed.
    pub fn refresh(&mut self) -> notify::Result<bool> {
        let dirs = watched_dirs(&self.prefix);
        if dirs == self.watched {
            return Ok(false);
        }
        for gone in self.watched.iter().filter(|dir| !dirs.contains(dir)) {
            self.watcher.unwatch(gone)?;
        }
        self.watched.retain(|dir| dirs.contains(dir));
        for dir in &dirs {
            if !self.watched.contains(dir) {
                self.watcher.watch(dir, RecursiveMode::Recursive)?;
                self.watched.push(dir.clone());
            }
        }
        // The same folders, in the order of `WATCHED`.
        self.watched = dirs;
        Ok(true)
    }

    /// The prefix watched.
    pub fn prefix(&self) -> &Path {
        &self.prefix
    }

    /// The folders watched, in the order of [`WATCHED`].
    pub fn watched(&self) -> &[PathBuf] {
        &self.watched
    }
}

/// Keeps a watch on Homebrew at the prefix of the brew each check ran, and
/// sends each change to the worker as [`Input::HomebrewChanged`].
pub struct Follower {
    inputs: Sender<Input>,
    watch: Option<Watch>,
}

impl Follower {
    /// A follower that sends changes to `inputs`. It watches nothing until
    /// a check has run a brew.
    pub fn new(inputs: Sender<Input>) -> Self {
        Self {
            inputs,
            watch: None,
        }
    }

    /// After a check that ran a brew: watches its prefix, starting a new
    /// watch if the prefix moved, and finds the folders to watch again. A
    /// check that found no brew leaves the watch as it was, and so does a
    /// brew whose prefix cannot be found.
    ///
    /// Returns the line for the log when the folders watched changed, or
    /// when they cannot be watched.
    pub fn checked(&mut self, outcome: &Outcome) -> Option<String> {
        let brew = outcome.brew.as_deref()?;
        match self.follow(brew) {
            Ok(false) => None,
            Ok(true) => Some(describe(self.prefix()?, self.watched())),
            Err(error) => Some(error),
        }
    }

    /// Watches the prefix of `brew`. Returns whether the folders watched
    /// changed.
    fn follow(&mut self, brew: &Path) -> Result<bool, String> {
        let prefix = prefix(brew)
            .map_err(|error| format!("cannot watch Homebrew for {}: {error}", brew.display()))?;
        let failed = |error: notify::Error| format!("cannot watch {}: {error}", prefix.display());
        if let Some(watch) = self.watch.as_mut().filter(|watch| watch.prefix() == prefix) {
            return watch.refresh().map_err(failed);
        }
        self.watch = None;
        let inputs = self.inputs.clone();
        let watch = Watch::new(prefix.clone(), move |change| {
            if let Some(line) = log_line(&change) {
                log_file::write(&format!("{} {line}", utc(SystemTime::now())));
            }
            // A send fails only once the worker has ended.
            let _ = inputs.send(Input::HomebrewChanged(SystemTime::now()));
        })
        .map_err(failed)?;
        self.watch = Some(watch);
        Ok(true)
    }

    /// The prefix watched, if any.
    pub fn prefix(&self) -> Option<&Path> {
        self.watch.as_ref().map(Watch::prefix)
    }

    /// The folders watched, in the order of [`WATCHED`].
    pub fn watched(&self) -> &[PathBuf] {
        self.watch.as_ref().map_or(&[], Watch::watched)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, EventKind, Flag};

    const PREFIX: &str = "/opt/homebrew";

    fn relevant(path: &str) -> bool {
        is_relevant(Path::new(PREFIX), &Path::new(PREFIX).join(path))
    }

    #[test]
    fn package_changes_are_relevant() {
        for path in [
            "Cellar",
            "Cellar/wget/1.25.0/bin/wget",
            "Cellar/python@3.14/3.14.11",
            "Cellar/python@3.14/3.14.11/lib/python3.14/json/decoder.py",
            "Cellar/x/1.0/__pycache__.txt",
            "Caskroom/firefox/134.0",
            "var/homebrew/pinned",
            "var/homebrew/pinned/wget",
        ] {
            assert!(relevant(path), "{path}");
        }
    }

    #[test]
    fn other_changes_are_not() {
        for path in [
            "var/homebrew/locks/update",
            "var/homebrew/linked/wget",
            "var/homebrew",
            "var/postgresql@18/postmaster.pid",
            "Library/Taps/x",
            "Cellarium/x",
            "bin/brew",
            "Cellar/python@3.14/3.14.11/lib/python3.14/json/__pycache__",
            "Cellar/python@3.14/3.14.11/lib/python3.14/json/__pycache__/decoder.cpython-314.pyc",
        ] {
            assert!(!relevant(path), "{path}");
        }
        assert!(!is_relevant(
            Path::new(PREFIX),
            Path::new("/usr/local/Cellar/wget")
        ));
    }

    #[test]
    fn a_prefix_under_a_pycache_folder_is_still_watched() {
        let prefix = Path::new("/tmp/__pycache__/homebrew");
        assert!(is_relevant(prefix, &prefix.join("Cellar/wget")));
    }

    #[test]
    fn an_event_counts_by_its_first_relevant_path() {
        let prefix = Path::new(PREFIX);
        let event = |paths: &[&str]| {
            let mut event = Event::new(EventKind::Create(CreateKind::File));
            for path in paths {
                event = event.add_path(prefix.join(path));
            }
            Ok(event)
        };
        assert_eq!(change(prefix, event(&["var/homebrew/locks/update"])), None);
        assert_eq!(
            change(prefix, event(&["var/homebrew/locks/update", "Cellar/wget"])),
            Some(Change::Path(prefix.join("Cellar/wget")))
        );
        assert_eq!(
            change(
                prefix,
                event(&["Cellar/x/1.0/__pycache__/a.pyc", "Cellar/wget"])
            ),
            Some(Change::Path(prefix.join("Cellar/wget")))
        );
    }

    #[test]
    fn an_overflow_counts() {
        let rescan = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        assert_eq!(change(Path::new(PREFIX), Ok(rescan)), Some(Change::Rescan));
    }

    #[test]
    fn an_error_counts() {
        let error = notify::Error::generic("stream stopped");
        assert_eq!(
            change(Path::new(PREFIX), Err(error)),
            Some(Change::Error("stream stopped".to_owned()))
        );
    }

    #[test]
    fn only_an_error_is_logged() {
        assert_eq!(
            log_line(&Change::Error("stream stopped".to_owned())),
            Some("the watch on Homebrew reported: stream stopped".to_owned())
        );
        assert_eq!(log_line(&Change::Rescan), None);
        assert_eq!(log_line(&Change::Path(PathBuf::from(PREFIX))), None);
    }

    #[test]
    fn a_watch_is_described_by_its_folders() {
        let prefix = Path::new(PREFIX);
        assert_eq!(
            describe(
                prefix,
                &[prefix.join("Cellar"), prefix.join("var/homebrew")]
            ),
            "watching /opt/homebrew: Cellar, var/homebrew"
        );
        assert_eq!(
            describe(prefix, &[]),
            "watching nothing: /opt/homebrew has none of Cellar, Caskroom, var/homebrew"
        );
    }

    #[test]
    fn the_prefix_is_above_brews_folder() {
        let brew = Path::new(crate::brew::BREW_PATHS[0]);
        assert!(
            brew.parent().is_some_and(Path::is_dir),
            "this test reads Homebrew's folder {}, which is missing",
            brew.display()
        );
        assert_eq!(prefix(brew).expect("a prefix"), Path::new(PREFIX));
    }

    #[test]
    fn a_symlinked_folder_gives_the_real_prefix() {
        let dir = tempfile::tempdir().expect("temp dir");
        let real = dir.path().join("real");
        std::fs::create_dir_all(real.join("bin")).expect("mkdir");
        std::os::unix::fs::symlink(&real, dir.path().join("link")).expect("symlink");
        let found = prefix(&dir.path().join("link/bin/brew")).expect("a prefix");
        assert_eq!(found, std::fs::canonicalize(&real).expect("canonical"));
    }

    #[test]
    fn a_brew_with_no_folder_above_has_no_prefix() {
        for brew in ["/brew", "brew"] {
            let error = prefix(Path::new(brew)).expect_err(brew);
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{brew}");
        }
    }

    #[test]
    fn only_existing_folders_are_watched_in_order() {
        let dir = tempfile::tempdir().expect("temp dir");
        for sub in ["var/homebrew", "Cellar"] {
            std::fs::create_dir_all(dir.path().join(sub)).expect("mkdir");
        }
        assert_eq!(
            watched_dirs(dir.path()),
            [dir.path().join("Cellar"), dir.path().join("var/homebrew")]
        );
    }
}
