// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The `brew-manager` command line.

use std::ffi::OsString;
use std::process::ExitCode;

const USAGE: &str = "\
Usage: brew-manager [--help | --version]

Shows a menu bar status for outdated Homebrew packages.

Options:
  --help     Print this help and exit
  --version  Print the version and exit
";

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Help,
    Version,
}

/// Parses the arguments after the program name. The error is the message for
/// stderr, naming the argument at fault.
fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, String> {
    let Some(arg) = args.into_iter().next() else {
        return Err("an option is required".to_owned());
    };
    let arg = arg
        .into_string()
        .map_err(|arg| format!("argument `{}` is not UTF-8", arg.to_string_lossy()))?;
    match arg.as_str() {
        "--help" => Ok(Command::Help),
        "--version" => Ok(Command::Version),
        other if other.starts_with('-') => Err(format!("unknown option `{other}`")),
        other => Err(format!("unexpected argument `{other}`")),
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
        for option in ["--help", "--version"] {
            assert!(USAGE.contains(option), "usage lacks {option}");
        }
    }
}
