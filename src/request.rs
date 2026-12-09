// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Upgrades and installs: what brew is to do, to which packages
//! ([`Request`]), the `brew upgrade` or `brew install` runs that ask
//! Homebrew what it would do and then do it ([`Batch`]), what each said or
//! how it ended ([`Plan`], [`Ran`]), and the helper that asks for a password
//! when Homebrew runs sudo ([`askpass_beside`]).

use crate::brew::Kind;
use crate::relations::Key;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What the log says when the app has no askpass helper.
pub const NO_ASKPASS: &str = "sudo prompts are off: brew-manager is not running from its \
                              bundle, Brew Manager.app, so an upgrade or install that needs \
                              sudo fails";

/// What brew is to do with a request's packages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    /// `brew upgrade`: newer versions of installed packages.
    Upgrade,
    /// `brew install`: packages not installed yet.
    Install,
}

impl Verb {
    /// The brew command: `upgrade` or `install`.
    pub fn command(self) -> &'static str {
        match self {
            Self::Upgrade => "upgrade",
            Self::Install => "install",
        }
    }
}

/// The askpass helper of the app bundle that `executable` is the binary of:
/// `Contents/Resources/askpass`, beside the binary's `Contents/MacOS`, found
/// by the binary's real path. None for a binary outside a bundle, such as
/// one `cargo build` made, and when the bundle has no such file.
pub fn askpass_beside(executable: &Path) -> Option<PathBuf> {
    let executable = std::fs::canonicalize(executable).ok()?;
    let macos = executable.parent()?;
    let contents = macos.parent()?;
    if macos.file_name()? != "MacOS" || contents.file_name()? != "Contents" {
        return None;
    }
    let askpass = contents.join("Resources/askpass");
    askpass.is_file().then_some(askpass)
}

/// What brew is to do ([`Verb`]), and to which packages, formulae and casks
/// apart, each kind in the order given. It is never empty, so no
/// `brew upgrade` or `brew install` runs without names: `brew upgrade` with
/// none would upgrade everything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    verb: Verb,
    formulae: Vec<String>,
    casks: Vec<String>,
}

impl Request {
    /// A request to `verb` `packages`; a repeat is dropped. Fails with no
    /// package, and with an empty name or one that starts with `-`, which
    /// brew would read as an option.
    pub fn new(verb: Verb, packages: impl IntoIterator<Item = Key>) -> Result<Self, String> {
        let mut request = Self {
            verb,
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
            return Err(format!("there is no package to {}", verb.command()));
        }
        Ok(request)
    }

    pub fn verb(&self) -> Verb {
        self.verb
    }

    /// The runs the request needs: one for each kind it has names of,
    /// formulae first.
    pub fn batches(&self) -> Vec<Batch<'_>> {
        [(Kind::Formula, &self.formulae), (Kind::Cask, &self.casks)]
            .into_iter()
            .filter(|(_, names)| !names.is_empty())
            .map(|(kind, names)| Batch {
                verb: self.verb,
                kind,
                names,
            })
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

/// The packages of one `brew upgrade` or `brew install` run: one kind, and
/// at least one name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Batch<'a> {
    verb: Verb,
    kind: Kind,
    names: &'a [String],
}

impl Batch<'_> {
    pub fn verb(&self) -> Verb {
        self.verb
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn names(&self) -> &[String] {
        self.names
    }

    /// `--formula a b` or `--cask c`: what follows `brew upgrade --dry-run`,
    /// `brew install --yes` and the like, as text.
    pub fn args(&self) -> String {
        std::iter::once(self.kind.option())
            .chain(self.names.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// `brew upgrade --dry-run --formula a b`: the dry-run, as the log and a
    /// failed plan name it.
    pub fn dry_run_text(&self) -> String {
        self.text("--dry-run")
    }

    /// `brew install --yes --cask c`: the run, as the log names it.
    pub fn run_text(&self) -> String {
        self.text("--yes")
    }

    fn text(&self, mode: &str) -> String {
        format!("brew {} {mode} {}", self.verb.command(), self.args())
    }

    /// `<brew> <verb> --dry-run --formula|--cask <names>`, which says what
    /// brew would do and changes no package, with `HOMEBREW_NO_ENV_HINTS=1`.
    /// Homebrew may update itself first, by its own rules, as it does for a
    /// check.
    pub fn dry_run_command(&self, brew: &Path) -> Command {
        let mut command = self.command(brew, "--dry-run");
        command.env("HOMEBREW_NO_ENV_HINTS", "1");
        command
    }

    /// `<brew> <verb> --yes --formula|--cask <names>`, with
    /// `HOMEBREW_NO_AUTO_UPDATE=1`, so brew works from the package data the
    /// dry-run used, `HOMEBREW_NO_ENV_HINTS=1`, and `SUDO_ASKPASS` set to
    /// `askpass` when there is one, for `sudo -A`. With none, `SUDO_ASKPASS`
    /// is removed, so sudo runs no helper the app did not choose.
    pub fn run_command(&self, brew: &Path, askpass: Option<&Path>) -> Command {
        let mut command = self.command(brew, "--yes");
        command
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            .env("HOMEBREW_NO_ENV_HINTS", "1");
        match askpass {
            Some(askpass) => command.env("SUDO_ASKPASS", askpass),
            None => command.env_remove("SUDO_ASKPASS"),
        };
        command
    }

    fn command(&self, brew: &Path, mode: &str) -> Command {
        let mut command = Command::new(brew);
        command
            .args([self.verb.command(), mode, self.kind.option()])
            .args(self.names);
        command
    }
}

/// What Homebrew said it would do for a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub request: Request,
    /// What each dry-run printed on stdout, formulae first, or why one
    /// failed; none runs after a failure.
    pub result: Result<Vec<String>, String>,
}

/// How one `brew upgrade` or `brew install` run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// brew exited 0.
    Finished,
    /// brew failed, or could not run, for this reason.
    Failed(String),
    /// Stop ended the run, or kept it from starting.
    Stopped,
}

/// How an upgrade or install ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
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
        let request = Request::new(
            Verb::Upgrade,
            [
                formula("zstd"),
                cask("docker-desktop"),
                formula("lz4"),
                formula("zstd"),
            ],
        )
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
        let request = Request::new(Verb::Upgrade, [cask("claude")]).expect("a request");
        let batches = request.batches();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].args(), "--cask claude");
    }

    #[test]
    fn a_request_for_nothing_is_refused() {
        assert_eq!(
            Request::new(Verb::Upgrade, []),
            Err("there is no package to upgrade".to_owned())
        );
        assert_eq!(
            Request::new(Verb::Install, []),
            Err("there is no package to install".to_owned())
        );
    }

    #[test]
    fn a_name_brew_would_read_as_an_option_is_refused() {
        for verb in [Verb::Upgrade, Verb::Install] {
            for name in ["-n", "--force", ""] {
                assert_eq!(
                    Request::new(verb, [formula("zstd"), formula(name)]),
                    Err(format!("{name:?} is not a package name")),
                    "{verb:?}"
                );
            }
        }
    }

    #[test]
    fn a_request_keeps_its_verb_in_each_batch() {
        let request =
            Request::new(Verb::Install, [cask("firefox"), formula("hello")]).expect("a request");
        assert_eq!(request.verb(), Verb::Install);
        let verbs: Vec<_> = request.batches().iter().map(Batch::verb).collect();
        assert_eq!(verbs, [Verb::Install, Verb::Install]);
    }

    #[test]
    fn the_texts_name_the_verb_the_mode_the_kind_and_the_packages() {
        let upgrade =
            Request::new(Verb::Upgrade, [formula("zstd"), formula("lz4")]).expect("a request");
        let install = Request::new(Verb::Install, [cask("firefox")]).expect("a request");
        let [upgrade] = &upgrade.batches()[..] else {
            panic!("one batch");
        };
        let [install] = &install.batches()[..] else {
            panic!("one batch");
        };
        assert_eq!(
            upgrade.dry_run_text(),
            "brew upgrade --dry-run --formula zstd lz4"
        );
        assert_eq!(upgrade.run_text(), "brew upgrade --yes --formula zstd lz4");
        assert_eq!(
            install.dry_run_text(),
            "brew install --dry-run --cask firefox"
        );
        assert_eq!(install.run_text(), "brew install --yes --cask firefox");
    }

    #[test]
    fn the_install_dry_run_names_the_kind_and_the_packages() {
        let request = Request::new(Verb::Install, [formula("hello")]).expect("a request");
        let command = request.batches()[0].dry_run_command(Path::new("/opt/homebrew/bin/brew"));
        assert_eq!(command.get_program(), "/opt/homebrew/bin/brew");
        assert_eq!(
            args(&command),
            ["install", "--dry-run", "--formula", "hello"]
        );
        assert_eq!(
            envs(&command),
            [(OsStr::new("HOMEBREW_NO_ENV_HINTS"), Some(OsStr::new("1")))]
        );
    }

    #[test]
    fn the_install_says_yes_and_works_from_the_dry_runs_data() {
        let request = Request::new(Verb::Install, [cask("firefox")]).expect("a request");
        let brew = Path::new("/opt/homebrew/bin/brew");
        let command = request.batches()[0].run_command(brew, None);
        assert_eq!(command.get_program(), "/opt/homebrew/bin/brew");
        assert_eq!(args(&command), ["install", "--yes", "--cask", "firefox"]);
        assert_eq!(
            envs(&command),
            [
                (OsStr::new("HOMEBREW_NO_AUTO_UPDATE"), Some(OsStr::new("1"))),
                (OsStr::new("HOMEBREW_NO_ENV_HINTS"), Some(OsStr::new("1"))),
                (OsStr::new("SUDO_ASKPASS"), None),
            ]
        );
        let askpass = Path::new("/Applications/Brew Manager.app/Contents/Resources/askpass");
        let command = request.batches()[0].run_command(brew, Some(askpass));
        assert_eq!(
            envs(&command),
            [
                (OsStr::new("HOMEBREW_NO_AUTO_UPDATE"), Some(OsStr::new("1"))),
                (OsStr::new("HOMEBREW_NO_ENV_HINTS"), Some(OsStr::new("1"))),
                (OsStr::new("SUDO_ASKPASS"), Some(askpass.as_os_str())),
            ]
        );
    }

    #[test]
    fn the_dry_run_names_the_kind_and_the_packages() {
        let request =
            Request::new(Verb::Upgrade, [formula("zstd"), formula("lz4")]).expect("a request");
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
        let request = Request::new(Verb::Upgrade, [cask("docker-desktop")]).expect("a request");
        let command = request.batches()[0].run_command(Path::new("/opt/homebrew/bin/brew"), None);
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
                (OsStr::new("SUDO_ASKPASS"), None),
            ],
            "with no helper, any SUDO_ASKPASS the app has is removed"
        );
    }

    #[test]
    fn sudo_askpass_is_the_helper_given() {
        let request = Request::new(Verb::Upgrade, [cask("docker-desktop")]).expect("a request");
        let askpass = Path::new("/Applications/Brew Manager.app/Contents/Resources/askpass");
        let command =
            request.batches()[0].run_command(Path::new("/opt/homebrew/bin/brew"), Some(askpass));
        assert_eq!(
            envs(&command),
            [
                (OsStr::new("HOMEBREW_NO_AUTO_UPDATE"), Some(OsStr::new("1"))),
                (OsStr::new("HOMEBREW_NO_ENV_HINTS"), Some(OsStr::new("1"))),
                (OsStr::new("SUDO_ASKPASS"), Some(askpass.as_os_str())),
            ]
        );
    }

    /// An app bundle in `dir` holding a binary, and the askpass helper unless
    /// `helper` is false: returns the binary.
    fn bundle(dir: &Path, helper: bool) -> PathBuf {
        let contents = dir.join("Brew Manager.app/Contents");
        std::fs::create_dir_all(contents.join("MacOS")).expect("MacOS");
        std::fs::create_dir_all(contents.join("Resources")).expect("Resources");
        let binary = contents.join("MacOS/brew-manager");
        std::fs::write(&binary, b"").expect("the binary");
        if helper {
            std::fs::write(contents.join("Resources/askpass"), b"").expect("the helper");
        }
        binary
    }

    fn real(path: &Path) -> PathBuf {
        std::fs::canonicalize(path).expect("a real path")
    }

    #[test]
    fn the_helper_is_found_in_the_binarys_bundle() {
        let dir = tempfile::tempdir().expect("temp dir");
        let binary = bundle(dir.path(), true);
        let helper = real(
            &dir.path()
                .join("Brew Manager.app/Contents/Resources/askpass"),
        );
        assert_eq!(askpass_beside(&binary), Some(helper.clone()));

        let link = dir.path().join("brew-manager");
        std::os::unix::fs::symlink(&binary, &link).expect("a link to the binary");
        assert_eq!(
            askpass_beside(&link),
            Some(helper),
            "by the binary's real path"
        );
    }

    #[test]
    fn a_binary_outside_a_bundle_has_no_helper() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert_eq!(askpass_beside(&bundle(dir.path(), false)), None);

        let debug = dir.path().join("target/debug");
        std::fs::create_dir_all(&debug).expect("target/debug");
        std::fs::create_dir_all(dir.path().join("target/Resources")).expect("Resources");
        std::fs::write(dir.path().join("target/Resources/askpass"), b"").expect("a file");
        std::fs::write(debug.join("brew-manager"), b"").expect("a bare binary");
        assert_eq!(
            askpass_beside(&debug.join("brew-manager")),
            None,
            "not in Contents/MacOS"
        );

        let folder = tempfile::tempdir().expect("temp dir");
        let binary = bundle(folder.path(), false);
        std::fs::create_dir(
            folder
                .path()
                .join("Brew Manager.app/Contents/Resources/askpass"),
        )
        .expect("a folder");
        assert_eq!(askpass_beside(&binary), None, "a folder is no helper");
        assert_eq!(askpass_beside(&dir.path().join("missing")), None);
    }
}
