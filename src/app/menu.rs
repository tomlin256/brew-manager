// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! AppKit objects for the menu model: `NSMenu` items from its entries, for
//! the status item's menu and the app's main menu; SF Symbol images; the
//! target that Upgrade…, Install…, Check Now, Open Log, Settings… and Quit
//! send their actions to; and the opening of a file in another app, with the
//! alert for when Open Log or Settings… cannot.

use crate::app::window::Packages;
use crate::menu_model::{Action, Entry};
use crate::window_model::Tab;
use crate::worker::Input;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSImage, NSMenu, NSMenuItem, NSRunningApplication, NSWorkspace,
    NSWorkspaceOpenConfiguration,
};
use objc2_foundation::{NSArray, NSError, NSObject, NSString, NSURL, ns_string};
use std::path::Path;
use std::sync::mpsc::Sender;
use std::time::SystemTime;

/// What the alert says when Open Log cannot open the log.
pub const LOG_ALERT: &str = "Brew Manager cannot open its log";

/// What the alert says when Settings… cannot open the config.
pub const SETTINGS_ALERT: &str = "Brew Manager cannot open its settings";

/// The app that opens the config when no app claims its kind of file, as no
/// app that comes with macOS claims `.toml`.
const TEXT_EDIT: &str = "com.apple.TextEdit";

/// What the menu's target needs: where Check Now goes, the packages window,
/// which Upgrade… and Install… open on their tabs and which Quit goes
/// through, and what Open Log and Settings… do.
pub struct TargetIvars {
    inputs: Sender<Input>,
    packages: Packages,
    open_log: Box<dyn Fn()>,
    open_settings: Box<dyn Fn()>,
    about: Box<dyn Fn()>,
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

        // SAFETY: `-(void)upgrade:(id)sender`, the signature of a menu
        // item's action.
        #[unsafe(method(upgrade:))]
        fn upgrade(&self, _sender: Option<&AnyObject>) {
            self.ivars().packages.open(Tab::Upgrade);
        }

        // SAFETY: `-(void)install:(id)sender`, the signature of a menu
        // item's action.
        #[unsafe(method(install:))]
        fn install(&self, _sender: Option<&AnyObject>) {
            self.ivars().packages.open(Tab::Install);
        }

        // SAFETY: `-(void)openLog:(id)sender`, the signature of a menu
        // item's action.
        #[unsafe(method(openLog:))]
        fn open_log(&self, _sender: Option<&AnyObject>) {
            (self.ivars().open_log)();
        }

        // SAFETY: `-(void)settings:(id)sender`, the signature of a menu
        // item's action.
        #[unsafe(method(settings:))]
        fn settings(&self, _sender: Option<&AnyObject>) {
            (self.ivars().open_settings)();
        }

        // SAFETY: `-(void)about:(id)sender`, the signature of a menu item's action.
        #[unsafe(method(about:))]
        fn about(&self, _sender: Option<&AnyObject>) {
            (self.ivars().about)();
        }

        // SAFETY: `-(void)quit:(id)sender`, the signature of a menu item's
        // action.
        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            self.ivars().packages.quit();
        }
    }

    unsafe impl NSObjectProtocol for Target {}
);

impl Target {
    /// A target that sends Check Now to `inputs`, opens `packages` on its
    /// Upgrade tab on Upgrade… and on its Install tab on Install…, runs
    /// `open_log` on Open Log and `open_settings` on Settings…, and quits
    /// through `packages`, which asks first while an upgrade or install
    /// runs.
    pub fn new(
        mtm: MainThreadMarker,
        inputs: Sender<Input>,
        packages: Packages,
        open_log: impl Fn() + 'static,
        open_settings: impl Fn() + 'static,
        about: impl Fn() + 'static,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TargetIvars {
            inputs,
            packages,
            open_log: Box::new(open_log),
            open_settings: Box::new(open_settings),
            about: Box::new(about),
        });
        // SAFETY: NSObject's `init` is its designated initializer, and the
        // ivars are set.
        unsafe { msg_send![super(this), init] }
    }
}

/// The selector an item with `action` sends: to the menu's [`Target`], or,
/// for an action [`Action::for_first_responder`], AppKit's own selector,
/// to the first responder.
pub fn selector(action: Action) -> Sel {
    match action {
        Action::Upgrade => sel!(upgrade:),
        Action::Install => sel!(install:),
        Action::CheckNow => sel!(checkNow:),
        Action::OpenLog => sel!(openLog:),
        Action::Settings => sel!(settings:),
        Action::About => sel!(about:),
        Action::Quit => sel!(quit:),
        Action::Close => sel!(performClose:),
        Action::Undo => sel!(undo:),
        Action::Redo => sel!(redo:),
        Action::Cut => sel!(cut:),
        Action::Copy => sel!(copy:),
        Action::Paste => sel!(paste:),
        Action::SelectAll => sel!(selectAll:),
    }
}

/// Opens the file at `path` in the app macOS opens its kind of file with,
/// as a double click in Finder does, and brings that app to the front.
/// Returns whether an app opened it. No test calls this: it would open the
/// file on the Mac running the test.
pub fn open_in_app(path: &Path) -> bool {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSWorkspace::sharedWorkspace().openURL(&url)
}

/// Opens the file at `path` in a text editor, which comes to the front: the
/// app macOS opens its kind of file with, as a double click in Finder does,
/// else TextEdit. Fails at once only when there is no such app; when the
/// app tries and fails, `failed` gets why, later, on a queue of AppKit's,
/// which is why it is `Send` and `Sync`. No test calls this: it would open
/// the file on the Mac running the test.
pub fn open_in_editor(
    path: &Path,
    failed: impl Fn(String) + Send + Sync + 'static,
) -> Result<(), String> {
    let workspace = NSWorkspace::sharedWorkspace();
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let editor = workspace
        .URLForApplicationToOpenURL(&url)
        .or_else(|| workspace.URLForApplicationWithBundleIdentifier(ns_string!(TEXT_EDIT)))
        .ok_or_else(|| "no app opens it".to_owned())?;
    let handler = RcBlock::new(
        move |_opened: *mut NSRunningApplication, error: *mut NSError| {
            // SAFETY: AppKit passes nil or an NSError that lives for the
            // call.
            if let Some(error) = unsafe { error.as_ref() } {
                failed(error.localizedDescription().to_string());
            }
        },
    );
    workspace.openURLs_withApplicationAtURL_configuration_completionHandler(
        &NSArray::from_retained_slice(&[url]),
        &editor,
        &NSWorkspaceOpenConfiguration::configuration(),
        Some(&handler),
    );
    Ok(())
}

/// The alert shown when Open Log or Settings… cannot open its file:
/// `message` ([`LOG_ALERT`] or [`SETTINGS_ALERT`]), then `reason`, which
/// says what failed, and OK.
pub fn alert(message: &str, reason: &str, mtm: MainThreadMarker) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(message));
    alert.setInformativeText(&NSString::from_str(reason));
    alert.addButtonWithTitle(ns_string!("OK"));
    alert
}

/// How a menu and its submenus enable their items.
#[derive(Debug, Clone, Copy)]
enum Enabling {
    /// Each item as its entry says, whatever answers its action.
    AsModelled,
    /// By AppKit's validation, each time the menu opens or takes a key: an
    /// item is enabled while something answers its action.
    ByValidation,
}

/// Replaces the items of `menu`, the status item's menu, with `entries`.
/// This menu never enables items by itself: each item is enabled as its
/// entry says.
pub fn render(menu: &NSMenu, entries: &[Entry], target: &Target, mtm: MainThreadMarker) {
    fill(menu, entries, target, Enabling::AsModelled, mtm);
}

/// The app's main menu, from `entries`
/// ([`main_menu`](crate::menu_model::main_menu)). Its menus enable their
/// items by AppKit's validation, so Close is enabled only while a window is
/// in front, and Copy only while what is in front can copy.
pub fn main_menu(entries: &[Entry], target: &Target, mtm: MainThreadMarker) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    fill(&menu, entries, target, Enabling::ByValidation, mtm);
    menu
}

/// Replaces the items of `menu` with `entries`, `menu` and its submenus
/// enabling them as `enabling` says.
fn fill(
    menu: &NSMenu,
    entries: &[Entry],
    target: &Target,
    enabling: Enabling,
    mtm: MainThreadMarker,
) {
    menu.setAutoenablesItems(matches!(enabling, Enabling::ByValidation));
    menu.removeAllItems();
    for entry in entries {
        menu.addItem(&item(entry, target, enabling, mtm));
    }
}

fn item(
    entry: &Entry,
    target: &Target,
    enabling: Enabling,
    mtm: MainThreadMarker,
) -> Retained<NSMenuItem> {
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
        if action.for_first_responder() {
            // SAFETY: with no target, AppKit sends the action to the first
            // responder up the chain that implements it. For these actions
            // `selector` returns AppKit's own selectors, which the views and
            // windows that implement them take with the signature of a menu
            // item's action, `-(void)…:(id)sender`.
            unsafe { item.setAction(Some(selector(action))) };
        } else {
            // SAFETY: `Target` implements each selector `selector` returns
            // for an action of the app's own, with the signature of a menu
            // item's action. A menu item does not retain its target: the
            // app keeps `target` for as long as it runs.
            unsafe {
                item.setAction(Some(selector(action)));
                item.setTarget(Some(target.as_ref()));
            }
        }
    }
    if let Some(entries) = &model.submenu {
        let submenu = NSMenu::new(mtm);
        fill(&submenu, entries, target, enabling, mtm);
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
