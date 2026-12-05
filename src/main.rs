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
use brew_manager::{config, menu_model, worker};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::SystemTime;

const USAGE: &str = "\
Usage: brew-manager --check-once [--config PATH] [--brew PATH]
       brew-manager --help | --version

Shows a menu bar status for outdated Homebrew packages.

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
}

/// The paths the command line can set.
#[derive(Debug, Default, PartialEq, Eq)]
struct Paths {
    config: Option<PathBuf>,
    brew: Option<PathBuf>,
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
        Err("an option is required".to_owned())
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
    let config_file = match &paths.config {
        Some(path) => Ok(path.clone()),
        None => config::home().map(|home| config::default_path(&home)),
    };
    let outcome = config_file.and_then(|config_file| {
        worker::check(
            &config_file,
            paths.brew.as_deref(),
            Timeouts::DEFAULT,
            |_| {},
        )
        .result
    });
    match outcome {
        Ok(packages) => status.succeeded(packages, SystemTime::now()),
        Err(reason) => status.failed(reason),
    }
    let entries = menu_model::entries(&status, SystemTime::now(), &LocalTime::new());
    print!("{}", menu_model::to_text(&entries));
    if status.failure.is_some() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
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
    fn no_argument_is_an_error() {
        assert_eq!(parse_strs(&[]), Err("an option is required".to_owned()));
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
