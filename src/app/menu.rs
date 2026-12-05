// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! AppKit objects for the menu model: `NSMenu` items from its entries, SF
//! Symbol images, and the target that Check Now and Quit send their actions
//! to.

use crate::menu_model::{Action, Entry};
use crate::worker::{Canceller, Input};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSApplication, NSImage, NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSString, ns_string};
use std::sync::mpsc::Sender;
use std::time::SystemTime;

/// What the menu's target needs: where Check Now goes, and how Quit stops a
/// running check.
pub struct TargetIvars {
    inputs: Sender<Input>,
    canceller: Canceller,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Target` does
    // not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrewManagerMenuTarget"]
    #[ivars = TargetIvars]
    /// The target of the menu's actions.
    pub struct Target;

    impl Target {
        // SAFETY: `-(void)checkNow:(id)sender`, the signature of a menu
        // item's action.
        #[unsafe(method(checkNow:))]
        fn check_now(&self, _sender: Option<&AnyObject>) {
            // A send fails only once the worker has ended; then nothing
            // could answer the press.
            let _ = self.ivars().inputs.send(Input::CheckNow(SystemTime::now()));
        }

        // SAFETY: `-(void)quit:(id)sender`, the signature of a menu item's
        // action.
        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            self.ivars().canceller.cancel();
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }
    }

    unsafe impl NSObjectProtocol for Target {}
);

impl Target {
    /// A target that sends Check Now to `inputs` and, on Quit, stops the
    /// running check through `canceller` before the app terminates.
    pub fn new(
        mtm: MainThreadMarker,
        inputs: Sender<Input>,
        canceller: Canceller,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TargetIvars { inputs, canceller });
        // SAFETY: NSObject's `init` is its designated initializer, and the
        // ivars are set.
        unsafe { msg_send![super(this), init] }
    }
}

/// The selector an item with `action` sends to its target.
pub fn selector(action: Action) -> Sel {
    match action {
        Action::CheckNow => sel!(checkNow:),
        Action::Quit => sel!(quit:),
    }
}

/// Replaces the items of `menu` with `entries`. Menus here never enable
/// items by themselves: each item is enabled as its entry says.
pub fn render(menu: &NSMenu, entries: &[Entry], target: &Target, mtm: MainThreadMarker) {
    menu.setAutoenablesItems(false);
    menu.removeAllItems();
    for entry in entries {
        menu.addItem(&item(entry, target, mtm));
    }
}

fn item(entry: &Entry, target: &Target, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let Entry::Item(model) = entry else {
        return NSMenuItem::separatorItem(mtm);
    };
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str(&model.title));
    item.setEnabled(model.enabled);
    if let Some(key) = model.key {
        item.setKeyEquivalent(&NSString::from_str(&key.to_string()));
    }
    if let Some(action) = model.action {
        // SAFETY: `Target` implements each selector `selector` returns, with
        // the signature of a menu item's action. A menu item does not
        // retain its target: the app keeps `target` for as long as it runs.
        unsafe {
            item.setAction(Some(selector(action)));
            item.setTarget(Some(target.as_ref()));
        }
    }
    if let Some(entries) = &model.submenu {
        let submenu = NSMenu::new(mtm);
        render(&submenu, entries, target, mtm);
        item.setSubmenu(Some(&submenu));
    }
    item
}

/// The SF Symbol `name` as a template image, which macOS draws to suit a
/// light or dark menu bar; `None` if this macOS has no such symbol.
pub fn symbol_image(name: &str) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(ns_string!("Brew Manager")),
    )?;
    image.setTemplate(true);
    Some(image)
}
