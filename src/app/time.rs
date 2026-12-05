// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Local times in the user's short style, through Foundation's
//! `NSDateFormatter` and current calendar.

use crate::menu_model::TimeFormat;
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{NSCalendar, NSDate, NSDateFormatter, NSDateFormatterStyle};
use std::time::SystemTime;

/// [`TimeFormat`] in the user's locale, time zone and calendar.
pub struct LocalTime {
    formatter: Retained<NSDateFormatter>,
    calendar: Retained<NSCalendar>,
}

impl LocalTime {
    pub fn new() -> Self {
        let formatter = NSDateFormatter::new();
        formatter.setTimeStyle(NSDateFormatterStyle::ShortStyle);
        Self {
            formatter,
            calendar: NSCalendar::autoupdatingCurrentCalendar(),
        }
    }
}

impl Default for LocalTime {
    fn default() -> Self {
        Self::new()
    }
}

fn ns_date(time: SystemTime) -> Retained<NSDate> {
    let secs = match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => after.as_secs_f64(),
        Err(before) => -before.duration().as_secs_f64(),
    };
    NSDate::dateWithTimeIntervalSince1970(secs)
}

impl TimeFormat for LocalTime {
    fn is_earlier_day(&self, time: SystemTime, now: SystemTime) -> bool {
        autoreleasepool(|_| {
            time < now
                && !self
                    .calendar
                    .isDate_inSameDayAsDate(&ns_date(time), &ns_date(now))
        })
    }

    fn format(&self, time: SystemTime, with_date: bool) -> String {
        autoreleasepool(|_| {
            self.formatter.setDateStyle(if with_date {
                NSDateFormatterStyle::ShortStyle
            } else {
                NSDateFormatterStyle::NoStyle
            });
            self.formatter.stringFromDate(&ns_date(time)).to_string()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const DAY: Duration = Duration::from_secs(86_400);

    #[test]
    fn the_same_instant_is_not_an_earlier_day() {
        let now = SystemTime::now();
        assert!(!LocalTime::new().is_earlier_day(now, now));
    }

    #[test]
    fn two_days_back_is_an_earlier_day() {
        let now = SystemTime::now();
        assert!(LocalTime::new().is_earlier_day(now - 2 * DAY, now));
    }

    #[test]
    fn a_later_time_is_not_an_earlier_day() {
        let now = SystemTime::now();
        assert!(!LocalTime::new().is_earlier_day(now + 2 * DAY, now));
    }

    #[test]
    fn the_date_is_added_only_when_asked_for() {
        let time = LocalTime::new();
        let now = SystemTime::now();
        let clock = time.format(now, false);
        let dated = time.format(now, true);
        assert!(!clock.is_empty());
        assert!(dated.len() > clock.len(), "{dated:?} vs {clock:?}");
        assert!(dated.contains(&clock), "{dated:?} lacks {clock:?}");
    }

    #[test]
    fn times_before_the_epoch_format() {
        let time = LocalTime::new();
        assert!(!time.format(SystemTime::UNIX_EPOCH - DAY, true).is_empty());
    }
}
