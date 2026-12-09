// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Notifications through `UNUserNotificationCenter`. Only a process with a
//! bundle identifier may use it: it raises an exception in one without, such
//! as the bare binary that `cargo run` starts.

use crate::log_file;
use crate::worker::utc;
use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
    UNUserNotificationCenter,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::SystemTime;

/// The identifier of brew-manager's notification: each one replaces the
/// last, so Notification Center holds only the newest list.
pub const IDENTIFIER: &str = "outdated";

/// What the log says when the app runs without its bundle.
pub const NO_BUNDLE: &str = "notifications are off: brew-manager is not running from its \
                             bundle, Brew Manager.app";

/// What macOS last answered about the app's notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Answer {
    /// No answer yet.
    Unknown = 0,
    Off = 1,
    On = 2,
}

impl Answer {
    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Off,
            2 => Self::On,
            _ => Self::Unknown,
        }
    }
}

/// Records `granted` in `answer`, and returns the new answer if it changed.
fn record(answer: &AtomicU8, granted: bool) -> Option<Answer> {
    let new = if granted { Answer::On } else { Answer::Off };
    let old = Answer::from_u8(answer.swap(new as u8, Ordering::Relaxed));
    (old != new).then_some(new)
}

/// Posts notifications, once macOS allows them.
#[derive(Clone)]
pub struct Notifier {
    answer: Arc<AtomicU8>,
    on_allowed: Arc<dyn Fn() + Send + Sync>,
}

impl Notifier {
    /// A notifier, if this process has a bundle identifier, which has asked
    /// macOS once (see [`Notifier::ask`]). When macOS's answer turns to yes,
    /// it calls `on_allowed`, on a queue of macOS's.
    pub fn new(on_allowed: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        NSBundle::mainBundle().bundleIdentifier()?;
        let notifier = Self {
            answer: Arc::new(AtomicU8::new(Answer::Unknown as u8)),
            on_allowed: Arc::new(on_allowed),
        };
        notifier.ask();
        Some(notifier)
    }

    /// Asks macOS whether the app may post. macOS asks the user the first
    /// time, and after that answers from System Settings > Notifications, so
    /// asking again picks up a change made there. The answer comes later, on
    /// a queue of macOS's; the log gets a line each time it changes.
    pub fn ask(&self) {
        let answer = Arc::clone(&self.answer);
        let on_allowed = Arc::clone(&self.on_allowed);
        let handler = RcBlock::new(move |granted: Bool, error: *mut NSError| {
            // SAFETY: macOS passes nil or an NSError that lives for the
            // call.
            let error = unsafe { error.as_ref() };
            match record(&answer, granted.as_bool()) {
                Some(Answer::On) => {
                    log("notifications are on");
                    on_allowed();
                }
                Some(_) => log(&match error {
                    Some(error) => {
                        format!("notifications are off: {}", error.localizedDescription())
                    }
                    None => "notifications are off: System Settings > Notifications does not \
                             allow them"
                        .to_owned(),
                }),
                None => {}
            }
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
                &handler,
            );
    }

    /// Whether macOS's last answer allows the app's notifications.
    pub fn allowed(&self) -> bool {
        Answer::from_u8(self.answer.load(Ordering::Relaxed)) == Answer::On
    }

    /// Posts `text` as the app's notification, replacing the last one. A
    /// failure is logged.
    pub fn post(&self, text: &str) {
        let content = UNMutableNotificationContent::new();
        content.setBody(&NSString::from_str(text));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(IDENTIFIER),
            &content,
            None,
        );
        let handler = RcBlock::new(|error: *mut NSError| {
            // SAFETY: macOS passes nil or an NSError that lives for the
            // call.
            if let Some(error) = unsafe { error.as_ref() } {
                log(&format!(
                    "posting a notification failed: {}",
                    error.localizedDescription()
                ));
            }
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, Some(&handler));
    }
}

fn log(line: &str) {
    log_file::write(&format!("{} {line}", utc(SystemTime::now())));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_answer_is_a_change() {
        for granted in [true, false] {
            let answer = AtomicU8::new(Answer::Unknown as u8);
            let expected = if granted { Answer::On } else { Answer::Off };
            assert_eq!(record(&answer, granted), Some(expected));
        }
    }

    #[test]
    fn the_same_answer_again_is_not() {
        let answer = AtomicU8::new(Answer::Unknown as u8);
        record(&answer, false);
        assert_eq!(record(&answer, false), None);
        record(&answer, true);
        assert_eq!(record(&answer, true), None);
    }

    #[test]
    fn a_turned_answer_is_a_change() {
        let answer = AtomicU8::new(Answer::Unknown as u8);
        record(&answer, false);
        assert_eq!(record(&answer, true), Some(Answer::On));
        assert_eq!(record(&answer, false), Some(Answer::Off));
    }
}
