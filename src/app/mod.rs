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
//! [`Status`] to the main queue, where the icon, the menu and the packages
//! window are drawn again, and hands over a search's answer, a plan, a run's
//! output and its end the same way.

pub mod about;
pub mod delegate;
pub mod menu;
pub mod notifications;
pub mod time;
pub mod window;

use crate::config;
use crate::log_file;
use crate::menu_model::{self, Log};
use crate::request::{self, Plan, Ran};
use crate::schedule::Trigger;
use crate::search::Search;
use crate::status::Status;
use crate::sys::{self, Signal};
use crate::watch::Follower;
use crate::worker::{self, Input, Observer, Outcome, Settings, Worker};
use dispatch2::{
    _dispatch_source_type_signal, DispatchObject as _, DispatchQueue, DispatchRetained,
    DispatchSource,
};
use notifications::Notifier;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSCellImagePosition, NSMenu, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSOperatingSystemVersion, NSProcessInfo, NSString};
use std::cell::OnceCell;
use std::ffi::c_void;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::SystemTime;
use time::LocalTime;

/// The app's AppKit objects, kept on the main thread for as long as it runs.
struct Ui {
    item: Retained<NSStatusItem>,
    menu: Retained<NSMenu>,
    target: Retained<menu::Target>,
    packages: window::Packages,
    /// The app's delegate, which AppKit holds weakly.
    #[allow(dead_code, reason = "kept alive here, never read")]
    delegate: Retained<delegate::Delegate>,
    /// The dispatch source that hears SIGTERM, if it is caught.
    #[allow(dead_code, reason = "kept alive here, never read")]
    sigterm: Option<DispatchRetained<DispatchSource>>,
    time: LocalTime,
    /// Where the app writes its log, which decides whether the menu has
    /// Open Log.
    log: Log,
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
        let entries = menu_model::entries(status, SystemTime::now(), &self.time, self.log);
        menu::render(&self.menu, &entries, &self.target, mtm);
        self.packages.set_status(status);
    }
}

/// Logs `line`, stamped with the time now.
fn log(line: &str) {
    log_file::write(&format!("{} {line}", worker::utc(SystemTime::now())));
}

/// Brings the app to the front, as for its window or an alert of its own.
pub fn activate(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let sonoma = NSOperatingSystemVersion {
        majorVersion: 14,
        minorVersion: 0,
        patchVersion: 0,
    };
    if NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(sonoma) {
        app.activate();
    } else {
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
}

/// What Open Log does: opens the log at `path` in the app macOS opens `.log`
/// files with, making it again first if it was removed or moved (see
/// [`log_file::show`]). When it cannot, the app comes to the front with an
/// alert that says why.
fn open_log(path: &Path, mtm: MainThreadMarker) {
    let shown = log_file::show(
        io::stderr().lock(),
        path,
        SystemTime::now(),
        menu::open_in_app,
    );
    if let Err(reason) = shown {
        activate(mtm);
        menu::alert(menu::LOG_ALERT, &reason, mtm).runModal();
    }
}

/// What Settings… does: opens the config at `config_file` in a text editor,
/// making it first if nothing is there (see [`config::edit`]). When it
/// cannot, at once or once the editor has tried, the app comes to the front
/// with an alert that says why; with no config file to open, the alert
/// gives the reason there is none.
fn open_settings(config_file: &Result<PathBuf, String>, mtm: MainThreadMarker) {
    let opened = config_file.as_ref().map_err(Clone::clone).and_then(|path| {
        config::edit(path, |path| {
            let shown = path.display().to_string();
            menu::open_in_editor(path, move |reason| {
                let reason = format!("{shown}: {reason}");
                on_main(move |_ui, mtm| settings_alert(&reason, mtm));
            })
        })
    });
    if let Err(reason) = opened {
        settings_alert(&reason, mtm);
    }
}

/// Brings the app to the front with the alert that Settings… could not open
/// the config, and why.
fn settings_alert(reason: &str, mtm: MainThreadMarker) {
    activate(mtm);
    menu::alert(menu::SETTINGS_ALERT, reason, mtm).runModal();
}

/// Runs `work` on the main queue with the app's AppKit objects, once they
/// exist.
fn on_main(work: impl FnOnce(&Ui, MainThreadMarker) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        let mtm = MainThreadMarker::new().expect("the main queue runs on the main thread");
        UI.with(|ui| {
            if let Some(ui) = ui.get() {
                work(ui, mtm);
            }
        });
    });
}

/// What the app does with the worker's news, on the worker thread: it hands
/// each status to the main queue to be drawn, and each search's answer,
/// plan, line of a run's output and run's end to the packages window there;
/// asks macOS whether it may post as each check starts, posts the worker's
/// alerts, and after each check watches Homebrew at the brew the check ran.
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
        on_main(move |ui, mtm| ui.render(&status, mtm));
    }

    fn searched(&mut self, search: &Search) {
        let search = search.clone();
        on_main(move |ui, _| ui.packages.searched(&search));
    }

    fn planned(&mut self, plan: &Plan) {
        let plan = plan.clone();
        on_main(move |ui, _| ui.packages.planned(&plan));
    }

    fn run_output(&mut self, line: &str) {
        let line = line.to_owned();
        on_main(move |ui, _| ui.packages.run_output(&line));
    }

    fn ran(&mut self, ran: &Ran) {
        let ran = ran.clone();
        on_main(move |ui, _| ui.packages.ran(&ran));
    }

    fn checked(&mut self, _trigger: Trigger, outcome: &Outcome) {
        if let Some(line) = self.follower.checked(outcome) {
            log(&line);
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

/// Takes SIGTERM, as `kill` and Quit in Activity Monitor send it, as the
/// menu's Quit from here on: each runs [`window::Packages::quit`] on the
/// main queue, which the app first serves once it runs, with its AppKit
/// objects made. Returns the dispatch source that hears SIGTERM, which must
/// be kept. If SIGTERM cannot be caught, the log says so, and it ends the
/// app at once, unasked.
fn quit_on_sigterm() -> Option<DispatchRetained<DispatchSource>> {
    if let Err(error) = sys::catch_term() {
        log(&format!(
            "SIGTERM ends the app unasked: it cannot be caught: {error}"
        ));
        return None;
    }
    let term = usize::try_from(Signal::Term.number()).expect("a signal's number is positive");
    // SAFETY: a signal source, as the type says, takes a signal's number for
    // its handle and 0 for its mask; the main queue lives as long as the app.
    let source = unsafe {
        DispatchSource::new(
            (&raw const _dispatch_source_type_signal).cast_mut(),
            term,
            0,
            Some(DispatchQueue::main()),
        )
    };
    source.set_event_handler_f(on_sigterm);
    source.activate();
    Some(source)
}

/// SIGTERM came: the menu's Quit.
extern "C" fn on_sigterm(_context: *mut c_void) {
    UI.with(|ui| {
        if let Some(ui) = ui.get() {
            ui.packages.quit();
        }
    });
}

/// Runs the menu bar app, with no Dock icon, until a quit ends the process.
/// `log_path` is the log file's path when stderr is on it, as
/// [`log_file::start`] returns it: the menu then has Open Log, which opens
/// it.
///
/// # Panics
///
/// If called off the main thread, or more than once.
pub fn run(settings: Settings, log_path: Option<PathBuf>) {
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
        log(notifications::NO_BUNDLE);
    }
    if settings.askpass.is_none() {
        log(request::NO_ASKPASS);
    }
    let observer = AppObserver {
        follower: Follower::new(inputs.clone()),
        notifier,
    };
    // From before the worker's first check, SIGTERM is a quit.
    let sigterm = quit_on_sigterm();
    // Settings… opens the config the worker reads.
    let config_file = settings.config_file.clone();
    let worker = Worker::spawn(settings, receiver, observer);
    let packages = window::Packages::new(
        mtm,
        inputs.clone(),
        worker.canceller(),
        window::Display::Show,
        move || NSApplication::sharedApplication(mtm).terminate(None),
        move |quit| NSApplication::sharedApplication(mtm).replyToApplicationShouldTerminate(quit),
    );
    if let Ok(path) = &config_file {
        packages.set_config_file(path);
    }
    // AppKit asks the window before it ends the app, whatever asked it to.
    let delegate = delegate::Delegate::new(mtm, packages.clone());
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    let logs_to = if log_path.is_some() {
        Log::File
    } else {
        Log::Elsewhere
    };
    let target = menu::Target::new(
        mtm,
        inputs,
        packages.clone(),
        move || {
            // Without a log file the menu has no Open Log.
            if let Some(path) = &log_path {
                open_log(path, mtm);
            }
        },
        move || open_settings(&config_file, mtm),
        {
            let window = OnceCell::new();
            move || {
                let window = window.get_or_init(|| about::running(mtm));
                activate(mtm);
                window.makeKeyAndOrderFront(None);
            }
        },
    );
    // The main menu gives the window in front ⌘, ⌘Q, ⌘W and the Edit keys.
    let main_menu = menu::main_menu(&menu_model::main_menu(), &target, mtm);
    app.setMainMenu(Some(&main_menu));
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
        packages,
        delegate,
        sigterm,
        time: LocalTime::new(),
        log: logs_to,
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
