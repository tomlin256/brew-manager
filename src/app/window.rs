// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The upgrade window: AppKit's drawing of the [`Window`] model, and what
//! its controls, the worker's answers and Quit do to it. The tree is an
//! `NSOutlineView` whose items stand for positions in the model's tree, the
//! upgrade's output an `NSTextView`, and the chicken box and the question
//! Quit asks during an upgrade are `NSAlert` sheets.

use crate::status::Status;
use crate::upgrade::{Plan, Upgraded};
use crate::window_model::{
    Button, Confirmation, Node, Phase, QUIT_INFORMATIVE, QUIT_QUESTION, QUIT_YES, Quit, Tick,
    Window,
};
use crate::worker::{Canceller, Input, Stopper};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSAutoresizingMaskOptions,
    NSBackingStoreType, NSBorderType, NSButton, NSColor, NSControl, NSControlSize,
    NSControlStateValue, NSControlStateValueOff, NSControlStateValueOn,
    NSControlTextEditingDelegate, NSFont, NSFontAttributeName, NSFontWeightRegular,
    NSForegroundColorAttributeName, NSModalResponse, NSOutlineView, NSOutlineViewDataSource,
    NSOutlineViewDelegate, NSProgressIndicator, NSProgressIndicatorStyle, NSScrollView,
    NSStackView, NSStackViewGravity, NSTableColumn, NSTextField, NSTextView,
    NSUserInterfaceLayoutOrientation, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    NSAttributedString, NSAttributedStringKey, NSDictionary, NSInteger, NSObject,
    NSOperatingSystemVersion, NSPoint, NSProcessInfo, NSRange, NSRect, NSSize, NSString, ns_string,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::mpsc::Sender;
use std::time::SystemTime;

/// The window's title.
pub const TITLE: &str = "Upgrade Homebrew Packages";

/// The tree's columns, in order, by identifier, with their titles and
/// widths. The first holds the tree and the tick boxes.
pub const COLUMNS: [(&str, &str, f64); 3] = [
    ("package", "Package", 320.0),
    ("installed", "Installed", 150.0),
    ("available", "Available", 150.0),
];

/// The buttons along the foot, in order.
const BUTTONS: [Button; 5] = [
    Button::SelectAll,
    Button::SelectNone,
    Button::Upgrade,
    Button::Stop,
    Button::Done,
];

/// How the window shows its alerts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sheets {
    /// As sheets on the window, which comes to the front for them.
    Show,
    /// Not at all: each waits in [`Upgrades::sheet`], and a test answers it
    /// through [`Upgrades::answer_box`] or [`Upgrades::answer_quit`].
    Hold,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Item` does not
    // implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrewManagerUpgradeItem"]
    #[ivars = Vec<Node>]
    /// An item of the outline view: a position in the model's tree, as the
    /// nodes from a group down to it. A package that shows in several places
    /// has an item for each.
    struct Item;

    unsafe impl NSObjectProtocol for Item {}
);

impl Item {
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

/// What the window's target needs: the window it serves.
struct TargetIvars {
    upgrades: Weak<Inner>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Target` does
    // not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrewManagerUpgradeTarget"]
    #[ivars = TargetIvars]
    /// The outline view's data source and delegate, and the target of the
    /// window's controls.
    struct Target;

    impl Target {
        // SAFETY: `-(void)tick:(id)sender`, the signature of a control's
        // action. The tick boxes send it; any other sender is ignored.
        #[unsafe(method(tick:))]
        fn tick(&self, sender: Option<&AnyObject>) {
            let button = sender.and_then(|sender| sender.downcast_ref::<NSButton>());
            if let (Some(upgrades), Some(button)) = (self.upgrades(), button) {
                upgrades.tick(button);
            }
        }

        // SAFETY: as for `tick:`.
        #[unsafe(method(selectAllPackages:))]
        fn select_all(&self, _sender: Option<&AnyObject>) {
            if let Some(upgrades) = self.upgrades() {
                upgrades.model.borrow_mut().select_all();
                upgrades.render();
            }
        }

        // SAFETY: as for `tick:`.
        #[unsafe(method(selectNoPackages:))]
        fn select_none(&self, _sender: Option<&AnyObject>) {
            if let Some(upgrades) = self.upgrades() {
                upgrades.model.borrow_mut().select_none();
                upgrades.render();
            }
        }

        // SAFETY: as for `tick:`.
        #[unsafe(method(upgradeTicked:))]
        fn upgrade(&self, _sender: Option<&AnyObject>) {
            if let Some(upgrades) = self.upgrades() {
                upgrades.ask();
            }
        }

        // SAFETY: as for `tick:`.
        #[unsafe(method(stopUpgrade:))]
        fn stop(&self, _sender: Option<&AnyObject>) {
            if let Some(upgrades) = self.upgrades() {
                upgrades.stop();
            }
        }

        // SAFETY: as for `tick:`.
        #[unsafe(method(doneWithUpgrade:))]
        fn done(&self, _sender: Option<&AnyObject>) {
            if let Some(upgrades) = self.upgrades() {
                upgrades.model.borrow_mut().done();
                upgrades.render();
            }
        }
    }

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSControlTextEditingDelegate for Target {}

    unsafe impl NSOutlineViewDataSource for Target {
        // SAFETY: the data source method's signature. `item` is nil or one
        // of this window's items, as are all the outline view has.
        #[unsafe(method(outlineView:numberOfChildrenOfItem:))]
        fn number_of_children(
            &self,
            _outline: &NSOutlineView,
            item: Option<&AnyObject>,
        ) -> NSInteger {
            self.upgrades().map_or(0, |upgrades| {
                let count = upgrades.children(&Item::path_of(item)).len();
                NSInteger::try_from(count).unwrap_or(NSInteger::MAX)
            })
        }

        // SAFETY: as above; the item returned is kept by the window.
        #[unsafe(method_id(outlineView:child:ofItem:))]
        fn child(
            &self,
            _outline: &NSOutlineView,
            index: NSInteger,
            item: Option<&AnyObject>,
        ) -> Retained<AnyObject> {
            let upgrades = self
                .upgrades()
                .expect("the outline view asks only while its window lives");
            let mut path = Item::path_of(item);
            let child = usize::try_from(index)
                .ok()
                .and_then(|index| upgrades.children(&path).get(index).cloned())
                .expect("the outline view asks only for children it was told of");
            path.push(child);
            Retained::into_super(Retained::into_super(upgrades.item(path)))
        }

        // SAFETY: as above.
        #[unsafe(method(outlineView:isItemExpandable:))]
        fn is_item_expandable(&self, _outline: &NSOutlineView, item: &AnyObject) -> bool {
            self.upgrades().is_some_and(|upgrades| {
                !upgrades.children(&Item::path_of(Some(item))).is_empty()
            })
        }
    }

    unsafe impl NSOutlineViewDelegate for Target {
        // SAFETY: the delegate method's signature; `item` is one of this
        // window's items.
        #[unsafe(method_id(outlineView:viewForTableColumn:item:))]
        fn view_for(
            &self,
            _outline: &NSOutlineView,
            column: Option<&NSTableColumn>,
            item: &AnyObject,
        ) -> Option<Retained<NSView>> {
            self.cell(column, item)
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker, upgrades: Weak<Inner>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TargetIvars { upgrades });
        // SAFETY: NSObject's `init` is its designated initializer, and the
        // ivars are set.
        unsafe { msg_send![super(this), init] }
    }

    fn upgrades(&self) -> Option<Rc<Inner>> {
        self.ivars().upgrades.upgrade()
    }

    /// The view of `item` in `column`.
    fn cell(&self, column: Option<&NSTableColumn>, item: &AnyObject) -> Option<Retained<NSView>> {
        let upgrades = self.upgrades()?;
        let column = column?.identifier().to_string();
        Some(upgrades.cell(&column, &Item::path_of(Some(item)), self))
    }
}

/// The window, on the main thread. Clones share it.
#[derive(Clone)]
pub struct Upgrades(Rc<Inner>);

/// The window's AppKit objects.
struct Views {
    window: Retained<NSWindow>,
    outline: Retained<NSOutlineView>,
    /// The scroll view around the tree.
    tree: Retained<NSScrollView>,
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
    /// The outline view's item for each tree position: the same object
    /// each time it asks, so a row stays open across a new list. Positions
    /// that leave the tree are dropped here; the outline view retains the
    /// items it shows.
    items: RefCell<HashMap<Vec<Node>, Retained<Item>>>,
    views: Views,
    /// The outline view's data source and delegate, which it holds weakly.
    target: Retained<Target>,
    inputs: Sender<Input>,
    canceller: Canceller,
    /// The stopper of the upgrade that runs, if one does.
    stopper: RefCell<Option<Stopper>>,
    sheets: Sheets,
    /// The alert showing as a sheet, or held, if one is.
    sheet: RefCell<Option<Retained<NSAlert>>>,
    /// Ends the app.
    quit: Box<dyn Fn()>,
    /// When the list shown was checked.
    listed: Cell<Option<SystemTime>>,
}

impl Upgrades {
    /// The window, hidden, with no list. Upgrade… sends `inputs` a plan and
    /// the chicken box's Upgrade the upgrade; Quit cancels the running check
    /// or plan through `canceller` and calls `quit`, or asks first while an
    /// upgrade runs.
    pub fn new(
        mtm: MainThreadMarker,
        inputs: Sender<Input>,
        canceller: Canceller,
        sheets: Sheets,
        quit: impl Fn() + 'static,
    ) -> Self {
        let inner = Rc::new_cyclic(|weak| {
            let target = Target::new(mtm, weak.clone());
            Inner {
                mtm,
                model: RefCell::new(Window::default()),
                items: RefCell::new(HashMap::new()),
                views: Views::new(mtm, &target),
                target,
                inputs,
                canceller,
                stopper: RefCell::new(None),
                sheets,
                sheet: RefCell::new(None),
                quit: Box::new(quit),
                listed: Cell::new(None),
            }
        });
        let outline = &inner.views.outline;
        let target = ProtocolObject::from_ref(&*inner.target);
        // SAFETY: the target implements both protocols; the outline view
        // holds it weakly, and `Inner` keeps it for as long as the window.
        unsafe {
            outline.setDataSource(Some(target));
            outline.setDelegate(Some(ProtocolObject::from_ref(&*inner.target)));
        }
        inner.render();
        Self(inner)
    }

    /// Brings the app and the window to the front.
    pub fn show(&self) {
        let app = NSApplication::sharedApplication(self.0.mtm);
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
        self.0.views.window.makeKeyAndOrderFront(None);
    }

    /// A new status: the list of a new good check replaces the tree.
    pub fn set_status(&self, status: &Status) {
        let inner = &self.0;
        let Some(good) = &status.last_good else {
            return;
        };
        if inner.listed.get() == Some(good.at) {
            return;
        }
        inner.listed.set(Some(good.at));
        let roots_before = inner.model.borrow().roots();
        inner
            .model
            .borrow_mut()
            .set_list(&good.packages, &good.relations);
        inner.views.outline.reloadData();
        inner.expand_new_groups(&roots_before);
        inner.prune_items();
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
            let upgrades = Rc::downgrade(inner);
            self.present(alert, move |response| {
                if let Some(inner) = upgrades.upgrade() {
                    Self(inner).answer_box(response == NSAlertFirstButtonReturn);
                }
            });
        }
    }

    /// The chicken box's answer: Upgrade sends the worker the upgrade, with
    /// a stopper of its own; Cancel goes back to the tree.
    pub fn answer_box(&self, upgrade: bool) {
        let inner = &self.0;
        inner.sheet.replace(None);
        if upgrade {
            let request = inner.model.borrow_mut().confirm();
            if let Some(request) = request {
                let stopper = Stopper::default();
                inner.stopper.replace(Some(stopper.clone()));
                inner.views.output.setString(ns_string!(""));
                // Fails only once the worker has ended, as the app does.
                let _ = inner.inputs.send(Input::Upgrade(request, stopper));
            }
        } else {
            inner.model.borrow_mut().cancel();
        }
        inner.render();
    }

    /// A line of the upgrade's output.
    pub fn upgrade_output(&self, line: &str) {
        let inner = &self.0;
        let dropped = inner.model.borrow_mut().output_line(line);
        inner.append_output(line, dropped);
    }

    /// The upgrade ended. If Stop and Quit was chosen, the app quits.
    pub fn upgraded(&self, upgraded: &Upgraded) {
        let inner = &self.0;
        inner.model.borrow_mut().upgraded(upgraded);
        inner.stopper.replace(None);
        inner.render();
        let quitting = inner.model.borrow().quitting();
        if quitting {
            inner.canceller.cancel();
            (inner.quit)();
        }
    }

    /// Quit was chosen: the app quits at once, cancelling a running check
    /// or plan, unless an upgrade runs, when it asks first.
    pub fn quit(&self) {
        let inner = &self.0;
        let asks = inner.model.borrow().quit_asks();
        if !asks {
            inner.canceller.cancel();
            (inner.quit)();
            return;
        }
        if inner.sheet.borrow().is_some() {
            self.show();
            return;
        }
        let alert = quit_box(inner.mtm);
        let upgrades = Rc::downgrade(inner);
        self.present(alert, move |response| {
            if let Some(inner) = upgrades.upgrade() {
                Self(inner).answer_quit(response == NSAlertFirstButtonReturn);
            }
        });
    }

    /// The answer to Quit's question: Stop and Quit stops the upgrade and
    /// quits once it has ended, cancelling any check it waits behind.
    pub fn answer_quit(&self, stop_and_quit: bool) {
        let inner = &self.0;
        inner.sheet.replace(None);
        if !stop_and_quit {
            return;
        }
        let quit = inner.model.borrow_mut().stop_and_quit();
        match quit {
            Quit::Now => {
                inner.canceller.cancel();
                (inner.quit)();
            }
            Quit::AfterUpgrade { stop } => {
                if stop && let Some(stopper) = inner.stopper.borrow().as_ref() {
                    stopper.stop();
                }
                inner.canceller.cancel();
                inner.render();
            }
        }
    }

    /// Expands the row `row`, as its disclosure triangle does.
    pub fn expand(&self, row: NSInteger) {
        let outline = &self.0.views.outline;
        if let Some(item) = outline.itemAtRow(row) {
            // SAFETY: the item is one of this window's.
            unsafe { outline.expandItem(Some(&item)) };
        }
    }

    /// Collapses the row `row`, as its disclosure triangle does.
    pub fn collapse(&self, row: NSInteger) {
        let outline = &self.0.views.outline;
        if let Some(item) = outline.itemAtRow(row) {
            // SAFETY: the item is one of this window's.
            unsafe { outline.collapseItem(Some(&item)) };
        }
    }

    /// Whether the row `row` can expand.
    pub fn is_expandable(&self, row: NSInteger) -> bool {
        let outline = &self.0.views.outline;
        // SAFETY: the item is one of this window's.
        outline
            .itemAtRow(row)
            .is_some_and(|item| unsafe { outline.isExpandable(Some(&item)) })
    }

    /// Whether the row `row` is expanded.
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

    pub fn window(&self) -> &NSWindow {
        &self.0.views.window
    }

    pub fn outline(&self) -> &NSOutlineView {
        &self.0.views.outline
    }

    /// The scroll view around the tree.
    pub fn tree(&self) -> &NSScrollView {
        &self.0.views.tree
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

    /// Shows `alert` as a sheet, handing `answer` the button chosen, unless
    /// the window holds its sheets: then it waits in [`Self::sheet`].
    fn present(&self, alert: Retained<NSAlert>, answer: impl Fn(NSModalResponse) + 'static) {
        let inner = &self.0;
        if inner.sheets == Sheets::Show {
            self.show();
            let handler = RcBlock::new(answer);
            alert.beginSheetModalForWindow_completionHandler(&inner.views.window, Some(&handler));
        }
        inner.sheet.replace(Some(alert));
    }
}

impl Inner {
    /// The model's nodes under the position `path`.
    fn children(&self, path: &[Node]) -> Vec<Node> {
        let model = self.model.borrow();
        match path.last() {
            None => model.roots(),
            Some(node) => model.children(node),
        }
    }

    /// The item for the position `path`, the same object each time.
    fn item(&self, path: Vec<Node>) -> Retained<Item> {
        self.items
            .borrow_mut()
            .entry(path)
            .or_insert_with_key(|path| Item::new(self.mtm, path.clone()))
            .clone()
    }

    /// The view of the position `path` in the column `column`.
    fn cell(&self, column: &str, path: &[Node], target: &Target) -> Retained<NSView> {
        let model = self.model.borrow();
        let Some(node) = path.last() else {
            return label("", self.mtm);
        };
        let row = model.row(node);
        match column {
            "installed" => label(&row.installed, self.mtm),
            "available" => label(&row.available, self.mtm),
            _ => match row.tick {
                Tick::Box(on) => checkbox(&row.title, on, model.controls().ticks, target, self.mtm),
                Tick::None | Tick::Pinned => {
                    let view = label(&row.title, self.mtm);
                    if let (Node::Group(_), Some(field)) =
                        (node, view.downcast_ref::<NSTextField>())
                    {
                        field.setFont(Some(
                            &NSFont::boldSystemFontOfSize(NSFont::systemFontSize()),
                        ));
                    }
                    view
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

    /// A tick box was clicked.
    fn tick(&self, sender: &NSButton) {
        let outline = &self.views.outline;
        let row = outline.rowForView(sender);
        let Some(item) = (row >= 0).then(|| outline.itemAtRow(row)).flatten() else {
            return;
        };
        let path = Item::path_of(Some(&item));
        let Some(Node::Package(key, _)) = path.last() else {
            return;
        };
        let ticked = sender.state() == NSControlStateValueOn;
        self.model.borrow_mut().set_ticked(key, ticked);
        self.render();
    }

    /// Upgrade… was chosen: the worker is asked for the plan.
    fn ask(&self) {
        let request = self.model.borrow_mut().ask();
        if let Some(request) = request {
            // Fails only once the worker has ended, as the app does.
            let _ = self.inputs.send(Input::Plan(request));
        }
        self.render();
    }

    /// Stop was chosen: the upgrade's stopper is told, once.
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

    /// Shows the model's controls, and its ticks in the rows the outline
    /// view has made.
    fn render(&self) {
        let controls = self.model.borrow().controls();
        let views = &self.views;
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
        views.tree.setHidden(!controls.tree);
        views.output_area.setHidden(controls.tree);
        for (button, view) in &views.buttons {
            let shown = controls.buttons.iter().find(|(shown, _)| shown == button);
            view.setHidden(shown.is_none());
            view.setEnabled(shown.is_some_and(|(_, enabled)| *enabled));
        }
        let outline = &views.outline;
        for row in 0..outline.numberOfRows() {
            let view = outline.viewAtColumn_row_makeIfNecessary(0, row, false);
            let Some(button) = view.as_deref().and_then(|v| v.downcast_ref::<NSButton>()) else {
                continue;
            };
            let Some(item) = outline.itemAtRow(row) else {
                continue;
            };
            let path = Item::path_of(Some(&item));
            if let Some(node) = path.last()
                && let Tick::Box(on) = self.model.borrow().row(node).tick
            {
                button.setState(state(on));
            }
            button.setEnabled(controls.ticks);
        }
    }
}

impl Views {
    fn new(mtm: MainThreadMarker, target: &Target) -> Self {
        let width = 720.0;
        let height = 480.0;
        let margin = 12.0;
        let foot = 44.0;
        let content = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height)),
        );
        let main = NSRect::new(
            NSPoint::new(margin, margin + foot + 8.0),
            NSSize::new(width - 2.0 * margin, height - 2.0 * margin - foot - 8.0),
        );
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable
            | NSAutoresizingMaskOptions::ViewHeightSizable;

        let outline = NSOutlineView::new(mtm);
        for (identifier, title, width) in COLUMNS {
            let column = NSTableColumn::initWithIdentifier(
                NSTableColumn::alloc(mtm),
                &NSString::from_str(identifier),
            );
            column.setTitle(&NSString::from_str(title));
            column.setWidth(width);
            outline.addTableColumn(&column);
            if identifier == COLUMNS[0].0 {
                // SAFETY: the column is one of the outline view's.
                unsafe { outline.setOutlineTableColumn(Some(&column)) };
            }
        }
        outline.setUsesAlternatingRowBackgroundColors(true);
        // SAFETY: an item holds only its position, never the outline view,
        // so retaining items makes no cycle.
        unsafe { outline.setStronglyReferencesItems(true) };
        let tree = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), main);
        tree.setDocumentView(Some(&outline));
        tree.setHasVerticalScroller(true);
        tree.setBorderType(NSBorderType::BezelBorder);
        tree.setAutoresizingMask(fill);
        content.addSubview(&tree);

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
        window.setTitle(&NSString::from_str(TITLE));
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
            outline,
            tree,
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

/// The chicken box for `confirmation`: its message, its informative text,
/// brew's plan in a scrolling monospaced view, and Upgrade, which takes
/// Return, then Cancel, which takes Escape.
pub fn chicken_box(confirmation: &Confirmation, mtm: MainThreadMarker) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&confirmation.message));
    alert.setInformativeText(&NSString::from_str(&confirmation.informative));
    alert.addButtonWithTitle(ns_string!("Upgrade"));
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

/// The question Quit asks while an upgrade runs: Stop and Quit, which takes
/// Return, then Cancel, which takes Escape.
pub fn quit_box(mtm: MainThreadMarker) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(QUIT_QUESTION));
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

/// The text view of a scroll view `NSTextView::scrollableTextView` made.
fn text_view_in(area: &NSScrollView) -> Retained<NSTextView> {
    area.documentView()
        .and_then(|view| view.downcast::<NSTextView>().ok())
        .expect("a scrollable text view holds a text view")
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

fn label(text: &str, mtm: MainThreadMarker) -> Retained<NSView> {
    let field = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    Retained::into_super(Retained::into_super(field))
}

fn checkbox(
    title: &str,
    on: bool,
    enabled: bool,
    target: &Target,
    mtm: MainThreadMarker,
) -> Retained<NSView> {
    // SAFETY: `Target` implements `tick:` with a control action's
    // signature, and the window keeps the target while its rows exist.
    let button = unsafe {
        NSButton::checkboxWithTitle_target_action(
            &NSString::from_str(title),
            Some(target.as_ref()),
            Some(sel!(tick:)),
            mtm,
        )
    };
    button.setState(state(on));
    button.setEnabled(enabled);
    Retained::into_super(Retained::into_super(button))
}

/// The selector `button` sends to the window's target.
fn action(button: Button) -> Sel {
    match button {
        Button::SelectAll => sel!(selectAllPackages:),
        Button::SelectNone => sel!(selectNoPackages:),
        Button::Upgrade => sel!(upgradeTicked:),
        Button::Stop => sel!(stopUpgrade:),
        Button::Done => sel!(doneWithUpgrade:),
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
