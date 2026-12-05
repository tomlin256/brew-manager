// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Upgrades: which packages ([`Request`]), the `brew upgrade` runs that ask
//! Homebrew what it would do and then do it ([`Batch`]), and what each said
//! or how it ended ([`Plan`], [`Upgraded`]).

use crate::brew::Kind;
use crate::relations::Key;
use std::path::Path;
use std::process::Command;

/// The packages an upgrade is for, formulae and casks apart, each kind in
/// the order given. It is never empty, so no `brew upgrade` runs without
/// names, which would upgrade everything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    formulae: Vec<String>,
    casks: Vec<String>,
}

impl Request {
    /// A request for `packages`; a repeat is dropped. Fails with no package,
    /// and with an empty name or one that starts with `-`, which brew would
    /// read as an option.
    pub fn new(packages: impl IntoIterator<Item = Key>) -> Result<Self, String> {
        let mut request = Self {
            formulae: Vec::new(),
            casks: Vec::new(),
        };
        for Key { kind, name } in packages {
            if name.is_empty() || name.starts_with('-') {
                return Err(format!("{name:?} is not a package name"));
            }
            let names = match kind {
                Kind::Formula => &mut request.formulae,
                Kind::Cask => &mut request.casks,
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if request.formulae.is_empty() && request.casks.is_empty() {
            return Err("there is no package to upgrade".to_owned());
        }
        Ok(request)
    }

    /// The `brew upgrade` runs the request needs: one for each kind it has
    /// names of, formulae first.
    pub fn batches(&self) -> Vec<Batch<'_>> {
        [(Kind::Formula, &self.formulae), (Kind::Cask, &self.casks)]
            .into_iter()
            .filter(|(_, names)| !names.is_empty())
            .map(|(kind, names)| Batch { kind, names })
            .collect()
    }

    /// Every package in the request, formulae first.
    pub fn keys(&self) -> Vec<Key> {
        self.batches()
            .into_iter()
            .flat_map(|batch| {
                batch
                    .names
                    .iter()
                    .map(move |name| Key::new(batch.kind, name))
            })
            .collect()
    }
}

/// The packages of one `brew upgrade` run: one kind, and at least one name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Batch<'a> {
    kind: Kind,
    names: &'a [String],
}

impl Batch<'_> {
    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn names(&self) -> &[String] {
        self.names
    }

    /// `--formula` or `--cask`.
    pub fn kind_option(&self) -> &'static str {
        match self.kind {
            Kind::Formula => "--formula",
            Kind::Cask => "--cask",
        }
    }

    /// `--formula a b` or `--cask c`: what follows `brew upgrade --dry-run`
    /// or `brew upgrade --yes`, as text.
    pub fn args(&self) -> String {
        std::iter::once(self.kind_option())
            .chain(self.names.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// `<brew> upgrade --dry-run --formula|--cask <names>`, which says what
    /// brew would upgrade and changes no package, with
    /// `HOMEBREW_NO_ENV_HINTS=1`. Homebrew may update itself first, by its
    /// own rules, as it does for a check.
    pub fn dry_run_command(&self, brew: &Path) -> Command {
        let mut command = self.command(brew, "--dry-run");
        command.env("HOMEBREW_NO_ENV_HINTS", "1");
        command
    }

    /// `<brew> upgrade --yes --formula|--cask <names>`, with
    /// `HOMEBREW_NO_AUTO_UPDATE=1`, so brew works from the package data the
    /// dry-run used, `HOMEBREW_NO_ENV_HINTS=1`, and `SUDO_ASKPASS` set to
    /// `askpass` when there is one, for `sudo -A`.
    pub fn upgrade_command(&self, brew: &Path, askpass: Option<&Path>) -> Command {
        let mut command = self.command(brew, "--yes");
        command
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            .env("HOMEBREW_NO_ENV_HINTS", "1");
        if let Some(askpass) = askpass {
            command.env("SUDO_ASKPASS", askpass);
        }
        command
    }

    fn command(&self, brew: &Path, mode: &str) -> Command {
        let mut command = Command::new(brew);
        command
            .args(["upgrade", mode, self.kind_option()])
            .args(self.names);
        command
    }
}

/// What Homebrew said it would do for a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub request: Request,
    /// What each `brew upgrade --dry-run` printed on stdout, formulae first,
    /// or why one failed; none runs after a failure.
    pub result: Result<Vec<String>, String>,
}

/// How one `brew upgrade` run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// brew exited 0.
    Finished,
    /// brew failed, or could not run, for this reason.
    Failed(String),
    /// Stop ended the run, or kept it from starting.
    Stopped,
}

/// How an upgrade ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upgraded {
    pub request: Request,
    /// How each run ended, formulae first.
    pub runs: Vec<(Kind, Ended)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    fn formula(name: &str) -> Key {
        Key::new(Kind::Formula, name)
    }

    fn cask(name: &str) -> Key {
        Key::new(Kind::Cask, name)
    }

    fn args(command: &Command) -> Vec<&OsStr> {
        command.get_args().collect()
    }

    /// The variables `command` sets, by name; `None` for one it removes.
    fn envs(command: &Command) -> Vec<(&OsStr, Option<&OsStr>)> {
        let mut envs: Vec<_> = command.get_envs().collect();
        envs.sort();
        envs
    }

    #[test]
    fn a_request_keeps_each_kind_in_order_without_repeats() {
        let request = Request::new([
            formula("zstd"),
            cask("docker-desktop"),
            formula("lz4"),
            formula("zstd"),
        ])
        .expect("a request");
        let batches = request.batches();
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].kind(), Kind::Formula);
        assert_eq!(batches[0].names(), ["zstd", "lz4"]);
        assert_eq!(batches[1].kind(), Kind::Cask);
        assert_eq!(batches[1].names(), ["docker-desktop"]);
        assert_eq!(
            request.keys(),
            [formula("zstd"), formula("lz4"), cask("docker-desktop")]
        );
    }

    #[test]
    fn a_request_of_one_kind_has_one_batch() {
        let request = Request::new([cask("claude")]).expect("a request");
        let batches = request.batches();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].args(), "--cask claude");
    }

    #[test]
    fn a_request_for_nothing_is_refused() {
        assert_eq!(
            Request::new([]),
            Err("there is no package to upgrade".to_owned())
        );
    }

    #[test]
    fn a_name_brew_would_read_as_an_option_is_refused() {
        for name in ["-n", "--force", ""] {
            assert_eq!(
                Request::new([formula("zstd"), formula(name)]),
                Err(format!("{name:?} is not a package name"))
            );
        }
    }

    #[test]
    fn the_dry_run_names_the_kind_and_the_packages() {
        let request = Request::new([formula("zstd"), formula("lz4")]).expect("a request");
        let command = request.batches()[0].dry_run_command(Path::new("/opt/homebrew/bin/brew"));
        assert_eq!(command.get_program(), "/opt/homebrew/bin/brew");
        assert_eq!(
            args(&command),
            ["upgrade", "--dry-run", "--formula", "zstd", "lz4"]
        );
        assert_eq!(
            envs(&command),
            [(OsStr::new("HOMEBREW_NO_ENV_HINTS"), Some(OsStr::new("1")))]
        );
    }

    #[test]
    fn the_upgrade_says_yes_and_works_from_the_dry_runs_data() {
        let request = Request::new([cask("docker-desktop")]).expect("a request");
        let command =
            request.batches()[0].upgrade_command(Path::new("/opt/homebrew/bin/brew"), None);
        assert_eq!(command.get_program(), "/opt/homebrew/bin/brew");
        assert_eq!(
            args(&command),
            ["upgrade", "--yes", "--cask", "docker-desktop"]
        );
        assert_eq!(
            envs(&command),
            [
                (OsStr::new("HOMEBREW_NO_AUTO_UPDATE"), Some(OsStr::new("1"))),
                (OsStr::new("HOMEBREW_NO_ENV_HINTS"), Some(OsStr::new("1"))),
            ]
        );
    }

    #[test]
    fn sudo_askpass_is_set_only_when_given() {
        let request = Request::new([cask("docker-desktop")]).expect("a request");
        let askpass = Path::new("/Applications/Brew Manager.app/Contents/Resources/askpass");
        let command = request.batches()[0]
            .upgrade_command(Path::new("/opt/homebrew/bin/brew"), Some(askpass));
        assert!(
            envs(&command).contains(&(OsStr::new("SUDO_ASKPASS"), Some(askpass.as_os_str()))),
            "{:?}",
            envs(&command)
        );
        let names: Vec<_> = envs(&command).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names.len(), 3, "{names:?}");
    }
}
