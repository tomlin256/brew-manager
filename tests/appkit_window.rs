// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The packages window drawn from its model in real AppKit objects, driven
//! through its controls and the worker's answers. It holds back: it never
//! comes to the front, its alerts are held, not shown, its quit is counted,
//! and its answers to AppKit are recorded. AppKit wants the main thread, so
//! this test has no harness: `main` runs each test in turn and a failure
//! panics, failing the run.

use brew_manager::app::delegate::Delegate;
use brew_manager::app::window::{self, Display, Packages};
use brew_manager::brew::{Kind, Package, Timeouts};
use brew_manager::relations::{self, Key};
use brew_manager::request::{Ended, Plan, Ran, Request, Verb};
use brew_manager::schedule::Trigger;
use brew_manager::search::{self, Listed, Query, Results, Search};
use brew_manager::status::{GoodCheck, Status};
use brew_manager::window_model::{Button, Confirmation, OUTPUT_LINES, Phase, Tab};
use brew_manager::worker::{Canceller, Clock, Input, Observer, Outcome, Settings, Stopper, Worker};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSApplicationDelegate, NSApplicationTerminateReply, NSButton,
    NSControlStateValueOn, NSLineBreakMode, NSScrollView, NSTextField, NSTextView, NSView,
};
use objc2_foundation::{NSInteger, NSRect, NSString};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, SystemTime};

/// A window whose alerts are held, the receiver of what it sends the
/// worker, how many times it quit the app, and each answer it gave AppKit.
struct Fixture {
    packages: Packages,
    inputs: Receiver<Input>,
    quits: Rc<Cell<u32>>,
    replies: Rc<RefCell<Vec<bool>>>,
}

fn fixture(mtm: MainThreadMarker) -> Fixture {
    let (sender, inputs) = mpsc::channel();
    let quits = Rc::new(Cell::new(0));
    let counted = Rc::clone(&quits);
    let replies = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&replies);
    let packages = Packages::new(
        mtm,
        sender,
        Canceller::default(),
        Display::Hold,
        move || {
            counted.set(counted.get() + 1);
        },
        move |quit| recorded.borrow_mut().push(quit),
    );
    Fixture {
        packages,
        inputs,
        quits,
        replies,
    }
}

fn package(kind: Kind, name: &str, installed: &str, current: &str, pinned: bool) -> Package {
    Package {
        name: name.to_owned(),
        kind,
        installed_version: installed.to_owned(),
        current_version: current.to_owned(),
        pinned,
    }
}

/// zstd needs lz4 and xz; libtiff, pinned, needs xz and zstd; the cask
/// wine-stable needs the cask gstreamer-runtime.
fn outdated() -> Vec<Package> {
    vec![
        package(Kind::Formula, "zstd", "1.5.7_1", "1.6.0", false),
        package(Kind::Formula, "lz4", "1.10.0", "1.11.1", false),
        package(Kind::Formula, "xz", "5.8.4", "5.8.5", false),
        package(Kind::Formula, "libtiff", "4.7.1_1", "4.7.2", true),
        package(Kind::Cask, "wine-stable", "10.0_3", "11.0_1", false),
        package(
            Kind::Cask,
            "gstreamer-runtime",
            "1.26.9,a1",
            "1.28.6,b2",
            false,
        ),
    ]
}

/// A status whose good check, at `secs` past the epoch, found `packages`.
fn status(secs: u64, packages: Vec<Package>) -> Status {
    let json = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/info-installed.json"
    ))
    .expect("the info fixture");
    let relations = relations::parse(&json, &packages).expect("the fixture lists them");
    Status {
        rules: Default::default(),
        last_good: Some(GoodCheck {
            at: SystemTime::UNIX_EPOCH + Duration::from_secs(secs),
            packages,
            relations: Ok(relations),
        }),
        failure: None,
        running: false,
        changing: None,
    }
}

/// A row as the outline view shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    level: NSInteger,
    title: String,
    installed: String,
    available: String,
    /// The tick box's state, if the row has one.
    tick: Option<bool>,
    /// Whether the tick box takes clicks.
    enabled: bool,
    expandable: bool,
}

/// The text a cell shows, and its tick box's state and whether it takes
/// clicks, if it is one.
fn cell_of(view: &NSView) -> (String, Option<bool>, bool) {
    if let Some(button) = view.downcast_ref::<NSButton>() {
        return (
            button.title().to_string(),
            Some(button.state() == NSControlStateValueOn),
            button.isEnabled(),
        );
    }
    let field = view
        .downcast_ref::<NSTextField>()
        .expect("a cell is a label or a tick box");
    (field.stringValue().to_string(), None, false)
}

fn rows(packages: &Packages) -> Vec<Seen> {
    let outline = packages.outline();
    (0..outline.numberOfRows())
        .map(|row| {
            let cell = |column| {
                let view = outline
                    .viewAtColumn_row_makeIfNecessary(column, row, true)
                    .unwrap_or_else(|| panic!("no view at column {column}, row {row}"));
                cell_of(&view)
            };
            let (title, tick, enabled) = cell(0);
            Seen {
                level: outline.levelForRow(row),
                title,
                installed: cell(1).0,
                available: cell(2).0,
                tick,
                enabled,
                expandable: packages.is_expandable(row),
            }
        })
        .collect()
}

/// The rows as (level, title, tick).
fn outline_of(packages: &Packages) -> Vec<(NSInteger, String, Option<bool>)> {
    rows(packages)
        .into_iter()
        .map(|seen| (seen.level, seen.title, seen.tick))
        .collect()
}

/// The first row titled `title` at `level`.
fn row_of(packages: &Packages, level: NSInteger, title: &str) -> NSInteger {
    let index = rows(packages)
        .iter()
        .position(|seen| seen.level == level && seen.title == title)
        .unwrap_or_else(|| panic!("no row {title:?} at level {level}"));
    NSInteger::try_from(index).expect("a row number")
}

/// Clicks the tick box of the row `row`.
fn click_tick(packages: &Packages, row: NSInteger) {
    click_column(packages, row, 0);
}

fn click_column(packages: &Packages, row: NSInteger, column: NSInteger) {
    let view = packages
        .outline()
        .viewAtColumn_row_makeIfNecessary(column, row, true)
        .expect("a cell");
    let button = view.downcast_ref::<NSButton>().expect("a tick box");
    window::click(button);
}

/// Lays the window out, so the outline view makes its rows' views.
fn lay_out(packages: &Packages) {
    packages.window().display();
}

fn key(kind: Kind, name: &str) -> Key {
    Key::new(kind, name)
}

/// A window showing the packages, with zstd ticked and Upgrade… clicked:
/// returns it and the request it sent.
fn asking(mtm: MainThreadMarker) -> (Fixture, Request) {
    let fixture = fixture(mtm);
    let packages = &fixture.packages;
    packages.set_status(&status(1, outdated()));
    lay_out(packages);
    click_tick(packages, row_of(packages, 1, "zstd"));
    window::click(packages.button(Button::Upgrade));
    let Ok(Input::Plan(request)) = fixture.inputs.try_recv() else {
        panic!("Upgrade… sent no plan");
    };
    assert_eq!(request.keys(), [key(Kind::Formula, "zstd")]);
    (fixture, request)
}

/// A window whose upgrade of zstd runs: returns it, the request and the
/// upgrade's stopper.
fn upgrading(mtm: MainThreadMarker) -> (Fixture, Request, Stopper) {
    let (fixture, request) = asking(mtm);
    fixture.packages.planned(&plan(&request));
    fixture.packages.answer_box(true);
    let Ok(Input::Run(sent, stopper)) = fixture.inputs.try_recv() else {
        panic!("Upgrade in the box sent no upgrade");
    };
    assert_eq!(sent, request);
    (fixture, request, stopper)
}

/// brew's plan for `request`: one text, ending in a newline.
fn plan(request: &Request) -> Plan {
    Plan {
        request: request.clone(),
        result: Ok(vec!["==> Would upgrade zstd\n".to_owned()]),
    }
}

/// The message of the alert the window holds, if it holds one.
fn sheet_message(packages: &Packages) -> Option<String> {
    packages
        .sheet()
        .map(|alert| alert.messageText().to_string())
}

fn shown(view: &NSView) -> bool {
    !view.isHidden()
}

/// The buttons shown, each with whether it takes clicks.
fn buttons(packages: &Packages) -> Vec<(Button, bool)> {
    [
        Button::SelectAll,
        Button::SelectNone,
        Button::Upgrade,
        Button::Install,
        Button::Stop,
        Button::Done,
    ]
    .into_iter()
    .filter(|button| shown(packages.button(*button)))
    .map(|button| (button, packages.button(button).isEnabled()))
    .collect()
}

fn text_of(area: &NSScrollView) -> String {
    area.documentView()
        .and_then(|view| view.downcast::<NSTextView>().ok())
        .expect("a text view")
        .string()
        .to_string()
}

/// Chooses `tab` on the tabs' control, as a click on its segment does.
fn choose(packages: &Packages, tab: Tab) {
    let segment = window::TABS
        .iter()
        .position(|shown| *shown == tab)
        .expect("a segment for each tab");
    packages
        .tabs()
        .setSelectedSegment(NSInteger::try_from(segment).expect("a segment number"));
    window::send_action(packages.tabs());
}

/// Types `text` in the search field and presses Return.
fn search_for(packages: &Packages, text: &str) {
    packages
        .search_field()
        .setStringValue(&NSString::from_str(text));
    window::send_action(packages.search_field());
}

/// The answer to a search for "fire": the info fixture's packages, which
/// list 3 of 6 formulae and 5 of 16 casks.
fn fire() -> Search {
    let json = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/info-found.json"
    ))
    .expect("the info fixture");
    let listed = |kind, count| Listed {
        count,
        packages: search::parse_info(&json, kind).expect("the fixture parses"),
    };
    Search {
        query: Query::new("fire").expect("a text"),
        result: Ok(Results {
            formulae: listed(Kind::Formula, 6),
            casks: listed(Kind::Cask, 16),
        }),
    }
}

/// A row of the Install tab's list as its outline view shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResultRow {
    level: NSInteger,
    title: String,
    version: String,
    description: String,
    /// The tick box's state, if the row has one.
    tick: Option<bool>,
    /// Whether the tick box takes clicks.
    enabled: bool,
}

fn result_rows(packages: &Packages) -> Vec<ResultRow> {
    let outline = packages.results_outline();
    (0..outline.numberOfRows())
        .map(|row| {
            let cell = |column| {
                let view = outline
                    .viewAtColumn_row_makeIfNecessary(column, row, true)
                    .unwrap_or_else(|| panic!("no view at column {column}, row {row}"));
                cell_of(&view)
            };
            let (title, tick, enabled) = cell(0);
            ResultRow {
                level: outline.levelForRow(row),
                title,
                version: cell(1).0,
                description: cell(2).0,
                tick,
                enabled,
            }
        })
        .collect()
}

/// The row of the Install tab's list titled `title`.
fn result_row_of(packages: &Packages, title: &str) -> NSInteger {
    let index = result_rows(packages)
        .iter()
        .position(|seen| seen.title == title)
        .unwrap_or_else(|| panic!("no row {title:?} in the list"));
    NSInteger::try_from(index).expect("a row number")
}

/// Clicks the tick box of the Install tab's row `row`.
fn click_found_tick(packages: &Packages, row: NSInteger) {
    let view = packages
        .results_outline()
        .viewAtColumn_row_makeIfNecessary(0, row, true)
        .expect("a cell");
    let button = view.downcast_ref::<NSButton>().expect("a tick box");
    window::click(button);
}

/// A window on its Install tab that searched for "fire" and lists what it
/// found; the search sent is taken from its inputs.
fn found(mtm: MainThreadMarker) -> Fixture {
    let fixture = fixture(mtm);
    let packages = &fixture.packages;
    choose(packages, Tab::Install);
    search_for(packages, "fire");
    let Ok(Input::Search(query)) = fixture.inputs.try_recv() else {
        panic!("Return sent no search");
    };
    assert_eq!(query.text(), "fire");
    packages.searched(&fire());
    lay_out(packages);
    fixture
}

/// brew's plan for the install `request`.
fn install_plan(request: &Request) -> Plan {
    Plan {
        request: request.clone(),
        result: Ok(vec![
            "==> Would install 1 formula:\narrayfire 3.10.1\n".to_owned(),
        ]),
    }
}

/// A window whose install of arrayfire runs: returns it, the request and
/// the install's stopper.
fn installing(mtm: MainThreadMarker) -> (Fixture, Request, Stopper) {
    let fixture = found(mtm);
    let packages = &fixture.packages;
    click_found_tick(packages, result_row_of(packages, "arrayfire"));
    window::click(packages.button(Button::Install));
    let Ok(Input::Plan(request)) = fixture.inputs.try_recv() else {
        panic!("Install… sent no plan");
    };
    packages.planned(&install_plan(&request));
    packages.answer_box(true);
    let Ok(Input::Run(sent, stopper)) = fixture.inputs.try_recv() else {
        panic!("Install in the box sent no install");
    };
    assert_eq!(sent, request);
    (fixture, request, stopper)
}

/// Whether the window's first responder is `view`.
fn takes_the_keys(packages: &Packages, view: &NSView) -> bool {
    packages
        .window()
        .firstResponder()
        .is_some_and(|first| std::ptr::eq(Retained::as_ptr(&first).cast::<NSView>(), view))
}

fn the_tree_follows_the_model(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    let packages = &fixture.packages;
    assert_eq!(
        packages.window().title().to_string(),
        "Upgrade Homebrew Packages"
    );
    assert!(
        !packages.window().isReleasedWhenClosed(),
        "closing hides the window"
    );
    let titles: Vec<_> = packages
        .outline()
        .tableColumns()
        .iter()
        .map(|column| column.title().to_string())
        .collect();
    assert_eq!(
        titles,
        ["Package", "Installed", "Available", "Ignore", "Auto-update"]
    );
    assert_eq!(packages.outline().numberOfRows(), 0, "no list yet");

    packages.set_status(&status(1, outdated()));
    lay_out(packages);
    let seen = |level, title: &str, installed: &str, available: &str, tick, expandable| Seen {
        level,
        title: title.to_owned(),
        installed: installed.to_owned(),
        available: available.to_owned(),
        tick,
        enabled: tick.is_some(),
        expandable,
    };
    assert_eq!(
        rows(packages),
        [
            seen(0, "Formulae (4)", "", "", None, true),
            seen(1, "libtiff (pinned)", "4.7.1_1", "4.7.2", None, true),
            seen(1, "lz4", "1.10.0", "1.11.1", Some(false), true),
            seen(1, "xz", "5.8.4", "5.8.5", Some(false), true),
            seen(1, "zstd", "1.5.7_1", "1.6.0", Some(false), true),
            seen(0, "Casks (2)", "", "", None, true),
            seen(
                1,
                "gstreamer-runtime",
                "1.26.9",
                "1.28.6",
                Some(false),
                true
            ),
            seen(1, "wine-stable", "10.0_3", "11.0_1", Some(false), true),
        ]
    );

    packages.expand(row_of(packages, 1, "zstd"));
    lay_out(packages);
    let row = row_of(packages, 1, "zstd");
    let under: Vec<_> = rows(packages)
        .into_iter()
        .skip(usize::try_from(row).expect("a row number") + 1)
        .take(2)
        .collect();
    assert_eq!(
        under,
        [
            seen(2, "Needs (2)", "", "", None, true),
            seen(2, "Used by (1)", "", "", None, true),
        ]
    );
    packages.expand(row + 1);
    lay_out(packages);
    let needs: Vec<_> = rows(packages)
        .into_iter()
        .skip(usize::try_from(row).expect("a row number") + 2)
        .take(2)
        .collect();
    assert_eq!(
        needs,
        [
            seen(3, "lz4", "1.10.0", "1.11.1", Some(false), false),
            seen(3, "xz", "5.8.4", "5.8.5", Some(false), false),
        ],
        "under Needs a package offers only its own Needs"
    );
}

fn a_tick_box_ticks_its_package_everywhere(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    let packages = &fixture.packages;
    packages.set_status(&status(1, outdated()));
    lay_out(packages);
    packages.expand(row_of(packages, 1, "libtiff (pinned)"));
    lay_out(packages);
    packages.expand(row_of(packages, 2, "Needs (2)"));
    lay_out(packages);
    assert!(!packages.button(Button::Upgrade).isEnabled());
    click_tick(packages, row_of(packages, 1, "zstd"));
    lay_out(packages);
    let zstd: Vec<_> = outline_of(packages)
        .into_iter()
        .filter(|(_, title, _)| title == "zstd")
        .collect();
    assert_eq!(
        zstd,
        [
            (3, "zstd".to_owned(), Some(true)),
            (1, "zstd".to_owned(), Some(true))
        ],
        "under libtiff's Needs and in Formulae"
    );
    assert!(packages.button(Button::Upgrade).isEnabled());
    assert_eq!(packages.status().stringValue().to_string(), "1 ticked");
    click_tick(packages, row_of(packages, 3, "zstd"));
    let ticked = outline_of(packages)
        .into_iter()
        .filter(|(_, _, tick)| *tick == Some(true))
        .count();
    assert_eq!(ticked, 0, "unticked everywhere");
    assert!(!packages.button(Button::Upgrade).isEnabled());
}

fn select_all_and_none_tick_every_unpinned_package(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    let packages = &fixture.packages;
    packages.set_status(&status(1, outdated()));
    lay_out(packages);
    window::click(packages.button(Button::SelectAll));
    let ticks: Vec<_> = outline_of(packages)
        .into_iter()
        .filter_map(|(_, title, tick)| tick.map(|tick| (title, tick)))
        .collect();
    assert_eq!(
        ticks,
        [
            ("lz4".to_owned(), true),
            ("xz".to_owned(), true),
            ("zstd".to_owned(), true),
            ("gstreamer-runtime".to_owned(), true),
            ("wine-stable".to_owned(), true),
        ]
    );
    window::click(packages.button(Button::SelectNone));
    assert!(
        outline_of(packages)
            .iter()
            .all(|(_, _, tick)| *tick != Some(true))
    );
}

fn output_lines_append_to_the_text_view(mtm: MainThreadMarker) {
    let (fixture, request, _) = upgrading(mtm);
    let packages = &fixture.packages;
    assert_eq!(text_of(packages.output_area()), "");
    packages.run_output("==> Upgrading zstd");
    packages.run_output("Warning: a stand-in upgrades nothing");
    assert_eq!(
        packages.output().string().to_string(),
        "==> Upgrading zstd\nWarning: a stand-in upgrades nothing\n"
    );

    packages.ran(&Ran {
        request: request.clone(),
        runs: vec![(Kind::Formula, Ended::Finished)],
    });
    window::click(packages.button(Button::Done));
    window::click(packages.button(Button::SelectAll));
    window::click(packages.button(Button::Upgrade));
    let Ok(Input::Plan(next)) = fixture.inputs.try_recv() else {
        panic!("Upgrade… sent no plan");
    };
    packages.planned(&plan(&next));
    assert_eq!(
        text_of(packages.output_area()),
        "==> Upgrading zstd\nWarning: a stand-in upgrades nothing\n",
        "kept until Upgrade"
    );
    packages.answer_box(true);
    assert_eq!(
        text_of(packages.output_area()),
        "",
        "a new upgrade's output"
    );
}

fn the_output_keeps_its_last_lines(mtm: MainThreadMarker) {
    let (fixture, _, _) = upgrading(mtm);
    let packages = &fixture.packages;
    for line in 0..OUTPUT_LINES + 2 {
        packages.run_output(&format!("line {line}"));
    }
    let text = packages.output().string().to_string();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), OUTPUT_LINES);
    assert_eq!(lines.first().copied(), Some("line 2"));
    assert_eq!(
        lines.last().copied(),
        Some(format!("line {}", OUTPUT_LINES + 1).as_str())
    );
}

fn the_chicken_box_is_an_alert_with_the_plan(mtm: MainThreadMarker) {
    let confirmation = Confirmation {
        message: "Upgrade with Homebrew?".to_owned(),
        informative: "You ticked zstd. An upgrade cannot be undone.".to_owned(),
        plan: "==> Would upgrade 1 dependency:\nlz4 1.10.0 -> 1.11.1".to_owned(),
        yes: "Upgrade".to_owned(),
    };
    let alert = window::chicken_box(&confirmation, mtm);
    assert_eq!(alert.messageText().to_string(), confirmation.message);
    assert_eq!(
        alert.informativeText().to_string(),
        confirmation.informative
    );
    let area = alert
        .accessoryView()
        .and_then(|view| view.downcast::<NSScrollView>().ok())
        .expect("a scroll view below the text");
    assert_eq!(text_of(&area), confirmation.plan);
    let buttons: Vec<_> = alert
        .buttons()
        .iter()
        .map(|button| {
            (
                button.title().to_string(),
                button.keyEquivalent().to_string(),
            )
        })
        .collect();
    assert_eq!(
        buttons,
        [
            ("Upgrade".to_owned(), "\r".to_owned()),
            ("Cancel".to_owned(), "\u{1b}".to_owned())
        ]
    );
    let install = Confirmation {
        yes: "Install".to_owned(),
        ..confirmation.clone()
    };
    let titles: Vec<_> = window::chicken_box(&install, mtm)
        .buttons()
        .iter()
        .map(|button| button.title().to_string())
        .collect();
    assert_eq!(titles, ["Install", "Cancel"]);
    let quit = window::quit_box("Stop the install and quit?", mtm);
    assert_eq!(quit.messageText().to_string(), "Stop the install and quit?");
    let buttons: Vec<_> = quit
        .buttons()
        .iter()
        .map(|button| button.title().to_string())
        .collect();
    assert_eq!(buttons, ["Stop and Quit", "Cancel"]);
}

fn each_phase_shows_its_views(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    let packages = &fixture.packages;
    assert!(shown(packages.tree()) && !shown(packages.output_area()));
    assert!(!shown(packages.spinner()));
    assert_eq!(
        buttons(packages),
        [
            (Button::SelectAll, false),
            (Button::SelectNone, false),
            (Button::Upgrade, false),
        ],
        "no list yet"
    );

    let (fixture, request) = asking(mtm);
    let packages = &fixture.packages;
    lay_out(packages);
    assert!(matches!(packages.phase(), Phase::Planning(_)));
    assert!(shown(packages.spinner()) && shown(packages.tree()));
    assert_eq!(
        packages.status().stringValue().to_string(),
        "Asking Homebrew what it would upgrade…"
    );
    assert_eq!(
        buttons(packages),
        [
            (Button::SelectAll, false),
            (Button::SelectNone, false),
            (Button::Upgrade, false),
        ]
    );
    assert!(
        rows(packages)
            .iter()
            .filter(|seen| seen.tick.is_some())
            .all(|seen| !seen.enabled),
        "the tree is locked"
    );
    packages.expand(row_of(packages, 1, "zstd"));
    lay_out(packages);
    packages.expand(row_of(packages, 2, "Needs (2)"));
    lay_out(packages);
    let made_since: Vec<_> = rows(packages)
        .into_iter()
        .filter(|seen| seen.level == 3)
        .map(|seen| (seen.title, seen.tick, seen.enabled))
        .collect();
    assert_eq!(
        made_since,
        [
            ("lz4".to_owned(), Some(false), false),
            ("xz".to_owned(), Some(false), false)
        ],
        "rows opened while it is locked are locked too"
    );

    packages.planned(&plan(&request));
    assert!(matches!(packages.phase(), Phase::Confirming { .. }));
    assert!(!shown(packages.spinner()));
    packages.answer_box(false);
    assert_eq!(packages.phase(), Phase::Browsing { notice: None });
    assert!(packages.button(Button::Upgrade).isEnabled(), "still ticked");

    let (fixture, request, stopper) = upgrading(mtm);
    let packages = &fixture.packages;
    assert!(!shown(packages.tree()) && shown(packages.output_area()));
    assert!(shown(packages.spinner()));
    assert_eq!(packages.status().stringValue().to_string(), "Upgrading…");
    assert_eq!(buttons(packages), [(Button::Stop, true)]);
    packages
        .window()
        .makeFirstResponder(Some(packages.output()));
    packages.open(Tab::Upgrade);
    assert!(
        takes_the_keys(packages, packages.output()),
        "Upgrade… during a run leaves the keys where they are"
    );
    window::click(packages.button(Button::Stop));
    assert!(stopper.stopped(), "Stop told the worker");
    assert_eq!(packages.status().stringValue().to_string(), "Stopping…");
    assert_eq!(buttons(packages), [(Button::Stop, false)]);

    packages.ran(&Ran {
        request,
        runs: vec![(Kind::Formula, Ended::Stopped)],
    });
    assert!(!shown(packages.tree()) && shown(packages.output_area()));
    assert!(!shown(packages.spinner()));
    assert_eq!(packages.status().stringValue().to_string(), "Stopped");
    assert_eq!(buttons(packages), [(Button::Done, true)]);
    window::click(packages.button(Button::Done));
    assert!(shown(packages.tree()) && !shown(packages.output_area()));
    assert_eq!(fixture.quits.get(), 0);
}

fn a_failed_plan_shows_its_reason(mtm: MainThreadMarker) {
    let (fixture, request) = asking(mtm);
    let packages = &fixture.packages;
    let reason = "brew upgrade --dry-run --formula zstd failed: brew exited with status 1";
    packages.planned(&Plan {
        request,
        result: Err(reason.to_owned()),
    });
    assert_eq!(packages.status().stringValue().to_string(), reason);
    assert!(shown(packages.tree()) && !shown(packages.spinner()));
    assert!(packages.button(Button::Upgrade).isEnabled());
    assert_eq!(sheet_message(packages), None, "no chicken box");
}

fn the_plan_asked_for_brings_the_chicken_box_once(mtm: MainThreadMarker) {
    let (fixture, request) = asking(mtm);
    let packages = &fixture.packages;
    assert_eq!(sheet_message(packages), None, "not before the plan");
    packages.planned(&plan(&request));
    let alert = packages.sheet().expect("the chicken box");
    assert_eq!(alert.messageText().to_string(), "Upgrade with Homebrew?");
    assert!(
        alert
            .informativeText()
            .to_string()
            .starts_with("You ticked zstd. "),
        "{}",
        alert.informativeText()
    );
    let area = alert
        .accessoryView()
        .and_then(|view| view.downcast::<NSScrollView>().ok())
        .expect("the plan below the text");
    assert_eq!(text_of(&area), "==> Would upgrade zstd");

    packages.planned(&plan(&request));
    let again = packages.sheet().expect("still the chicken box");
    assert_eq!(
        Retained::as_ptr(&again),
        Retained::as_ptr(&alert),
        "the same plan again brings no second box"
    );
    packages.answer_box(false);
    assert_eq!(sheet_message(packages), None, "Cancel takes it away");
    packages.planned(&plan(&request));
    assert_eq!(sheet_message(packages), None, "a plan not asked for");
    assert_eq!(packages.phase(), Phase::Browsing { notice: None });

    let (fixture, _, _) = upgrading(mtm);
    assert_eq!(
        sheet_message(&fixture.packages),
        None,
        "Upgrade takes it away"
    );
}

fn quit_asks_during_an_upgrade_and_quits_once_it_has_ended(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    fixture.packages.quit();
    assert_eq!(fixture.quits.get(), 1, "no upgrade runs: Quit quits");

    let (fixture, request, stopper) = upgrading(mtm);
    let packages = &fixture.packages;
    packages.quit();
    assert_eq!(fixture.quits.get(), 0, "Quit asks first");
    assert_eq!(
        sheet_message(packages).as_deref(),
        Some("Stop the upgrade and quit?")
    );
    packages.answer_quit(false);
    assert!(!stopper.stopped() && fixture.quits.get() == 0, "Cancel");
    assert_eq!(sheet_message(packages), None);
    packages.quit();
    packages.answer_quit(true);
    assert_eq!(sheet_message(packages), None);
    assert!(stopper.stopped(), "Stop and Quit stops the upgrade");
    assert_eq!(fixture.quits.get(), 0, "and waits for it to end");
    packages.ran(&Ran {
        request,
        runs: vec![(Kind::Formula, Ended::Stopped)],
    });
    assert_eq!(fixture.quits.get(), 1);
}

fn a_new_list_keeps_open_rows_and_ticks(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    let packages = &fixture.packages;
    packages.set_status(&status(1, outdated()));
    lay_out(packages);
    packages.expand(row_of(packages, 1, "zstd"));
    packages.collapse(row_of(packages, 0, "Casks (2)"));
    lay_out(packages);
    click_tick(packages, row_of(packages, 1, "zstd"));
    let before = outline_of(packages);

    let zstd = row_of(packages, 1, "zstd");
    let made = |packages: &Packages| {
        packages
            .outline()
            .viewAtColumn_row_makeIfNecessary(0, zstd, false)
            .map(|view| Retained::as_ptr(&view))
    };
    let cell = made(packages);
    assert!(cell.is_some());
    packages.set_status(&status(1, outdated()));
    assert_eq!(
        made(packages),
        cell,
        "a status from the same check leaves the tree as it is"
    );

    packages.set_status(&status(2, outdated()));
    lay_out(packages);
    assert_eq!(outline_of(packages), before);
    assert!(packages.is_expanded(row_of(packages, 1, "zstd")));
    assert!(
        !packages.is_expanded(row_of(packages, 0, "Casks (2)")),
        "a closed group stays closed"
    );

    let without_xz: Vec<_> = outdated()
        .into_iter()
        .filter(|package| package.name != "xz")
        .collect();
    packages.set_status(&status(3, without_xz));
    lay_out(packages);
    let titles: Vec<_> = outline_of(packages)
        .into_iter()
        .map(|(level, title, _)| (level, title))
        .collect();
    let expected: Vec<_> = [
        (0, "Formulae (3)"),
        (1, "libtiff (pinned)"),
        (1, "lz4"),
        (1, "zstd"),
        (2, "Needs (1)"),
        (2, "Used by (1)"),
        (0, "Casks (2)"),
    ]
    .into_iter()
    .map(|(level, title)| (level, title.to_owned()))
    .collect();
    assert_eq!(titles, expected);
    assert_eq!(
        packages.status().stringValue().to_string(),
        "1 ticked",
        "zstd stays ticked"
    );
}

fn the_tabs_control_chooses_the_tab(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    let packages = &fixture.packages;
    let tabs = packages.tabs();
    let labels: Vec<_> = (0..tabs.segmentCount())
        .map(|segment| tabs.labelForSegment(segment).map(|label| label.to_string()))
        .collect();
    assert_eq!(
        labels,
        [Some("Upgrade".to_owned()), Some("Install".to_owned())]
    );
    assert_eq!(tabs.selectedSegment(), 0);
    assert!(tabs.isEnabled());
    assert!(shown(packages.tree()));
    assert!(!shown(packages.search_field()) && !shown(packages.results()));

    choose(packages, Tab::Install);
    assert_eq!(packages.tab(), Tab::Install);
    assert_eq!(tabs.selectedSegment(), 1);
    assert_eq!(
        packages.window().title().to_string(),
        "Install Homebrew Packages"
    );
    assert!(shown(packages.search_field()) && shown(packages.results()));
    assert!(!shown(packages.tree()) && !shown(packages.output_area()));
    assert!(
        packages.search_field().currentEditor().is_some(),
        "the search field takes the keys"
    );
    assert_eq!(
        packages
            .search_field()
            .placeholderString()
            .map(|text| text.to_string())
            .as_deref(),
        Some(window::SEARCH_PLACEHOLDER)
    );
    let titles: Vec<_> = packages
        .results_outline()
        .tableColumns()
        .iter()
        .map(|column| column.title().to_string())
        .collect();
    assert_eq!(titles, ["Package", "Version", "Description"]);
    assert_eq!(
        buttons(packages),
        [(Button::SelectNone, false), (Button::Install, false)]
    );
    assert_eq!(packages.status().stringValue().to_string(), "0 ticked");

    choose(packages, Tab::Upgrade);
    assert_eq!(tabs.selectedSegment(), 0);
    assert_eq!(
        packages.window().title().to_string(),
        "Upgrade Homebrew Packages"
    );
    assert!(shown(packages.tree()));
    assert!(!shown(packages.search_field()) && !shown(packages.results()));
    assert!(
        takes_the_keys(packages, packages.outline()),
        "the tree takes the keys"
    );

    packages.set_status(&status(1, outdated()));
    lay_out(packages);
    click_tick(packages, row_of(packages, 1, "zstd"));
    window::click(packages.button(Button::Upgrade));
    assert!(!tabs.isEnabled(), "no tab switch while asking");
    choose(packages, Tab::Install);
    assert_eq!(packages.tab(), Tab::Upgrade);
    assert_eq!(tabs.selectedSegment(), 0, "the control shows the tab shown");
}

fn the_tabs_control_sits_above_both_tabs_lists(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    let packages = &fixture.packages;
    let top = |frame: NSRect| frame.origin.y + frame.size.height;
    let tabs = packages.tabs().frame();
    let field = packages.search_field().frame();
    let results = packages.results().frame();
    let tree = packages.tree().frame();
    assert!(
        tabs.origin.y > top(field),
        "the tabs above the search field"
    );
    assert!(
        field.origin.y > top(results),
        "the search field above the list"
    );
    assert_eq!(top(field), top(tree), "the search field tops the tab");
    assert_eq!(results.origin.y, tree.origin.y);
    assert_eq!(
        (results.origin.x, results.size.width),
        (tree.origin.x, tree.size.width)
    );
    assert_eq!(
        packages.output_area().frame(),
        tree,
        "the output where the tree is"
    );
    let width = packages
        .window()
        .contentView()
        .expect("a content view")
        .frame()
        .size
        .width;
    let centre = tabs.origin.x + tabs.size.width / 2.0;
    assert!((centre - width / 2.0).abs() <= 1.0, "the tabs centred");
}

fn return_in_the_search_field_sends_the_trimmed_text(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    let packages = &fixture.packages;
    choose(packages, Tab::Install);
    search_for(packages, "  fire ");
    let Ok(Input::Search(query)) = fixture.inputs.try_recv() else {
        panic!("Return sent no search");
    };
    assert_eq!(query.text(), "fire");
    assert!(shown(packages.spinner()));
    assert_eq!(
        packages.status().stringValue().to_string(),
        "Searching Homebrew for “fire”…"
    );
    search_for(packages, "fire");
    assert!(
        matches!(fixture.inputs.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "the text of the search running is sent again"
    );
    packages.searched(&fire());
    assert!(!shown(packages.spinner()));
    assert_eq!(packages.status().stringValue().to_string(), "0 ticked");
    assert!(packages.results_outline().numberOfRows() > 0);
    search_for(packages, "   ");
    assert!(
        matches!(fixture.inputs.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "a blank text was sent"
    );
    assert_eq!(
        packages.results_outline().numberOfRows(),
        0,
        "a blank text empties the list"
    );
}

fn a_search_answer_lists_what_it_found(mtm: MainThreadMarker) {
    let fixture = found(mtm);
    let packages = &fixture.packages;
    let seen =
        |level, title: &str, version: &str, description: &str, tick: Option<bool>| ResultRow {
            level,
            title: title.to_owned(),
            version: version.to_owned(),
            description: description.to_owned(),
            tick,
            enabled: tick.is_some(),
        };
    let more = |count: &str| format!("{count} more not shown: a longer text narrows the search");
    assert_eq!(
        result_rows(packages),
        [
            seen(0, "Formulae (6)", "", "", None),
            seen(
                1,
                "arrayfire",
                "3.10.1",
                "General purpose GPU library",
                Some(false)
            ),
            seen(
                1,
                "gh (installed)",
                "2.106.1",
                "GitHub command-line tool",
                None
            ),
            seen(
                1,
                "go",
                "1.27.5",
                "Open source programming language to build simple/reliable/efficient software",
                Some(false)
            ),
            seen(1, &more("3"), "", "", None),
            seen(0, "Casks (16)", "", "", None),
            seen(
                1,
                "firefox",
                "162.0",
                "(Mozilla Firefox) Web browser",
                Some(false)
            ),
            seen(
                1,
                "firefox@nightly",
                "164.0a1",
                "(Mozilla Firefox Nightly) Web browser",
                Some(false)
            ),
            seen(
                1,
                "claude (installed)",
                "18.57950.1",
                "(Claude) Anthropic's official Claude AI desktop app",
                None
            ),
            seen(
                1,
                "firebase-admin (disabled)",
                "1.0.1",
                "(Firebase Admin) Admin user interface for Firebase",
                None
            ),
            seen(
                1,
                "firefly-shimmer (deprecated)",
                "2.2.2",
                "(Firefly Shimmer) Official wallet for IOTA",
                Some(false)
            ),
            seen(1, &more("11"), "", "", None),
        ]
    );
    let description = packages
        .results_outline()
        .viewAtColumn_row_makeIfNecessary(2, 1, true)
        .expect("a cell");
    let description = description.downcast_ref::<NSTextField>().expect("a label");
    assert_eq!(
        description.lineBreakMode(),
        NSLineBreakMode::ByTruncatingTail,
        "a long description ends in …"
    );

    packages.collapse_found(result_row_of(packages, "Casks (16)"));
    search_for(packages, "fire");
    assert!(matches!(fixture.inputs.try_recv(), Ok(Input::Search(_))));
    packages.searched(&fire());
    lay_out(packages);
    let titles: Vec<_> = result_rows(packages)
        .into_iter()
        .map(|seen| seen.title)
        .collect();
    assert_eq!(
        titles.last().map(String::as_str),
        Some("Casks (16)"),
        "a closed group stays closed: {titles:?}"
    );
    assert_eq!(titles.len(), 6, "an open group stays open: {titles:?}");
}

fn an_install_runs_from_the_install_tab_and_searches_again(mtm: MainThreadMarker) {
    let fixture = found(mtm);
    let packages = &fixture.packages;
    assert_eq!(
        buttons(packages),
        [(Button::SelectNone, false), (Button::Install, false)]
    );
    click_found_tick(packages, result_row_of(packages, "arrayfire"));
    assert_eq!(
        buttons(packages),
        [(Button::SelectNone, true), (Button::Install, true)]
    );
    assert_eq!(packages.status().stringValue().to_string(), "1 ticked");
    let arrayfire = result_row_of(packages, "arrayfire");
    click_found_tick(packages, arrayfire);
    assert_eq!(packages.status().stringValue().to_string(), "0 ticked");
    click_found_tick(packages, arrayfire);
    window::click(packages.button(Button::SelectNone));
    assert_eq!(
        result_rows(packages)[usize::try_from(arrayfire).expect("a row")].tick,
        Some(false)
    );
    click_found_tick(packages, arrayfire);
    choose(packages, Tab::Install);
    let editor = packages
        .search_field()
        .currentEditor()
        .expect("the search field takes the keys");
    editor.setString(&NSString::from_str("firefox"));
    window::click(packages.button(Button::Install));
    let Ok(Input::Plan(request)) = fixture.inputs.try_recv() else {
        panic!("Install… sent no plan");
    };
    assert_eq!(request.verb(), Verb::Install);
    assert_eq!(request.keys(), [key(Kind::Formula, "arrayfire")]);
    assert_eq!(
        packages.status().stringValue().to_string(),
        "Asking Homebrew what it would install…"
    );
    assert!(!packages.tabs().isEnabled() && !packages.search_field().isEnabled());
    assert!(
        packages.search_field().currentEditor().is_none(),
        "the search field gives up the keys"
    );
    assert_eq!(
        packages.search_field().stringValue().to_string(),
        "firefox",
        "and keeps the text typed"
    );
    choose(packages, Tab::Install);
    assert!(
        packages.search_field().currentEditor().is_none(),
        "the search field takes no keys while asking"
    );
    assert!(
        result_rows(packages)
            .iter()
            .filter(|seen| seen.tick.is_some())
            .all(|seen| !seen.enabled),
        "the list is locked"
    );
    packages.searched(&fire());
    lay_out(packages);
    assert!(
        result_rows(packages)
            .iter()
            .filter(|seen| seen.tick.is_some())
            .all(|seen| !seen.enabled),
        "a list that comes while asking is locked too"
    );

    packages.planned(&install_plan(&request));
    let alert = packages.sheet().expect("the chicken box");
    assert_eq!(alert.messageText().to_string(), "Install with Homebrew?");
    assert!(
        alert
            .informativeText()
            .to_string()
            .starts_with("You ticked arrayfire. "),
        "{}",
        alert.informativeText()
    );
    let answers: Vec<_> = alert
        .buttons()
        .iter()
        .map(|button| {
            (
                button.title().to_string(),
                button.keyEquivalent().to_string(),
            )
        })
        .collect();
    assert_eq!(
        answers,
        [
            ("Install".to_owned(), "\r".to_owned()),
            ("Cancel".to_owned(), "\u{1b}".to_owned())
        ]
    );
    packages.answer_box(false);
    assert_eq!(packages.phase(), Phase::Browsing { notice: None });
    assert!(shown(packages.results()) && packages.search_field().isEnabled());

    window::click(packages.button(Button::Install));
    let Ok(Input::Plan(request)) = fixture.inputs.try_recv() else {
        panic!("Install… sent no plan");
    };
    packages.planned(&install_plan(&request));
    packages.answer_box(true);
    let Ok(Input::Run(sent, _)) = fixture.inputs.try_recv() else {
        panic!("Install in the box sent no install");
    };
    assert_eq!(sent, request);
    assert!(shown(packages.output_area()));
    assert!(!shown(packages.results()) && !shown(packages.search_field()));
    assert!(!shown(packages.tree()));
    assert_eq!(packages.status().stringValue().to_string(), "Installing…");
    packages.run_output("==> Installing arrayfire");
    assert_eq!(
        packages.output().string().to_string(),
        "==> Installing arrayfire\n"
    );

    packages.ran(&Ran {
        request,
        runs: vec![(Kind::Formula, Ended::Finished)],
    });
    assert_eq!(
        packages.status().stringValue().to_string(),
        "Install finished"
    );
    let Ok(Input::Search(query)) = fixture.inputs.try_recv() else {
        panic!("the install's end sent no search");
    };
    assert_eq!(query.text(), "fire");
    window::click(packages.button(Button::Done));
    assert_eq!(
        packages.window().title().to_string(),
        "Install Homebrew Packages"
    );
    assert!(shown(packages.results()) && shown(packages.search_field()));
    assert!(!shown(packages.output_area()) && !shown(packages.tree()));
    assert_eq!(
        packages.status().stringValue().to_string(),
        "Searching Homebrew for “fire”…"
    );
    assert!(shown(packages.spinner()));
    assert_eq!(fixture.quits.get(), 0);
}

fn quit_asks_during_an_install_and_searches_nothing_after(mtm: MainThreadMarker) {
    let (fixture, request, stopper) = installing(mtm);
    let packages = &fixture.packages;
    packages.quit();
    assert_eq!(
        sheet_message(packages).as_deref(),
        Some("Stop the install and quit?")
    );
    packages.answer_quit(true);
    assert!(stopper.stopped(), "Stop and Quit stops the install");
    assert_eq!(fixture.quits.get(), 0, "and waits for it to end");
    packages.ran(&Ran {
        request,
        runs: vec![(Kind::Formula, Ended::Stopped)],
    });
    assert_eq!(fixture.quits.get(), 1);
    assert!(
        matches!(fixture.inputs.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "a search was sent as the app quits"
    );
}

/// Each answer the window gave AppKit, oldest first.
fn replies(fixture: &Fixture) -> Vec<bool> {
    fixture.replies.borrow().clone()
}

/// The alert the window holds, as a pointer, so two can be told apart.
fn sheet_held(packages: &Packages) -> Option<*const objc2_app_kit::NSAlert> {
    packages.sheet().map(|alert| Retained::as_ptr(&alert))
}

const LATER: NSApplicationTerminateReply = NSApplicationTerminateReply::TerminateLater;

fn appkit_ends_the_app_at_once_with_no_run(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    assert_eq!(
        fixture.packages.should_terminate(),
        NSApplicationTerminateReply::TerminateNow
    );
    assert_eq!(sheet_message(&fixture.packages), None);
    assert_eq!(fixture.quits.get(), 0, "AppKit ends the app itself");
    assert_eq!(replies(&fixture), [false; 0], "and waits for no answer");
}

fn appkit_asks_during_an_upgrade_and_hears_the_answer(mtm: MainThreadMarker) {
    let (fixture, request, stopper) = upgrading(mtm);
    let packages = &fixture.packages;
    assert_eq!(packages.should_terminate(), LATER);
    assert_eq!(
        sheet_message(packages).as_deref(),
        Some("Stop the upgrade and quit?")
    );
    let asked = sheet_held(packages);
    assert_eq!(packages.should_terminate(), LATER, "asked again");
    assert_eq!(sheet_held(packages), asked, "the same question");
    packages.answer_quit(false);
    assert_eq!(replies(&fixture), [false], "Cancel answers no");
    assert!(!stopper.stopped(), "and the upgrade goes on");
    assert_eq!(sheet_message(packages), None);
    assert_eq!(packages.should_terminate(), LATER);
    assert_eq!(
        sheet_message(packages).as_deref(),
        Some("Stop the upgrade and quit?")
    );
    packages.answer_quit(true);
    assert!(stopper.stopped(), "Stop and Quit stops the upgrade");
    assert_eq!(replies(&fixture), [false], "and waits for it to end");
    packages.ran(&Ran {
        request,
        runs: vec![(Kind::Formula, Ended::Stopped)],
    });
    assert_eq!(replies(&fixture), [false, true], "the end answers yes");
    assert_eq!(fixture.quits.get(), 0, "AppKit ends the app itself");
}

fn appkit_asking_after_quit_waits_for_the_run_to_end(mtm: MainThreadMarker) {
    let (fixture, request, _stopper) = upgrading(mtm);
    let packages = &fixture.packages;
    packages.quit();
    let asked = sheet_held(packages);
    assert!(asked.is_some(), "Quit asks");
    assert_eq!(packages.should_terminate(), LATER);
    assert_eq!(sheet_held(packages), asked, "one question");
    packages.answer_quit(true);
    assert_eq!(replies(&fixture), [false; 0]);
    packages.ran(&Ran {
        request,
        runs: vec![(Kind::Formula, Ended::Stopped)],
    });
    assert_eq!(replies(&fixture), [true]);
    assert_eq!(fixture.quits.get(), 0, "AppKit ends the app itself");

    let (fixture, request, _stopper) = upgrading(mtm);
    let packages = &fixture.packages;
    packages.quit();
    packages.answer_quit(true);
    assert_eq!(packages.should_terminate(), LATER, "after Stop and Quit");
    assert_eq!(sheet_message(packages), None, "no question");
    packages.ran(&Ran {
        request,
        runs: vec![(Kind::Formula, Ended::Stopped)],
    });
    assert_eq!(replies(&fixture), [true]);
    assert_eq!(fixture.quits.get(), 0);
}

fn a_run_that_ends_while_the_question_shows_quits_the_app(mtm: MainThreadMarker) {
    let (fixture, request, stopper) = upgrading(mtm);
    let packages = &fixture.packages;
    packages.should_terminate();
    packages.ran(&Ran {
        request,
        runs: vec![(Kind::Formula, Ended::Finished)],
    });
    assert_eq!(sheet_message(packages), None, "the question went");
    assert_eq!(replies(&fixture), [true], "AppKit gets yes");
    assert_eq!(fixture.quits.get(), 0);
    assert!(!stopper.stopped(), "nothing was stopped");
    packages.answer_quit(false);
    assert_eq!(
        replies(&fixture),
        [true],
        "a Cancel after it answers nothing"
    );

    let (fixture, request, _stopper) = upgrading(mtm);
    let packages = &fixture.packages;
    packages.quit();
    packages.ran(&Ran {
        request,
        runs: vec![(Kind::Formula, Ended::Finished)],
    });
    assert_eq!(sheet_message(packages), None, "the question went");
    assert_eq!(fixture.quits.get(), 1, "the app quits");
    assert_eq!(replies(&fixture), [false; 0]);
}

fn appkit_asks_during_an_install_and_searches_nothing_after(mtm: MainThreadMarker) {
    let (fixture, request, stopper) = installing(mtm);
    let packages = &fixture.packages;
    assert_eq!(packages.should_terminate(), LATER);
    assert_eq!(
        sheet_message(packages).as_deref(),
        Some("Stop the install and quit?")
    );
    packages.answer_quit(true);
    assert!(stopper.stopped(), "Stop and Quit stops the install");
    packages.ran(&Ran {
        request,
        runs: vec![(Kind::Formula, Ended::Stopped)],
    });
    assert_eq!(replies(&fixture), [true]);
    assert_eq!(fixture.quits.get(), 0);
    assert!(
        matches!(fixture.inputs.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "a search was sent as the app quits"
    );
}

fn the_delegate_hands_appkits_question_to_the_window(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let fixture = fixture(mtm);
    let delegate = Delegate::new(mtm, fixture.packages.clone());
    assert_eq!(
        delegate.applicationShouldTerminate(&app),
        NSApplicationTerminateReply::TerminateNow
    );
    let (fixture, _request, _stopper) = upgrading(mtm);
    let delegate = Delegate::new(mtm, fixture.packages.clone());
    assert_eq!(delegate.applicationShouldTerminate(&app), LATER);
    assert_eq!(
        sheet_message(&fixture.packages).as_deref(),
        Some("Stop the upgrade and quit?")
    );
    assert_eq!(replies(&fixture), [false; 0]);
}

/// Tells the test of each check's end.
struct ChecksEnded(mpsc::Sender<()>);

impl Observer for ChecksEnded {
    fn status(&mut self, _status: &Status) {}

    fn checked(&mut self, _trigger: Trigger, _outcome: &Outcome) {
        // Fails only once the test has stopped listening.
        let _ = self.0.send(());
    }
}

/// A worker whose first check waits in the stand-in brew, a script in `dir`,
/// until it is cancelled. Returns once the check waits, with the sender of
/// the worker's inputs and the receiver of each check's end.
fn checking(dir: &Path) -> (Worker, mpsc::Sender<Input>, Receiver<()>) {
    let pids = dir.join("pids");
    let made = Command::new("/usr/bin/mkfifo")
        .arg(&pids)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "mkfifo {}", pids.display());
    let brew = dir.join("brew");
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-brew");
    let script = format!(
        "#!/bin/sh\nFAKE_BREW_BLOCK='{}' exec '{}' \"$@\"\n",
        pids.display(),
        fake.display()
    );
    std::fs::write(&brew, script).expect("write the stand-in");
    let made = Command::new("/bin/chmod")
        .arg("+x")
        .arg(&brew)
        .status()
        .expect("chmod runs");
    assert!(made.success(), "chmod {}", brew.display());
    let (inputs, receiver) = mpsc::channel();
    let (ended, checks) = mpsc::channel();
    let settings = Settings {
        config_file: Ok(dir.join("config.toml")),
        brew_override: Some(brew),
        timeouts: Timeouts::DEFAULT,
        clock: Clock::Wall,
        askpass: None,
    };
    let worker = Worker::spawn(settings, receiver, ChecksEnded(ended));
    // Opening the FIFO waits until the check waits in the stand-in.
    std::fs::read_to_string(&pids).expect("read the stand-in's pids");
    (worker, inputs, checks)
}

/// With no upgrade or install running, Quit and AppKit's question each
/// cancel the running check: its brew gets SIGTERM, and the check ends. The
/// worker logs each check's line on stderr, which this test, having no
/// harness, does not capture.
fn a_quit_with_no_run_cancels_the_running_check(mtm: MainThreadMarker) {
    for appkit in [false, true] {
        let dir = tempfile::tempdir().expect("temp dir");
        let (worker, inputs, checks) = checking(dir.path());
        let quits = Rc::new(Cell::new(0));
        let counted = Rc::clone(&quits);
        let packages = Packages::new(
            mtm,
            inputs,
            worker.canceller(),
            Display::Hold,
            move || counted.set(counted.get() + 1),
            |_| panic!("AppKit waits with no run"),
        );
        if appkit {
            assert_eq!(
                packages.should_terminate(),
                NSApplicationTerminateReply::TerminateNow
            );
            assert_eq!(quits.get(), 0, "AppKit ends the app itself");
        } else {
            packages.quit();
            assert_eq!(quits.get(), 1);
        }
        checks.recv().expect("the check ends, cancelled");
        // The window holds the last sender of the worker's inputs.
        drop(packages);
        worker.join().expect("the worker thread ends cleanly");
    }
}

/// A test: its name, and the function that panics if it fails.
type Test = (&'static str, fn(MainThreadMarker));

fn show_all_allows_preferences_but_not_upgrades_for_current_packages(mtm: MainThreadMarker) {
    let dir = tempfile::tempdir().expect("temp dir");
    let config = dir.path().join("config.toml");
    let fixture = fixture(mtm);
    let packages = &fixture.packages;
    packages.set_config_file(&config);
    packages.set_status(&status(1, vec![]));
    lay_out(packages);
    assert!(rows(packages).is_empty());
    window::click(packages.show_all());
    lay_out(packages);
    let formula = row_of(packages, 1, "lz4");
    assert!(rows(packages).iter().all(|row| row.tick.is_none()));
    assert!(!packages.button(Button::SelectAll).isEnabled());
    click_column(packages, formula, 3);
    lay_out(packages);
    assert!(!rows(packages).iter().any(|row| row.title == "lz4"));
    let cask = row_of(packages, 1, "wine-stable");
    click_column(packages, cask, 4);
    packages.answer_auto(true);
    let rules = brew_manager::config::Rules::load(&config).unwrap();
    assert!(rules.ignored.contains(&Key::new(Kind::Formula, "lz4")));
    assert!(
        rules
            .automatic
            .contains(&Key::new(Kind::Cask, "wine-stable"))
    );
    let mut checked = status(2, vec![]);
    checked.rules = rules.clone();
    packages.set_status(&checked);
    assert!(
        fixture
            .inputs
            .try_iter()
            .all(|input| matches!(input, Input::CheckNow(_)))
    );
    window::click(packages.show_all());
    lay_out(packages);
    assert!(!rows(packages).iter().any(|row| row.title == "node"));
    window::click(packages.show_all());
    let mut next = status(3, outdated());
    next.rules = rules;
    packages.set_status(&next);
    let Ok(Input::Automatic(request, _, _)) = fixture.inputs.try_recv() else {
        panic!("expected upgrade when the cask becomes outdated")
    };
    assert_eq!(request.keys(), [Key::new(Kind::Cask, "wine-stable")]);
}

fn package_preferences(mtm: MainThreadMarker) {
    use brew_manager::config::Rules;
    let dir = tempfile::tempdir().expect("temp dir");
    let config = dir.path().join("config.toml");
    let fixture = fixture(mtm);
    let packages = &fixture.packages;
    packages.set_config_file(&config);
    packages.set_status(&status(1, outdated()));
    lay_out(packages);
    let row = row_of(packages, 1, "wine-stable");
    click_tick(packages, row);
    click_column(packages, row, 3);
    assert!(matches!(fixture.inputs.try_recv(), Ok(Input::CheckNow(_))));
    lay_out(packages);
    assert!(!rows(packages).iter().any(|row| row.title == "wine-stable"));
    assert!(!packages.button(Button::Upgrade).isEnabled());
    window::click(packages.button(Button::SelectAll));
    assert_eq!(packages.status().stringValue().to_string(), "4 ticked");
    window::click(packages.button(Button::SelectNone));
    window::click(packages.hide_ignored());
    assert_eq!(fixture.inputs.try_recv().unwrap(), Input::ShowIgnored(true));
    assert!(Rules::load(&config).unwrap().show_ignored);
    lay_out(packages);
    let row = row_of(packages, 1, "wine-stable");
    click_tick(packages, row);
    assert!(packages.button(Button::Upgrade).isEnabled());
    click_column(packages, row, 4);
    assert!(packages.sheet().is_some());
    packages.answer_auto(false);
    assert!(Rules::load(&config).unwrap().automatic.is_empty());
    click_column(packages, row, 4);
    packages.answer_auto(true);
    assert!(matches!(fixture.inputs.try_recv(), Ok(Input::CheckNow(_))));
    let mut checked = status(2, outdated());
    checked.rules = Rules::load(&config).unwrap();
    let wine = Key::new(Kind::Cask, "wine-stable");
    assert!(checked.rules.ignored.contains(&wine));
    packages.set_status(&checked);
    let Input::Automatic(request, _, _) = fixture.inputs.try_recv().unwrap() else {
        panic!("expected automatic upgrade")
    };
    assert_eq!(request.keys(), [wine]);
    packages.ran(&Ran {
        request,
        runs: vec![(Kind::Cask, Ended::Stopped)],
    });
    checked.last_good.as_mut().unwrap().at += Duration::from_secs(1);
    packages.set_status(&checked);
    assert!(fixture.inputs.try_recv().is_err(), "no retry loop");
    let mut current = status(4, vec![]);
    current.rules = checked.rules;
    packages.set_status(&current);
    lay_out(packages);
    click_column(packages, row_of(packages, 1, "wine-stable (saved)"), 4);
    assert!(Rules::load(&config).unwrap().automatic.is_empty());
}

fn main() {
    let mtm = MainThreadMarker::new().expect("a test without a harness runs on the main thread");
    let _app = NSApplication::sharedApplication(mtm);
    let tests: [Test; 26] = [
        (
            "show_all",
            show_all_allows_preferences_but_not_upgrades_for_current_packages,
        ),
        ("package_preferences", package_preferences),
        ("the_tree_follows_the_model", the_tree_follows_the_model),
        (
            "a_tick_box_ticks_its_package_everywhere",
            a_tick_box_ticks_its_package_everywhere,
        ),
        (
            "select_all_and_none_tick_every_unpinned_package",
            select_all_and_none_tick_every_unpinned_package,
        ),
        (
            "output_lines_append_to_the_text_view",
            output_lines_append_to_the_text_view,
        ),
        (
            "the_output_keeps_its_last_lines",
            the_output_keeps_its_last_lines,
        ),
        (
            "the_chicken_box_is_an_alert_with_the_plan",
            the_chicken_box_is_an_alert_with_the_plan,
        ),
        ("each_phase_shows_its_views", each_phase_shows_its_views),
        (
            "a_failed_plan_shows_its_reason",
            a_failed_plan_shows_its_reason,
        ),
        (
            "the_plan_asked_for_brings_the_chicken_box_once",
            the_plan_asked_for_brings_the_chicken_box_once,
        ),
        (
            "quit_asks_during_an_upgrade_and_quits_once_it_has_ended",
            quit_asks_during_an_upgrade_and_quits_once_it_has_ended,
        ),
        (
            "a_new_list_keeps_open_rows_and_ticks",
            a_new_list_keeps_open_rows_and_ticks,
        ),
        (
            "the_tabs_control_chooses_the_tab",
            the_tabs_control_chooses_the_tab,
        ),
        (
            "the_tabs_control_sits_above_both_tabs_lists",
            the_tabs_control_sits_above_both_tabs_lists,
        ),
        (
            "return_in_the_search_field_sends_the_trimmed_text",
            return_in_the_search_field_sends_the_trimmed_text,
        ),
        (
            "a_search_answer_lists_what_it_found",
            a_search_answer_lists_what_it_found,
        ),
        (
            "an_install_runs_from_the_install_tab_and_searches_again",
            an_install_runs_from_the_install_tab_and_searches_again,
        ),
        (
            "quit_asks_during_an_install_and_searches_nothing_after",
            quit_asks_during_an_install_and_searches_nothing_after,
        ),
        (
            "appkit_ends_the_app_at_once_with_no_run",
            appkit_ends_the_app_at_once_with_no_run,
        ),
        (
            "appkit_asks_during_an_upgrade_and_hears_the_answer",
            appkit_asks_during_an_upgrade_and_hears_the_answer,
        ),
        (
            "appkit_asking_after_quit_waits_for_the_run_to_end",
            appkit_asking_after_quit_waits_for_the_run_to_end,
        ),
        (
            "a_run_that_ends_while_the_question_shows_quits_the_app",
            a_run_that_ends_while_the_question_shows_quits_the_app,
        ),
        (
            "appkit_asks_during_an_install_and_searches_nothing_after",
            appkit_asks_during_an_install_and_searches_nothing_after,
        ),
        (
            "the_delegate_hands_appkits_question_to_the_window",
            the_delegate_hands_appkits_question_to_the_window,
        ),
        (
            "a_quit_with_no_run_cancels_the_running_check",
            a_quit_with_no_run_cancels_the_running_check,
        ),
    ];
    println!("\nrunning {} tests", tests.len());
    for (name, test) in tests {
        test(mtm);
        println!("test {name} ... ok");
    }
    println!("\ntest result: ok. {} passed; 0 failed\n", tests.len());
}
