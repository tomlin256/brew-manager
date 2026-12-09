// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The upgrade window drawn from its model in real AppKit objects, driven
//! through its controls and the worker's answers. Its alerts are held, not
//! shown, and its quit is counted. AppKit wants the main thread, so this
//! test has no harness: `main` runs each test in turn and a failure panics,
//! failing the run.

use brew_manager::app::window::{self, Sheets, TITLE, Upgrades};
use brew_manager::brew::{Kind, Package};
use brew_manager::relations::{self, Key};
use brew_manager::request::{Ended, Plan, Ran, Request};
use brew_manager::status::{GoodCheck, Status};
use brew_manager::window_model::{Button, Confirmation, OUTPUT_LINES, Phase};
use brew_manager::worker::{Canceller, Input, Stopper};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSButton, NSControlStateValueOn, NSScrollView, NSTextField, NSTextView, NSView,
};
use objc2_foundation::NSInteger;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, SystemTime};

/// A window whose alerts are held, the receiver of what it sends the
/// worker, and how many times it quit the app.
struct Fixture {
    upgrades: Upgrades,
    inputs: Receiver<Input>,
    quits: Rc<Cell<u32>>,
}

fn fixture(mtm: MainThreadMarker) -> Fixture {
    let (sender, inputs) = mpsc::channel();
    let quits = Rc::new(Cell::new(0));
    let counted = Rc::clone(&quits);
    let upgrades = Upgrades::new(mtm, sender, Canceller::default(), Sheets::Hold, move || {
        counted.set(counted.get() + 1);
    });
    Fixture {
        upgrades,
        inputs,
        quits,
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
fn packages() -> Vec<Package> {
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

fn rows(upgrades: &Upgrades) -> Vec<Seen> {
    let outline = upgrades.outline();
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
                expandable: upgrades.is_expandable(row),
            }
        })
        .collect()
}

/// The rows as (level, title, tick).
fn outline_of(upgrades: &Upgrades) -> Vec<(NSInteger, String, Option<bool>)> {
    rows(upgrades)
        .into_iter()
        .map(|seen| (seen.level, seen.title, seen.tick))
        .collect()
}

/// The first row titled `title` at `level`.
fn row_of(upgrades: &Upgrades, level: NSInteger, title: &str) -> NSInteger {
    let index = rows(upgrades)
        .iter()
        .position(|seen| seen.level == level && seen.title == title)
        .unwrap_or_else(|| panic!("no row {title:?} at level {level}"));
    NSInteger::try_from(index).expect("a row number")
}

/// Clicks the tick box of the row `row`.
fn click_tick(upgrades: &Upgrades, row: NSInteger) {
    let view = upgrades
        .outline()
        .viewAtColumn_row_makeIfNecessary(0, row, true)
        .expect("a cell");
    let button = view.downcast_ref::<NSButton>().expect("a tick box");
    window::click(button);
}

/// Lays the window out, so the outline view makes its rows' views.
fn lay_out(upgrades: &Upgrades) {
    upgrades.window().display();
}

fn key(kind: Kind, name: &str) -> Key {
    Key::new(kind, name)
}

/// A window showing the packages, with zstd ticked and Upgrade… clicked:
/// returns it and the request it sent.
fn asking(mtm: MainThreadMarker) -> (Fixture, Request) {
    let fixture = fixture(mtm);
    let upgrades = &fixture.upgrades;
    upgrades.set_status(&status(1, packages()));
    lay_out(upgrades);
    click_tick(upgrades, row_of(upgrades, 1, "zstd"));
    window::click(upgrades.button(Button::Upgrade));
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
    fixture.upgrades.planned(&plan(&request));
    fixture.upgrades.answer_box(true);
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
fn sheet_message(upgrades: &Upgrades) -> Option<String> {
    upgrades
        .sheet()
        .map(|alert| alert.messageText().to_string())
}

fn shown(view: &NSView) -> bool {
    !view.isHidden()
}

/// The buttons shown, each with whether it takes clicks.
fn buttons(upgrades: &Upgrades) -> Vec<(Button, bool)> {
    [
        Button::SelectAll,
        Button::SelectNone,
        Button::Upgrade,
        Button::Stop,
        Button::Done,
    ]
    .into_iter()
    .filter(|button| shown(upgrades.button(*button)))
    .map(|button| (button, upgrades.button(button).isEnabled()))
    .collect()
}

fn text_of(area: &NSScrollView) -> String {
    area.documentView()
        .and_then(|view| view.downcast::<NSTextView>().ok())
        .expect("a text view")
        .string()
        .to_string()
}

fn the_tree_follows_the_model(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    let upgrades = &fixture.upgrades;
    assert_eq!(upgrades.window().title().to_string(), TITLE);
    assert!(
        !upgrades.window().isReleasedWhenClosed(),
        "closing hides the window"
    );
    let titles: Vec<_> = upgrades
        .outline()
        .tableColumns()
        .iter()
        .map(|column| column.title().to_string())
        .collect();
    assert_eq!(titles, ["Package", "Installed", "Available"]);
    assert_eq!(upgrades.outline().numberOfRows(), 0, "no list yet");

    upgrades.set_status(&status(1, packages()));
    lay_out(upgrades);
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
        rows(upgrades),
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

    upgrades.expand(row_of(upgrades, 1, "zstd"));
    lay_out(upgrades);
    let row = row_of(upgrades, 1, "zstd");
    let under: Vec<_> = rows(upgrades)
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
    upgrades.expand(row + 1);
    lay_out(upgrades);
    let needs: Vec<_> = rows(upgrades)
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
    let upgrades = &fixture.upgrades;
    upgrades.set_status(&status(1, packages()));
    lay_out(upgrades);
    upgrades.expand(row_of(upgrades, 1, "libtiff (pinned)"));
    lay_out(upgrades);
    upgrades.expand(row_of(upgrades, 2, "Needs (2)"));
    lay_out(upgrades);
    assert!(!upgrades.button(Button::Upgrade).isEnabled());
    click_tick(upgrades, row_of(upgrades, 1, "zstd"));
    lay_out(upgrades);
    let zstd: Vec<_> = outline_of(upgrades)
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
    assert!(upgrades.button(Button::Upgrade).isEnabled());
    assert_eq!(upgrades.status().stringValue().to_string(), "1 ticked");
    click_tick(upgrades, row_of(upgrades, 3, "zstd"));
    let ticked = outline_of(upgrades)
        .into_iter()
        .filter(|(_, _, tick)| *tick == Some(true))
        .count();
    assert_eq!(ticked, 0, "unticked everywhere");
    assert!(!upgrades.button(Button::Upgrade).isEnabled());
}

fn select_all_and_none_tick_every_unpinned_package(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    let upgrades = &fixture.upgrades;
    upgrades.set_status(&status(1, packages()));
    lay_out(upgrades);
    window::click(upgrades.button(Button::SelectAll));
    let ticks: Vec<_> = outline_of(upgrades)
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
    window::click(upgrades.button(Button::SelectNone));
    assert!(
        outline_of(upgrades)
            .iter()
            .all(|(_, _, tick)| *tick != Some(true))
    );
}

fn output_lines_append_to_the_text_view(mtm: MainThreadMarker) {
    let (fixture, request, _) = upgrading(mtm);
    let upgrades = &fixture.upgrades;
    assert_eq!(text_of(upgrades.output_area()), "");
    upgrades.run_output("==> Upgrading zstd");
    upgrades.run_output("Warning: a stand-in upgrades nothing");
    assert_eq!(
        upgrades.output().string().to_string(),
        "==> Upgrading zstd\nWarning: a stand-in upgrades nothing\n"
    );

    upgrades.ran(&Ran {
        request: request.clone(),
        runs: vec![(Kind::Formula, Ended::Finished)],
    });
    window::click(upgrades.button(Button::Done));
    window::click(upgrades.button(Button::SelectAll));
    window::click(upgrades.button(Button::Upgrade));
    let Ok(Input::Plan(next)) = fixture.inputs.try_recv() else {
        panic!("Upgrade… sent no plan");
    };
    upgrades.planned(&plan(&next));
    assert_eq!(
        text_of(upgrades.output_area()),
        "==> Upgrading zstd\nWarning: a stand-in upgrades nothing\n",
        "kept until Upgrade"
    );
    upgrades.answer_box(true);
    assert_eq!(
        text_of(upgrades.output_area()),
        "",
        "a new upgrade's output"
    );
}

fn the_output_keeps_its_last_lines(mtm: MainThreadMarker) {
    let (fixture, _, _) = upgrading(mtm);
    let upgrades = &fixture.upgrades;
    for line in 0..OUTPUT_LINES + 2 {
        upgrades.run_output(&format!("line {line}"));
    }
    let text = upgrades.output().string().to_string();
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
    let upgrades = &fixture.upgrades;
    assert!(shown(upgrades.tree()) && !shown(upgrades.output_area()));
    assert!(!shown(upgrades.spinner()));
    assert_eq!(
        buttons(upgrades),
        [
            (Button::SelectAll, false),
            (Button::SelectNone, false),
            (Button::Upgrade, false),
        ],
        "no list yet"
    );

    let (fixture, request) = asking(mtm);
    let upgrades = &fixture.upgrades;
    lay_out(upgrades);
    assert!(matches!(upgrades.phase(), Phase::Planning(_)));
    assert!(shown(upgrades.spinner()) && shown(upgrades.tree()));
    assert_eq!(
        upgrades.status().stringValue().to_string(),
        "Asking Homebrew what it would upgrade…"
    );
    assert_eq!(
        buttons(upgrades),
        [
            (Button::SelectAll, false),
            (Button::SelectNone, false),
            (Button::Upgrade, false),
        ]
    );
    assert!(
        rows(upgrades)
            .iter()
            .filter(|seen| seen.tick.is_some())
            .all(|seen| !seen.enabled),
        "the tree is locked"
    );
    upgrades.expand(row_of(upgrades, 1, "zstd"));
    lay_out(upgrades);
    upgrades.expand(row_of(upgrades, 2, "Needs (2)"));
    lay_out(upgrades);
    let made_since: Vec<_> = rows(upgrades)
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

    upgrades.planned(&plan(&request));
    assert!(matches!(upgrades.phase(), Phase::Confirming { .. }));
    assert!(!shown(upgrades.spinner()));
    upgrades.answer_box(false);
    assert_eq!(upgrades.phase(), Phase::Browsing { notice: None });
    assert!(upgrades.button(Button::Upgrade).isEnabled(), "still ticked");

    let (fixture, request, stopper) = upgrading(mtm);
    let upgrades = &fixture.upgrades;
    assert!(!shown(upgrades.tree()) && shown(upgrades.output_area()));
    assert!(shown(upgrades.spinner()));
    assert_eq!(upgrades.status().stringValue().to_string(), "Upgrading…");
    assert_eq!(buttons(upgrades), [(Button::Stop, true)]);
    window::click(upgrades.button(Button::Stop));
    assert!(stopper.stopped(), "Stop told the worker");
    assert_eq!(upgrades.status().stringValue().to_string(), "Stopping…");
    assert_eq!(buttons(upgrades), [(Button::Stop, false)]);

    upgrades.ran(&Ran {
        request,
        runs: vec![(Kind::Formula, Ended::Stopped)],
    });
    assert!(!shown(upgrades.tree()) && shown(upgrades.output_area()));
    assert!(!shown(upgrades.spinner()));
    assert_eq!(upgrades.status().stringValue().to_string(), "Stopped");
    assert_eq!(buttons(upgrades), [(Button::Done, true)]);
    window::click(upgrades.button(Button::Done));
    assert!(shown(upgrades.tree()) && !shown(upgrades.output_area()));
    assert_eq!(fixture.quits.get(), 0);
}

fn a_failed_plan_shows_its_reason(mtm: MainThreadMarker) {
    let (fixture, request) = asking(mtm);
    let upgrades = &fixture.upgrades;
    let reason = "brew upgrade --dry-run --formula zstd failed: brew exited with status 1";
    upgrades.planned(&Plan {
        request,
        result: Err(reason.to_owned()),
    });
    assert_eq!(upgrades.status().stringValue().to_string(), reason);
    assert!(shown(upgrades.tree()) && !shown(upgrades.spinner()));
    assert!(upgrades.button(Button::Upgrade).isEnabled());
    assert_eq!(sheet_message(upgrades), None, "no chicken box");
}

fn the_plan_asked_for_brings_the_chicken_box_once(mtm: MainThreadMarker) {
    let (fixture, request) = asking(mtm);
    let upgrades = &fixture.upgrades;
    assert_eq!(sheet_message(upgrades), None, "not before the plan");
    upgrades.planned(&plan(&request));
    let alert = upgrades.sheet().expect("the chicken box");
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

    upgrades.planned(&plan(&request));
    let again = upgrades.sheet().expect("still the chicken box");
    assert_eq!(
        Retained::as_ptr(&again),
        Retained::as_ptr(&alert),
        "the same plan again brings no second box"
    );
    upgrades.answer_box(false);
    assert_eq!(sheet_message(upgrades), None, "Cancel takes it away");
    upgrades.planned(&plan(&request));
    assert_eq!(sheet_message(upgrades), None, "a plan not asked for");
    assert_eq!(upgrades.phase(), Phase::Browsing { notice: None });

    let (fixture, _, _) = upgrading(mtm);
    assert_eq!(
        sheet_message(&fixture.upgrades),
        None,
        "Upgrade takes it away"
    );
}

fn quit_asks_during_an_upgrade_and_quits_once_it_has_ended(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    fixture.upgrades.quit();
    assert_eq!(fixture.quits.get(), 1, "no upgrade runs: Quit quits");

    let (fixture, request, stopper) = upgrading(mtm);
    let upgrades = &fixture.upgrades;
    upgrades.quit();
    assert_eq!(fixture.quits.get(), 0, "Quit asks first");
    assert_eq!(
        sheet_message(upgrades).as_deref(),
        Some("Stop the upgrade and quit?")
    );
    upgrades.answer_quit(false);
    assert!(!stopper.stopped() && fixture.quits.get() == 0, "Cancel");
    assert_eq!(sheet_message(upgrades), None);
    upgrades.quit();
    upgrades.answer_quit(true);
    assert_eq!(sheet_message(upgrades), None);
    assert!(stopper.stopped(), "Stop and Quit stops the upgrade");
    assert_eq!(fixture.quits.get(), 0, "and waits for it to end");
    upgrades.ran(&Ran {
        request,
        runs: vec![(Kind::Formula, Ended::Stopped)],
    });
    assert_eq!(fixture.quits.get(), 1);
}

fn a_new_list_keeps_open_rows_and_ticks(mtm: MainThreadMarker) {
    let fixture = fixture(mtm);
    let upgrades = &fixture.upgrades;
    upgrades.set_status(&status(1, packages()));
    lay_out(upgrades);
    upgrades.expand(row_of(upgrades, 1, "zstd"));
    upgrades.collapse(row_of(upgrades, 0, "Casks (2)"));
    lay_out(upgrades);
    click_tick(upgrades, row_of(upgrades, 1, "zstd"));
    let before = outline_of(upgrades);

    let zstd = row_of(upgrades, 1, "zstd");
    let made = |upgrades: &Upgrades| {
        upgrades
            .outline()
            .viewAtColumn_row_makeIfNecessary(0, zstd, false)
            .map(|view| Retained::as_ptr(&view))
    };
    let cell = made(upgrades);
    assert!(cell.is_some());
    upgrades.set_status(&status(1, packages()));
    assert_eq!(
        made(upgrades),
        cell,
        "a status from the same check leaves the tree as it is"
    );

    upgrades.set_status(&status(2, packages()));
    lay_out(upgrades);
    assert_eq!(outline_of(upgrades), before);
    assert!(upgrades.is_expanded(row_of(upgrades, 1, "zstd")));
    assert!(
        !upgrades.is_expanded(row_of(upgrades, 0, "Casks (2)")),
        "a closed group stays closed"
    );

    let without_xz: Vec<_> = packages()
        .into_iter()
        .filter(|package| package.name != "xz")
        .collect();
    upgrades.set_status(&status(3, without_xz));
    lay_out(upgrades);
    let titles: Vec<_> = outline_of(upgrades)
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
        upgrades.status().stringValue().to_string(),
        "1 ticked",
        "zstd stays ticked"
    );
}

/// A test: its name, and the function that panics if it fails.
type Test = (&'static str, fn(MainThreadMarker));

fn main() {
    let mtm = MainThreadMarker::new().expect("a test without a harness runs on the main thread");
    let _app = NSApplication::sharedApplication(mtm);
    let tests: [Test; 11] = [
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
    ];
    println!("\nrunning {} tests", tests.len());
    for (name, test) in tests {
        test(mtm);
        println!("test {name} ... ok");
    }
    println!("\ntest result: ok. {} passed; 0 failed\n", tests.len());
}
