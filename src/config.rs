// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The optional config file, `config.toml`, read before each check and, by
//! the worker, between checks to find a change.
//!
//! No file, or a key left out, gives that key's default. Anything else that
//! is not exactly right fails, naming the file, the key and what is allowed:
//! there is never a silent default. Settings… opens the file through
//! [`edit`], which first makes it from [`template`] if nothing is there.

use crate::brew::{BREW_PATHS, Package};
use crate::relations::Key;
use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The keys a config file may set, in the order the docs list them.
pub const KEYS: [&str; 6] = [
    "check_interval_hours",
    "refresh_interval_hours",
    "brew_path",
    "notify",
    "log_max_size_mb",
    "log_keep",
];

/// The default for `check_interval_hours`.
pub const DEFAULT_INTERVAL_HOURS: u64 = 6;

/// The range allowed for `check_interval_hours`.
pub const INTERVAL_HOURS: std::ops::RangeInclusive<u64> = 1..=24;

/// The default for `refresh_interval_hours`: every check refreshes.
pub const DEFAULT_REFRESH_HOURS: u64 = 0;

/// The range allowed for `refresh_interval_hours`.
pub const REFRESH_HOURS: std::ops::RangeInclusive<u64> = 0..=24;

pub const DEFAULT_LOG_MAX_SIZE_MB: u64 = 10;
pub const DEFAULT_LOG_KEEP: u64 = 3;
pub const LOG_MAX_SIZE_MB: std::ops::RangeInclusive<u64> = 1..=1024;
pub const LOG_KEEP: std::ops::RangeInclusive<u64> = 0..=20;

/// The curly quotes that editors such as TextEdit type in place of `'` and
/// `"`, which TOML does not take as quotes.
const CURLY_QUOTES: [char; 4] = ['‘', '’', '“', '”'];

/// The last line of the reason a config is not valid TOML when the text the
/// error points at holds a curly quote.
pub const CURLY_QUOTES_LINE: &str = "curly quotes (‘ ’ “ ”) are not quotes to TOML: type straight ones \
     (\" or '); TextEdit types curly ones while Edit > Substitutions > Smart Quotes is on";

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub ignored: BTreeSet<Key>,
    pub automatic: BTreeSet<Key>,
    #[serde(default)]
    pub show_ignored: bool,
}

impl Rules {
    pub fn visible(&self, key: &Key) -> bool {
        self.show_ignored || !self.ignored.contains(key)
    }

    pub fn ignores(&self, package: &Package) -> bool {
        !self.ignored.is_empty() && self.ignored.contains(&Key::of(package))
    }

    pub fn load(config: &Path) -> Result<Self, String> {
        let path = config.with_added_extension("packages.json");
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| format!("{}: {error}", path.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("cannot read {}: {error}", path.display())),
        }
    }

    pub fn save(&self, config: &Path) -> Result<(), String> {
        crate::alerts::save_json(&config.with_added_extension("packages.json"), self)
    }
}

/// What a config file sets, with the defaults filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// How long after a check starts the next one is due.
    pub check_interval: Duration,
    /// How long after a check that refreshed Homebrew's taps starts the next
    /// refresh is due; zero refreshes on every check.
    pub refresh_interval: Duration,
    /// The `brew` to run, when set; else it is found at Homebrew's prefixes.
    pub brew_path: Option<PathBuf>,
    /// Whether to post a notification for newly outdated packages.
    pub notify: bool,
    pub log_max_size_mb: u64,
    pub log_keep: u64,
    pub rules: Rules,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            check_interval: hours(DEFAULT_INTERVAL_HOURS),
            refresh_interval: hours(DEFAULT_REFRESH_HOURS),
            brew_path: None,
            notify: true,
            log_max_size_mb: DEFAULT_LOG_MAX_SIZE_MB,
            log_keep: DEFAULT_LOG_KEEP,
            rules: Rules::default(),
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
    let mut config = match std::fs::read_to_string(path) {
        Ok(text) => parse(&text).map_err(|error| format!("{}: {error}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }?;
    config.rules = Rules::load(path)?;
    Ok(config)
}

/// The text Settings… writes to a new config: each key at its default,
/// commented out, with what it does and allows. It reads as no file does.
pub fn template() -> String {
    format!(
        "# Brew Manager's settings. Each key is shown at its default, commented out:\n\
         # remove the # before a key to set it. A saved change applies within a\n\
         # minute; Check Now applies it at once.\n\
         \n\
         # Hours from the start of a good check to the next check: a whole number,\n\
         # {} to {}.\n\
         # check_interval_hours = {DEFAULT_INTERVAL_HOURS}\n\
         \n\
         # Hours before a check refreshes Homebrew's taps again, by running brew\n\
         # update: a whole number, {} to {}; 0 refreshes them on every check. A check\n\
         # between refreshes may miss new versions in third-party taps.\n\
         # refresh_interval_hours = {DEFAULT_REFRESH_HOURS}\n\
         \n\
         # The brew to run, as an absolute path. Left out, Brew Manager runs\n\
         # {}, else {}.\n\
         # brew_path = \"{}\"\n\
         \n\
         # Whether to post a notification when packages become outdated.\n\
         # notify = {}\n\
         \n\
         # Size in MB at which the log rolls: the log becomes brew-manager.log.1, the\n\
         # one before becomes .2, and so on. A whole number, 1 to 1024.\n\
         # log_max_size_mb = {DEFAULT_LOG_MAX_SIZE_MB}\n\
         \n\
         # How many rolled logs to keep beside the current one; older ones are\n\
         # removed. A whole number, 0 to 20; 0 keeps none.\n\
         # log_keep = {DEFAULT_LOG_KEEP}\n",
        INTERVAL_HOURS.start(),
        INTERVAL_HOURS.end(),
        REFRESH_HOURS.start(),
        REFRESH_HOURS.end(),
        BREW_PATHS[0],
        BREW_PATHS[1],
        BREW_PATHS[0],
        Config::default().notify,
    )
}

/// Readies the config at `path` for editing, as Settings… does, then runs
/// `opener` on it, which says why it could not open it. With nothing at
/// `path`, it first makes the file, holding [`template`], and makes its
/// folder only if that is missing. A file already there is left as it is; a
/// folder there is an error. The error is for the person who chose
/// Settings…: the path, then what failed.
pub fn edit(path: &Path, opener: impl FnOnce(&Path) -> Result<(), String>) -> Result<(), String> {
    make_if_missing(path).map_err(|error| format!("{}: {error}", path.display()))?;
    opener(path).map_err(|reason| format!("{}: {reason}", path.display()))
}

/// Makes the config at `path`, holding [`template`], when nothing is there,
/// as [`edit`] says.
fn make_if_missing(path: &Path) -> io::Result<()> {
    let made = match create_new(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            create_new(path)
        }
        made => made,
    };
    match made {
        Ok(mut file) => file.write_all(template().as_bytes()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if std::fs::metadata(path)?.is_dir() {
                Err(io::Error::from_raw_os_error(libc::EISDIR))
            } else {
                Ok(())
            }
        }
        Err(error) => Err(error),
    }
}

/// Opens a new file at `path` to write; fails if anything is there, so it
/// never writes over a file.
fn create_new(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

/// Validates the text of a config file. The error names the key at fault and
/// what is allowed, but not the file.
fn parse(text: &str) -> Result<Config, String> {
    let table: toml::Table = toml::from_str(text).map_err(|error| not_toml(text, &error))?;
    let mut config = Config::default();
    for (key, value) in &table {
        match key.as_str() {
            "check_interval_hours" => config.check_interval = hours(interval_hours(value)?),
            "refresh_interval_hours" => {
                config.refresh_interval = hours(whole_number(key, value, REFRESH_HOURS)?);
            }
            "brew_path" => config.brew_path = Some(brew_path(value)?),
            "notify" => {
                config.notify = value
                    .as_bool()
                    .ok_or_else(|| format!("notify must be true or false, not {}", shown(value)))?;
            }
            "log_max_size_mb" => {
                config.log_max_size_mb = whole_number(key, value, LOG_MAX_SIZE_MB)?;
            }
            "log_keep" => config.log_keep = whole_number(key, value, LOG_KEEP)?,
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

fn whole_number(
    key: &str,
    value: &toml::Value,
    range: std::ops::RangeInclusive<u64>,
) -> Result<u64, String> {
    value
        .as_integer()
        .and_then(|number| u64::try_from(number).ok())
        .filter(|number| range.contains(number))
        .ok_or_else(|| {
            format!(
                "{key} must be a whole number from {} to {}, not {}",
                range.start(),
                range.end(),
                shown(value)
            )
        })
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

/// The reason `text` is not valid TOML: the parser's error, then
/// [`CURLY_QUOTES_LINE`] when the text the error points at holds a curly
/// quote.
fn not_toml(text: &str, error: &toml::de::Error) -> String {
    let curly = error
        .span()
        .and_then(|span| text.get(span))
        .is_some_and(|pointed| pointed.contains(CURLY_QUOTES));
    let reason = format!("not valid TOML: {}", error.to_string().trim_end());
    if curly {
        format!("{reason}\n{CURLY_QUOTES_LINE}")
    } else {
        reason
    }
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
        assert_eq!(config.refresh_interval, Duration::ZERO);
        assert_eq!(config.brew_path, None);
        assert!(config.notify);
        assert_eq!(config.log_max_size_mb, 10);
        assert_eq!(config.log_keep, 3);
    }

    #[test]
    fn an_empty_file_gives_the_defaults() {
        assert_eq!(load_text("").1, Ok(Config::default()));
    }

    #[test]
    fn every_key_is_read() {
        let config = load_text(
            "check_interval_hours = 3\nrefresh_interval_hours = 12\nbrew_path = \"/usr/local/bin/brew\"\nnotify = false\nlog_max_size_mb = 42\nlog_keep = 2\n",
        )
        .1
        .expect("valid");
        assert_eq!(
            config,
            Config {
                check_interval: Duration::from_secs(3 * 3600),
                refresh_interval: Duration::from_secs(12 * 3600),
                brew_path: Some(PathBuf::from("/usr/local/bin/brew")),
                notify: false,
                log_max_size_mb: 42,
                log_keep: 2,
                rules: Rules::default(),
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
    fn refresh_interval_validates_bounds_and_type() {
        for hours in [0, 24] {
            let config = load_text(&format!("refresh_interval_hours = {hours}"))
                .1
                .expect("valid");
            assert_eq!(config.refresh_interval, Duration::from_secs(hours * 3600));
        }
        for value in ["25", "-1", "1.5", "\"1\""] {
            let error = error_for(&format!("refresh_interval_hours = {value}"));
            assert!(
                error.ends_with(&format!(
                    "refresh_interval_hours must be a whole number from 0 to 24, not {value}"
                )),
                "{error}"
            );
        }
    }

    #[test]
    fn log_settings_validate_bounds_and_types() {
        for (key, valid, invalid, range) in [
            (
                "log_max_size_mb",
                [1, 1024],
                ["0", "1025", "-1", "\"1\"", "1.5"],
                "1 to 1024",
            ),
            (
                "log_keep",
                [0, 20],
                ["-1", "21", "-2", "\"1\"", "1.5"],
                "0 to 20",
            ),
        ] {
            for number in valid {
                let config = load_text(&format!("{key} = {number}")).1.expect("valid");
                assert_eq!(
                    if key == "log_keep" {
                        config.log_keep
                    } else {
                        config.log_max_size_mb
                    },
                    number
                );
            }
            for value in invalid {
                let error = error_for(&format!("{key} = {value}"));
                assert!(
                    error.contains(&format!("{key} must be a whole number from {range}")),
                    "{error}"
                );
            }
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
                "unknown key `check_interval`; the keys are `check_interval_hours`, `refresh_interval_hours`, `brew_path`, `notify`, `log_max_size_mb`, `log_keep`"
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

    #[test]
    fn the_template_says_what_each_key_does_and_allows() {
        assert_eq!(
            template(),
            "# Brew Manager's settings. Each key is shown at its default, commented out:\n\
             # remove the # before a key to set it. A saved change applies within a\n\
             # minute; Check Now applies it at once.\n\
             \n\
             # Hours from the start of a good check to the next check: a whole number,\n\
             # 1 to 24.\n\
             # check_interval_hours = 6\n\
             \n\
             # Hours before a check refreshes Homebrew's taps again, by running brew\n\
             # update: a whole number, 0 to 24; 0 refreshes them on every check. A check\n\
             # between refreshes may miss new versions in third-party taps.\n\
             # refresh_interval_hours = 0\n\
             \n\
             # The brew to run, as an absolute path. Left out, Brew Manager runs\n\
             # /opt/homebrew/bin/brew, else /usr/local/bin/brew.\n\
             # brew_path = \"/opt/homebrew/bin/brew\"\n\
             \n\
             # Whether to post a notification when packages become outdated.\n\
             # notify = true\n\
             \n\
             # Size in MB at which the log rolls: the log becomes brew-manager.log.1, the\n\
             # one before becomes .2, and so on. A whole number, 1 to 1024.\n\
             # log_max_size_mb = 10\n\
             \n\
             # How many rolled logs to keep beside the current one; older ones are\n\
             # removed. A whole number, 0 to 20; 0 keeps none.\n\
             # log_keep = 3\n"
        );
    }

    #[test]
    fn the_readme_shows_the_template() {
        let readme = include_str!("../README.md");
        let shown = format!("```toml\n{}```\n", template());
        assert!(
            readme.contains(&shown),
            "README.md's Config shows another template"
        );
    }

    #[test]
    fn the_template_reads_as_no_file_does() {
        let template = template();
        for line in template.lines() {
            assert!(line.is_empty() || line.starts_with('#'), "{line:?}");
        }
        assert_eq!(parse(&template), Ok(Config::default()));
    }

    #[test]
    fn the_template_with_each_key_set_gives_the_defaults() {
        let key_line = |line: &str| {
            KEYS.iter()
                .any(|key| line.starts_with(&format!("# {key} = ")))
        };
        let set: String = template()
            .lines()
            .map(|line| {
                let line = if key_line(line) { &line[2..] } else { line };
                format!("{line}\n")
            })
            .collect();
        for key in KEYS {
            let lines = set
                .lines()
                .filter(|line| line.starts_with(&format!("{key} = ")))
                .count();
            assert_eq!(lines, 1, "{key}");
        }
        assert_eq!(
            parse(&set),
            Ok(Config {
                brew_path: Some(PathBuf::from("/opt/homebrew/bin/brew")),
                ..Config::default()
            })
        );
    }

    #[test]
    fn edit_makes_a_missing_config_and_its_folders_before_it_opens_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = default_path(dir.path());
        let mut seen = None;
        let edited = edit(&path, |opened| {
            let text = std::fs::read_to_string(opened).expect("the config is made");
            seen = Some((opened.to_owned(), text));
            Ok(())
        });
        assert_eq!(edited, Ok(()));
        assert_eq!(seen, Some((path, template())));
    }

    #[test]
    fn edit_leaves_a_config_there_as_it_is() {
        let dir = tempfile::tempdir().expect("temp dir");
        for text in ["notify = false\n# mine\n", ""] {
            let path = write(&dir, text);
            let mut opened = Vec::new();
            let edited = edit(&path, |path| {
                opened.push(path.to_owned());
                Ok(())
            });
            assert_eq!(edited, Ok(()));
            assert_eq!(opened, std::slice::from_ref(&path));
            let now = std::fs::read_to_string(&path).expect("read the config");
            assert_eq!(now, text);
        }
    }

    #[test]
    fn edit_names_the_path_and_the_error_when_it_cannot_make_the_config() {
        let dir = tempfile::tempdir().expect("temp dir");
        let folder = dir.path().join("config.toml");
        std::fs::create_dir(&folder).expect("a folder at the path");
        let file = dir.path().join("a-file");
        std::fs::write(&file, "").expect("a file");
        let below_a_file = file.join("config.toml");
        for (path, error) in [
            (&folder, "Is a directory (os error 21)"),
            (&below_a_file, "Not a directory (os error 20)"),
        ] {
            let mut opened = false;
            let edited = edit(path, |_| {
                opened = true;
                Ok(())
            });
            assert_eq!(edited, Err(format!("{}: {error}", path.display())));
            assert!(!opened, "the opener ran for {}", path.display());
        }
    }

    #[test]
    fn edit_names_the_path_when_the_opener_fails() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = write(&dir, "");
        let edited = edit(&path, |_| Err("no app opens it".to_owned()));
        assert_eq!(edited, Err(format!("{}: no app opens it", path.display())));
    }

    #[test]
    fn a_curly_quote_gets_a_last_line_that_names_it() {
        for text in [
            "brew_path = “/opt/homebrew/bin/brew”\n",
            "check_interval_hours = ‘6’\n",
        ] {
            let error = error_for(text);
            assert!(error.contains(": not valid TOML: "), "{error}");
            assert!(
                error.ends_with(&format!("\n{CURLY_QUOTES_LINE}")),
                "{error}"
            );
            assert!(!error.contains("\n\n"), "a blank line: {error}");
        }
    }

    #[test]
    fn a_curly_quote_in_a_comment_is_valid_and_gets_no_line() {
        let config = load_text("# say “hi”\nnotify = false\n").1;
        assert_eq!(config.map(|config| config.notify), Ok(false));
        let error = error_for("# say “hi”\ncheck_interval_hours = \n");
        assert!(error.contains("line 2"), "{error}");
        assert!(!error.contains(CURLY_QUOTES_LINE), "{error}");
    }
}
