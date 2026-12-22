// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The `brew-manager` command line.

use brew_manager::app::time::LocalTime;
use brew_manager::brew::Timeouts;
use brew_manager::status::Status;
use brew_manager::{app, config, log_file, menu_model, request, worker};
use std::ffi::OsString;
use std::fs::{File, TryLockError};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::SystemTime;

const USAGE: &str = "\
Usage: brew-manager [--config PATH] [--brew PATH]
       brew-manager --check-once [--config PATH] [--brew PATH]
       brew-manager --help | --version

With no option, runs the menu bar app: a ! beside its icon while Homebrew
packages can be upgraded, and the outdated packages in its menu.

Options:
  --check-once   Check once, print what the menu would show and exit:
                 0 after a good check, 1 after a failed one
  --config PATH  Read this config file, not
                 ~/Library/Application Support/brew-manager/config.toml
  --brew PATH    Run this brew, an absolute path, whatever the config says
  --help         Print this help and exit
  --version      Print the version and exit
";

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Help,
    Version,
    CheckOnce(Paths),
    App(Paths),
}

/// The paths the command line can set.
#[derive(Debug, Default, PartialEq, Eq)]
struct Paths {
    config: Option<PathBuf>,
    brew: Option<PathBuf>,
}

impl Paths {
    /// The config file: `--config`, else the one under the home folder.
    fn config_file(&self) -> Result<PathBuf, String> {
        match &self.config {
            Some(path) => Ok(path.clone()),
            None => config::home().map(|home| config::default_path(&home)),
        }
    }
}

/// Parses the arguments after the program name. The error is the message for
/// stderr, naming the argument at fault.
fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, String> {
    let mut args = args.into_iter();
    let mut check_once = false;
    let mut paths = Paths::default();
    while let Some(arg) = args.next() {
        let arg = arg
            .into_string()
            .map_err(|arg| format!("argument `{}` is not UTF-8", arg.to_string_lossy()))?;
        match arg.as_str() {
            "--help" => return Ok(Command::Help),
            "--version" => return Ok(Command::Version),
            "--check-once" => check_once = true,
            "--config" => set_path(&mut paths.config, "--config", args.next())?,
            "--brew" => {
                set_path(&mut paths.brew, "--brew", args.next())?;
                if paths.brew.as_ref().is_some_and(|brew| !brew.is_absolute()) {
                    return Err("`--brew` needs an absolute path".to_owned());
                }
            }
            other if other.starts_with('-') => return Err(format!("unknown option `{other}`")),
            other => return Err(format!("unexpected argument `{other}`")),
        }
    }
    if check_once {
        Ok(Command::CheckOnce(paths))
    } else {
        Ok(Command::App(paths))
    }
}

/// Stores the value after `option` in `slot`, which must still be empty.
fn set_path(
    slot: &mut Option<PathBuf>,
    option: &str,
    value: Option<OsString>,
) -> Result<(), String> {
    let Some(value) = value else {
        return Err(format!("`{option}` needs a path"));
    };
    if slot.is_some() {
        return Err(format!("`{option}` is given twice"));
    }
    *slot = Some(PathBuf::from(value));
    Ok(())
}

/// One check, printed as the menu's text. Exits 0 after a good check and 1
/// after a failed one.
fn check_once(paths: &Paths) -> ExitCode {
    let mut status = Status::default();
    let outcome = paths.config_file().and_then(|config_file| {
        let outcome = worker::check(
            &config_file,
            paths.brew.as_deref(),
            Timeouts::DEFAULT,
            |_| {},
        );
        if let Some(Err(reason)) = &outcome.refresh {
            eprintln!("brew-manager: brew update failed: {reason}");
        }
        status.rules = outcome.config?.rules;
        outcome.result
    });
    match outcome {
        Ok(found) => status.succeeded(found.packages, found.relations, SystemTime::now()),
        Err(reason) => status.failed(reason),
    }
    let entries = menu_model::entries(
        &status,
        SystemTime::now(),
        &LocalTime::new(),
        menu_model::Log::Elsewhere,
    );
    print!("{}", menu_model::to_text(&entries));
    if status.failure.is_some() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Hold the lock until the menu bar app exits. Never unlink the file: another
/// launch could lock a new inode while the first one is still locked.
fn lock_instance() -> Result<Option<File>, String> {
    let path = std::env::temp_dir().join("io.github.tomlin256.brew-manager.lock");
    let error = |err| format!("cannot lock {}: {err}", path.display());
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .map_err(error)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(err)) => Err(error(err)),
    }
}

fn main() -> ExitCode {
    match parse(std::env::args_os().skip(1)) {
        Ok(Command::Help) => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Command::Version) => {
            println!("brew-manager {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Ok(Command::CheckOnce(paths)) => check_once(&paths),
        Ok(Command::App(paths)) => {
            // Finder, `open` and Login Items start the app with stderr on the
            // null device: its log then goes to the file that launchd sends
            // the agent's stderr to. Either way, that file is made again if it
            // is removed or moved while the app runs, and Open Log opens it.
            // A failure goes unreported: stderr is still the null device, and
            // nothing else is open yet, so the menu has no Open Log. With HOME
            // unset, the log goes where stderr is. From here on, a log line
            // that cannot be written is dropped.
            let log_path = log_file::start(config::home().ok().as_deref());
            let log =
                |line: &str| log_file::write(&format!("{} {line}", worker::utc(SystemTime::now())));
            let _instance = match lock_instance() {
                Ok(Some(lock)) => lock,
                Ok(None) => {
                    log("Brew Manager is already running");
                    return ExitCode::SUCCESS;
                }
                Err(reason) => {
                    log(&reason);
                    return ExitCode::FAILURE;
                }
            };
            let config_file = paths.config_file();
            if let Ok(path) = &config_file
                && let Ok(config) = config::load(path)
            {
                log_file::configure(&config);
            }
            app::run(
                worker::Settings {
                    config_file,
                    brew_override: paths.brew,
                    timeouts: Timeouts::DEFAULT,
                    clock: worker::Clock::Wall,
                    askpass: std::env::current_exe()
                        .ok()
                        .and_then(|binary| request::askpass_beside(&binary)),
                },
                log_path,
            );
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("brew-manager: {message}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    fn parse_strs(args: &[&str]) -> Result<Command, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn help_and_version_parse() {
        assert_eq!(parse_strs(&["--help"]), Ok(Command::Help));
        assert_eq!(parse_strs(&["--version"]), Ok(Command::Version));
        assert_eq!(parse_strs(&["--check-once", "--help"]), Ok(Command::Help));
    }

    #[test]
    fn check_once_takes_the_paths() {
        assert_eq!(
            parse_strs(&["--check-once"]),
            Ok(Command::CheckOnce(Paths::default()))
        );
        assert_eq!(
            parse_strs(&["--config", "c.toml", "--check-once", "--brew", "/b/brew"]),
            Ok(Command::CheckOnce(Paths {
                config: Some(PathBuf::from("c.toml")),
                brew: Some(PathBuf::from("/b/brew")),
            }))
        );
    }

    #[test]
    fn a_path_option_needs_its_value() {
        assert_eq!(
            parse_strs(&["--check-once", "--config"]),
            Err("`--config` needs a path".to_owned())
        );
        assert_eq!(
            parse_strs(&["--check-once", "--brew"]),
            Err("`--brew` needs a path".to_owned())
        );
    }

    #[test]
    fn a_path_option_given_twice_is_an_error() {
        assert_eq!(
            parse_strs(&["--check-once", "--brew", "/a", "--brew", "/b"]),
            Err("`--brew` is given twice".to_owned())
        );
    }

    #[test]
    fn brew_must_be_absolute() {
        assert_eq!(
            parse_strs(&["--check-once", "--brew", "bin/brew"]),
            Err("`--brew` needs an absolute path".to_owned())
        );
    }

    #[test]
    fn unknown_option_is_named() {
        assert_eq!(
            parse_strs(&["--frobnicate"]),
            Err("unknown option `--frobnicate`".to_owned())
        );
    }

    #[test]
    fn positional_argument_is_named() {
        assert_eq!(
            parse_strs(&["outdated"]),
            Err("unexpected argument `outdated`".to_owned())
        );
    }

    #[test]
    fn no_option_runs_the_app() {
        assert_eq!(parse_strs(&[]), Ok(Command::App(Paths::default())));
        assert_eq!(
            parse_strs(&["--brew", "/b/brew"]),
            Ok(Command::App(Paths {
                config: None,
                brew: Some(PathBuf::from("/b/brew")),
            }))
        );
    }

    #[test]
    fn config_file_is_the_option_else_under_home() {
        let given = Paths {
            config: Some(PathBuf::from("c.toml")),
            brew: None,
        };
        assert_eq!(given.config_file(), Ok(PathBuf::from("c.toml")));
        let default = Paths::default()
            .config_file()
            .expect("HOME is set for tests");
        assert!(
            default.ends_with("Library/Application Support/brew-manager/config.toml"),
            "{}",
            default.display()
        );
    }

    #[test]
    fn non_utf8_argument_is_an_error() {
        let arg = OsString::from_vec(vec![b'-', b'-', 0xff]);
        assert_eq!(
            parse([arg]),
            Err("argument `--\u{fffd}` is not UTF-8".to_owned())
        );
    }

    #[test]
    fn usage_names_each_option() {
        for option in ["--check-once", "--config", "--brew", "--help", "--version"] {
            assert!(USAGE.contains(option), "usage lacks {option}");
        }
    }
}
