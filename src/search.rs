// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Searches: the text searched for ([`Query`]); the `brew search` and
//! `brew info` commands a search runs, and what they print ([`Names`],
//! [`kind_of`], [`parse_info`]); and what a search found ([`Search`],
//! [`Results`], [`Listed`], [`Available`]).
//!
//! `brew search`, piped, prints bare names, one a line: the formulae, then a
//! blank line only when both kinds are found, then the casks. When it prints
//! one group, `brew search --formula` for the same text tells its kind.

use crate::brew::{Exited, Kind, RunError};
use serde::Deserialize;
use std::path::Path;
use std::process::Command;

/// The most packages of each kind a search describes and lists; it counts
/// the rest.
pub const KEPT: usize = 100;

/// The text of a search: what was typed, trimmed, never blank.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query(String);

impl Query {
    /// The query for `text`, trimmed; none for a blank text.
    pub fn new(text: &str) -> Option<Self> {
        let text = text.trim();
        (!text.is_empty()).then(|| Self(text.to_owned()))
    }

    pub fn text(&self) -> &str {
        &self.0
    }

    /// `brew search -- TEXT`: the search, as the log names it.
    pub fn search_text(&self) -> String {
        format!("brew search -- {}", self.0)
    }

    /// `brew search --formula -- TEXT`: the kind check, as its failure names
    /// it.
    fn kind_text(&self) -> String {
        format!("brew search --formula -- {}", self.0)
    }

    /// Whether `name` is what the text names: the text, ignoring ASCII case,
    /// or a tap's full name (`user/tap/name`) whose last part is.
    fn names(&self, name: &str) -> bool {
        let last = name.rsplit('/').next().unwrap_or(name);
        last.eq_ignore_ascii_case(&self.0) || name.eq_ignore_ascii_case(&self.0)
    }
}

/// `<brew> search -- TEXT`, the text one argument, with
/// `HOMEBREW_NO_AUTO_UPDATE=1`: the names of the formulae and casks that
/// match. `--` keeps a text that starts with `-` from being read as an
/// option.
pub fn search_command(brew: &Path, query: &Query) -> Command {
    no_auto_update(brew, ["search", "--", query.text()])
}

/// `<brew> search --formula -- TEXT`, with `HOMEBREW_NO_AUTO_UPDATE=1`: the
/// formulae alone, which tells the kind of one group of names.
pub fn kind_command(brew: &Path, query: &Query) -> Command {
    no_auto_update(brew, ["search", "--formula", "--", query.text()])
}

/// `<brew> info --json=v2 --formula|--cask NAMES`, with
/// `HOMEBREW_NO_AUTO_UPDATE=1`: what the packages are. Each name is read as
/// of `kind`, so a formula alias that is also a cask's token stays the cask.
pub fn info_command(brew: &Path, kind: Kind, names: &[String]) -> Command {
    let mut command = no_auto_update(brew, ["info", "--json=v2", kind.option()]);
    command.args(names);
    command
}

fn no_auto_update<'a>(brew: &Path, args: impl IntoIterator<Item = &'a str>) -> Command {
    let mut command = Command::new(brew);
    command.args(args).env("HOMEBREW_NO_AUTO_UPDATE", "1");
    command
}

/// The names `brew search` printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Names {
    /// Two groups: the formulae, then the casks.
    Both {
        formulae: Vec<String>,
        casks: Vec<String>,
    },
    /// One group, all of one kind, which [`kind_of`] tells.
    OneKind(Vec<String>),
}

/// The names in `brew search`'s piped output: one a line, in groups split
/// by a blank line; blank lines at the end say nothing. A line that holds
/// whitespace or starts with `-`, and a third group, fail, naming the line,
/// so a change in brew's format shows rather than misleads.
pub fn parse_names(stdout: &str) -> Result<Names, String> {
    let lines: Vec<&str> = stdout.lines().collect();
    let end = lines
        .iter()
        .rposition(|line| !line.is_empty())
        .map_or(0, |last| last + 1);
    let mut first = Vec::new();
    let mut second: Option<Vec<String>> = None;
    for (at, line) in lines[..end].iter().enumerate() {
        let number = at + 1;
        if line.is_empty() {
            if second.is_some() {
                return Err(format!(
                    "line {number}: a second blank line, which starts a third group of names"
                ));
            }
            second = Some(Vec::new());
        } else if line.contains(char::is_whitespace) || line.starts_with('-') {
            return Err(format!("line {number}: {line:?} is not a package name"));
        } else {
            second
                .as_mut()
                .unwrap_or(&mut first)
                .push((*line).to_owned());
        }
    }
    Ok(match second {
        Some(casks) => Names::Both {
            formulae: first,
            casks,
        },
        None => Names::OneKind(first),
    })
}

/// The kind of `names`, the one group `brew search` printed for `query`,
/// from how `brew search --formula` for the same text `exited`: status 0
/// and the same names, formulae; status 1 and nothing on stdout, casks.
/// Anything else fails, naming what brew printed.
pub fn kind_of(names: &[String], query: &Query, exited: &Exited) -> Result<Kind, String> {
    let command = query.kind_text();
    let stdout = String::from_utf8_lossy(&exited.stdout);
    match exited.status.code() {
        Some(0) => {
            let mut listed: Vec<&str> = stdout.lines().filter(|line| !line.is_empty()).collect();
            let mut searched: Vec<&str> = names.iter().map(String::as_str).collect();
            listed.sort_unstable();
            searched.sort_unstable();
            if listed == searched {
                return Ok(Kind::Formula);
            }
            let missing = searched.iter().find(|name| !listed.contains(name));
            let extra = listed.iter().find(|name| !searched.contains(name));
            Err(match (missing, extra) {
                (Some(name), _) => {
                    format!(
                        "{command} does not list {name}, so the kind of what it found is unknown"
                    )
                }
                (None, Some(name)) => format!(
                    "{command} lists {name}, which brew search did not, so the kind of what it \
                     found is unknown"
                ),
                (None, None) => format!(
                    "{command} lists {} names where brew search listed {}, so the kind of what \
                     it found is unknown",
                    listed.len(),
                    searched.len()
                ),
            })
        }
        Some(1) if stdout.trim().is_empty() => Ok(Kind::Cask),
        Some(1) => Err(format!(
            "{command} exited with status 1 but printed {:?}",
            stdout.lines().next().unwrap_or_default()
        )),
        _ => Err(format!(
            "{command} failed: {}",
            RunError::Exit {
                status: exited.status,
                stderr: exited.stderr.clone(),
            }
        )),
    }
}

/// Of all `names` of one kind that brew listed for `query`, the ones to
/// describe and list, and the count of all: a name the text names
/// ([`Query`]) first, the rest in brew's order, so a regular expression
/// (`/…/`), which names no package, keeps it; then the first [`KEPT`].
pub fn kept(mut names: Vec<String>, query: &Query) -> (Vec<String>, usize) {
    let count = names.len();
    // A stable sort, so the rest keep brew's order.
    names.sort_by_key(|name| !query.names(name));
    names.truncate(KEPT);
    (names, count)
}

/// A package a search found, as `brew info --json=v2` describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Available {
    pub kind: Kind,
    /// The formula's full name or the cask's full token: what
    /// `brew install` takes.
    pub name: String,
    /// A formula's stable version, or a cask's version; empty when brew
    /// gives none.
    pub version: String,
    /// The description, a cask's display names first in brackets, as
    /// `brew desc` prints them: "(Mozilla Firefox) Web browser". Empty when
    /// brew has neither.
    pub description: String,
    pub installed: bool,
    pub disabled: bool,
    pub deprecated: bool,
}

/// What `brew info --json=v2` prints. Each field read must be there, even
/// when it may be null, so a field brew renames shows as missing.
#[derive(Deserialize)]
struct Info {
    formulae: Vec<FormulaInfo>,
    casks: Vec<CaskInfo>,
}

#[derive(Deserialize)]
struct FormulaInfo {
    full_name: String,
    #[serde(deserialize_with = "Option::deserialize")]
    desc: Option<String>,
    versions: Versions,
    /// The versions installed; empty when none is.
    installed: Vec<serde::de::IgnoredAny>,
    deprecated: bool,
    disabled: bool,
}

#[derive(Deserialize)]
struct Versions {
    #[serde(deserialize_with = "Option::deserialize")]
    stable: Option<String>,
}

#[derive(Deserialize)]
struct CaskInfo {
    full_token: String,
    /// The display names.
    name: Vec<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    desc: Option<String>,
    version: String,
    /// The version installed, if one is.
    #[serde(deserialize_with = "Option::deserialize")]
    installed: Option<String>,
    deprecated: bool,
    disabled: bool,
}

impl FormulaInfo {
    fn available(self) -> Available {
        Available {
            kind: Kind::Formula,
            name: self.full_name,
            version: self.versions.stable.unwrap_or_default(),
            description: self.desc.unwrap_or_default(),
            installed: !self.installed.is_empty(),
            disabled: self.disabled,
            deprecated: self.deprecated,
        }
    }
}

impl CaskInfo {
    fn available(self) -> Available {
        let names = self.name.join(", ");
        let description = match (names.is_empty(), self.desc) {
            (true, desc) => desc.unwrap_or_default(),
            (false, Some(desc)) => format!("({names}) {desc}"),
            (false, None) => format!("({names})"),
        };
        Available {
            kind: Kind::Cask,
            name: self.full_token,
            version: self.version,
            description,
            installed: self.installed.is_some(),
            disabled: self.disabled,
            deprecated: self.deprecated,
        }
    }
}

/// The packages of `kind` that `brew info --json=v2` described in `json`, in
/// its order. Fields brew-manager does not read are ignored; a missing one
/// is named, and text that is not JSON fails with serde's line and column.
pub fn parse_info(json: &str, kind: Kind) -> Result<Vec<Available>, String> {
    let info: Info = serde_json::from_str(json).map_err(|error| error.to_string())?;
    Ok(match kind {
        Kind::Formula => info
            .formulae
            .into_iter()
            .map(FormulaInfo::available)
            .collect(),
        Kind::Cask => info.casks.into_iter().map(CaskInfo::available).collect(),
    })
}

/// What a search found of one kind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listed {
    /// How many `brew search` listed.
    pub count: usize,
    /// The ones [`kept`], as `brew info` described them, in its order: an
    /// alias brew search listed shows as the package it names.
    pub packages: Vec<Available>,
}

/// What a search found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Results {
    pub formulae: Listed,
    pub casks: Listed,
}

impl Results {
    /// How many of each kind `brew search` listed, as the log says it: "6
    /// formulae, 16 casks", "1 formula, 1 cask".
    pub fn summary(&self) -> String {
        let count = |count: usize, one: &str, many: &str| {
            format!("{count} {}", if count == 1 { one } else { many })
        };
        format!(
            "{}, {}",
            count(self.formulae.count, "formula", "formulae"),
            count(self.casks.count, "cask", "casks")
        )
    }
}

/// A search, and what it found or why it failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    pub query: Query,
    pub result: Result<Results, String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::process::ExitStatusExt;
    use std::path::PathBuf;
    use std::process::ExitStatus;

    fn fixture(name: &str) -> String {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn query(text: &str) -> Query {
        Query::new(text).expect("a query")
    }

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn args(command: &Command) -> Vec<&OsStr> {
        command.get_args().collect()
    }

    fn envs(command: &Command) -> Vec<(&OsStr, Option<&OsStr>)> {
        command.get_envs().collect()
    }

    const BREW: &str = "/opt/homebrew/bin/brew";

    #[test]
    fn a_blank_text_is_no_query() {
        assert_eq!(Query::new(""), None);
        assert_eq!(Query::new(" \t\n "), None);
        assert_eq!(
            Query::new("  fire \n").map(|q| q.text().to_owned()),
            Some("fire".to_owned())
        );
    }

    #[test]
    fn the_search_takes_the_text_as_one_argument_after_double_dash() {
        let no_auto_update = [(OsStr::new("HOMEBREW_NO_AUTO_UPDATE"), Some(OsStr::new("1")))];
        let command = search_command(Path::new(BREW), &query("fire fox"));
        assert_eq!(command.get_program(), BREW);
        assert_eq!(args(&command), ["search", "--", "fire fox"]);
        assert_eq!(envs(&command), no_auto_update);
        let command = kind_command(Path::new(BREW), &query("-x"));
        assert_eq!(command.get_program(), BREW);
        assert_eq!(args(&command), ["search", "--formula", "--", "-x"]);
        assert_eq!(envs(&command), no_auto_update);
    }

    #[test]
    fn info_names_the_kind_and_the_packages() {
        let no_auto_update = [(OsStr::new("HOMEBREW_NO_AUTO_UPDATE"), Some(OsStr::new("1")))];
        let command = info_command(Path::new(BREW), Kind::Formula, &strings(&["go", "gh"]));
        assert_eq!(command.get_program(), BREW);
        assert_eq!(
            args(&command),
            ["info", "--json=v2", "--formula", "go", "gh"]
        );
        assert_eq!(envs(&command), no_auto_update);
        let command = info_command(Path::new(BREW), Kind::Cask, &strings(&["dash"]));
        assert_eq!(args(&command), ["info", "--json=v2", "--cask", "dash"]);
        assert_eq!(envs(&command), no_auto_update);
    }

    #[test]
    fn the_texts_name_the_commands() {
        let query = query("fire");
        assert_eq!(query.search_text(), "brew search -- fire");
        assert_eq!(query.kind_text(), "brew search --formula -- fire");
    }

    #[test]
    fn two_groups_give_formulae_and_casks() {
        let Ok(Names::Both { formulae, casks }) = parse_names(&fixture("search-fire.txt")) else {
            panic!("not two groups");
        };
        assert_eq!(
            formulae,
            [
                "arrayfire",
                "firebase-cli",
                "firefly",
                "firefoxpwa",
                "fuego-firestore",
                "nifi-registry"
            ]
        );
        assert_eq!(casks.len(), 16);
        assert_eq!(casks.first().map(String::as_str), Some("firealpaca"));
        assert_eq!(casks.last().map(String::as_str), Some("spitfire-audio"));
    }

    #[test]
    fn one_group_gives_names_of_a_kind_still_to_be_told() {
        assert_eq!(
            parse_names(&fixture("search-wget.txt")),
            Ok(Names::OneKind(strings(&["wget", "wget2", "wgetpaste"])))
        );
    }

    #[test]
    fn blank_lines_at_the_end_say_nothing() {
        assert_eq!(
            parse_names("a\nb\n\n\n"),
            Ok(Names::OneKind(strings(&["a", "b"])))
        );
        assert_eq!(
            parse_names("a\n\nb\n\n"),
            Ok(Names::Both {
                formulae: strings(&["a"]),
                casks: strings(&["b"]),
            })
        );
        assert_eq!(parse_names(""), Ok(Names::OneKind(Vec::new())));
    }

    #[test]
    fn a_line_that_is_not_a_name_fails_naming_it() {
        assert_eq!(
            parse_names("==> Formulae\nwget\n"),
            Err("line 1: \"==> Formulae\" is not a package name".to_owned())
        );
        assert_eq!(
            parse_names("wget\n\nfirefox\tx\n"),
            Err("line 3: \"firefox\\tx\" is not a package name".to_owned())
        );
        assert_eq!(
            parse_names("wget\n--cask\n"),
            Err("line 2: \"--cask\" is not a package name".to_owned())
        );
    }

    #[test]
    fn a_third_group_fails_naming_its_line() {
        assert_eq!(
            parse_names("a\n\nb\n\nc\n"),
            Err("line 4: a second blank line, which starts a third group of names".to_owned())
        );
    }

    fn exited(code: i32, stdout: &str, stderr: &[&str]) -> Exited {
        Exited {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: strings(stderr),
        }
    }

    #[test]
    fn the_same_names_are_formulae_and_nothing_with_status_1_casks() {
        let names = strings(&["wget", "wget2", "wgetpaste"]);
        let query = query("wget");
        let same = exited(0, "wget\nwget2\nwgetpaste\n", &[]);
        assert_eq!(kind_of(&names, &query, &same), Ok(Kind::Formula));
        let reordered = exited(0, "wgetpaste\nwget\nwget2\n", &[]);
        assert_eq!(kind_of(&names, &query, &reordered), Ok(Kind::Formula));
        let none = exited(1, "", &["Error: No formulae or casks found for \"wget\"."]);
        assert_eq!(kind_of(&names, &query, &none), Ok(Kind::Cask));
    }

    #[test]
    fn other_names_or_other_output_fail_naming_them() {
        let names = strings(&["wget", "wget2"]);
        let query = query("wget");
        assert_eq!(
            kind_of(&names, &query, &exited(0, "wget\nwgetx\n", &[])),
            Err(
                "brew search --formula -- wget does not list wget2, so the kind of what it \
                 found is unknown"
                    .to_owned()
            )
        );
        assert_eq!(
            kind_of(&names, &query, &exited(0, "wget\n", &[])),
            Err(
                "brew search --formula -- wget does not list wget2, so the kind of what it \
                 found is unknown"
                    .to_owned()
            )
        );
        assert_eq!(
            kind_of(&names, &query, &exited(0, "wget\nwget2\nwgetx\n", &[])),
            Err(
                "brew search --formula -- wget lists wgetx, which brew search did not, so the \
                 kind of what it found is unknown"
                    .to_owned()
            )
        );
        assert_eq!(
            kind_of(&names, &query, &exited(0, "wget\nwget2\nwget\n", &[])),
            Err(
                "brew search --formula -- wget lists 3 names where brew search listed 2, so \
                 the kind of what it found is unknown"
                    .to_owned()
            )
        );
        assert_eq!(
            kind_of(&names, &query, &exited(1, "wget\n", &[])),
            Err(
                "brew search --formula -- wget exited with status 1 but printed \"wget\""
                    .to_owned()
            )
        );
        assert_eq!(
            kind_of(&names, &query, &exited(2, "", &["Error: Invalid usage"])),
            Err(
                "brew search --formula -- wget failed: brew exited with status 2\n\
                 Error: Invalid usage"
                    .to_owned()
            )
        );
    }

    /// The formulae of `search-go.txt`: "go" is the 81st of 248.
    fn go_formulae() -> Vec<String> {
        let Ok(Names::Both { formulae, .. }) = parse_names(&fixture("search-go.txt")) else {
            panic!("not two groups");
        };
        formulae
    }

    #[test]
    fn a_name_the_text_names_comes_first_and_the_rest_keep_brews_order() {
        let formulae = go_formulae();
        assert_eq!(formulae.len(), 248);
        assert_eq!(formulae[80], "go");
        let (kept, count) = kept(formulae.clone(), &query("go"));
        assert_eq!(count, 248);
        assert_eq!(kept.len(), KEPT);
        assert_eq!(kept[0], "go");
        let others: Vec<&String> = formulae.iter().filter(|name| *name != "go").collect();
        assert_eq!(kept[1..].iter().collect::<Vec<_>>(), others[..KEPT - 1]);
    }

    #[test]
    fn a_regular_expression_keeps_brews_order() {
        let formulae = go_formulae();
        let (kept, count) = kept(formulae.clone(), &query("/go/"));
        assert_eq!(count, 248);
        assert_eq!(kept, formulae[..KEPT]);
    }

    #[test]
    fn a_name_is_named_ignoring_case_or_by_its_last_part() {
        let names = strings(&["gox", "user/tap/go", "go-x", "Go"]);
        let (shown, count) = kept(names, &query("GO"));
        assert_eq!(count, 4);
        assert_eq!(shown, ["user/tap/go", "Go", "gox", "go-x"]);
        let names = strings(&["go", "user/tap/go"]);
        let (shown, _) = kept(names, &query("User/Tap/Go"));
        assert_eq!(
            shown,
            ["user/tap/go", "go"],
            "a full name names its package"
        );
    }

    #[test]
    fn the_cap_keeps_100_and_counts_all() {
        let names: Vec<String> = (0..250).map(|n| format!("p{n}")).collect();
        let (shown, count) = kept(names.clone(), &query("x"));
        assert_eq!(count, 250);
        assert_eq!(shown, names[..100]);
        let (shown, count) = kept(names[..3].to_vec(), &query("x"));
        assert_eq!((shown.len(), count), (3, 3));
    }

    fn available(
        kind: Kind,
        name: &str,
        version: &str,
        description: &str,
        flags: (bool, bool, bool),
    ) -> Available {
        let (installed, disabled, deprecated) = flags;
        Available {
            kind,
            name: name.to_owned(),
            version: version.to_owned(),
            description: description.to_owned(),
            installed,
            disabled,
            deprecated,
        }
    }

    const NONE: (bool, bool, bool) = (false, false, false);

    #[test]
    fn this_macs_info_gives_each_formula_its_row() {
        assert_eq!(
            parse_info(&fixture("info-found.json"), Kind::Formula),
            Ok(vec![
                available(
                    Kind::Formula,
                    "arrayfire",
                    "3.10.1",
                    "General purpose GPU library",
                    NONE
                ),
                available(
                    Kind::Formula,
                    "gh",
                    "2.106.1",
                    "GitHub command-line tool",
                    (true, false, false)
                ),
                available(
                    Kind::Formula,
                    "go",
                    "1.27.5",
                    "Open source programming language to build simple/reliable/efficient \
                     software",
                    NONE
                ),
            ])
        );
    }

    #[test]
    fn this_macs_info_gives_each_cask_its_row_names_first() {
        assert_eq!(
            parse_info(&fixture("info-found.json"), Kind::Cask),
            Ok(vec![
                available(
                    Kind::Cask,
                    "firefox",
                    "162.0",
                    "(Mozilla Firefox) Web browser",
                    NONE
                ),
                available(
                    Kind::Cask,
                    "firefox@nightly",
                    "164.0a1,2026-12-09-08-51-51",
                    "(Mozilla Firefox Nightly) Web browser",
                    NONE
                ),
                available(
                    Kind::Cask,
                    "claude",
                    "18.57950.1,26d9be8bf6768a2be5278b66ded4d120ac7240a7",
                    "(Claude) Anthropic's official Claude AI desktop app",
                    (true, false, false)
                ),
                available(
                    Kind::Cask,
                    "firebase-admin",
                    "1.0.1",
                    "(Firebase Admin) Admin user interface for Firebase",
                    (false, true, true)
                ),
                available(
                    Kind::Cask,
                    "firefly-shimmer",
                    "2.2.2",
                    "(Firefly Shimmer) Official wallet for IOTA",
                    (false, false, true)
                ),
            ])
        );
    }

    /// `brew info --json=v2` output holding the formula hello and the cask
    /// dash, `formula` and `cask` adding fields to each.
    fn info(formula: &str, cask: &str) -> String {
        format!(
            r#"{{"formulae": [{{"full_name": "hello", {formula} "versions": {{"stable": "2.12.3"}},
                "installed": [], "deprecated": false, "disabled": false}}],
               "casks": [{{"full_token": "dash", {cask} "version": "7.4.6",
                "installed": null, "deprecated": false, "disabled": false}}]}}"#
        )
    }

    #[test]
    fn a_null_desc_is_no_description() {
        let json = info(r#""desc": null,"#, r#""name": ["Dash"], "desc": null,"#);
        let formula = parse_info(&json, Kind::Formula).expect("it parses");
        assert_eq!(formula[0].description, "");
        let cask = parse_info(&json, Kind::Cask).expect("it parses");
        assert_eq!(cask[0].description, "(Dash)");
        let json = info(r#""desc": "x","#, r#""name": [], "desc": "API docs","#);
        let cask = parse_info(&json, Kind::Cask).expect("it parses");
        assert_eq!(cask[0].description, "API docs");
        let json = info(
            r#""desc": "x","#,
            r#""name": ["Dash", "Kapeli Dash"], "desc": "API docs","#,
        );
        let cask = parse_info(&json, Kind::Cask).expect("it parses");
        assert_eq!(cask[0].description, "(Dash, Kapeli Dash) API docs");
    }

    #[test]
    fn a_formula_with_no_stable_version_shows_none() {
        let json = info(r#""desc": "x","#, r#""name": [], "desc": "y","#)
            .replace(r#""stable": "2.12.3""#, r#""stable": null"#);
        let formula = parse_info(&json, Kind::Formula).expect("it parses");
        assert_eq!(formula[0].version, "");
    }

    #[test]
    fn a_formulas_flags_are_its_own() {
        let json = info(r#""desc": "x","#, r#""name": [], "desc": "y","#);
        let deprecated = json.replacen(r#""deprecated": false"#, r#""deprecated": true"#, 1);
        let formula = parse_info(&deprecated, Kind::Formula).expect("it parses");
        assert_eq!((formula[0].deprecated, formula[0].disabled), (true, false));
        let disabled = json.replacen(r#""disabled": false"#, r#""disabled": true"#, 1);
        let formula = parse_info(&disabled, Kind::Formula).expect("it parses");
        assert_eq!((formula[0].deprecated, formula[0].disabled), (false, true));
    }

    #[test]
    fn unknown_fields_are_ignored_and_a_missing_one_is_named() {
        let json = info(
            r#""desc": "x", "tap": "homebrew/core","#,
            r#""name": [], "desc": "y","#,
        );
        assert!(parse_info(&json, Kind::Formula).is_ok());
        let whole = info(r#""desc": "x","#, r#""name": [], "desc": "y","#);
        let missing = [
            ("desc", info("", r#""name": [], "desc": "y","#)),
            ("stable", whole.replace(r#""stable": "2.12.3""#, "")),
            ("desc", info(r#""desc": "x","#, r#""name": [],"#)),
            ("installed", whole.replace(r#""installed": null, "#, "")),
        ];
        for (field, json) in missing {
            let error = parse_info(&json, Kind::Formula).expect_err(field);
            let named = format!("missing field `{field}` at line ");
            assert!(error.starts_with(&named), "{field}: {error}");
        }
    }

    #[test]
    fn text_that_is_not_json_fails_with_line_and_column() {
        assert_eq!(
            parse_info("Error: No available formula", Kind::Formula),
            Err("expected value at line 1 column 1".to_owned())
        );
    }

    fn results(formulae: usize, casks: usize) -> Results {
        Results {
            formulae: Listed {
                count: formulae,
                packages: Vec::new(),
            },
            casks: Listed {
                count: casks,
                packages: Vec::new(),
            },
        }
    }

    #[test]
    fn the_summary_counts_each_kind() {
        assert_eq!(results(6, 16).summary(), "6 formulae, 16 casks");
        assert_eq!(results(1, 1).summary(), "1 formula, 1 cask");
        assert_eq!(results(0, 0).summary(), "0 formulae, 0 casks");
    }
}
