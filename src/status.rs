// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! What the menu shows: the last good result, the last failure, and whether
//! a check, an upgrade or an install is running.

use crate::brew::Package;
use crate::relations::Relations;
use crate::request::Verb;
use std::time::SystemTime;

/// A check that gave a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoodCheck {
    /// When the check finished.
    pub at: SystemTime,
    /// Every outdated package, pinned ones included.
    pub packages: Vec<Package>,
    /// Which of them need which, or why `brew info` could not say. The menu
    /// does without it.
    pub relations: Result<Relations, String>,
}

/// The state of the checks so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub rules: crate::config::Rules,
    /// The last check that gave a result, if any has.
    pub last_good: Option<GoodCheck>,
    /// Why the last check failed, if it did. A good check clears it; the
    /// last good result stays through failures.
    pub failure: Option<String>,
    /// Whether a check is running.
    pub running: bool,
    /// The upgrade or install running, if one is: what it does.
    pub changing: Option<Verb>,
}

impl Status {
    pub fn flagged(&self) -> impl Iterator<Item = &Package> {
        self.upgradable().filter(|p| !self.rules.ignores(p))
    }

    /// A check has started.
    pub fn started(&mut self) {
        self.running = true;
    }

    /// The running check, finished at `at`, found `packages` outdated, and
    /// `relations` among them or why it could not.
    pub fn succeeded(
        &mut self,
        packages: Vec<Package>,
        relations: Result<Relations, String>,
        at: SystemTime,
    ) {
        self.running = false;
        self.failure = None;
        self.last_good = Some(GoodCheck {
            at,
            packages,
            relations,
        });
    }

    /// The running check failed, for `reason`.
    pub fn failed(&mut self, reason: String) {
        self.running = false;
        self.failure = Some(reason);
    }

    /// The outdated packages that `brew upgrade` would upgrade: those not
    /// pinned, as of the last good check.
    pub fn upgradable(&self) -> impl Iterator<Item = &Package> {
        self.last_good
            .iter()
            .flat_map(|good| &good.packages)
            .filter(|package| !package.pinned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brew::Kind;
    use std::time::Duration;

    fn package(name: &str, pinned: bool) -> Package {
        Package {
            name: name.to_owned(),
            kind: Kind::Formula,
            installed_version: "1".to_owned(),
            current_version: "2".to_owned(),
            pinned,
        }
    }

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn a_new_status_has_nothing() {
        let status = Status::default();
        assert_eq!(status.last_good, None);
        assert_eq!(status.failure, None);
        assert!(!status.running);
        assert_eq!(status.upgradable().count(), 0);
    }

    #[test]
    fn a_good_check_clears_the_failure() {
        let mut status = Status::default();
        status.started();
        assert!(status.running);
        status.failed("no network".to_owned());
        assert!(!status.running);
        status.started();
        status.succeeded(
            vec![package("wget", false)],
            Ok(Relations::default()),
            at(10),
        );
        assert_eq!(status.failure, None);
        assert_eq!(
            status.last_good,
            Some(GoodCheck {
                at: at(10),
                packages: vec![package("wget", false)],
                relations: Ok(Relations::default()),
            })
        );
    }

    #[test]
    fn a_good_check_whose_relations_failed_is_good() {
        let mut status = Status::default();
        status.failed("no network".to_owned());
        let reason = "brew info failed: brew exited with status 1".to_owned();
        status.succeeded(vec![package("wget", false)], Err(reason.clone()), at(10));
        assert_eq!(status.failure, None);
        let good = status.last_good.expect("a good check");
        assert_eq!(good.packages, [package("wget", false)]);
        assert_eq!(good.relations, Err(reason));
    }

    #[test]
    fn a_failure_keeps_the_last_good_result() {
        let mut status = Status::default();
        status.succeeded(
            vec![package("wget", false)],
            Ok(Relations::default()),
            at(10),
        );
        status.started();
        status.failed("no network".to_owned());
        assert_eq!(status.failure.as_deref(), Some("no network"));
        assert_eq!(status.last_good.map(|good| good.at), Some(at(10)));
    }

    #[test]
    fn pinned_packages_are_not_upgradable() {
        let mut status = Status::default();
        status.succeeded(
            vec![package("wget", true), package("node", false)],
            Ok(Relations::default()),
            at(10),
        );
        let names: Vec<_> = status.upgradable().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["node"]);
    }
}
