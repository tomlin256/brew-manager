// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The menu model rendered into real AppKit objects, Open Log's alert, and
//! the notifier in a process with no bundle. AppKit wants the main thread,
//! so this test has no harness: `main` runs each test in turn and a failure
//! panics, failing the run.
//!
//! No test here opens the log: Open Log runs whatever the target was given,
//! and these targets count, or do nothing.

use brew_manager::app::menu::{self, Target};
use brew_manager::app::notifications::Notifier;
use brew_manager::app::window::{Sheets, Upgrades};
use brew_manager::brew::{Kind, Package};
use brew_manager::menu_model::{self, Entry, Log, TimeFormat};
use brew_manager::relations::Relations;
use brew_manager::status::{GoodCheck, Status};
use brew_manager::worker::{Canceller, Input};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
use objc2_foundation::{NSBundle, NSString};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

/// Every time is "10:31", and never on an earlier day.
struct FixedTime;

impl TimeFormat for FixedTime {
    fn is_earlier_day(&self, _time: SystemTime, _now: SystemTime) -> bool {
        false
    }

    fn format(&self, _time: SystemTime, _with_date: bool) -> String {
        "10:31".to_owned()
    }
}

fn package(name: &str, kind: Kind, pinned: bool) -> Package {
    Package {
        name: name.to_owned(),
        kind,
        installed_version: "1.0".to_owned(),
        current_version: "2.0".to_owned(),
        pinned,
    }
}

fn entries(packages: Vec<Package>) -> Vec<Entry> {
    let status = Status {
        last_good: Some(GoodCheck {
            at: SystemTime::UNIX_EPOCH + Duration::from_secs(1),
            packages,
            relations: Ok(Relations::default()),
        }),
        failure: None,
        running: false,
        upgrading: false,
    };
    menu_model::entries(&status, SystemTime::now(), &FixedTime, Log::File)
}

fn target(mtm: MainThreadMarker) -> Retained<Target> {
    let (inputs, _receiver) = mpsc::channel();
    let upgrades = Upgrades::new(
        mtm,
        inputs.clone(),
        Canceller::default(),
        Sheets::Hold,
        || {},
    );
    Target::new(mtm, inputs, upgrades, || {})
}

fn items(menu: &NSMenu) -> Vec<Retained<NSMenuItem>> {
    (0..menu.numberOfItems())
        .map(|index| menu.itemAtIndex(index).expect("an item at each index"))
        .collect()
}

/// An item as (title, separator, enabled, key equivalent).
fn describe(item: &NSMenuItem) -> (String, bool, bool, String) {
    (
        item.title().to_string(),
        item.isSeparatorItem(),
        item.isEnabled(),
        item.keyEquivalent().to_string(),
    )
}

fn menu_items_follow_the_model(mtm: MainThreadMarker) {
    let target = target(mtm);
    let menu = NSMenu::new(mtm);
    let model = entries(vec![
        package("wget", Kind::Formula, true),
        package("node", Kind::Formula, false),
        package("firefox", Kind::Cask, false),
    ]);
    menu::render(&menu, &model, &target, mtm);
    assert!(!menu.autoenablesItems());
    let described: Vec<_> = items(&menu).iter().map(|item| describe(item)).collect();
    let row =
        |title: &str, enabled: bool, key: &str| (title.to_owned(), false, enabled, key.to_owned());
    let separator = (String::new(), true, false, String::new());
    assert_eq!(
        described,
        [
            row("2 updates available", false, ""),
            row("Checked 10:31", false, ""),
            separator.clone(),
            row("Formulae (2)", true, ""),
            row("Casks (1)", true, ""),
            separator,
            row("Upgrade…", true, "u"),
            row("Check Now", true, "r"),
            row("Open Log", true, "l"),
            row("Quit Brew Manager", true, "q"),
        ]
    );

    let items = items(&menu);
    let formulae = items[3].submenu().expect("Formulae has a submenu");
    assert!(!formulae.autoenablesItems());
    let rows: Vec<_> = self::items(&formulae)
        .iter()
        .map(|item| describe(item))
        .collect();
    assert_eq!(
        rows,
        [
            row("node 1.0 → 2.0", false, ""),
            row("wget 1.0 → 2.0 (pinned)", false, ""),
        ]
    );
    let casks = items[4].submenu().expect("Casks has a submenu");
    assert_eq!(casks.numberOfItems(), 1);

    for (index, selector) in [
        (6, sel!(upgrade:)),
        (7, sel!(checkNow:)),
        (8, sel!(openLog:)),
        (9, sel!(quit:)),
    ] {
        assert_eq!(items[index].action(), Some(selector), "item {index}");
        assert!(
            items[index].target().is_some(),
            "item {index} has no target"
        );
    }
    for index in [0, 1] {
        assert_eq!(items[index].action(), None, "item {index}");
    }
    // AppKit gives an item with a submenu its own action, which opens it.
    for index in [3, 4] {
        assert_eq!(
            items[index].action(),
            Some(sel!(submenuAction:)),
            "item {index}"
        );
    }
}

fn a_shorter_model_leaves_no_stale_item(mtm: MainThreadMarker) {
    let target = target(mtm);
    let menu = NSMenu::new(mtm);
    let long = entries(vec![
        package("node", Kind::Formula, false),
        package("firefox", Kind::Cask, false),
    ]);
    menu::render(&menu, &long, &target, mtm);
    assert_eq!(items(&menu).len(), long.len());
    let short = entries(vec![]);
    menu::render(&menu, &short, &target, mtm);
    let titles: Vec<_> = items(&menu)
        .iter()
        .map(|item| item.title().to_string())
        .collect();
    assert_eq!(
        titles,
        [
            "Up to date",
            "Checked 10:31",
            "",
            "Upgrade…",
            "Check Now",
            "Open Log",
            "Quit Brew Manager"
        ]
    );
}

fn check_now_reaches_the_worker_and_quit_the_window(mtm: MainThreadMarker) {
    let (inputs, receiver) = mpsc::channel();
    let quits = Rc::new(Cell::new(0));
    let counted = Rc::clone(&quits);
    let upgrades = Upgrades::new(
        mtm,
        inputs.clone(),
        Canceller::default(),
        Sheets::Hold,
        move || counted.set(counted.get() + 1),
    );
    let target = Target::new(mtm, inputs, upgrades, || {});
    let menu = NSMenu::new(mtm);
    menu::render(
        &menu,
        &entries(vec![package("node", Kind::Formula, false)]),
        &target,
        mtm,
    );
    let index = |title: &str| menu.indexOfItemWithTitle(&NSString::from_str(title));
    menu.performActionForItemAtIndex(index("Check Now"));
    assert!(matches!(receiver.try_recv(), Ok(Input::CheckNow(_))));
    assert_eq!(quits.get(), 0);
    menu.performActionForItemAtIndex(index("Quit Brew Manager"));
    assert_eq!(quits.get(), 1, "with no upgrade running, Quit quits");
}

fn open_log_runs_what_the_target_was_given_and_tells_the_worker_nothing(mtm: MainThreadMarker) {
    let (inputs, receiver) = mpsc::channel();
    let upgrades = Upgrades::new(
        mtm,
        inputs.clone(),
        Canceller::default(),
        Sheets::Hold,
        || panic!("Open Log quit the app"),
    );
    let opened = Rc::new(Cell::new(0));
    let counted = Rc::clone(&opened);
    let target = Target::new(mtm, inputs, upgrades, move || {
        counted.set(counted.get() + 1);
    });
    let menu = NSMenu::new(mtm);
    menu::render(&menu, &entries(vec![]), &target, mtm);
    menu.performActionForItemAtIndex(menu.indexOfItemWithTitle(&NSString::from_str("Open Log")));
    assert_eq!(opened.get(), 1);
    assert!(
        matches!(receiver.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "the worker was told something"
    );
}

fn the_log_alert_says_why_with_one_button(mtm: MainThreadMarker) {
    let reason = "/Users/u/Library/Logs/brew-manager.log: no app opened it";
    let alert = menu::log_alert(reason, mtm);
    assert_eq!(
        alert.messageText().to_string(),
        "Brew Manager cannot open its log"
    );
    assert_eq!(alert.informativeText().to_string(), reason);
    let buttons: Vec<_> = alert
        .buttons()
        .iter()
        .map(|button| button.title().to_string())
        .collect();
    assert_eq!(buttons, ["OK"]);
}

fn each_symbol_resolves_to_a_template_image(_mtm: MainThreadMarker) {
    for name in menu_model::SYMBOLS {
        let image = menu::symbol_image(name).unwrap_or_else(|| panic!("no SF Symbol {name}"));
        assert!(image.isTemplate(), "{name} is not a template");
    }
    assert!(menu::symbol_image("no.such.symbol.brew-manager").is_none());
}

fn without_a_bundle_there_is_no_notifier(_mtm: MainThreadMarker) {
    assert!(
        NSBundle::mainBundle().bundleIdentifier().is_none(),
        "a test binary has no bundle identifier"
    );
    // UNUserNotificationCenter would raise here: the notifier never asks it.
    assert!(Notifier::new(|| {}).is_none());
}

/// A test: its name, and the function that panics if it fails.
type Test = (&'static str, fn(MainThreadMarker));

fn main() {
    let mtm = MainThreadMarker::new().expect("a test without a harness runs on the main thread");
    let _app = NSApplication::sharedApplication(mtm);
    let tests: [Test; 7] = [
        ("menu_items_follow_the_model", menu_items_follow_the_model),
        (
            "a_shorter_model_leaves_no_stale_item",
            a_shorter_model_leaves_no_stale_item,
        ),
        (
            "check_now_reaches_the_worker_and_quit_the_window",
            check_now_reaches_the_worker_and_quit_the_window,
        ),
        (
            "open_log_runs_what_the_target_was_given_and_tells_the_worker_nothing",
            open_log_runs_what_the_target_was_given_and_tells_the_worker_nothing,
        ),
        (
            "the_log_alert_says_why_with_one_button",
            the_log_alert_says_why_with_one_button,
        ),
        (
            "each_symbol_resolves_to_a_template_image",
            each_symbol_resolves_to_a_template_image,
        ),
        (
            "without_a_bundle_there_is_no_notifier",
            without_a_bundle_there_is_no_notifier,
        ),
    ];
    println!("\nrunning {} tests", tests.len());
    for (name, test) in tests {
        test(mtm);
        println!("test {name} ... ok");
    }
    println!("\ntest result: ok. {} passed; 0 failed\n", tests.len());
}
