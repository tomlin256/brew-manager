// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The menu bar icon and the menu for a [`Status`], and the app's main menu,
//! as plain data: `src/app/` turns them into AppKit objects, and
//! `--check-once` the menu into text.
//!
//! ```text
//! 76 updates available
//! Checked 10:31                    "Checking…" while a check runs,
//!                                  "Upgrading…" while an upgrade runs,
//!                                  "Installing…" while an install runs
//! ──────────────
//! Formulae (73)                ▸   ada-url 4.0.0_1 → 4.1.1_1, …
//! Casks (3)                    ▸   claude 1.9659.2 → 18.35363.2, …
//! ──────────────
//! Upgrade…                    ⌘U   enabled after a good check for Show All
//! Install…                    ⌘I   always enabled
//! Check Now                   ⌘R
//! Open Log                    ⌘L   only while the app writes its log file
//! Settings…                   ⌘,
//! About Brew Manager…
//! Quit Brew Manager           ⌘Q
//! ```

use crate::brew::{Kind, Package};
use crate::relations::Key;
use crate::request::Verb;
use crate::status::Status;
use std::time::SystemTime;

/// The SF Symbol shown while nothing can be upgraded.
pub const SYMBOL: &str = "shippingbox";

/// The SF Symbol shown while packages can be upgraded.
pub const SYMBOL_UPDATES: &str = "shippingbox.fill";

/// Every SF Symbol the model names.
pub const SYMBOLS: [&str; 2] = [SYMBOL, SYMBOL_UPDATES];

/// The longest line of information, in characters: longer text wraps onto
/// more lines.
pub const LINE_WIDTH: usize = 80;

/// The menu bar icon: an SF Symbol, drawn as a template image, and the text
/// beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Icon {
    pub symbol: &'static str,
    /// "!" while packages can be upgraded, "?" when the last check failed,
    /// else empty.
    pub badge: &'static str,
}

/// What choosing a menu item does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Opens the window on its Upgrade tab.
    Upgrade,
    /// Opens the window on its Install tab.
    Install,
    CheckNow,
    /// Opens the log file in the app that opens `.log` files.
    OpenLog,
    /// Opens the config in a text editor, making it first if nothing is
    /// there.
    Settings,
    /// Opens the About window.
    About,
    /// Quits, asking first while an upgrade or install runs.
    Quit,
    /// Closes the window in front.
    Close,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

impl Action {
    /// Whether AppKit answers the action, through the first responder: the
    /// window in front, its focused view, and the views and window that
    /// view sits in. The app answers the rest itself, through the menu's
    /// target.
    pub fn for_first_responder(self) -> bool {
        match self {
            Self::Upgrade
            | Self::Install
            | Self::CheckNow
            | Self::OpenLog
            | Self::Settings
            | Self::About
            | Self::Quit => false,
            Self::Close
            | Self::Undo
            | Self::Redo
            | Self::Cut
            | Self::Copy
            | Self::Paste
            | Self::SelectAll => true,
        }
    }
}

/// Where the app writes its log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Log {
    /// To its log file, which Open Log opens.
    File,
    /// Elsewhere, as to a terminal or a pipe: the menu has no Open Log.
    Elsewhere,
}

/// A menu entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Separator,
    Item(Item),
}

/// A menu item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub title: String,
    /// A disabled item is information only.
    pub enabled: bool,
    pub action: Option<Action>,
    /// The key that chooses the item with ⌘; an upper-case letter adds ⇧.
    pub key: Option<char>,
    pub submenu: Option<Vec<Entry>>,
}

impl Item {
    /// A disabled line of information.
    fn info(title: String) -> Self {
        Self {
            title,
            enabled: false,
            action: None,
            key: None,
            submenu: None,
        }
    }

    fn action(title: &str, action: Action, key: char) -> Self {
        Self {
            title: title.to_owned(),
            enabled: true,
            action: Some(action),
            key: Some(key),
            submenu: None,
        }
    }

    fn about() -> Self {
        Self {
            title: "About Brew Manager…".to_owned(),
            enabled: true,
            action: Some(Action::About),
            key: None,
            submenu: None,
        }
    }

    fn submenu(title: String, entries: Vec<Entry>) -> Self {
        Self {
            title,
            enabled: true,
            action: None,
            key: None,
            submenu: Some(entries),
        }
    }
}

/// Local time, as the menu shows it.
pub trait TimeFormat {
    /// Whether `time` falls on an earlier day than `now`.
    fn is_earlier_day(&self, time: SystemTime, now: SystemTime) -> bool;
    /// `time` in the short style: the time of day, with the date before it
    /// when `with_date` is set.
    fn format(&self, time: SystemTime, with_date: bool) -> String;
}

/// The menu bar icon for `status`.
pub fn icon(status: &Status) -> Icon {
    if status.failure.is_some() {
        Icon {
            symbol: SYMBOL,
            badge: "?",
        }
    } else if status.flagged().next().is_some() {
        Icon {
            symbol: SYMBOL_UPDATES,
            badge: "!",
        }
    } else {
        Icon {
            symbol: SYMBOL,
            badge: "",
        }
    }
}

/// The menu for `status` at `now`, with Open Log when `log` is the log file.
pub fn entries(status: &Status, now: SystemTime, time: &dyn TimeFormat, log: Log) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut info = |text: &str| {
        let lines = wrap(text, LINE_WIDTH).into_iter();
        entries.extend(lines.map(|line| Entry::Item(Item::info(line))));
    };

    match (&status.failure, &status.last_good) {
        (Some(failure), _) => {
            let mut lines = failure.lines();
            info(&format!(
                "Check failed: {}",
                lines.next().unwrap_or_default()
            ));
            lines.for_each(&mut info);
        }
        (None, Some(_)) => match status.flagged().count() {
            0 => info("Up to date"),
            1 => info("1 update available"),
            count => info(&format!("{count} updates available")),
        },
        (None, None) => info("Checking…"),
    }
    let checked = |good_at: SystemTime| time.format(good_at, time.is_earlier_day(good_at, now));
    match (status.changing, &status.last_good, status.running) {
        (Some(Verb::Upgrade), _, _) => info("Upgrading…"),
        (Some(Verb::Install), _, _) => info("Installing…"),
        (None, _, true) if status.last_good.is_some() || status.failure.is_some() => {
            info("Checking…");
        }
        (None, Some(good), false) if status.failure.is_some() => {
            info(&format!("Last good check {}", checked(good.at)));
        }
        (None, Some(good), false) => info(&format!("Checked {}", checked(good.at))),
        _ => {}
    }

    entries.push(Entry::Separator);
    if let Some(good) = &status.last_good {
        let before = entries.len();
        for (kind, plural) in [(Kind::Formula, "Formulae"), (Kind::Cask, "Casks")] {
            let mut packages: Vec<&Package> = good
                .packages
                .iter()
                .filter(|p| p.kind == kind && status.rules.visible(&Key::of(p)))
                .collect();
            if packages.is_empty() {
                continue;
            }
            packages.sort_by(|a, b| a.name.cmp(&b.name));
            let rows = packages
                .iter()
                .map(|package| {
                    let mut text = row(package);
                    if status.rules.ignores(package) {
                        text.push_str(" (ignored)");
                    }
                    Entry::Item(Item::info(text))
                })
                .collect();
            let title = format!("{plural} ({})", packages.len());
            entries.push(Entry::Item(Item::submenu(title, rows)));
        }
        if entries.len() != before {
            entries.push(Entry::Separator);
        }
    }
    let mut upgrade = Item::action("Upgrade…", Action::Upgrade, 'u');
    upgrade.enabled = status.changing.is_some()
        || status.last_good.is_some()
        || !status.rules.ignored.is_empty()
        || !status.rules.automatic.is_empty();
    entries.push(Entry::Item(upgrade));
    entries.push(Entry::Item(Item::action("Install…", Action::Install, 'i')));
    entries.push(Entry::Item(Item::action(
        "Check Now",
        Action::CheckNow,
        'r',
    )));
    if log == Log::File {
        entries.push(Entry::Item(Item::action("Open Log", Action::OpenLog, 'l')));
    }
    entries.push(Entry::Item(Item::action(
        "Settings…",
        Action::Settings,
        ',',
    )));
    entries.push(Entry::Item(Item::about()));
    entries.push(Entry::Item(Item::action(
        "Quit Brew Manager",
        Action::Quit,
        'q',
    )));
    entries
}

/// The app's main menu, through which macOS sends the window in front the
/// ⌘ keys its views do not take themselves:
///
/// ```text
/// Brew Manager   About Brew Manager…
///                ──────────────
///                Settings…            ⌘,
///                ──────────────
///                Quit Brew Manager    ⌘Q
/// File           Close                ⌘W
/// Edit           Undo                 ⌘Z
///                Redo                ⇧⌘Z
///                ──────────────
///                Cut                  ⌘X
///                Copy                 ⌘C
///                Paste                ⌘V
///                Select All           ⌘A
/// ```
pub fn main_menu() -> Vec<Entry> {
    let menu = |title: &str, entries| Entry::Item(Item::submenu(title.to_owned(), entries));
    let item = |title, action, key| Entry::Item(Item::action(title, action, key));
    vec![
        menu(
            "Brew Manager",
            vec![
                Entry::Item(Item::about()),
                Entry::Separator,
                item("Settings…", Action::Settings, ','),
                Entry::Separator,
                item("Quit Brew Manager", Action::Quit, 'q'),
            ],
        ),
        menu("File", vec![item("Close", Action::Close, 'w')]),
        menu(
            "Edit",
            vec![
                item("Undo", Action::Undo, 'z'),
                item("Redo", Action::Redo, 'Z'),
                Entry::Separator,
                item("Cut", Action::Cut, 'x'),
                item("Copy", Action::Copy, 'c'),
                item("Paste", Action::Paste, 'v'),
                item("Select All", Action::SelectAll, 'a'),
            ],
        ),
    ]
}

/// A package's row: "wget 1.24.5 → 1.25.0", "(pinned)" after a pinned one,
/// each version as [`version_shown`] gives it.
fn row(package: &Package) -> String {
    let pinned = if package.pinned { " (pinned)" } else { "" };
    format!(
        "{} {} → {}{pinned}",
        package.name,
        version_shown(package.kind, &package.installed_version),
        version_shown(package.kind, &package.current_version)
    )
}

/// A version as the menu and the packages window show it: a cask's cut
/// at its first comma.
pub fn version_shown(kind: Kind, version: &str) -> &str {
    match kind {
        Kind::Cask => version.split(',').next().unwrap_or(version),
        Kind::Formula => version,
    }
}

/// `text` as lines of at most `width` characters. Text that fits stays as it
/// is; longer text breaks at runs of spaces, and a word longer than `width`
/// breaks where the line ends.
fn wrap(text: &str, width: usize) -> Vec<String> {
    if text.chars().count() <= width {
        return vec![text.to_owned()];
    }
    let mut lines = Vec::new();
    let mut line: Vec<char> = Vec::new();
    for word in text.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        loop {
            let gap = usize::from(!line.is_empty());
            if line.len() + gap + word.len() <= width {
                if gap == 1 {
                    line.push(' ');
                }
                line.append(&mut word);
                break;
            }
            if !line.is_empty() {
                lines.push(line.drain(..).collect());
                continue;
            }
            let rest = word.split_off(width);
            lines.push(word.iter().collect());
            word = rest;
        }
    }
    if !line.is_empty() {
        lines.push(line.iter().collect());
    }
    lines
}

/// The menu as text, for `--check-once`: each line of information, with a
/// submenu's rows indented under its title. Separators and actions are left
/// out.
pub fn to_text(entries: &[Entry]) -> String {
    let mut text = String::new();
    write_text(entries, 0, &mut text);
    text
}

fn write_text(entries: &[Entry], depth: usize, text: &mut String) {
    for entry in entries {
        let Entry::Item(item) = entry else { continue };
        if item.action.is_some() {
            continue;
        }
        text.push_str(&"  ".repeat(depth));
        text.push_str(&item.title);
        text.push('\n');
        if let Some(submenu) = &item.submenu {
            write_text(submenu, depth + 1, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relations::Relations;
    use crate::status::GoodCheck;
    use std::time::Duration;

    const DAY: u64 = 86_400;

    /// Days count from the epoch in UTC; times show as "h:mm" from the start
    /// of their day, after "day N, " when the date is asked for.
    struct FakeTime;

    impl TimeFormat for FakeTime {
        fn is_earlier_day(&self, time: SystemTime, now: SystemTime) -> bool {
            day(time) < day(now)
        }

        fn format(&self, time: SystemTime, with_date: bool) -> String {
            let secs = secs(time) % DAY;
            let clock = format!("{}:{:02}", secs / 3600, secs % 3600 / 60);
            if with_date {
                format!("day {}, {clock}", day(time))
            } else {
                clock
            }
        }
    }

    fn secs(time: SystemTime) -> u64 {
        time.duration_since(SystemTime::UNIX_EPOCH)
            .expect("after the epoch")
            .as_secs()
    }

    fn day(time: SystemTime) -> u64 {
        secs(time) / DAY
    }

    /// Day 20000 at `h:m`.
    fn at(h: u64, m: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(20_000 * DAY + h * 3600 + m * 60)
    }

    fn package(name: &str, kind: Kind, installed: &str, current: &str, pinned: bool) -> Package {
        Package {
            name: name.to_owned(),
            kind,
            installed_version: installed.to_owned(),
            current_version: current.to_owned(),
            pinned,
        }
    }

    fn good(packages: Vec<Package>, at: SystemTime) -> Status {
        Status {
            rules: Default::default(),
            last_good: Some(GoodCheck {
                at,
                packages,
                relations: Ok(Relations::default()),
            }),
            failure: None,
            running: false,
            changing: None,
        }
    }

    fn mixed() -> Vec<Package> {
        vec![
            package("wget", Kind::Formula, "1.24.5", "1.25.0", true),
            package("ada-url", Kind::Formula, "4.0.0_1", "4.1.1_1", false),
            package(
                "docker-desktop",
                Kind::Cask,
                "4.83.0,234302",
                "4.101.0,247714",
                false,
            ),
        ]
    }

    /// The menu of an app that writes its log file.
    fn menu(status: &Status) -> Vec<Entry> {
        entries(status, at(12, 0), &FakeTime, Log::File)
    }

    /// A status in each state the menu shows: before any check, up to date,
    /// with updates, after a failed check, and during an upgrade or install.
    fn every_state() -> [(&'static str, Status); 6] {
        let failed = Status {
            failure: Some("no network".to_owned()),
            ..good(mixed(), at(10, 31))
        };
        let upgrading = Status {
            changing: Some(Verb::Upgrade),
            ..good(mixed(), at(10, 31))
        };
        let installing = Status {
            changing: Some(Verb::Install),
            ..good(mixed(), at(10, 31))
        };
        [
            ("before any check", Status::default()),
            ("up to date", good(vec![], at(10, 31))),
            ("with updates", good(mixed(), at(10, 31))),
            ("failed", failed),
            ("upgrading", upgrading),
            ("installing", installing),
        ]
    }

    /// The titles of the entries, with "---" for a separator.
    fn titles(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| match entry {
                Entry::Separator => "---".to_owned(),
                Entry::Item(item) => item.title.clone(),
            })
            .collect()
    }

    fn item<'a>(entries: &'a [Entry], title: &str) -> &'a Item {
        entries
            .iter()
            .find_map(|entry| match entry {
                Entry::Item(item) if item.title == title => Some(item),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no item {title:?} in {:?}", titles(entries)))
    }

    #[test]
    fn icon_follows_the_state_table() {
        let checking = Status {
            running: true,
            ..Status::default()
        };
        let up_to_date = good(vec![], at(10, 31));
        let outdated = good(mixed(), at(10, 31));
        let failed = Status {
            failure: Some("no network".to_owned()),
            ..outdated.clone()
        };
        let plain = Icon {
            symbol: "shippingbox",
            badge: "",
        };
        assert_eq!(icon(&checking), plain);
        assert_eq!(icon(&up_to_date), plain);
        assert_eq!(
            icon(&outdated),
            Icon {
                symbol: "shippingbox.fill",
                badge: "!"
            }
        );
        assert_eq!(
            icon(&failed),
            Icon {
                symbol: "shippingbox",
                badge: "?"
            }
        );
    }

    #[test]
    fn only_pinned_packages_outdated_gives_no_bang() {
        let status = good(
            vec![package("wget", Kind::Formula, "1", "2", true)],
            at(10, 31),
        );
        assert_eq!(icon(&status).badge, "");
        assert_eq!(titles(&menu(&status))[0], "Up to date");
    }

    #[test]
    fn the_whole_menu_with_updates() {
        assert_eq!(
            titles(&menu(&good(mixed(), at(10, 31)))),
            [
                "2 updates available",
                "Checked 10:31",
                "---",
                "Formulae (2)",
                "Casks (1)",
                "---",
                "Upgrade…",
                "Install…",
                "Check Now",
                "Open Log",
                "Settings…",
                "About Brew Manager…",
                "Quit Brew Manager",
            ]
        );
    }

    #[test]
    fn one_update_is_singular() {
        let status = good(
            vec![package("node", Kind::Formula, "1", "2", false)],
            at(10, 31),
        );
        assert_eq!(titles(&menu(&status))[0], "1 update available");
    }

    #[test]
    fn submenus_list_every_package_by_name() {
        let entries = menu(&good(mixed(), at(10, 31)));
        let formulae = item(&entries, "Formulae (2)");
        assert!(formulae.enabled, "a submenu's item must be enabled to open");
        let rows = formulae.submenu.as_deref().expect("a submenu");
        assert_eq!(
            titles(rows),
            ["ada-url 4.0.0_1 → 4.1.1_1", "wget 1.24.5 → 1.25.0 (pinned)"]
        );
        let casks = item(&entries, "Casks (1)")
            .submenu
            .as_deref()
            .expect("a submenu");
        assert_eq!(titles(casks), ["docker-desktop 4.83.0 → 4.101.0"]);
        for row in rows.iter().chain(casks) {
            let Entry::Item(row) = row else {
                panic!("a separator in a submenu")
            };
            assert!(!row.enabled && row.action.is_none(), "{row:?}");
        }
    }

    #[test]
    fn no_submenu_for_a_kind_with_none() {
        let status = good(
            vec![package("node", Kind::Formula, "1", "2", false)],
            at(10, 31),
        );
        let titles = titles(&menu(&status));
        assert!(titles.contains(&"Formulae (1)".to_owned()), "{titles:?}");
        assert!(!titles.iter().any(|t| t.starts_with("Casks")), "{titles:?}");
    }

    #[test]
    fn up_to_date_has_no_lists() {
        assert_eq!(
            titles(&menu(&good(vec![], at(10, 31)))),
            [
                "Up to date",
                "Checked 10:31",
                "---",
                "Upgrade…",
                "Install…",
                "Check Now",
                "Open Log",
                "Settings…",
                "About Brew Manager…",
                "Quit Brew Manager"
            ]
        );
    }

    #[test]
    fn a_check_on_an_earlier_day_shows_its_date() {
        let yesterday = at(10, 31) - Duration::from_secs(DAY);
        let titles = titles(&menu(&good(vec![], yesterday)));
        assert_eq!(titles[1], "Checked day 19999, 10:31");
    }

    #[test]
    fn checking_while_a_check_runs() {
        let first = Status {
            running: true,
            ..Status::default()
        };
        assert_eq!(
            titles(&menu(&first)),
            [
                "Checking…",
                "---",
                "Upgrade…",
                "Install…",
                "Check Now",
                "Open Log",
                "Settings…",
                "About Brew Manager…",
                "Quit Brew Manager"
            ]
        );
        let again = Status {
            running: true,
            ..good(mixed(), at(10, 31))
        };
        assert_eq!(
            titles(&menu(&again))[..2],
            ["2 updates available", "Checking…"]
        );
    }

    #[test]
    fn a_failure_keeps_the_last_good_lists() {
        let status = Status {
            failure: Some("brew exited with status 1\nError: no network".to_owned()),
            ..good(mixed(), at(10, 31))
        };
        assert_eq!(
            titles(&menu(&status)),
            [
                "Check failed: brew exited with status 1",
                "Error: no network",
                "Last good check 10:31",
                "---",
                "Formulae (2)",
                "Casks (1)",
                "---",
                "Upgrade…",
                "Install…",
                "Check Now",
                "Open Log",
                "Settings…",
                "About Brew Manager…",
                "Quit Brew Manager",
            ]
        );
    }

    #[test]
    fn a_failure_before_any_good_check_has_no_second_line() {
        let status = Status {
            failure: Some("timed out after 5 min".to_owned()),
            ..Status::default()
        };
        assert_eq!(
            titles(&menu(&status)),
            [
                "Check failed: timed out after 5 min",
                "---",
                "Upgrade…",
                "Install…",
                "Check Now",
                "Open Log",
                "Settings…",
                "About Brew Manager…",
                "Quit Brew Manager"
            ]
        );
        let retrying = Status {
            running: true,
            ..status
        };
        assert_eq!(
            titles(&menu(&retrying))[..2],
            ["Check failed: timed out after 5 min", "Checking…"]
        );
    }

    #[test]
    fn check_now_and_quit_have_their_keys() {
        let entries = menu(&good(vec![], at(10, 31)));
        let check_now = item(&entries, "Check Now");
        assert_eq!(
            (check_now.action, check_now.key, check_now.enabled),
            (Some(Action::CheckNow), Some('r'), true)
        );
        let quit = item(&entries, "Quit Brew Manager");
        assert_eq!(
            (quit.action, quit.key, quit.enabled),
            (Some(Action::Quit), Some('q'), true)
        );
    }

    #[test]
    fn open_log_comes_between_check_now_and_settings_enabled_in_every_state() {
        for (state, status) in every_state() {
            let entries = menu(&status);
            let titles = titles(&entries);
            let index = |title: &str| {
                titles
                    .iter()
                    .position(|t| t == title)
                    .unwrap_or_else(|| panic!("{state}: no {title:?} in {titles:?}"))
            };
            assert_eq!(
                (index("Check Now") + 1, index("Open Log") + 1),
                (index("Open Log"), index("Settings…")),
                "{state}: {titles:?}"
            );
            let open_log = item(&entries, "Open Log");
            assert_eq!(
                (open_log.action, open_log.key, open_log.enabled),
                (Some(Action::OpenLog), Some('l'), true),
                "{state}"
            );
        }
    }

    #[test]
    fn settings_and_about_come_before_quit_enabled_in_every_state() {
        for log in [Log::File, Log::Elsewhere] {
            for (state, status) in every_state() {
                let entries = entries(&status, at(12, 0), &FakeTime, log);
                let titles = titles(&entries);
                let settings = titles
                    .iter()
                    .position(|t| t == "Settings…")
                    .unwrap_or_else(|| panic!("{state}, {log:?}: no Settings… in {titles:?}"));
                assert_eq!(
                    titles[settings + 1..],
                    ["About Brew Manager…", "Quit Brew Manager"],
                    "{state}, {log:?}: {titles:?}"
                );
                let settings = item(&entries, "Settings…");
                assert_eq!(
                    (settings.action, settings.key, settings.enabled),
                    (Some(Action::Settings), Some(','), true),
                    "{state}, {log:?}"
                );
                let about = item(&entries, "About Brew Manager…");
                assert_eq!(
                    (about.action, about.key, about.enabled),
                    (Some(Action::About), None, true),
                    "{state}, {log:?}"
                );
            }
        }
    }

    #[test]
    fn with_the_log_elsewhere_the_menu_has_no_open_log() {
        for (state, status) in every_state() {
            let mut expected = menu(&status);
            expected
                .retain(|entry| !matches!(entry, Entry::Item(item) if item.title == "Open Log"));
            assert_eq!(
                entries(&status, at(12, 0), &FakeTime, Log::Elsewhere),
                expected,
                "{state}"
            );
        }
    }

    #[test]
    fn ignored_updates_are_hidden_by_default_and_never_badged() {
        let mut status = good(
            vec![package("claude", Kind::Cask, "1", "2", false)],
            at(10, 31),
        );
        status
            .rules
            .ignored
            .insert(crate::relations::Key::new(Kind::Cask, "claude"));
        assert_eq!(icon(&status).badge, "");
        let entries = menu(&status);
        assert!(item(&entries, "Upgrade…").enabled);
        let text = to_text(&entries);
        assert!(text.contains("Up to date"));
        assert!(!text.contains("Casks"));
        assert_eq!(titles(&entries)[3], "Upgrade…");
        status.rules.show_ignored = true;
        assert_eq!(icon(&status).badge, "");
        assert!(to_text(&menu(&status)).contains("claude 1 → 2 (ignored)"));
    }

    #[test]
    fn upgrade_is_enabled_after_a_check_even_when_everything_is_current() {
        let upgrade = |status: &Status| {
            let entries = menu(status);
            let upgrade = item(&entries, "Upgrade…");
            assert_eq!(
                (upgrade.action, upgrade.key),
                (Some(Action::Upgrade), Some('u'))
            );
            upgrade.enabled
        };
        assert!(upgrade(&good(mixed(), at(10, 31))));
        let pinned = vec![package("wget", Kind::Formula, "1", "2", true)];
        assert!(upgrade(&good(pinned, at(10, 31))));
        assert!(upgrade(&good(vec![], at(10, 31))));
        assert!(!upgrade(&Status::default()), "before any check");
        for verb in [Verb::Upgrade, Verb::Install] {
            let running = Status {
                changing: Some(verb),
                ..good(vec![], at(10, 31))
            };
            assert!(upgrade(&running), "the window shows the {verb:?}");
        }
    }

    #[test]
    fn install_comes_after_upgrade_and_is_enabled_in_every_state() {
        for (state, status) in every_state() {
            let entries = menu(&status);
            let titles = titles(&entries);
            let index = |title: &str| {
                titles
                    .iter()
                    .position(|t| t == title)
                    .unwrap_or_else(|| panic!("{state}: no {title:?} in {titles:?}"))
            };
            assert_eq!(index("Upgrade…") + 1, index("Install…"), "{state}");
            let install = item(&entries, "Install…");
            assert_eq!(
                (install.action, install.key, install.enabled),
                (Some(Action::Install), Some('i'), true),
                "{state}"
            );
        }
    }

    #[test]
    fn upgrading_shows_while_an_upgrade_runs() {
        let status = Status {
            changing: Some(Verb::Upgrade),
            ..good(mixed(), at(10, 31))
        };
        assert_eq!(
            titles(&menu(&status))[..2],
            ["2 updates available", "Upgrading…"]
        );
    }

    #[test]
    fn installing_shows_while_an_install_runs() {
        let status = Status {
            changing: Some(Verb::Install),
            ..good(mixed(), at(10, 31))
        };
        assert_eq!(
            titles(&menu(&status))[..2],
            ["2 updates available", "Installing…"]
        );
        let first = Status {
            changing: Some(Verb::Install),
            ..Status::default()
        };
        assert_eq!(
            titles(&menu(&first))[..2],
            ["Checking…", "Installing…"],
            "before any check"
        );
    }

    #[test]
    fn information_lines_are_disabled() {
        let entries = menu(&good(mixed(), at(10, 31)));
        for title in ["2 updates available", "Checked 10:31"] {
            assert!(!item(&entries, title).enabled, "{title}");
        }
    }

    #[test]
    fn long_failure_lines_wrap_onto_more_lines() {
        let reason = "brew not found at /opt/homebrew/bin/brew or /usr/local/bin/brew; set \
                      brew_path in /Users/someone/Library/Application Support/brew-manager/config.toml";
        let status = Status {
            failure: Some(reason.to_owned()),
            ..Status::default()
        };
        assert_eq!(
            titles(&menu(&status))[..3],
            [
                "Check failed: brew not found at /opt/homebrew/bin/brew or /usr/local/bin/brew;",
                "set brew_path in /Users/someone/Library/Application",
                "Support/brew-manager/config.toml",
            ]
        );
    }

    /// An entry as (title, action, key), with "---" for a separator.
    fn described(entry: &Entry) -> (&str, Option<Action>, Option<char>) {
        match entry {
            Entry::Separator => ("---", None, None),
            Entry::Item(item) => (&item.title, item.action, item.key),
        }
    }

    #[test]
    fn the_main_menu_has_settings_quit_close_and_the_edit_items() {
        let main = main_menu();
        assert_eq!(titles(&main), ["Brew Manager", "File", "Edit"]);
        let menus: Vec<Vec<_>> = main
            .iter()
            .map(|entry| {
                let Entry::Item(item) = entry else {
                    panic!("a separator in the main menu")
                };
                assert!(item.enabled && item.action.is_none(), "{item:?}");
                let entries = item.submenu.as_deref().expect("a menu");
                for entry in entries {
                    if let Entry::Item(item) = entry {
                        assert!(item.enabled, "{item:?}");
                    }
                }
                entries.iter().map(described).collect()
            })
            .collect();
        assert_eq!(
            menus,
            [
                vec![
                    ("About Brew Manager…", Some(Action::About), None),
                    ("---", None, None),
                    ("Settings…", Some(Action::Settings), Some(',')),
                    ("---", None, None),
                    ("Quit Brew Manager", Some(Action::Quit), Some('q')),
                ],
                vec![("Close", Some(Action::Close), Some('w'))],
                vec![
                    ("Undo", Some(Action::Undo), Some('z')),
                    ("Redo", Some(Action::Redo), Some('Z')),
                    ("---", None, None),
                    ("Cut", Some(Action::Cut), Some('x')),
                    ("Copy", Some(Action::Copy), Some('c')),
                    ("Paste", Some(Action::Paste), Some('v')),
                    ("Select All", Some(Action::SelectAll), Some('a')),
                ],
            ]
        );
    }

    #[test]
    fn only_appkits_own_actions_go_to_the_first_responder() {
        let ours = [
            Action::Upgrade,
            Action::Install,
            Action::CheckNow,
            Action::OpenLog,
            Action::Settings,
            Action::About,
            Action::Quit,
        ];
        let appkits = [
            Action::Close,
            Action::Undo,
            Action::Redo,
            Action::Cut,
            Action::Copy,
            Action::Paste,
            Action::SelectAll,
        ];
        for action in ours {
            assert!(!action.for_first_responder(), "{action:?}");
        }
        for action in appkits {
            assert!(action.for_first_responder(), "{action:?}");
        }
    }

    #[test]
    fn wrap_keeps_short_text_and_breaks_long_words() {
        assert_eq!(wrap("a  b", 4), ["a  b"]);
        assert_eq!(wrap("aa bb cc", 5), ["aa bb", "cc"]);
        assert_eq!(wrap("aa  bb   cc", 5), ["aa bb", "cc"]);
        assert_eq!(wrap("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(wrap("x abcdefgh y", 3), ["x", "abc", "def", "gh", "y"]);
        assert_eq!(wrap("→→→→ →→", 4), ["→→→→", "→→"]);
        assert_eq!(wrap("", 4), [""]);
    }

    #[test]
    fn text_lists_the_lines_and_indents_submenu_rows() {
        let text = to_text(&menu(&good(mixed(), at(10, 31))));
        assert_eq!(
            text,
            "2 updates available\n\
             Checked 10:31\n\
             Formulae (2)\n  \
             ada-url 4.0.0_1 → 4.1.1_1\n  \
             wget 1.24.5 → 1.25.0 (pinned)\n\
             Casks (1)\n  \
             docker-desktop 4.83.0 → 4.101.0\n"
        );
    }
}
