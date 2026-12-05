// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

#![allow(unsafe_code)]

//! The menu bar app, and the only code that calls Apple's frameworks through
//! `objc2`. With `src/sys.rs` it is the only code allowed `unsafe`; each
//! `unsafe` block says why it is sound in a `// SAFETY:` comment.
//!
//! AppKit objects live on the main thread. The worker thread hands each new
//! [`Status`] to the main queue, where the icon and the menu are drawn again.

pub mod menu;
pub mod notifications;
pub mod time;

use crate::menu_model;
use crate::status::Status;
use crate::watch::Follower;
use crate::worker::{self, Input, Observer, Outcome, Settings, Worker};
use dispatch2::DispatchQueue;
use notifications::Notifier;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSCellImagePosition, NSMenu, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::NSString;
use std::cell::OnceCell;
use std::sync::mpsc;
use std::time::SystemTime;
use time::LocalTime;

/// The app's AppKit objects, kept on the main thread for as long as it runs.
struct Ui {
    item: Retained<NSStatusItem>,
    menu: Retained<NSMenu>,
    target: Retained<menu::Target>,
    time: LocalTime,
}

thread_local! {
    static UI: OnceCell<Ui> = const { OnceCell::new() };
}

impl Ui {
    fn render(&self, status: &Status, mtm: MainThreadMarker) {
        let icon = menu_model::icon(status);
        if let Some(button) = self.item.button(mtm) {
            button.setImage(menu::symbol_image(icon.symbol).as_deref());
            button.setTitle(&NSString::from_str(icon.badge));
        }
        let entries = menu_model::entries(status, SystemTime::now(), &self.time);
        menu::render(&self.menu, &entries, &self.target, mtm);
    }
}

/// What the app does with the worker's news, on the worker thread: it hands
/// each status to the main queue to be drawn, asks macOS whether it may post
/// as each check starts, posts the worker's alerts, and after each check
/// watches Homebrew at the brew the check ran.
struct AppObserver {
    follower: Follower,
    /// `None` when the app runs without its bundle.
    notifier: Option<Notifier>,
}

impl Observer for AppObserver {
    fn status(&mut self, status: &Status) {
        // Ask macOS again as each check starts. The answer usually comes
        // while brew runs, so a change made in System Settings applies to
        // this check; a yes that comes later gets a check of its own.
        if let (true, Some(notifier)) = (status.running, &self.notifier) {
            notifier.ask();
        }
        let status = status.clone();
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("the main queue runs on the main thread");
            UI.with(|ui| {
                if let Some(ui) = ui.get() {
                    ui.render(&status, mtm);
                }
            });
        });
    }

    fn checked(&mut self, outcome: &Outcome) {
        if let Some(line) = self.follower.checked(outcome) {
            eprintln!("{} {line}", worker::utc(SystemTime::now()));
        }
    }

    fn alerts_on(&self) -> bool {
        self.notifier.as_ref().is_some_and(Notifier::allowed)
    }

    fn alert(&mut self, text: &str) {
        if let Some(notifier) = &self.notifier {
            notifier.post(text);
        }
    }
}

/// Runs the menu bar app, with no Dock icon, until Quit ends the process.
///
/// # Panics
///
/// If called off the main thread, or more than once.
pub fn run(settings: Settings) {
    let mtm = MainThreadMarker::new().expect("the app runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let (inputs, receiver) = mpsc::channel();
    // When macOS's answer turns to yes, the worker hears that alerts are
    // allowed, and checks again unless its last check knew already, so the
    // list need not wait for the schedule.
    let allowed = inputs.clone();
    let notifier = Notifier::new(move || {
        // Fails only once the worker has ended.
        let _ = allowed.send(Input::AlertsAllowed(SystemTime::now()));
    });
    if notifier.is_none() {
        eprintln!(
            "{} {}",
            worker::utc(SystemTime::now()),
            notifications::NO_BUNDLE
        );
    }
    let observer = AppObserver {
        follower: Follower::new(inputs.clone()),
        notifier,
    };
    let worker = Worker::spawn(settings, receiver, observer);
    let target = menu::Target::new(mtm, inputs, worker.canceller());
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = item.button(mtm) {
        button.setImagePosition(NSCellImagePosition::ImageLeft);
    }
    let menu = NSMenu::new(mtm);
    item.setMenu(Some(&menu));
    let ui = Ui {
        item,
        menu,
        target,
        time: LocalTime::new(),
    };
    ui.render(&Status::default(), mtm);
    UI.with(|cell| {
        if cell.set(ui).is_err() {
            panic!("the app runs once");
        }
    });
    // The main queue, and with it each new status, is served from here on.
    app.run();
}
