// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The packages window: AppKit's drawing of the [`Window`] model, and what
//! its controls, the worker's answers and a quit do to it, whether Quit was
//! chosen or AppKit asks before it ends the app. A segmented control along
//! its top chooses the tab. The Upgrade tab's tree is an `NSOutlineView`
//! whose items stand for positions in the model's tree; the Install tab has
//! a search field, and an `NSOutlineView` of what the search found. A run's
//! output is an `NSTextView`, and the chicken box and the question a quit
//! asks during a run are `NSAlert` sheets.

use crate::config::Rules;
use crate::relations::Key;
use crate::request::{Plan, Ran, Request};
use crate::search::Search;
use crate::status::Status;
use crate::window_model::{
    Button, Confirmation, Found, Node, Phase, QUIT_INFORMATIVE, QUIT_YES, Quit, QuitAsked, Tab,
    Tick, Window,
};
use crate::worker::{Canceller, Input, Stopper};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSApplicationTerminateReply,
    NSAutoresizingMaskOptions, NSBackingStoreType, NSBorderType, NSButton, NSColor, NSControl,
    NSControlSize, NSControlStateValue, NSControlStateValueOff, NSControlStateValueOn,
    NSControlTextEditingDelegate, NSFont, NSFontAttributeName, NSFontWeightRegular,
    NSForegroundColorAttributeName, NSLineBreakMode, NSModalResponse, NSOutlineView,
    NSOutlineViewDataSource, NSOutlineViewDelegate, NSProgressIndicator, NSProgressIndicatorStyle,
    NSResponder, NSScrollView, NSSearchField, NSSegmentSwitchTracking, NSSegmentedControl,
    NSStackView, NSStackViewGravity, NSTableColumn, NSTextField, NSTextView,
    NSUserInterfaceLayoutOrientation, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSDictionary, NSInteger, NSObject, NSPoint,
    NSRange, NSRect, NSSize, NSString, ns_string,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::mpsc::Sender;
use std::time::SystemTime;

/// The Upgrade tab's columns, in order, by identifier, with their titles and
/// widths. The first holds the tree and the tick boxes.
pub const COLUMNS: [(&str, &str, f64); 5] = [
    ("package", "Package", 275.0),
    ("installed", "Installed", 105.0),
    ("available", "Available", 105.0),
    ("ignore", "Ignore", 60.0),
    ("automatic", "Auto-update", 100.0),
];

/// The Install tab's columns, in order, by identifier, with their titles and
/// widths. The first holds the groups and the tick boxes.
pub const FOUND_COLUMNS: [(&str, &str, f64); 3] = [
    ("package", "Package", 250.0),
    ("version", "Version", 110.0),
    ("description", "Description", 300.0),
];

/// The tabs, in the order of the segments that choose them.
pub const TABS: [Tab; 2] = [Tab::Upgrade, Tab::Install];

/// What the search field shows while it is empty.
pub const SEARCH_PLACEHOLDER: &str = "Search formulae and casks";

/// The width of each segment of the control that chooses the tab.
const SEGMENT_WIDTH: f64 = 100.0;

/// The buttons along the foot, in order.
const BUTTONS: [Button; 6] = [
    Button::SelectAll,
    Button::SelectNone,
    Button::Upgrade,
    Button::Install,
    Button::Stop,
    Button::Done,
];

/// How the window shows itself and its alerts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    /// On screen: the window comes to the front when the menu opens it or an
    /// alert needs it, and its alerts show as sheets on it.
    Show,
    /// Not at all: the window stays as it is, hidden unless shown, and each
    /// alert waits in [`Packages::sheet`] for a test to answer it through
    /// [`Packages::answer_box`] or [`Packages::answer_quit`].
    Hold,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `TreeItem` does
    // not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrewManagerTreeItem"]
    #[ivars = Vec<Node>]
    /// An item of the Upgrade tab's outline view: a position in the model's
    /// tree, as the nodes from a group down to it. A package that shows in
    /// several places has an item for each.
    struct TreeItem;

    unsafe impl NSObjectProtocol for TreeItem {}
);

impl TreeItem {
    fn new(mtm: MainThreadMarker, path: Vec<Node>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(path);
        // SAFETY: NSObject's `init` is its designated initializer, and the
        // ivars are set.
        unsafe { msg_send![super(this), init] }
    }

    /// The position `item` stands for: the top of the tree for none.
    fn path_of(item: Option<&AnyObject>) -> Vec<Node> {
        item.and_then(|item| item.downcast_ref::<Self>())
            .map(|item| item.ivars().clone())
            .unwrap_or_default()
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `FoundItem` does
    // not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrewManagerFoundItem"]
    #[ivars = Found]
    /// An item of the Install tab's outline view: a row of the model's list,
    /// each of which shows once.
    struct FoundItem;

    unsafe impl NSObjectProtocol for FoundItem {}
);

impl FoundItem {
    fn new(mtm: MainThreadMarker, found: Found) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(found);
        // SAFETY: NSObject's `init` is its designated initializer, and the
        // ivars are set.
        unsafe { msg_send![super(this), init] }
    }

    /// The row `item` stands for: none for the top of the list.
    fn found_of(item: Option<&AnyObject>) -> Option<Found> {
        item.and_then(|item| item.downcast_ref::<Self>())
            .map(|item| item.ivars().clone())
    }
}

/// What the window's target needs: the window it serves.
struct TargetIvars {
    packages: Weak<Inner>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Target` does
    // not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrewManagerPackagesTarget"]
    #[ivars = TargetIvars]
    /// The outline views' data source and delegate, and the target of the
    /// window's controls.
    struct Target;

    impl Target {
        // SAFETY: `-(void)tick:(id)sender`, the signature of a control's
        // action. The Upgrade tab's tick boxes send it; any other sender is
        // ignored.
        #[unsafe(method(tick:))]
        fn tick(&self, sender: Option<&AnyObject>) {
            let button = sender.and_then(|sender| sender.downcast_ref::<NSButton>());
            if let (Some(packages), Some(button)) = (self.packages(), button) {
                packages.tick(button);
            }
        }

        // SAFETY: as for `tick:`. Only the Show All checkbox sends this.
        #[unsafe(method(showAll:))]
        fn show_all(&self, _sender: Option<&AnyObject>) {
            if let Some(inner) = self.packages() {
                let before = inner.model.borrow().roots();
                inner.model.borrow_mut().show_all = inner.views.show_all.state() == NSControlStateValueOn;
                inner.views.outline.reloadData();
                inner.expand_new_groups(&before);
                inner.prune_items();
                inner.render();
            }
        }

        // SAFETY: as for `tick:`. Only the Hide Ignored checkbox sends this.
        #[unsafe(method(hideIgnored:))]
        fn hide_ignored(&self, _sender: Option<&AnyObject>) {
            if let Some(inner) = self.packages() {
                let show = inner.views.hide_ignored.state() != NSControlStateValueOn;
                Packages(inner).save_rules(|rules| {
                    rules.show_ignored = show;
                    Input::ShowIgnored(show)
                });
            }
        }

        // SAFETY: as for `tick:`. Only package preference boxes send this.
        #[unsafe(method(preference:))]
        fn preference(&self, sender: Option<&AnyObject>) {
            if let (Some(inner), Some(button)) = (self.packages(), sender.and_then(|s| s.downcast_ref::<NSButton>())) {
                Packages(inner).preference(button);
            }
        }

        // SAFETY: as for `tick:`. The Install tab's tick boxes send it; any
        // other sender is ignored.
        #[unsafe(method(tickFound:))]
        fn tick_found(&self, sender: Option<&AnyObject>) {
            let button = sender.and_then(|sender| sender.downcast_ref::<NSButton>());
            if let (Some(packages), Some(button)) = (self.packages(), button) {
                packages.tick_found(button);
            }
        }

        // SAFETY: as for `tick:`. The segmented control sends it; the
        // segment chosen is read from the window's own control.
        #[unsafe(method(chooseTab:))]
        fn choose_tab(&self, _sender: Option<&AnyObject>) {
            if let Some(packages) = self.packages() {
                packages.choose_segment();
            }
        }

        // SAFETY: as for `tick:`. The search field sends it; its text is
        // read from the window's own field.
        #[unsafe(method(searchHomebrew:))]
        fn search(&self, _sender: Option<&AnyObject>) {
            if let Some(packages) = self.packages() {
                packages.search();
            }
        }

        // SAFETY: as for `tick:`.
        #[unsafe(method(selectAllPackages:))]
        fn select_all(&self, _sender: Option<&AnyObject>) {
            if let Some(packages) = self.packages() {
                packages.model.borrow_mut().select_all();
                packages.render();
            }
        }

        // SAFETY: as for `tick:`.
        #[unsafe(method(selectNoPackages:))]
        fn select_none(&self, _sender: Option<&AnyObject>) {
            if let Some(packages) = self.packages() {
                packages.model.borrow_mut().select_none();
                packages.render();
            }
        }

        // SAFETY: as for `tick:`.
        #[unsafe(method(askAboutTicked:))]
        fn ask(&self, _sender: Option<&AnyObject>) {
            if let Some(packages) = self.packages() {
                packages.ask();
            }
        }

        // SAFETY: as for `tick:`.
        #[unsafe(method(stopRun:))]
        fn stop(&self, _sender: Option<&AnyObject>) {
            if let Some(packages) = self.packages() {
                packages.stop();
            }
        }

        // SAFETY: as for `tick:`.
        #[unsafe(method(doneWithRun:))]
        fn done(&self, _sender: Option<&AnyObject>) {
            if let Some(packages) = self.packages() {
                packages.model.borrow_mut().done();
                packages.render();
            }
        }
    }

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSControlTextEditingDelegate for Target {}

    unsafe impl NSOutlineViewDataSource for Target {
        // SAFETY: the data source method's signature. `item` is nil or one
        // of the items this window gave `outline`, as are all it has.
        #[unsafe(method(outlineView:numberOfChildrenOfItem:))]
        fn number_of_children(
            &self,
            outline: &NSOutlineView,
            item: Option<&AnyObject>,
        ) -> NSInteger {
            self.packages().map_or(0, |packages| {
                let count = packages.child_count(outline, item);
                NSInteger::try_from(count).unwrap_or(NSInteger::MAX)
            })
        }

        // SAFETY: as above; the item returned is kept by the window.
        #[unsafe(method_id(outlineView:child:ofItem:))]
        fn child(
            &self,
            outline: &NSOutlineView,
            index: NSInteger,
            item: Option<&AnyObject>,
        ) -> Retained<AnyObject> {
            let packages = self
                .packages()
                .expect("the outline view asks only while its window lives");
            usize::try_from(index)
                .ok()
                .and_then(|index| packages.child(outline, index, item))
                .expect("the outline view asks only for children it was told of")
        }

        // SAFETY: as above.
        #[unsafe(method(outlineView:isItemExpandable:))]
        fn is_item_expandable(&self, outline: &NSOutlineView, item: &AnyObject) -> bool {
            self.packages()
                .is_some_and(|packages| packages.child_count(outline, Some(item)) > 0)
        }
    }

    unsafe impl NSOutlineViewDelegate for Target {
        // SAFETY: the delegate method's signature; `item` is one of the
        // items this window gave `outline`.
        #[unsafe(method_id(outlineView:viewForTableColumn:item:))]
        fn view_for(
            &self,
            outline: &NSOutlineView,
            column: Option<&NSTableColumn>,
            item: &AnyObject,
        ) -> Option<Retained<NSView>> {
            self.cell(outline, column, item)
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker, packages: Weak<Inner>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TargetIvars { packages });
        // SAFETY: NSObject's `init` is its designated initializer, and the
        // ivars are set.
        unsafe { msg_send![super(this), init] }
    }

    fn packages(&self) -> Option<Rc<Inner>> {
        self.ivars().packages.upgrade()
    }

    /// The view of `item` in `column` of `outline`.
    fn cell(
        &self,
        outline: &NSOutlineView,
        column: Option<&NSTableColumn>,
        item: &AnyObject,
    ) -> Option<Retained<NSView>> {
        let packages = self.packages()?;
        let column = column?.identifier().to_string();
        Some(packages.cell(outline, &column, item, self))
    }
}

/// The window, on the main thread. Clones share it.
#[derive(Clone)]
pub struct Packages(Rc<Inner>);

/// The window's AppKit objects.
struct Views {
    window: Retained<NSWindow>,
    /// The segmented control that chooses the tab.
    tabs: Retained<NSSegmentedControl>,
    show_all: Retained<NSButton>,
    hide_ignored: Retained<NSButton>,
    /// The Upgrade tab's outline view.
    outline: Retained<NSOutlineView>,
    /// The scroll view around the Upgrade tab's tree.
    tree: Retained<NSScrollView>,
    /// The Install tab's search field.
    search_field: Retained<NSSearchField>,
    /// The Install tab's outline view.
    results_outline: Retained<NSOutlineView>,
    /// The scroll view around the Install tab's list.
    results: Retained<NSScrollView>,
    /// The scroll view around the output.
    output_area: Retained<NSScrollView>,
    output: Retained<NSTextView>,
    status: Retained<NSTextField>,
    spinner: Retained<NSProgressIndicator>,
    buttons: Vec<(Button, Retained<NSButton>)>,
    /// The attributes of each line of output: the monospaced font and the
    /// text colour.
    attributes: Retained<NSDictionary<NSAttributedStringKey, AnyObject>>,
}

struct Inner {
    mtm: MainThreadMarker,
    model: RefCell<Window>,
    /// The Upgrade tab's outline view's item for each tree position: the
    /// same object each time it asks, so a row stays open across a new
    /// list. Positions that leave the tree are dropped here; the outline
    /// view retains the items it shows.
    items: RefCell<HashMap<Vec<Node>, Retained<TreeItem>>>,
    /// The Install tab's outline view's item for each row of its list, the
    /// same object each time it asks, so a group stays open or closed
    /// across a new list. Rows that leave the list are dropped here.
    found_items: RefCell<HashMap<Found, Retained<FoundItem>>>,
    views: Views,
    /// The outline views' data source and delegate, which they hold weakly.
    target: Retained<Target>,
    inputs: Sender<Input>,
    canceller: Canceller,
    /// The stopper of the upgrade or install that runs, if one does.
    stopper: RefCell<Option<Stopper>>,
    display: Display,
    /// The alert showing as a sheet, or held, if one is.
    sheet: RefCell<Option<Retained<NSAlert>>>,
    /// Ends the app.
    quit: Box<dyn Fn()>,
    /// Answers AppKit, which waits to hear whether it may end the app.
    reply: Box<dyn Fn(bool)>,
    /// When the list shown was checked.
    listed: Cell<Option<SystemTime>>,
    config_file: std::cell::OnceCell<std::path::PathBuf>,
    pending_auto: RefCell<Option<Key>>,
}

impl Packages {
    /// The window, hidden, on its Upgrade tab with no list. Return in the
    /// search field sends `inputs` the search, Upgrade… and Install… the
    /// plan, and the chicken box's yes the run. Quit, and AppKit's question
    /// before it ends the app, ask first while an upgrade or install runs
    /// (see [`Self::quit`] and [`Self::should_terminate`]). As the app ends,
    /// the running check, search or plan is cancelled through `canceller`;
    /// then `reply` answers AppKit yes if it waits, and otherwise `quit` ends
    /// the app. `reply` also answers AppKit no when the question's answer is
    /// Cancel.
    pub fn new(
        mtm: MainThreadMarker,
        inputs: Sender<Input>,
        canceller: Canceller,
        display: Display,
        quit: impl Fn() + 'static,
        reply: impl Fn(bool) + 'static,
    ) -> Self {
        let inner = Rc::new_cyclic(|weak| {
            let target = Target::new(mtm, weak.clone());
            Inner {
                mtm,
                model: RefCell::new(Window::default()),
                items: RefCell::new(HashMap::new()),
                found_items: RefCell::new(HashMap::new()),
                views: Views::new(mtm, &target),
                target,
                inputs,
                canceller,
                stopper: RefCell::new(None),
                display,
                sheet: RefCell::new(None),
                quit: Box::new(quit),
                reply: Box::new(reply),
                listed: Cell::new(None),
                config_file: Default::default(),
                pending_auto: Default::default(),
            }
        });
        for outline in [&inner.views.outline, &inner.views.results_outline] {
            // SAFETY: the target implements both protocols; the outline
            // views hold it weakly, and `Inner` keeps it for as long as the
            // window.
            unsafe {
                outline.setDataSource(Some(ProtocolObject::from_ref(&*inner.target)));
                outline.setDelegate(Some(ProtocolObject::from_ref(&*inner.target)));
            }
        }
        inner.render();
        Self(inner)
    }

    /// Upgrade… or Install… in the status menu: the window comes to the
    /// front and shows `tab` if it can switch, which it can while browsing.
    /// The tab's list, or the Install tab's search field, then takes the
    /// keys.
    pub fn open(&self, tab: Tab) {
        self.show();
        self.0.choose(tab);
    }

    pub fn set_config_file(&self, path: &std::path::Path) {
        self.0
            .config_file
            .set(path.to_owned())
            .expect("one config per window");
    }

    fn preference(&self, sender: &NSButton) {
        let inner = &self.0;
        let outline = &inner.views.outline;
        let row = outline.rowForView(sender);
        if row < 0 || !inner.model.borrow().controls().ticks {
            return;
        }
        let path = TreeItem::path_of(outline.itemAtRow(row).as_deref());
        let Some(Node::Package(key, _)) = path.last() else {
            return;
        };
        let automatic = sender.tag() == 1;
        let enabled = sender.state() == NSControlStateValueOn;
        if !automatic || !enabled {
            self.save_preference(key, automatic, enabled);
            return;
        }
        sender.setState(state(false));
        inner.pending_auto.replace(Some(key.clone()));
        let alert = NSAlert::new(inner.mtm);
        alert.setMessageText(&NSString::from_str(&format!(
            "Automatically upgrade {}?",
            key.name
        )));
        alert.setInformativeText(ns_string!("After checks, Brew Manager will upgrade this package without asking again. Homebrew may also change related packages or ask for a password. Clear Auto-update to stop."));
        alert.addButtonWithTitle(ns_string!("Enable Auto-update"));
        alert.addButtonWithTitle(ns_string!("Cancel"));
        let weak = Rc::downgrade(inner);
        self.present(alert, move |response| {
            if let Some(inner) = weak.upgrade() {
                Self(inner).answer_auto(response == NSAlertFirstButtonReturn);
            }
        });
    }

    pub fn answer_auto(&self, yes: bool) {
        if let Some(key) = self.0.pending_auto.take() {
            self.0.sheet.take();
            if yes {
                self.save_preference(&key, true, true);
            }
        }
    }

    fn save_preference(&self, key: &Key, automatic: bool, enabled: bool) {
        self.save_rules(|rules| {
            let keys = if automatic {
                &mut rules.automatic
            } else {
                &mut rules.ignored
            };
            if enabled {
                keys.insert(key.clone());
            } else {
                keys.remove(key);
            }
            Input::CheckNow(SystemTime::now())
        });
    }

    fn save_rules(&self, change: impl FnOnce(&mut Rules) -> Input) {
        let inner = &self.0;
        let Some(path) = inner.config_file.get() else {
            return;
        };
        let before = inner.model.borrow().roots();
        let saved = Rules::load(path).and_then(|mut rules| {
            let input = change(&mut rules);
            rules.save(path)?;
            Ok((rules, input))
        });
        match saved {
            Ok((rules, input)) => {
                inner.model.borrow_mut().set_rules(rules);
                let _ = inner.inputs.send(input);
            }
            Err(error) => {
                super::log(&error);
                let alert =
                    super::menu::alert("Could not save package settings", &error, inner.mtm);
                let weak = Rc::downgrade(inner);
                self.present(alert, move |_| {
                    if let Some(inner) = weak.upgrade() {
                        inner.sheet.take();
                    }
                });
            }
        }
        inner.views.outline.reloadData();
        inner.expand_new_groups(&before);
        inner.prune_items();
        inner.render();
    }

    /// A new status: the list of a new good check replaces the tree.
    pub fn set_status(&self, status: &Status) {
        let inner = &self.0;
        let at = status.last_good.as_ref().map(|good| good.at);
        let fresh = inner.listed.get() != at;
        if !fresh && (status.running || inner.model.borrow().rules == status.rules) {
            return;
        }
        inner.listed.set(at);
        let roots_before = inner.model.borrow().roots();
        inner.model.borrow_mut().set_rules(status.rules.clone());
        if let Some(good) = &status.last_good {
            inner
                .model
                .borrow_mut()
                .set_list(&good.packages, &good.relations);
        }
        inner.views.outline.reloadData();
        inner.expand_new_groups(&roots_before);
        inner.prune_items();
        if let Some(at) = at
            && fresh
            && !status.running
            && status.failure.is_none()
            && status.changing.is_none()
            && inner.sheet.borrow().is_none()
            && inner.config_file.get().is_some()
        {
            let due = inner.model.borrow_mut().automatic();
            match due {
                Ok(Some(request)) => self.run(request, Some(at)),
                Ok(None) => {}
                Err(error) => super::log(&error),
            }
        }
        inner.render();
    }

    /// The worker's answer to a search: if it is for the text last searched
    /// for, the Install tab lists what it found, or says why it failed.
    pub fn searched(&self, search: &Search) {
        let inner = &self.0;
        let roots_before = inner.model.borrow().found_roots();
        inner.model.borrow_mut().searched(search);
        inner.reload_found(&roots_before);
        inner.render();
    }

    /// The worker's plan: the chicken box comes down if it is the plan the
    /// window asked for and it succeeded.
    pub fn planned(&self, plan: &Plan) {
        let inner = &self.0;
        let asked = matches!(inner.model.borrow().phase(), Phase::Planning(_));
        inner.model.borrow_mut().planned(plan);
        inner.render();
        let confirmation = inner.model.borrow().confirmation();
        if asked && let Some(confirmation) = confirmation {
            let alert = chicken_box(&confirmation, inner.mtm);
            let packages = Rc::downgrade(inner);
            self.present(alert, move |response| {
                if let Some(inner) = packages.upgrade() {
                    Self(inner).answer_box(response == NSAlertFirstButtonReturn);
                }
            });
        }
    }

    /// The chicken box's answer: Upgrade or Install sends the worker the
    /// run, with a stopper of its own; Cancel goes back to the tab's list.
    pub fn answer_box(&self, yes: bool) {
        let inner = &self.0;
        inner.sheet.replace(None);
        if yes {
            let request = inner.model.borrow_mut().confirm();
            if let Some(request) = request {
                self.run(request, None);
            }
        } else {
            inner.model.borrow_mut().cancel();
        }
        inner.render();
    }

    fn run(&self, request: Request, automatic: Option<SystemTime>) {
        let inner = &self.0;
        let stopper = Stopper::default();
        inner.stopper.replace(Some(stopper.clone()));
        inner.views.output.setString(ns_string!(""));
        let input = match automatic {
            Some(at) => Input::Automatic(request, stopper, at),
            None => Input::Run(request, stopper),
        };
        // Fails only once the worker has ended, as the app does.
        let _ = inner.inputs.send(input);
    }

    /// A line of the run's output.
    pub fn run_output(&self, line: &str) {
        let inner = &self.0;
        let dropped = inner.model.borrow_mut().output_line(line);
        inner.append_output(line, dropped);
    }

    /// The run ended. After an install the worker is sent the Install tab's
    /// text again, so its list shows what is now installed. If Stop and
    /// Quit was chosen, or the question about Quit still shows, the app
    /// quits, and the question goes, answered by the run's end.
    pub fn ran(&self, ran: &Ran) {
        let inner = &self.0;
        let again = inner.model.borrow_mut().ran(ran);
        if let Some(query) = again {
            // Fails only once the worker has ended, as the app does.
            let _ = inner.inputs.send(Input::Search(query));
        }
        inner.stopper.replace(None);
        let quitting = inner.model.borrow().quitting();
        // During a run, the only alert is the question about Quit. Its
        // handler then hears Cancel, which finds no question to answer.
        if quitting
            && let Some(alert) = inner.sheet.take()
            && inner.display == Display::Show
        {
            inner
                .views
                .window
                .endSheet_returnCode(&alert.window(), NSAlertSecondButtonReturn);
        }
        inner.render();
        if quitting {
            self.end();
        }
    }

    /// Quit was chosen, in the status menu or with ⌘Q: the app quits at
    /// once, cancelling a running check, search or plan, unless an upgrade
    /// or install runs. Then it asks first; if the question shows already,
    /// or Stop and Quit was chosen, the window comes to the front, and the
    /// app quits once the run has ended.
    pub fn quit(&self) {
        let asked = self.0.model.borrow_mut().quit();
        match asked {
            QuitAsked::Now => self.end(),
            QuitAsked::Ask(question) => self.ask_quit(&question),
            QuitAsked::Wait => self.show(),
        }
    }

    /// AppKit asks whether it may end the app, as on a logout, a restart or
    /// Quit in Activity Monitor. With no upgrade or install running it may,
    /// now, and the running check, search or plan is cancelled. While one
    /// runs, the window asks first, as for Quit, unless the question shows
    /// already or Stop and Quit was chosen, when it comes to the front; and
    /// AppKit waits. Cancel answers it no; once the run has ended, after
    /// Stop and Quit or with the question unanswered, it gets yes.
    pub fn should_terminate(&self) -> NSApplicationTerminateReply {
        let inner = &self.0;
        let asked = inner.model.borrow_mut().should_terminate();
        match asked {
            QuitAsked::Now => {
                inner.canceller.cancel();
                return NSApplicationTerminateReply::TerminateNow;
            }
            QuitAsked::Ask(question) => self.ask_quit(&question),
            QuitAsked::Wait => self.show(),
        }
        NSApplicationTerminateReply::TerminateLater
    }

    /// Asks `question`, the question about Quit, which
    /// [`Self::answer_quit`] hears the answer to.
    fn ask_quit(&self, question: &str) {
        let inner = &self.0;
        let alert = quit_box(question, inner.mtm);
        let packages = Rc::downgrade(inner);
        self.present(alert, move |response| {
            if let Some(inner) = packages.upgrade() {
                Self(inner).answer_quit(response == NSAlertFirstButtonReturn);
            }
        });
    }

    /// The answer to the question about Quit. Stop and Quit stops the run
    /// and quits once it has ended, cancelling any check it waits behind.
    /// Cancel lets the run go on, and answers AppKit no if it waits; with no
    /// question showing, as after the run's end, Cancel does nothing.
    pub fn answer_quit(&self, stop_and_quit: bool) {
        let inner = &self.0;
        inner.sheet.replace(None);
        if !stop_and_quit {
            let waits = inner.model.borrow_mut().cancel_quit();
            if waits {
                (inner.reply)(false);
            }
            return;
        }
        let quit = inner.model.borrow_mut().stop_and_quit();
        match quit {
            Quit::Now => self.end(),
            Quit::AfterRun { stop } => {
                if stop && let Some(stopper) = inner.stopper.borrow().as_ref() {
                    stopper.stop();
                }
                inner.canceller.cancel();
                inner.render();
            }
        }
    }

    /// The app ends: the running check, search or plan is cancelled; then
    /// AppKit, if it waits to hear whether it may end the app, is answered
    /// yes, and otherwise `quit` ends it. While AppKit waits, nothing may
    /// call `terminate:`, which would end the app at once, unasked.
    fn end(&self) {
        let inner = &self.0;
        inner.canceller.cancel();
        let waits = inner.model.borrow_mut().take_reply();
        if waits {
            (inner.reply)(true);
        } else {
            (inner.quit)();
        }
    }

    /// Expands the row `row` of the Upgrade tab's tree, as its disclosure
    /// triangle does.
    pub fn expand(&self, row: NSInteger) {
        let outline = &self.0.views.outline;
        if let Some(item) = outline.itemAtRow(row) {
            // SAFETY: the item is one of this window's.
            unsafe { outline.expandItem(Some(&item)) };
        }
    }

    /// Collapses the row `row` of the Upgrade tab's tree, as its disclosure
    /// triangle does.
    pub fn collapse(&self, row: NSInteger) {
        let outline = &self.0.views.outline;
        if let Some(item) = outline.itemAtRow(row) {
            // SAFETY: the item is one of this window's.
            unsafe { outline.collapseItem(Some(&item)) };
        }
    }

    /// Collapses the row `row` of the Install tab's list, as its disclosure
    /// triangle does.
    pub fn collapse_found(&self, row: NSInteger) {
        let outline = &self.0.views.results_outline;
        if let Some(item) = outline.itemAtRow(row) {
            // SAFETY: the item is one of this window's.
            unsafe { outline.collapseItem(Some(&item)) };
        }
    }

    /// Whether the row `row` of the Upgrade tab's tree can expand.
    pub fn is_expandable(&self, row: NSInteger) -> bool {
        let outline = &self.0.views.outline;
        // SAFETY: the item is one of this window's.
        outline
            .itemAtRow(row)
            .is_some_and(|item| unsafe { outline.isExpandable(Some(&item)) })
    }

    /// Whether the row `row` of the Upgrade tab's tree is expanded.
    pub fn is_expanded(&self, row: NSInteger) -> bool {
        let outline = &self.0.views.outline;
        // SAFETY: the item is one of this window's.
        outline
            .itemAtRow(row)
            .is_some_and(|item| unsafe { outline.isItemExpanded(Some(&item)) })
    }

    /// The model's phase.
    pub fn phase(&self) -> Phase {
        self.0.model.borrow().phase().clone()
    }

    /// The tab showing.
    pub fn tab(&self) -> Tab {
        self.0.model.borrow().tab()
    }

    pub fn window(&self) -> &NSWindow {
        &self.0.views.window
    }

    /// The segmented control that chooses the tab.
    pub fn tabs(&self) -> &NSSegmentedControl {
        &self.0.views.tabs
    }

    pub fn show_all(&self) -> &NSButton {
        &self.0.views.show_all
    }

    pub fn hide_ignored(&self) -> &NSButton {
        &self.0.views.hide_ignored
    }

    /// The Upgrade tab's outline view.
    pub fn outline(&self) -> &NSOutlineView {
        &self.0.views.outline
    }

    /// The scroll view around the Upgrade tab's tree.
    pub fn tree(&self) -> &NSScrollView {
        &self.0.views.tree
    }

    /// The Install tab's search field.
    pub fn search_field(&self) -> &NSSearchField {
        &self.0.views.search_field
    }

    /// The Install tab's outline view.
    pub fn results_outline(&self) -> &NSOutlineView {
        &self.0.views.results_outline
    }

    /// The scroll view around the Install tab's list.
    pub fn results(&self) -> &NSScrollView {
        &self.0.views.results
    }

    /// The scroll view around the output.
    pub fn output_area(&self) -> &NSScrollView {
        &self.0.views.output_area
    }

    pub fn output(&self) -> &NSTextView {
        &self.0.views.output
    }

    /// The text along the foot.
    pub fn status(&self) -> &NSTextField {
        &self.0.views.status
    }

    pub fn spinner(&self) -> &NSProgressIndicator {
        &self.0.views.spinner
    }

    pub fn button(&self, button: Button) -> &NSButton {
        self.0
            .views
            .buttons
            .iter()
            .find(|(shown, _)| *shown == button)
            .map(|(_, view)| &**view)
            .expect("the window has every button")
    }

    /// The alert showing as a sheet, or held for a test to answer, if one
    /// is.
    pub fn sheet(&self) -> Option<Retained<NSAlert>> {
        self.0.sheet.borrow().clone()
    }

    /// Brings the app and the window to the front, unless the window holds
    /// back.
    fn show(&self) {
        let inner = &self.0;
        if inner.display == Display::Hold {
            return;
        }
        crate::app::activate(inner.mtm);
        inner.views.window.makeKeyAndOrderFront(None);
    }

    /// Shows `alert` as a sheet, handing `answer` the button chosen, unless
    /// the window holds back: then it waits in [`Self::sheet`].
    fn present(&self, alert: Retained<NSAlert>, answer: impl Fn(NSModalResponse) + 'static) {
        let inner = &self.0;
        if inner.display == Display::Show {
            self.show();
            let handler = RcBlock::new(answer);
            alert.beginSheetModalForWindow_completionHandler(&inner.views.window, Some(&handler));
        }
        inner.sheet.replace(Some(alert));
    }
}

impl Inner {
    /// Whether `outline` is the Install tab's, not the Upgrade tab's.
    fn lists_found(&self, outline: &NSOutlineView) -> bool {
        std::ptr::eq(outline, &*self.views.results_outline)
    }

    /// How many rows `outline` has under `item`.
    fn child_count(&self, outline: &NSOutlineView, item: Option<&AnyObject>) -> usize {
        if self.lists_found(outline) {
            self.found_children(FoundItem::found_of(item).as_ref())
                .len()
        } else {
            self.children(&TreeItem::path_of(item)).len()
        }
    }

    /// The item of the row `index` under `item` in `outline`, if it has
    /// one.
    fn child(
        &self,
        outline: &NSOutlineView,
        index: usize,
        item: Option<&AnyObject>,
    ) -> Option<Retained<AnyObject>> {
        if self.lists_found(outline) {
            let child = self
                .found_children(FoundItem::found_of(item).as_ref())
                .get(index)?
                .clone();
            Some(Retained::into_super(Retained::into_super(
                self.found_item(child),
            )))
        } else {
            let mut path = TreeItem::path_of(item);
            let child = self.children(&path).get(index)?.clone();
            path.push(child);
            Some(Retained::into_super(Retained::into_super(self.item(path))))
        }
    }

    /// The model's nodes under the position `path`.
    fn children(&self, path: &[Node]) -> Vec<Node> {
        let model = self.model.borrow();
        match path.last() {
            None => model.roots(),
            Some(node) => model.children(node),
        }
    }

    /// The model's rows of the Install tab's list under `found`: the groups
    /// for none.
    fn found_children(&self, found: Option<&Found>) -> Vec<Found> {
        let model = self.model.borrow();
        match found {
            None => model.found_roots(),
            Some(found) => model.found_children(found),
        }
    }

    /// The item for the position `path`, the same object each time.
    fn item(&self, path: Vec<Node>) -> Retained<TreeItem> {
        self.items
            .borrow_mut()
            .entry(path)
            .or_insert_with_key(|path| TreeItem::new(self.mtm, path.clone()))
            .clone()
    }

    /// The item for the row `found`, the same object each time.
    fn found_item(&self, found: Found) -> Retained<FoundItem> {
        self.found_items
            .borrow_mut()
            .entry(found)
            .or_insert_with_key(|found| FoundItem::new(self.mtm, found.clone()))
            .clone()
    }

    /// The view of `item` in the column `column` of `outline`.
    fn cell(
        &self,
        outline: &NSOutlineView,
        column: &str,
        item: &AnyObject,
        target: &Target,
    ) -> Retained<NSView> {
        if !self.lists_found(outline) {
            return self.tree_cell(column, &TreeItem::path_of(Some(item)), target);
        }
        match FoundItem::found_of(Some(item)) {
            Some(found) => self.found_cell(column, &found, target),
            None => label("", self.mtm),
        }
    }

    /// The view of the position `path` in the column `column` of the
    /// Upgrade tab's tree.
    fn tree_cell(&self, column: &str, path: &[Node], target: &Target) -> Retained<NSView> {
        let model = self.model.borrow();
        let Some(node) = path.last() else {
            return label("", self.mtm);
        };
        let row = model.row(node);
        match column {
            "installed" => label(&row.installed, self.mtm),
            "available" => label(&row.available, self.mtm),
            "ignore" | "automatic" => {
                let Some(Node::Package(key, _)) = path.last() else {
                    return label("", self.mtm);
                };
                let automatic = column == "automatic";
                let keys = if automatic {
                    &model.rules.automatic
                } else {
                    &model.rules.ignored
                };
                let on = keys.contains(key);
                if !on && !matches!(row.tick, Tick::Box(_)) && model.current_version(key).is_none()
                {
                    return label("", self.mtm);
                }
                let view = checkbox(
                    "",
                    on,
                    model.controls().ticks && self.config_file.get().is_some(),
                    target,
                    sel!(preference:),
                    self.mtm,
                );
                view.downcast_ref::<NSButton>()
                    .expect("checkbox")
                    .setTag(NSInteger::from(automatic));
                view
            }
            _ => match row.tick {
                Tick::Box(on) => checkbox(
                    &row.title,
                    on,
                    model.controls().ticks,
                    target,
                    sel!(tick:),
                    self.mtm,
                ),
                Tick::None | Tick::Pinned => {
                    let field = label_field(&row.title, self.mtm);
                    if let Node::Group(_) = node {
                        field.setFont(Some(
                            &NSFont::boldSystemFontOfSize(NSFont::systemFontSize()),
                        ));
                    }
                    into_view(field)
                }
            },
        }
    }

    /// The view of the row `found` in the column `column` of the Install
    /// tab's list: a group's title in bold, the row that says how many more
    /// were found in grey, and a long description cut short with "…".
    fn found_cell(&self, column: &str, found: &Found, target: &Target) -> Retained<NSView> {
        let model = self.model.borrow();
        let row = model.found_row(found);
        match column {
            "version" => label(&row.version, self.mtm),
            "description" => {
                let field = label_field(&row.description, self.mtm);
                field.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
                into_view(field)
            }
            _ => match row.tick {
                Tick::Box(on) => checkbox(
                    &row.title,
                    on,
                    model.controls().ticks,
                    target,
                    sel!(tickFound:),
                    self.mtm,
                ),
                Tick::None | Tick::Pinned => {
                    let field = label_field(&row.title, self.mtm);
                    match found {
                        Found::Group(_) => field.setFont(Some(&NSFont::boldSystemFontOfSize(
                            NSFont::systemFontSize(),
                        ))),
                        Found::More(_) => field.setTextColor(Some(&NSColor::secondaryLabelColor())),
                        Found::Package(_) => {}
                    }
                    into_view(field)
                }
            },
        }
    }

    /// Expands each group that `before` did not have: a group starts open.
    fn expand_new_groups(&self, before: &[Node]) {
        let roots = self.model.borrow().roots();
        for root in roots.into_iter().filter(|root| !before.contains(root)) {
            let item = self.item(vec![root]);
            let item: &AnyObject = &item;
            // SAFETY: the item is one of this window's.
            unsafe { self.views.outline.expandItem(Some(item)) };
        }
    }

    /// Drops the items of positions no longer in the tree.
    fn prune_items(&self) {
        let model = self.model.borrow();
        self.items
            .borrow_mut()
            .retain(|path, _| in_tree(&model, path));
    }

    /// Shows the model's list again in the Install tab's outline view, a
    /// group that `before` did not have open, and drops the items of rows
    /// no longer in it.
    fn reload_found(&self, before: &[Found]) {
        let outline = &self.views.results_outline;
        outline.reloadData();
        let roots = self.model.borrow().found_roots();
        for root in roots.into_iter().filter(|root| !before.contains(root)) {
            let item = self.found_item(root);
            let item: &AnyObject = &item;
            // SAFETY: the item is one of this window's.
            unsafe { outline.expandItem(Some(item)) };
        }
        let model = self.model.borrow();
        self.found_items
            .borrow_mut()
            .retain(|found, _| in_found(&model, found));
    }

    /// A tick box of the Upgrade tab's tree was clicked.
    fn tick(&self, sender: &NSButton) {
        let outline = &self.views.outline;
        let row = outline.rowForView(sender);
        let Some(item) = (row >= 0).then(|| outline.itemAtRow(row)).flatten() else {
            return;
        };
        let path = TreeItem::path_of(Some(&item));
        let Some(Node::Package(key, _)) = path.last() else {
            return;
        };
        let ticked = sender.state() == NSControlStateValueOn;
        self.model.borrow_mut().set_ticked(key, ticked);
        self.render();
    }

    /// A tick box of the Install tab's list was clicked.
    fn tick_found(&self, sender: &NSButton) {
        let outline = &self.views.results_outline;
        let row = outline.rowForView(sender);
        let Some(item) = (row >= 0).then(|| outline.itemAtRow(row)).flatten() else {
            return;
        };
        let Some(Found::Package(key)) = FoundItem::found_of(Some(&item)) else {
            return;
        };
        let ticked = sender.state() == NSControlStateValueOn;
        self.model.borrow_mut().set_ticked(&key, ticked);
        self.render();
    }

    /// A segment of the tabs' control was chosen.
    fn choose_segment(&self) {
        let segment = self.views.tabs.selectedSegment();
        match usize::try_from(segment)
            .ok()
            .and_then(|index| TABS.get(index))
        {
            Some(tab) => self.choose(*tab),
            None => self.render(),
        }
    }

    /// The window shows `tab` if it can switch, as the model says. While
    /// browsing `tab`, its list, or the Install tab's search field, takes
    /// the keys.
    fn choose(&self, tab: Tab) {
        self.model.borrow_mut().open(tab);
        self.render();
        let (shown, browsing) = {
            let model = self.model.borrow();
            let browsing = matches!(model.phase(), Phase::Browsing { .. });
            (model.tab(), browsing)
        };
        if shown != tab || !browsing {
            return;
        }
        let views = &self.views;
        let keys: &NSResponder = match tab {
            Tab::Upgrade => &views.outline,
            Tab::Install => &views.search_field,
        };
        views.window.makeFirstResponder(Some(keys));
    }

    /// Return in the search field: the worker is sent its text, trimmed,
    /// unless the model holds it back; a blank text empties the list.
    fn search(&self) {
        let text = self.views.search_field.stringValue().to_string();
        let roots_before = self.model.borrow().found_roots();
        let query = self.model.borrow_mut().search(&text);
        if let Some(query) = query {
            // Fails only once the worker has ended, as the app does.
            let _ = self.inputs.send(Input::Search(query));
        }
        self.reload_found(&roots_before);
        self.render();
    }

    /// Upgrade… or Install… was chosen: the worker is asked for the plan.
    fn ask(&self) {
        let request = self.model.borrow_mut().ask();
        if let Some(request) = request {
            // Fails only once the worker has ended, as the app does.
            let _ = self.inputs.send(Input::Plan(request));
        }
        self.render();
    }

    /// Stop was chosen: the run's stopper is told, once.
    fn stop(&self) {
        let stop = self.model.borrow_mut().stop();
        if stop && let Some(stopper) = self.stopper.borrow().as_ref() {
            stopper.stop();
        }
        self.render();
    }

    /// Appends `line` to the output, first dropping its first line if the
    /// model dropped its oldest, and scrolls to the end.
    fn append_output(&self, line: &str, dropped: bool) {
        let output = &self.views.output;
        // SAFETY: the text view's storage is read and changed only here and
        // by the text view, both on the main thread.
        let Some(storage) = (unsafe { output.textStorage() }) else {
            return;
        };
        if dropped {
            let first = storage.string().rangeOfString(ns_string!("\n"));
            if first.length > 0 {
                storage.deleteCharactersInRange(NSRange::new(0, first.location + 1));
            }
        }
        let text = NSString::from_str(&format!("{line}\n"));
        // SAFETY: the attributes are a font and a colour, under AppKit's
        // keys for them.
        let text =
            unsafe { NSAttributedString::new_with_attributes(&text, &self.views.attributes) };
        storage.appendAttributedString(&text);
        output.scrollRangeToVisible(NSRange::new(storage.length(), 0));
    }

    /// Shows the model's tab and controls: the title, the tab's list or the
    /// run's output, and the ticks in the rows the outline views have made.
    /// While the tabs take no clicks, the search field takes no text.
    fn render(&self) {
        let (controls, tab) = {
            let model = self.model.borrow();
            (model.controls(), model.tab())
        };
        let views = &self.views;
        views.window.setTitle(&NSString::from_str(tab.title()));
        views.tabs.setSelectedSegment(segment(tab));
        views.tabs.setEnabled(controls.tabs);
        views
            .status
            .setStringValue(&NSString::from_str(&controls.status));
        views.spinner.setHidden(!controls.spinner);
        // SAFETY: a nil sender is always valid.
        unsafe {
            if controls.spinner {
                views.spinner.startAnimation(None);
            } else {
                views.spinner.stopAnimation(None);
            }
        }
        let upgrade_list = controls.list && tab == Tab::Upgrade;
        let install_list = controls.list && tab == Tab::Install;
        views.tree.setHidden(!upgrade_list);
        views.show_all.setHidden(!upgrade_list);
        views.show_all.setEnabled(controls.ticks);
        views.hide_ignored.setHidden(!upgrade_list);
        views.hide_ignored.setEnabled(controls.ticks);
        views
            .hide_ignored
            .setState(state(!self.model.borrow().rules.show_ignored));
        views.search_field.setHidden(!install_list);
        views.results.setHidden(!install_list);
        views.output_area.setHidden(controls.list);
        if !controls.tabs {
            end_editing(&views.search_field);
        }
        views.search_field.setEnabled(controls.tabs);
        for (button, view) in &views.buttons {
            let shown = controls.buttons.iter().find(|(shown, _)| shown == button);
            view.setHidden(shown.is_none());
            view.setEnabled(shown.is_some_and(|(_, enabled)| *enabled));
        }
        self.render_ticks(&views.outline, controls.ticks);
        self.render_ticks(&views.results_outline, controls.ticks);
    }

    /// Shows the model's ticks in the tick boxes `outline` has made, which
    /// take clicks when `enabled`.
    fn render_ticks(&self, outline: &NSOutlineView, enabled: bool) {
        let found = self.lists_found(outline);
        for row in 0..outline.numberOfRows() {
            if !found {
                for column in [3, 4] {
                    if let Some(view) = outline.viewAtColumn_row_makeIfNecessary(column, row, false)
                        && let Some(button) = view.downcast_ref::<NSButton>()
                    {
                        button.setEnabled(enabled && self.config_file.get().is_some());
                    }
                }
            }
            let view = outline.viewAtColumn_row_makeIfNecessary(0, row, false);
            let Some(button) = view.as_deref().and_then(|v| v.downcast_ref::<NSButton>()) else {
                continue;
            };
            let Some(item) = outline.itemAtRow(row) else {
                continue;
            };
            let tick = {
                let model = self.model.borrow();
                if found {
                    FoundItem::found_of(Some(&item)).map(|found| model.found_row(&found).tick)
                } else {
                    let path = TreeItem::path_of(Some(&item));
                    path.last().map(|node| model.row(node).tick)
                }
            };
            if let Some(Tick::Box(on)) = tick {
                button.setState(state(on));
            }
            button.setEnabled(enabled);
        }
    }
}

impl Views {
    fn new(mtm: MainThreadMarker, target: &Target) -> Self {
        let width = 720.0;
        let height = 480.0;
        let margin = 12.0;
        let foot = 44.0;
        let gap = 8.0;
        let content = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height)),
        );
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable
            | NSAutoresizingMaskOptions::ViewHeightSizable;

        // The tabs' control, centred along the top.
        let tabs = tab_control(target, mtm);
        let size = tabs.frame().size;
        tabs.setFrameOrigin(NSPoint::new(
            ((width - size.width) / 2.0).round(),
            height - margin - size.height,
        ));
        tabs.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewMinXMargin
                | NSAutoresizingMaskOptions::ViewMaxXMargin
                | NSAutoresizingMaskOptions::ViewMinYMargin,
        );
        content.addSubview(&tabs);
        let show_all = checkbox_button("Show All", target, sel!(showAll:), mtm);
        show_all.sizeToFit();
        show_all.setFrameOrigin(NSPoint::new(
            margin,
            height - margin - (size.height + show_all.frame().size.height) / 2.0,
        ));
        show_all.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinYMargin);
        content.addSubview(&show_all);
        let hide_ignored = checkbox_button("Hide Ignored", target, sel!(hideIgnored:), mtm);
        hide_ignored.sizeToFit();
        hide_ignored.setFrameOrigin(NSPoint::new(
            width - margin - hide_ignored.frame().size.width,
            show_all.frame().origin.y,
        ));
        hide_ignored.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewMinYMargin,
        );
        content.addSubview(&hide_ignored);

        // Under it, the tab's list or the run's output.
        let top = height - margin - size.height - gap;
        let bottom = margin + foot + gap;
        let main = NSRect::new(
            NSPoint::new(margin, bottom),
            NSSize::new(width - 2.0 * margin, top - bottom),
        );

        let (outline, tree) = outline_in(&COLUMNS, main, mtm);
        tree.setHasHorizontalScroller(true);
        content.addSubview(&tree);

        // The Install tab: the search field along the top, the list under
        // it.
        let search_field = search_field(target, mtm);
        let field_height = search_field.frame().size.height;
        search_field.setFrame(NSRect::new(
            NSPoint::new(margin, top - field_height),
            NSSize::new(width - 2.0 * margin, field_height),
        ));
        search_field.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin,
        );
        content.addSubview(&search_field);
        let below_field = NSRect::new(
            NSPoint::new(margin, bottom),
            NSSize::new(width - 2.0 * margin, top - field_height - gap - bottom),
        );
        let (results_outline, results) = outline_in(&FOUND_COLUMNS, below_field, mtm);
        content.addSubview(&results);

        let output_area = NSTextView::scrollableTextView(mtm);
        output_area.setFrame(main);
        output_area.setBorderType(NSBorderType::BezelBorder);
        output_area.setAutoresizingMask(fill);
        let output = text_view_in(&output_area);
        output.setEditable(false);
        let font = monospaced();
        output.setFont(Some(&font));
        content.addSubview(&output_area);

        let status = NSTextField::wrappingLabelWithString(ns_string!(""), mtm);
        status.setMaximumNumberOfLines(2);
        status.setPreferredMaxLayoutWidth(320.0);
        let spinner = NSProgressIndicator::new(mtm);
        spinner.setStyle(NSProgressIndicatorStyle::Spinning);
        spinner.setControlSize(NSControlSize::Small);
        spinner.setDisplayedWhenStopped(false);
        let buttons: Vec<_> = BUTTONS
            .into_iter()
            .map(|button| (button, foot_button(button, target, mtm)))
            .collect();
        let bar = NSStackView::initWithFrame(
            NSStackView::alloc(mtm),
            NSRect::new(
                NSPoint::new(margin, margin),
                NSSize::new(width - 2.0 * margin, foot),
            ),
        );
        bar.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        bar.addView_inGravity(&spinner, NSStackViewGravity::Leading);
        bar.addView_inGravity(&status, NSStackViewGravity::Leading);
        for (_, button) in &buttons {
            bar.addView_inGravity(button, NSStackViewGravity::Trailing);
        }
        bar.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMaxYMargin,
        );
        content.addSubview(&bar);

        // SAFETY: a titled, closable, resizable window with a valid frame,
        // made on the main thread; it is not released when closed, below.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height)),
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Miniaturizable
                    | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: closing only hides the window: `Retained` owns it, and the
        // app keeps it for as long as it runs.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setContentView(Some(&content));
        window.setContentMinSize(NSSize::new(560.0, 320.0));
        window.center();

        // SAFETY: AppKit's attribute names are constant strings it sets up.
        let (font_key, colour_key) =
            unsafe { (NSFontAttributeName, NSForegroundColorAttributeName) };
        let colour = NSColor::textColor();
        let values: [&AnyObject; 2] = [&font, &colour];
        let attributes = NSDictionary::from_slices(&[font_key, colour_key], &values);
        Self {
            window,
            tabs,
            show_all,
            hide_ignored,
            outline,
            tree,
            search_field,
            results_outline,
            results,
            output_area,
            output,
            status,
            spinner,
            buttons,
            attributes,
        }
    }
}

/// Whether `path` is a position in `model`'s tree.
fn in_tree(model: &Window, path: &[Node]) -> bool {
    let mut children = model.roots();
    for node in path {
        if !children.contains(node) {
            return false;
        }
        children = model.children(node);
    }
    true
}

/// Whether `found` is a row of `model`'s list.
fn in_found(model: &Window, found: &Found) -> bool {
    let kind = match found {
        Found::Group(_) => return model.found_roots().contains(found),
        Found::Package(key) => key.kind,
        Found::More(kind) => *kind,
    };
    model.found_children(&Found::Group(kind)).contains(found)
}

/// The segment that chooses `tab`.
fn segment(tab: Tab) -> NSInteger {
    let index = TABS
        .iter()
        .position(|shown| *shown == tab)
        .expect("every tab has a segment");
    NSInteger::try_from(index).expect("a segment number")
}

/// The chicken box for `confirmation`: its message, its informative text,
/// brew's plan in a scrolling monospaced view, and the button that answers
/// yes, Upgrade or Install, which takes Return, then Cancel, which takes
/// Escape.
pub fn chicken_box(confirmation: &Confirmation, mtm: MainThreadMarker) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&confirmation.message));
    alert.setInformativeText(&NSString::from_str(&confirmation.informative));
    alert.addButtonWithTitle(&NSString::from_str(&confirmation.yes));
    alert.addButtonWithTitle(ns_string!("Cancel"));
    let area = NSTextView::scrollableTextView(mtm);
    area.setFrameSize(NSSize::new(520.0, 240.0));
    area.setBorderType(NSBorderType::BezelBorder);
    let text = text_view_in(&area);
    text.setEditable(false);
    text.setFont(Some(&monospaced()));
    text.setString(&NSString::from_str(&confirmation.plan));
    alert.setAccessoryView(Some(&area));
    alert
}

/// The question Quit asks while an upgrade or install runs, `question`:
/// Stop and Quit, which takes Return, then Cancel, which takes Escape.
pub fn quit_box(question: &str, mtm: MainThreadMarker) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(question));
    alert.setInformativeText(&NSString::from_str(QUIT_INFORMATIVE));
    alert.addButtonWithTitle(&NSString::from_str(QUIT_YES));
    alert.addButtonWithTitle(ns_string!("Cancel"));
    alert
}

/// Clicks `control` as a person would: a tick box changes its state, and
/// the control sends its action to its target. Tests click through this, as
/// they use no `unsafe`.
pub fn click(control: &NSControl) {
    // SAFETY: a nil sender is always valid; the action's sender is the
    // control, as each of the window's actions expects.
    unsafe { control.performClick(None) };
}

/// Sends `control`'s action to its target, as choosing a segment or Return
/// in a search field does once the control holds its new value. Tests
/// choose a tab and search through this, as they use no `unsafe`.
pub fn send_action(control: &NSControl) {
    // SAFETY: the action and the target are the control's own, as a click
    // sends them: the target implements the action with a control action's
    // signature, and the sender is the control.
    unsafe { control.sendAction_to(control.action(), control.target().as_deref()) };
}

/// Ends the editing of `field`, if it is being edited, keeping the text
/// typed, so a field that takes no text does not keep the keys either.
fn end_editing(field: &NSTextField) {
    if field.currentEditor().is_some() {
        field.validateEditing();
        field.abortEditing();
    }
}

/// The text view of a scroll view `NSTextView::scrollableTextView` made.
fn text_view_in(area: &NSScrollView) -> Retained<NSTextView> {
    area.documentView()
        .and_then(|view| view.downcast::<NSTextView>().ok())
        .expect("a scrollable text view holds a text view")
}

/// An outline view with `columns`, the first holding the disclosure
/// triangles, in a scroll view with the frame `frame` that grows with the
/// window.
fn outline_in(
    columns: &[(&str, &str, f64)],
    frame: NSRect,
    mtm: MainThreadMarker,
) -> (Retained<NSOutlineView>, Retained<NSScrollView>) {
    let outline = NSOutlineView::new(mtm);
    for (index, (identifier, title, width)) in columns.iter().enumerate() {
        let column = NSTableColumn::initWithIdentifier(
            NSTableColumn::alloc(mtm),
            &NSString::from_str(identifier),
        );
        column.setTitle(&NSString::from_str(title));
        column.setWidth(*width);
        outline.addTableColumn(&column);
        if index == 0 {
            // SAFETY: the column is one of the outline view's.
            unsafe { outline.setOutlineTableColumn(Some(&column)) };
        }
    }
    outline.setUsesAlternatingRowBackgroundColors(true);
    // SAFETY: an item holds only its position or its row, never the outline
    // view, so retaining items makes no cycle.
    unsafe { outline.setStronglyReferencesItems(true) };
    let area = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
    area.setDocumentView(Some(&outline));
    area.setHasVerticalScroller(true);
    area.setBorderType(NSBorderType::BezelBorder);
    area.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    (outline, area)
}

/// The segmented control that chooses the tab: a segment for each of
/// [`TABS`], each as wide, that sends `chooseTab:` to `target`.
fn tab_control(target: &Target, mtm: MainThreadMarker) -> Retained<NSSegmentedControl> {
    let labels: Vec<_> = TABS
        .iter()
        .map(|tab| NSString::from_str(tab.label()))
        .collect();
    let labels = NSArray::from_retained_slice(&labels);
    // SAFETY: `Target` implements `chooseTab:` with a control action's
    // signature, and the window keeps the target.
    let control = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &labels,
            NSSegmentSwitchTracking::SelectOne,
            Some(target.as_ref()),
            Some(sel!(chooseTab:)),
            mtm,
        )
    };
    for segment in 0..control.segmentCount() {
        control.setWidth_forSegment(SEGMENT_WIDTH, segment);
    }
    control.sizeToFit();
    control
}

/// The Install tab's search field, as tall as its text needs. It sends
/// `searchHomebrew:` to `target` on Return, and when its cancel button
/// empties it, not as each key is typed.
fn search_field(target: &Target, mtm: MainThreadMarker) -> Retained<NSSearchField> {
    let field = NSSearchField::new(mtm);
    field.setSendsWholeSearchString(true);
    field.setPlaceholderString(Some(&NSString::from_str(SEARCH_PLACEHOLDER)));
    // SAFETY: `Target` implements `searchHomebrew:` with a control action's
    // signature, and the window keeps the target.
    unsafe {
        field.setTarget(Some(target.as_ref()));
        field.setAction(Some(sel!(searchHomebrew:)));
    }
    field.sizeToFit();
    field
}

fn monospaced() -> Retained<NSFont> {
    // SAFETY: AppKit's font weights are constants it sets up.
    let regular = unsafe { NSFontWeightRegular };
    NSFont::monospacedSystemFontOfSize_weight(11.0, regular)
}

fn state(on: bool) -> NSControlStateValue {
    if on {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    }
}

fn label_field(text: &str, mtm: MainThreadMarker) -> Retained<NSTextField> {
    NSTextField::labelWithString(&NSString::from_str(text), mtm)
}

fn into_view(field: Retained<NSTextField>) -> Retained<NSView> {
    Retained::into_super(Retained::into_super(field))
}

fn label(text: &str, mtm: MainThreadMarker) -> Retained<NSView> {
    into_view(label_field(text, mtm))
}

/// A tick box titled `title` that sends `action` to `target`.
fn checkbox(
    title: &str,
    on: bool,
    enabled: bool,
    target: &Target,
    action: Sel,
    mtm: MainThreadMarker,
) -> Retained<NSView> {
    let button = checkbox_button(title, target, action, mtm);
    button.setState(state(on));
    button.setEnabled(enabled);
    Retained::into_super(Retained::into_super(button))
}

fn checkbox_button(
    title: &str,
    target: &Target,
    action: Sel,
    mtm: MainThreadMarker,
) -> Retained<NSButton> {
    // SAFETY: `Target` implements `tick:`, `showAll:`, `hideIgnored:`, `preference:` and `tickFound:`, the actions the
    // window gives its tick boxes, with a control action's signature, and
    // the window keeps the target while its rows exist.
    unsafe {
        NSButton::checkboxWithTitle_target_action(
            &NSString::from_str(title),
            Some(target.as_ref()),
            Some(action),
            mtm,
        )
    }
}

/// The selector `button` sends to the window's target.
fn action(button: Button) -> Sel {
    match button {
        Button::SelectAll => sel!(selectAllPackages:),
        Button::SelectNone => sel!(selectNoPackages:),
        Button::Upgrade | Button::Install => sel!(askAboutTicked:),
        Button::Stop => sel!(stopRun:),
        Button::Done => sel!(doneWithRun:),
    }
}

fn foot_button(button: Button, target: &Target, mtm: MainThreadMarker) -> Retained<NSButton> {
    // SAFETY: `Target` implements each selector `action` returns, with a
    // control action's signature, and the window keeps the target.
    unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str(button.title()),
            Some(target.as_ref()),
            Some(action(button)),
            mtm,
        )
    }
}
