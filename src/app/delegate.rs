// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The app's delegate, which AppKit asks before it ends the app, whatever
//! asked it to: a logout, a restart or a shutdown, Quit in Activity
//! Monitor, or the app's own `terminate:`. The packages window answers, as
//! it answers Quit in the app.

use crate::app::window::Packages;
use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSApplicationDelegate, NSApplicationTerminateReply};
use objc2_foundation::NSObject;

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Delegate` does
    // not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BrewManagerAppDelegate"]
    #[ivars = Packages]
    /// The app's delegate: AppKit's question before it ends the app goes to
    /// the packages window.
    pub struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        // SAFETY: `-(NSApplicationTerminateReply)applicationShouldTerminate:
        // (NSApplication *)sender`, the protocol's signature.
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _sender: &NSApplication) -> NSApplicationTerminateReply {
            self.ivars().should_terminate()
        }
    }
);

impl Delegate {
    /// The delegate that hands AppKit's question to `packages`. AppKit holds
    /// its delegate weakly, so whoever sets it keeps it.
    pub fn new(mtm: MainThreadMarker, packages: Packages) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(packages);
        // SAFETY: NSObject's `init` is its designated initializer, and the
        // ivars are set.
        unsafe { msg_send![super(this), init] }
    }
}
