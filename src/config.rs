// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The optional config file, `config.toml`, read before each check.
//!
//! No file, or a key left out, gives that key's default. Anything else that
//! is not exactly right fails, naming the file, the key and what is allowed:
//! there is never a silent default.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The keys a config file may set, in the order the docs list them.
pub const KEYS: [&str; 3] = ["check_interval_hours", "brew_path", "notify"];

/// The default for `check_interval_hours`.
pub const DEFAULT_INTERVAL_HOURS: u64 = 6;

/// The range allowed for `check_interval_hours`.
pub const INTERVAL_HOURS: std::ops::RangeInclusive<u64> = 1..=24;

/// What a config file sets, with the defaults filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// How long after a check starts the next one is due.
    pub check_interval: Duration,
    /// The `brew` to run, when set; else it is found at Homebrew's prefixes.
    pub brew_path: Option<PathBuf>,
    /// Whether to post a notification for newly outdated packages.
    pub notify: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            check_interval: hours(DEFAULT_INTERVAL_HOURS),
            brew_path: None,
            notify: true,
        }
    }
}

fn hours(hours: u64) -> Duration {
    Duration::from_secs(hours * 3600)
}

/// The folder that holds the config and state files:
/// `~/Library/Application Support/brew-manager` under `home`.
pub fn support_dir(home: &Path) -> PathBuf {
    home.join("Library/Application Support/brew-manager")
}

/// The config file's path under `home`.
pub fn default_path(home: &Path) -> PathBuf {
    support_dir(home).join("config.toml")
}

/// The user's home folder, from `HOME`, which launchd sets for an agent.
pub fn home() -> Result<PathBuf, String> {
    home_from(std::env::var_os("HOME"))
}

/// The home folder named by a value of `HOME`, which must be an absolute path.
fn home_from(value: Option<std::ffi::OsString>) -> Result<PathBuf, String> {
    match value {
        Some(home) if Path::new(&home).is_absolute() => Ok(PathBuf::from(home)),
        Some(home) => Err(format!(
            "HOME is \"{}\", which is not an absolute path; set HOME to your home folder",
            Path::new(&home).display()
        )),
        None => Err("HOME is not set; set HOME to your home folder".to_owned()),
    }
}

/// Reads and validates the config file at `path`. A missing file gives the
/// defaults; any other problem is an error naming the file.
pub fn load(path: &Path) -> Result<Config, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text).map_err(|error| format!("{}: {error}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }
}

/// Validates the text of a config file. The error names the key at fault and
/// what is allowed, but not the file.
fn parse(text: &str) -> Result<Config, String> {
    let table: toml::Table =
        toml::from_str(text).map_err(|error| format!("not valid TOML: {error}"))?;
    let mut config = Config::default();
    for (key, value) in &table {
        match key.as_str() {
            "check_interval_hours" => config.check_interval = hours(interval_hours(value)?),
            "brew_path" => config.brew_path = Some(brew_path(value)?),
            "notify" => {
                config.notify = value
                    .as_bool()
                    .ok_or_else(|| format!("notify must be true or false, not {}", shown(value)))?;
            }
            _ => {
                return Err(format!(
                    "unknown key `{key}`; the keys are {}",
                    KEYS.map(|key| format!("`{key}`")).join(", ")
                ));
            }
        }
    }
    Ok(config)
}

fn interval_hours(value: &toml::Value) -> Result<u64, String> {
    value
        .as_integer()
        .and_then(|hours| u64::try_from(hours).ok())
        .filter(|hours| INTERVAL_HOURS.contains(hours))
        .ok_or_else(|| {
            format!(
                "check_interval_hours must be a whole number of hours from {} to {}, not {}",
                INTERVAL_HOURS.start(),
                INTERVAL_HOURS.end(),
                shown(value)
            )
        })
}

fn brew_path(value: &toml::Value) -> Result<PathBuf, String> {
    value
        .as_str()
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| {
            format!(
                "brew_path must be an absolute path such as \"/opt/homebrew/bin/brew\", not {}",
                shown(value)
            )
        })
}

/// A value as it would be written in TOML, for error messages.
fn shown(value: &toml::Value) -> String {
    match value {
        toml::Value::Table(_) => "a table".to_owned(),
        toml::Value::Array(_) => "an array".to_owned(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &tempfile::TempDir, text: &str) -> PathBuf {
        let path = dir.path().join("config.toml");
        std::fs::write(&path, text).expect("write config");
        path
    }

    fn load_text(text: &str) -> (PathBuf, Result<Config, String>) {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = write(&dir, text);
        let result = load(&path);
        (path, result)
    }

    /// Loads `text` and returns the error, checking it names the file.
    fn error_for(text: &str) -> String {
        let (path, result) = load_text(text);
        let error = result.expect_err("config is rejected");
        assert!(
            error.starts_with(&format!("{}: ", path.display())),
            "error does not name the file: {error}"
        );
        error
    }

    #[test]
    fn no_file_gives_the_defaults() {
        let dir = tempfile::tempdir().expect("temp dir");
        let config = load(&dir.path().join("config.toml")).expect("defaults");
        assert_eq!(config, Config::default());
        assert_eq!(config.check_interval, Duration::from_secs(6 * 3600));
        assert_eq!(config.brew_path, None);
        assert!(config.notify);
    }

    #[test]
    fn an_empty_file_gives_the_defaults() {
        assert_eq!(load_text("").1, Ok(Config::default()));
    }

    #[test]
    fn every_key_is_read() {
        let config = load_text(
            "check_interval_hours = 3\nbrew_path = \"/usr/local/bin/brew\"\nnotify = false\n",
        )
        .1
        .expect("valid");
        assert_eq!(
            config,
            Config {
                check_interval: Duration::from_secs(3 * 3600),
                brew_path: Some(PathBuf::from("/usr/local/bin/brew")),
                notify: false,
            }
        );
    }

    #[test]
    fn interval_limits_are_allowed() {
        for hours in [1, 24] {
            let config = load_text(&format!("check_interval_hours = {hours}"))
                .1
                .expect("valid");
            assert_eq!(config.check_interval, Duration::from_secs(hours * 3600));
        }
    }

    #[test]
    fn interval_out_of_range_names_the_key_and_the_range() {
        for hours in ["0", "25", "-1"] {
            let error = error_for(&format!("check_interval_hours = {hours}"));
            assert!(
                error.ends_with(&format!(
                    "check_interval_hours must be a whole number of hours from 1 to 24, not {hours}"
                )),
                "{error}"
            );
        }
    }

    #[test]
    fn wrong_types_name_the_key() {
        let cases = [
            (
                "check_interval_hours = \"6\"",
                "check_interval_hours",
                "not \"6\"",
            ),
            (
                "check_interval_hours = 6.5",
                "check_interval_hours",
                "not 6.5",
            ),
            ("brew_path = 5", "brew_path", "not 5"),
            ("brew_path = [\"/bin/brew\"]", "brew_path", "not an array"),
            ("notify = \"yes\"", "notify", "not \"yes\""),
            ("notify = { on = true }", "notify", "not a table"),
        ];
        for (text, key, shown) in cases {
            let error = error_for(text);
            assert!(error.contains(&format!(": {key} must be ")), "{error}");
            assert!(error.ends_with(shown), "{error}");
        }
    }

    #[test]
    fn relative_brew_path_is_refused() {
        let error = error_for("brew_path = \"bin/brew\"");
        assert!(
            error.ends_with(
                "brew_path must be an absolute path such as \"/opt/homebrew/bin/brew\", not \"bin/brew\""
            ),
            "{error}"
        );
    }

    #[test]
    fn unknown_key_is_named_with_the_allowed_keys() {
        let error = error_for("check_interval = 6");
        assert!(
            error.ends_with(
                "unknown key `check_interval`; the keys are `check_interval_hours`, `brew_path`, `notify`"
            ),
            "{error}"
        );
    }

    #[test]
    fn a_table_is_an_unknown_key() {
        let error = error_for("[brew]\npath = \"/opt/homebrew/bin/brew\"");
        assert!(error.contains("unknown key `brew`"), "{error}");
    }

    #[test]
    fn toml_syntax_error_names_the_line_and_its_key() {
        let error = error_for("notify = true\ncheck_interval_hours = \n");
        assert!(error.contains(": not valid TOML: "), "{error}");
        assert!(error.contains("line 2"), "{error}");
        assert!(error.contains("check_interval_hours"), "{error}");
    }

    #[test]
    fn an_unreadable_path_is_an_error_naming_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        // A folder where the file should be: reading it fails with something
        // other than NotFound.
        let error = load(dir.path()).expect_err("a folder is not a config file");
        assert!(
            error.starts_with(&format!("cannot read {}: ", dir.path().display())),
            "{error}"
        );
    }

    #[test]
    fn home_must_be_set_and_absolute() {
        assert_eq!(
            home_from(Some("/Users/someone".into())),
            Ok(PathBuf::from("/Users/someone"))
        );
        assert_eq!(
            home_from(Some("someone".into())),
            Err(
                "HOME is \"someone\", which is not an absolute path; set HOME to your home folder"
                    .to_owned()
            )
        );
        assert_eq!(
            home_from(None),
            Err("HOME is not set; set HOME to your home folder".to_owned())
        );
    }

    #[test]
    fn paths_are_under_application_support() {
        let home = Path::new("/Users/someone");
        assert_eq!(
            default_path(home),
            Path::new("/Users/someone/Library/Application Support/brew-manager/config.toml")
        );
    }
}
