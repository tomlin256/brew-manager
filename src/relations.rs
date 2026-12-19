// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Which outdated packages need which, from what `brew info --json=v2
//! --installed` prints: each outdated package's direct dependencies that are
//! outdated too. A formula's are its `dependencies`, those of the version brew
//! would upgrade to; a cask's are its `depends_on.formula` and
//! `depends_on.cask`.
//!
//! These are relations, not a forecast of `brew upgrade`: brew upgrades a
//! dependency only when the installed one is older than the new version was
//! built against.

use crate::brew::{Kind, Package};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::process::Command;

/// A package, by its kind and its name as `brew outdated` gives it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, Deserialize)]
pub struct Key {
    pub kind: Kind,
    pub name: String,
}

impl Key {
    pub fn new(kind: Kind, name: &str) -> Self {
        Self {
            kind,
            name: name.to_owned(),
        }
    }

    pub fn of(package: &Package) -> Self {
        Self::new(package.kind, &package.name)
    }
}

/// Each outdated package's outdated direct dependencies.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Relations {
    needs: BTreeMap<Key, BTreeSet<Key>>,
    /// Installed packages not reported by `brew outdated`, for Show All.
    pub current: BTreeMap<Key, String>,
}

impl Relations {
    /// The outdated packages that `key` depends on directly, by kind, then
    /// name.
    pub fn needs(&self, key: &Key) -> Vec<&Key> {
        self.needs.get(key).into_iter().flatten().collect()
    }

    /// The outdated packages that depend directly on `key`, by kind, then
    /// name.
    pub fn used_by(&self, key: &Key) -> Vec<&Key> {
        self.needs
            .iter()
            .filter(|(_, needs)| needs.contains(key))
            .map(|(user, _)| user)
            .collect()
    }
}

/// `<brew> info --json=v2 --installed`.
pub fn info_command(brew: &Path) -> Command {
    let mut command = Command::new(brew);
    command.args(["info", "--json=v2", "--installed"]);
    command
}

#[derive(Deserialize)]
struct Info {
    formulae: Vec<FormulaInfo>,
    casks: Vec<CaskInfo>,
}

#[derive(Deserialize)]
struct FormulaInfo {
    name: String,
    full_name: String,
    linked_keg: Option<String>,
    #[serde(default)]
    installed: Vec<Keg>,
    dependencies: Vec<String>,
}

#[derive(Deserialize)]
struct Keg {
    version: String,
}

#[derive(Deserialize)]
struct CaskInfo {
    token: String,
    full_token: String,
    installed: Option<String>,
    depends_on: DependsOn,
}

/// A cask's `depends_on`; keys other than these two (`macos`, `arch` …)
/// name no package.
#[derive(Deserialize)]
struct DependsOn {
    #[serde(default)]
    formula: Vec<String>,
    #[serde(default)]
    cask: Vec<String>,
}

/// The relations among `outdated`, from `json`, what `brew info --json=v2
/// --installed` printed. A package is matched by its name or its full name
/// (`user/tap/name` for a tap's). Unknown fields are ignored; a missing one,
/// or an outdated package that `json` does not list, is an error naming it.
pub fn parse(json: &str, outdated: &[Package]) -> Result<Relations, String> {
    let info: Info = serde_json::from_str(json)
        .map_err(|error| format!("brew info printed output that does not parse: {error}"))?;
    let wanted: HashMap<(Kind, &str), Key> = outdated
        .iter()
        .map(|package| ((package.kind, package.name.as_str()), Key::of(package)))
        .collect();
    // Every name, short or full, of every outdated package `json` lists, and
    // the names each of them depends on.
    let mut names: HashMap<(Kind, &str), &Key> = HashMap::new();
    let mut deps: Vec<(&Key, Vec<(Kind, &str)>)> = Vec::new();
    let mut relations = Relations::default();
    for formula in &info.formulae {
        let both = [formula.name.as_str(), formula.full_name.as_str()];
        let Some(key) = both
            .iter()
            .find_map(|name| wanted.get(&(Kind::Formula, *name)))
        else {
            let version = formula
                .linked_keg
                .as_ref()
                .or_else(|| formula.installed.last().map(|keg| &keg.version));
            relations.current.insert(
                Key::new(Kind::Formula, &formula.full_name),
                version.cloned().unwrap_or_default(),
            );
            continue;
        };
        for name in both {
            names.insert((Kind::Formula, name), key);
        }
        let on = formula
            .dependencies
            .iter()
            .map(|name| (Kind::Formula, name.as_str()));
        deps.push((key, on.collect()));
    }
    for cask in &info.casks {
        let both = [cask.token.as_str(), cask.full_token.as_str()];
        let Some(key) = both
            .iter()
            .find_map(|name| wanted.get(&(Kind::Cask, *name)))
        else {
            // `brew outdated` uses a cask's token, but a formula's full name.
            relations.current.insert(
                Key::new(Kind::Cask, &cask.token),
                cask.installed.clone().unwrap_or_default(),
            );
            continue;
        };
        for name in both {
            names.insert((Kind::Cask, name), key);
        }
        let formulae = cask
            .depends_on
            .formula
            .iter()
            .map(|name| (Kind::Formula, name.as_str()));
        let casks = cask
            .depends_on
            .cask
            .iter()
            .map(|name| (Kind::Cask, name.as_str()));
        deps.push((key, formulae.chain(casks).collect()));
    }
    let listed: HashSet<&Key> = names.values().copied().collect();
    if let Some(missing) = outdated
        .iter()
        .find(|package| !listed.contains(&Key::of(package)))
    {
        let kind = match missing.kind {
            Kind::Formula => "formula",
            Kind::Cask => "cask",
        };
        return Err(format!(
            "brew info does not list the {kind} {}, which brew outdated lists",
            missing.name
        ));
    }
    for (key, on) in deps {
        let needs: BTreeSet<Key> = on
            .iter()
            .filter_map(|name| names.get(name))
            .map(|need| (*need).clone())
            .collect();
        if !needs.is_empty() {
            relations.needs.insert(key.clone(), needs);
        }
    }
    Ok(relations)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/info-installed.json");
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn outdated(names: &[(Kind, &str)]) -> Vec<Package> {
        names
            .iter()
            .map(|(kind, name)| Package {
                name: (*name).to_owned(),
                kind: *kind,
                installed_version: "1".to_owned(),
                current_version: "2".to_owned(),
                pinned: false,
            })
            .collect()
    }

    fn formula(name: &str) -> Key {
        Key::new(Kind::Formula, name)
    }

    fn names(keys: Vec<&Key>) -> Vec<&str> {
        keys.into_iter().map(|key| key.name.as_str()).collect()
    }

    const F: Kind = Kind::Formula;

    #[test]
    fn a_formula_needs_its_outdated_dependencies() {
        let packages = outdated(&[(F, "zstd"), (F, "lz4"), (F, "xz")]);
        let relations = parse(&fixture(), &packages).expect("parses");
        assert_eq!(names(relations.needs(&formula("zstd"))), ["lz4", "xz"]);
        assert!(relations.needs(&formula("lz4")).is_empty());
    }

    #[test]
    fn a_dependency_that_is_not_outdated_is_no_relation() {
        let packages = outdated(&[(F, "zstd"), (F, "lz4")]);
        let relations = parse(&fixture(), &packages).expect("parses");
        assert_eq!(names(relations.needs(&formula("zstd"))), ["lz4"]);
    }

    #[test]
    fn used_by_is_the_other_way_round() {
        let packages = outdated(&[(F, "zstd"), (F, "lz4"), (F, "libtiff"), (F, "node")]);
        let relations = parse(&fixture(), &packages).expect("parses");
        assert_eq!(
            names(relations.used_by(&formula("zstd"))),
            ["libtiff", "node"]
        );
        assert_eq!(names(relations.used_by(&formula("lz4"))), ["zstd"]);
        assert!(relations.used_by(&formula("node")).is_empty());
    }

    #[test]
    fn a_tap_formula_matches_by_its_full_name() {
        // brew outdated may give a tap's formula by its full name, and a
        // dependency is listed by its full name.
        let packages = outdated(&[(F, "example/tools/ferry"), (F, "example/tools/dock")]);
        let relations = parse(&fixture(), &packages).expect("parses");
        let ferry = formula("example/tools/ferry");
        assert_eq!(names(relations.needs(&ferry)), ["example/tools/dock"]);
        let packages = outdated(&[(F, "ferry"), (F, "dock")]);
        let relations = parse(&fixture(), &packages).expect("parses");
        assert_eq!(names(relations.needs(&formula("ferry"))), ["dock"]);
    }

    #[test]
    fn a_cask_needs_the_casks_and_formulae_it_depends_on() {
        let cask = |name| Key::new(Kind::Cask, name);
        let packages = outdated(&[
            (Kind::Cask, "wine-stable"),
            (Kind::Cask, "gstreamer-runtime"),
            (Kind::Cask, "example-viewer"),
            (F, "xz"),
        ]);
        let relations = parse(&fixture(), &packages).expect("parses");
        assert_eq!(
            relations.needs(&cask("wine-stable")),
            [&cask("gstreamer-runtime")]
        );
        assert_eq!(
            relations.used_by(&cask("gstreamer-runtime")),
            [&cask("wine-stable")]
        );
        assert_eq!(relations.needs(&cask("example-viewer")), [&formula("xz")]);
        assert_eq!(relations.used_by(&formula("xz")), [&cask("example-viewer")]);
    }

    #[test]
    fn a_formula_and_a_cask_of_one_name_are_two_packages() {
        let packages = outdated(&[(Kind::Cask, "wine-stable"), (Kind::Cask, "lz4")]);
        let Err(error) = parse(&fixture(), &packages) else {
            panic!("the fixture has no cask lz4");
        };
        assert_eq!(
            error,
            "brew info does not list the cask lz4, which brew outdated lists"
        );
    }

    #[test]
    fn an_outdated_package_brew_info_does_not_list_is_named() {
        let packages = outdated(&[(F, "zstd"), (F, "wget")]);
        assert_eq!(
            parse(&fixture(), &packages),
            Err("brew info does not list the formula wget, which brew outdated lists".to_owned())
        );
    }

    #[test]
    fn nothing_outdated_still_lists_installed_names_and_versions() {
        let relations = parse(&fixture(), &[]).unwrap();
        assert!(relations.needs.is_empty());
        assert_eq!(relations.current[&formula("lz4")], "1.10.0");
        assert!(
            relations
                .current
                .contains_key(&formula("example/tools/ferry"))
        );
        assert_eq!(
            relations.current[&Key::new(Kind::Cask, "wine-stable")],
            "10.0_3"
        );
    }

    #[test]
    fn unknown_fields_are_ignored_and_a_missing_one_is_named() {
        let json = r#"{"formulae": [{"name": "a", "full_name": "a", "dependencies": ["b"],
            "extra": 1}], "casks": [], "more": true}"#;
        let packages = outdated(&[(F, "a")]);
        assert_eq!(parse(json, &packages), Ok(Relations::default()));
        let json = r#"{"formulae": [{"name": "a", "full_name": "a"}], "casks": []}"#;
        let error = parse(json, &packages).expect_err("no dependencies");
        assert!(
            error.starts_with(
                "brew info printed output that does not parse: missing field `dependencies` at line "
            ),
            "{error}"
        );
    }

    #[test]
    fn text_that_is_not_json_fails_with_line_and_column() {
        assert_eq!(
            parse("Error: no", &[]),
            Err(
                "brew info printed output that does not parse: expected value at line 1 column 1"
                    .to_owned()
            )
        );
    }

    #[test]
    fn the_command_is_info_json_v2_installed() {
        let command = info_command(Path::new("/opt/homebrew/bin/brew"));
        assert_eq!(command.get_program(), "/opt/homebrew/bin/brew");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, ["info", "--json=v2", "--installed"]);
    }
}
