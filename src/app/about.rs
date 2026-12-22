// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The About window and its scrollable, selectable licence notices.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSFont, NSFontAttributeName,
    NSForegroundColorAttributeName, NSLinkAttributeName, NSTextView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    NSMutableAttributedString, NSPoint, NSRange, NSRect, NSSize, NSString, NSURL,
};
use std::path::Path;

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// Builds the About window without showing it.
pub fn window(
    version: &str,
    executable: &Path,
    notices: &str,
    mtm: MainThreadMarker,
) -> Retained<NSWindow> {
    let prefix = format!(
        "Brew Manager {version}\nRunning from: {}\n\nMIT License\nCopyright (c) 2026 Rob Tomlin\n\n",
        executable.display()
    );
    let text = format!("{prefix}{REPOSITORY}\n\n{notices}");
    let attributed = NSMutableAttributedString::from_nsstring(&NSString::from_str(&text));
    let whole = NSRange::new(0, attributed.length());
    // The storage takes its attributes from this string alone, not from the
    // view, and text with no colour draws black. `textColor` follows light and
    // dark mode.
    // SAFETY: the font attribute accepts an NSFont and the colour attribute an
    // NSColor, and the range is the whole string.
    unsafe {
        attributed.addAttribute_value_range(
            NSFontAttributeName,
            &NSFont::systemFontOfSize(13.0),
            whole,
        );
        attributed.addAttribute_value_range(
            NSForegroundColorAttributeName,
            &NSColor::textColor(),
            whole,
        );
    }
    let url = NSURL::URLWithString(&NSString::from_str(REPOSITORY)).expect("the repository URL");
    let range = NSRange::new(
        prefix.encode_utf16().count(),
        REPOSITORY.encode_utf16().count(),
    );
    // SAFETY: AppKit's link attribute accepts an NSURL, and the range is
    // measured in UTF-16 code units within the attributed string.
    unsafe { attributed.addAttribute_value_range(NSLinkAttributeName, &url, range) };

    let size = NSSize::new(700.0, 500.0);
    let area = NSTextView::scrollableTextView(mtm);
    area.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), size));
    area.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    let view = area
        .documentView()
        .and_then(|view| view.downcast::<NSTextView>().ok())
        .expect("a scrollable text view holds a text view");
    view.setEditable(false);
    view.setSelectable(true);
    // SAFETY: the text view was created with a text system by AppKit.
    let storage = unsafe { view.textStorage() }.expect("a text view has text storage");
    storage.setAttributedString(&attributed);

    // SAFETY: the frame and style describe a normal window on the main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), size),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the caller retains the window until the app exits.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str("About Brew Manager"));
    window.setContentView(Some(&area));
    window.setContentMinSize(NSSize::new(400.0, 250.0));
    window.center();
    window
}

/// Builds the window for the running executable and its bundle.
pub fn running(mtm: MainThreadMarker) -> Retained<NSWindow> {
    let bundle = objc2_foundation::NSBundle::mainBundle();
    let version = bundle
        .objectForInfoDictionaryKey(&NSString::from_str("CFBundleShortVersionString"))
        .and_then(|value| value.downcast::<NSString>().ok())
        .map_or_else(
            || env!("CARGO_PKG_VERSION").to_owned(),
            |value| value.to_string(),
        );
    let executable = std::env::current_exe().unwrap_or_else(|_| "<unavailable>".into());
    let notices = bundle
        .resourcePath()
        .and_then(|path| {
            std::fs::read_to_string(Path::new(&path.to_string()).join("Licenses.txt")).ok()
        })
        .unwrap_or_else(|| "Licence notices are unavailable.".to_owned());
    window(&version, &executable, &notices, mtm)
}
