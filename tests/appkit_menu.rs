// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The menu model rendered into real AppKit objects, the main menu, the
//! alerts of Open Log and Settings…, and the notifier in a process with no
//! bundle. AppKit wants the main thread, so this test has no harness: `main`
//! runs each test in turn and a failure panics, failing the run.
//!
//! No test here opens the log or the config: Open Log and Settings… run
//! whatever the target was given, and these targets count, or do nothing.
//! No window here is in front: each holds back (`Display::Hold`), so
//! Upgrade… and Install… show none.

use brew_manager::app::about;
use brew_manager::app::menu::{self, Target};
use brew_manager::app::notifications::Notifier;
use brew_manager::app::window::{Display, Packages};
use brew_manager::brew::{Kind, Package};
use brew_manager::menu_model::{self, Entry, Log, TimeFormat};
use brew_manager::relations::Relations;
use brew_manager::status::{GoodCheck, Status};
use brew_manager::window_model::Tab;
use brew_manager::worker::{Canceller, Input};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{
    NSApplication, NSColor, NSEvent, NSEventModifierFlags, NSEventType, NSFont, NSMenu, NSMenuItem,
    NSScrollView, NSTextView,
};
use objc2_foundation::{NSBundle, NSPoint, NSString};
use std::cell::Cell;
use std::path::Path;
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
        rules: Default::default(),
        last_good: Some(GoodCheck {
            at: SystemTime::UNIX_EPOCH + Duration::from_secs(1),
            packages,
            relations: Ok(Relations::default()),
        }),
        failure: None,
        running: false,
        changing: None,
    };
    menu_model::entries(&status, SystemTime::now(), &FixedTime, Log::File)
}

fn target(mtm: MainThreadMarker) -> Retained<Target> {
    let (inputs, _receiver) = mpsc::channel();
    let packages = Packages::new(
        mtm,
        inputs.clone(),
        Canceller::default(),
        Display::Hold,
        || {},
        |_| panic!("the menu answered AppKit"),
    );
    Target::new(mtm, inputs, packages, || {}, || {}, || {})
}

/// A target that counts the times it runs Open Log's closure and Settings…'
/// closure, each apart, and that fails the test if it quits; with what it
/// tells the worker.
struct Counted {
    target: Retained<Target>,
    logs: Rc<Cell<u32>>,
    settings: Rc<Cell<u32>>,
    about: Rc<Cell<u32>>,
    told: mpsc::Receiver<Input>,
}

impl Counted {
    fn new(mtm: MainThreadMarker) -> Self {
        let (inputs, told) = mpsc::channel();
        let packages = Packages::new(
            mtm,
            inputs.clone(),
            Canceller::default(),
            Display::Hold,
            || panic!("the menu quit the app"),
            |_| panic!("the menu answered AppKit"),
        );
        let logs = Rc::new(Cell::new(0));
        let settings = Rc::new(Cell::new(0));
        let about = Rc::new(Cell::new(0));
        let (log_count, settings_count) = (Rc::clone(&logs), Rc::clone(&settings));
        let about_count = Rc::clone(&about);
        let target = Target::new(
            mtm,
            inputs,
            packages,
            move || log_count.set(log_count.get() + 1),
            move || settings_count.set(settings_count.get() + 1),
            move || about_count.set(about_count.get() + 1),
        );
        Self {
            target,
            logs,
            settings,
            about,
            told,
        }
    }

    /// The times Open Log and Settings… ran.
    fn runs(&self) -> (u32, u32) {
        (self.logs.get(), self.settings.get())
    }

    fn worker_told_nothing(&self) -> bool {
        matches!(self.told.try_recv(), Err(mpsc::TryRecvError::Empty))
    }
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
            row("Install…", true, "i"),
            row("Check Now", true, "r"),
            row("Open Log", true, "l"),
            row("Settings…", true, ","),
            row("About Brew Manager…", true, ""),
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
        (7, sel!(install:)),
        (8, sel!(checkNow:)),
        (9, sel!(openLog:)),
        (10, sel!(settings:)),
        (11, sel!(about:)),
        (12, sel!(quit:)),
    ] {
        assert_eq!(items[index].action(), Some(selector), "item {index}");
        assert!(
            sends_to(&items[index], &target),
            "item {index} sends to another target, or none"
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
            "Install…",
            "Check Now",
            "Open Log",
            "Settings…",
            "About Brew Manager…",
            "Quit Brew Manager"
        ]
    );
}

fn check_now_reaches_the_worker_and_quit_the_window(mtm: MainThreadMarker) {
    let (inputs, receiver) = mpsc::channel();
    let quits = Rc::new(Cell::new(0));
    let counted = Rc::clone(&quits);
    let packages = Packages::new(
        mtm,
        inputs.clone(),
        Canceller::default(),
        Display::Hold,
        move || counted.set(counted.get() + 1),
        |_| panic!("the menu answered AppKit"),
    );
    let target = Target::new(mtm, inputs, packages, || {}, || {}, || {});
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

fn install_and_upgrade_open_the_window_on_their_tabs(mtm: MainThreadMarker) {
    let (inputs, receiver) = mpsc::channel();
    let packages = Packages::new(
        mtm,
        inputs.clone(),
        Canceller::default(),
        Display::Hold,
        || panic!("the menu quit the app"),
        |_| panic!("the menu answered AppKit"),
    );
    let target = Target::new(mtm, inputs, packages.clone(), || {}, || {}, || {});
    let menu = NSMenu::new(mtm);
    let first = menu_model::entries(&Status::default(), SystemTime::now(), &FixedTime, Log::File);
    menu::render(&menu, &first, &target, mtm);
    let install = menu
        .itemWithTitle(&NSString::from_str("Install…"))
        .expect("Install… in the menu");
    assert!(install.isEnabled(), "Install… before any check");
    assert_eq!(install.keyEquivalent().to_string(), "i");
    assert_eq!(install.action(), Some(sel!(install:)));
    assert!(sends_to(&install, &target));

    menu::render(
        &menu,
        &entries(vec![package("node", Kind::Formula, false)]),
        &target,
        mtm,
    );
    let index = |title: &str| menu.indexOfItemWithTitle(&NSString::from_str(title));
    assert_eq!(index("Upgrade…") + 1, index("Install…"));
    menu.performActionForItemAtIndex(index("Install…"));
    assert_eq!(packages.tab(), Tab::Install);
    assert_eq!(
        packages.window().title().to_string(),
        "Install Homebrew Packages"
    );
    assert!(
        packages.search_field().currentEditor().is_some(),
        "the search field takes the keys"
    );
    menu.performActionForItemAtIndex(index("Upgrade…"));
    assert_eq!(packages.tab(), Tab::Upgrade);
    assert_eq!(
        packages.window().title().to_string(),
        "Upgrade Homebrew Packages"
    );
    assert!(
        !packages.window().isVisible(),
        "a window held back stays hidden"
    );
    assert!(
        matches!(receiver.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "the worker was told something"
    );
}

fn open_log_and_settings_each_run_their_own_closure_and_tell_the_worker_nothing(
    mtm: MainThreadMarker,
) {
    let counted = Counted::new(mtm);
    let menu = NSMenu::new(mtm);
    menu::render(&menu, &entries(vec![]), &counted.target, mtm);
    let perform = |title: &str| {
        let index = menu.indexOfItemWithTitle(&NSString::from_str(title));
        assert!(index >= 0, "no {title} in the menu");
        menu.performActionForItemAtIndex(index);
    };
    perform("Open Log");
    assert_eq!(counted.runs(), (1, 0), "after Open Log");
    perform("Settings…");
    assert_eq!(counted.runs(), (1, 1), "after Settings…");
    assert!(
        counted.worker_told_nothing(),
        "the worker was told something"
    );
}

/// Whether `item` sends its action to `target`.
fn sends_to(item: &NSMenuItem, target: &Target) -> bool {
    item.target()
        .is_some_and(|sent_to| std::ptr::eq::<AnyObject>(&*sent_to, target.as_ref()))
}

/// The main menu's menus, each item as (title, key equivalent, action,
/// whether it has a target), with "---" for a separator.
type MainMenu = Vec<Vec<(String, String, Option<Sel>, bool)>>;

fn main_menu_of(main: &NSMenu, target: &Target) -> MainMenu {
    items(main)
        .iter()
        .map(|item| {
            let submenu = item.submenu().expect("a menu");
            self::items(&submenu)
                .iter()
                .map(|item| {
                    let title = if item.isSeparatorItem() {
                        "---".to_owned()
                    } else {
                        item.title().to_string()
                    };
                    let target_ok = item.target().is_none() || sends_to(item, target);
                    assert!(target_ok, "{title} sends to another target");
                    (
                        title,
                        item.keyEquivalent().to_string(),
                        item.action(),
                        item.target().is_some(),
                    )
                })
                .collect()
        })
        .collect()
}

fn the_main_menu_follows_its_model(mtm: MainThreadMarker) {
    let target = target(mtm);
    let main = menu::main_menu(&menu_model::main_menu(), &target, mtm);
    let titles: Vec<_> = items(&main)
        .iter()
        .map(|item| item.title().to_string())
        .collect();
    assert_eq!(titles, ["Brew Manager", "File", "Edit"]);
    let row = |title: &str, key: &str, action: Option<Sel>, targeted: bool| {
        (title.to_owned(), key.to_owned(), action, targeted)
    };
    assert_eq!(
        main_menu_of(&main, &target),
        [
            vec![
                row("About Brew Manager…", "", Some(sel!(about:)), true),
                row("---", "", None, false),
                row("Settings…", ",", Some(sel!(settings:)), true),
                row("---", "", None, false),
                row("Quit Brew Manager", "q", Some(sel!(quit:)), true),
            ],
            vec![row("Close", "w", Some(sel!(performClose:)), false)],
            vec![
                row("Undo", "z", Some(sel!(undo:)), false),
                row("Redo", "Z", Some(sel!(redo:)), false),
                row("---", "", None, false),
                row("Cut", "x", Some(sel!(cut:)), false),
                row("Copy", "c", Some(sel!(copy:)), false),
                row("Paste", "v", Some(sel!(paste:)), false),
                row("Select All", "a", Some(sel!(selectAll:)), false),
            ],
        ]
    );
}

fn the_main_menu_enables_by_validation_and_the_status_menu_as_modelled(mtm: MainThreadMarker) {
    let target = target(mtm);
    let main = menu::main_menu(&menu_model::main_menu(), &target, mtm);
    assert!(main.autoenablesItems());
    let mut enabled = Vec::new();
    for item in items(&main) {
        let submenu = item.submenu().expect("a menu");
        assert!(submenu.autoenablesItems(), "{}", item.title());
        submenu.update();
        for item in items(&submenu) {
            if !item.isSeparatorItem() {
                enabled.push((item.title().to_string(), item.isEnabled()));
            }
        }
    }
    // With no window in front, nothing answers Close or the Edit items;
    // the target answers Settings… and Quit.
    let expected = [
        ("About Brew Manager…", true),
        ("Settings…", true),
        ("Quit Brew Manager", true),
        ("Close", false),
        ("Undo", false),
        ("Redo", false),
        ("Cut", false),
        ("Copy", false),
        ("Paste", false),
        ("Select All", false),
    ]
    .map(|(title, on)| (title.to_owned(), on));
    assert_eq!(enabled, expected);

    // Show All is available even when nothing is outdated.
    let status_menu = NSMenu::new(mtm);
    menu::render(&status_menu, &entries(vec![]), &target, mtm);
    status_menu.update();
    let upgrade = status_menu
        .itemWithTitle(&NSString::from_str("Upgrade…"))
        .expect("Upgrade… in the menu");
    assert!(upgrade.isEnabled(), "Upgrade… must still open for Show All");
}

/// A key press of ⌘ and `key`.
fn command(key: &str) -> Retained<NSEvent> {
    let key = NSString::from_str(key);
    NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown,
        NSPoint::ZERO,
        NSEventModifierFlags::Command,
        0.0,
        0,
        None,
        &key,
        &key,
        false,
        0,
    )
    .expect("a key event")
}

fn command_q_through_the_main_menu_quits_once(mtm: MainThreadMarker) {
    let (inputs, receiver) = mpsc::channel();
    let quits = Rc::new(Cell::new(0));
    let counted = Rc::clone(&quits);
    let packages = Packages::new(
        mtm,
        inputs.clone(),
        Canceller::default(),
        Display::Hold,
        move || counted.set(counted.get() + 1),
        |_| panic!("the menu answered AppKit"),
    );
    let target = Target::new(mtm, inputs, packages, || {}, || {}, || {});
    let main = menu::main_menu(&menu_model::main_menu(), &target, mtm);
    for key in ["w", "z", "x", "c", "v", "a"] {
        main.performKeyEquivalent(&command(key));
        assert_eq!(quits.get(), 0, "⌘{key} quit");
    }
    assert!(main.performKeyEquivalent(&command("q")), "no item took ⌘Q");
    assert_eq!(quits.get(), 1, "with no upgrade running, ⌘Q quits");
    assert!(
        matches!(receiver.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "the worker was told something"
    );
}

fn command_comma_through_the_main_menu_runs_settings_once(mtm: MainThreadMarker) {
    let counted = Counted::new(mtm);
    let main = menu::main_menu(&menu_model::main_menu(), &counted.target, mtm);
    assert!(main.performKeyEquivalent(&command(",")), "no item took ⌘,");
    assert_eq!(counted.runs(), (0, 1));
    assert!(
        counted.worker_told_nothing(),
        "the worker was told something"
    );
}

fn about_in_both_menus_runs_the_same_action(mtm: MainThreadMarker) {
    let counted = Counted::new(mtm);
    let status = NSMenu::new(mtm);
    menu::render(&status, &entries(vec![]), &counted.target, mtm);
    let title = NSString::from_str("About Brew Manager…");
    let index = status.indexOfItemWithTitle(&title);
    assert!(index >= 0);
    status.performActionForItemAtIndex(index);
    assert_eq!(counted.about.get(), 1);
    let main = menu::main_menu(&menu_model::main_menu(), &counted.target, mtm);
    let app_menu = items(&main)[0].submenu().expect("the app menu");
    let index = app_menu.indexOfItemWithTitle(&title);
    assert!(index >= 0);
    app_menu.performActionForItemAtIndex(index);
    assert_eq!(counted.about.get(), 2);
    assert_eq!(counted.runs(), (0, 0));
    assert!(counted.worker_told_nothing());
}

fn about_window_shows_metadata_and_notices_without_coming_to_the_front(mtm: MainThreadMarker) {
    let window = about::window(
        "9.8.7",
        Path::new("/Applications/Old Brew Manager.app/Contents/MacOS/brew-manager"),
        "crate one: MIT\ncrate two: Apache-2.0",
        mtm,
    );
    assert!(!window.isVisible());
    let area = window
        .contentView()
        .and_then(|view| view.downcast::<NSScrollView>().ok())
        .expect("a scroll view");
    let view = area
        .documentView()
        .and_then(|view| view.downcast::<NSTextView>().ok())
        .expect("a text view");
    assert!(!view.isEditable());
    assert!(view.isSelectable());
    assert_eq!(
        view.string().to_string(),
        "Brew Manager 9.8.7\nRunning from: /Applications/Old Brew Manager.app/Contents/MacOS/brew-manager\n\nMIT License\nCopyright (c) 2026 Rob Tomlin\n\nhttps://github.com/tomlin256/brew-manager\n\ncrate one: MIT\ncrate two: Apache-2.0"
    );
    // Text with no colour of its own draws black, unreadable in dark mode.
    assert_eq!(view.textColor(), Some(NSColor::textColor()));
    assert_eq!(view.font(), Some(NSFont::systemFontOfSize(13.0)));
}

fn the_alerts_say_why_with_one_button(mtm: MainThreadMarker) {
    for (message, says, reason) in [
        (
            menu::LOG_ALERT,
            "Brew Manager cannot open its log",
            "/Users/u/Library/Logs/brew-manager.log: no app opened it",
        ),
        (
            menu::SETTINGS_ALERT,
            "Brew Manager cannot open its settings",
            "/Users/u/a-file/config.toml: Not a directory (os error 20)",
        ),
    ] {
        let alert = menu::alert(message, reason, mtm);
        assert_eq!(alert.messageText().to_string(), says);
        assert_eq!(alert.informativeText().to_string(), reason);
        let buttons: Vec<_> = alert
            .buttons()
            .iter()
            .map(|button| button.title().to_string())
            .collect();
        assert_eq!(buttons, ["OK"], "{says}");
    }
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
    let tests: [Test; 14] = [
        ("menu_items_follow_the_model", menu_items_follow_the_model),
        (
            "a_shorter_model_leaves_no_stale_item",
            a_shorter_model_leaves_no_stale_item,
        ),
        (
            "the_main_menu_follows_its_model",
            the_main_menu_follows_its_model,
        ),
        (
            "the_main_menu_enables_by_validation_and_the_status_menu_as_modelled",
            the_main_menu_enables_by_validation_and_the_status_menu_as_modelled,
        ),
        (
            "command_q_through_the_main_menu_quits_once",
            command_q_through_the_main_menu_quits_once,
        ),
        (
            "command_comma_through_the_main_menu_runs_settings_once",
            command_comma_through_the_main_menu_runs_settings_once,
        ),
        (
            "about_in_both_menus_runs_the_same_action",
            about_in_both_menus_runs_the_same_action,
        ),
        (
            "about_window_shows_metadata_and_notices_without_coming_to_the_front",
            about_window_shows_metadata_and_notices_without_coming_to_the_front,
        ),
        (
            "check_now_reaches_the_worker_and_quit_the_window",
            check_now_reaches_the_worker_and_quit_the_window,
        ),
        (
            "install_and_upgrade_open_the_window_on_their_tabs",
            install_and_upgrade_open_the_window_on_their_tabs,
        ),
        (
            "open_log_and_settings_each_run_their_own_closure_and_tell_the_worker_nothing",
            open_log_and_settings_each_run_their_own_closure_and_tell_the_worker_nothing,
        ),
        (
            "the_alerts_say_why_with_one_button",
            the_alerts_say_why_with_one_button,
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
