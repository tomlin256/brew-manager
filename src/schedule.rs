// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! When to check: the worker's state machine. It is fed inputs with the wall
//! clock time they happened at and holds no clock of its own, so tests drive
//! it with explicit times.
//!
//! - The first check is due at once.
//! - After a good check the next is due once the wall clock passes its start
//!   by the interval. The wall clock keeps running while the Mac sleeps, so a
//!   check that fell due in sleep runs at the first look after waking.
//! - After a failure the next is due after 1 min, doubling with each failure
//!   in a row, capped at the interval.
//! - Check Now starts a check at once, unless the press came before the last
//!   check finished: that check answers it.
//! - Alerts becoming allowed (macOS has just allowed notifications) start a
//!   check at once, unless a check knew: the worker decides a check's alerts
//!   after its finish, so the running check knows, and so does the last one
//!   if it finished after. A tie on the clock starts the check, since it
//!   cannot say which came first.
//! - The end of an upgrade or install starts a check at once, even just
//!   after a check: the worker runs them and checks one at a time, so the
//!   one before cannot have seen it.
//! - A config that says something other than what the last check read
//!   starts a check at once. The worker reads the config again each time it
//!   looks, so it finds the change after a check or at its next wake.
//! - Each Homebrew change restarts a quiet timer; a check starts when it
//!   expires. Changes during a check count. A change stamped before the
//!   start of the last check, or of the running one, does not: that check
//!   saw it. Changes queue in the worker's inputs while a run or a check
//!   blocks it, so they can arrive long after they were stamped (#11).
//! - A wall clock earlier than the time a wait started from makes the check
//!   due: the clock was moved back.

use crate::request::Verb;
use std::time::{Duration, SystemTime};

/// How long Homebrew must be quiet after a change before a check.
pub const QUIET: Duration = Duration::from_secs(30);

/// The longest the worker waits between looks at the clock.
pub const MAX_WAIT: Duration = Duration::from_secs(60);

/// The wait after a first failure; it doubles with each failure in a row.
pub const FIRST_RETRY: Duration = Duration::from_secs(60);

/// Why a check started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// The first check after the worker starts.
    Start,
    /// Check Now was pressed.
    CheckNow,
    /// A retry after a failed check.
    Retry,
    /// The interval since the last good check has passed.
    Schedule,
    /// Homebrew changed and has been quiet since.
    HomebrewChanged,
    /// Alerts became allowed after the last check had decided its own.
    AlertsAllowed,
    /// An upgrade ended.
    Upgraded,
    /// An install ended.
    Installed,
    /// The config says something other than what the last check read.
    ConfigChanged,
}

/// A check that is due `after` the time `from`, or at once if the wall clock
/// reads earlier than `from`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Due {
    from: SystemTime,
    after: Duration,
    trigger: Trigger,
}

impl Due {
    fn at(&self) -> SystemTime {
        self.from.checked_add(self.after).unwrap_or(self.from)
    }

    fn is_due(&self, now: SystemTime) -> bool {
        now < self.from || now >= self.at()
    }
}

/// The worker's state machine.
#[derive(Debug, Clone)]
pub struct Schedule {
    interval: Duration,
    /// The start of the running check, if one is running.
    running: Option<SystemTime>,
    /// The start of the running check, or of the last one; `None` before
    /// the first.
    last_start: Option<SystemTime>,
    /// When the last check finished, if one has.
    last_finish: Option<SystemTime>,
    /// The next check from the schedule or a retry; `None` before the first.
    next: Option<Due>,
    /// Failed checks in a row.
    failures: u32,
    /// Check Now was pressed and no check has answered it yet.
    check_now: bool,
    /// Alerts became allowed and no check has decided its alerts since.
    alerts_allowed: bool,
    /// An upgrade or install ended and no check has started since: which.
    ran: Option<Verb>,
    /// The config says something other than what the last check read, and
    /// no check has started since.
    config_changed: bool,
    /// When the quiet timer expires, if Homebrew changed.
    quiet_until: Option<SystemTime>,
}

impl Schedule {
    /// A schedule with checks `interval` apart, its first check due at once.
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            running: None,
            last_start: None,
            last_finish: None,
            next: None,
            failures: 0,
            check_now: false,
            alerts_allowed: false,
            ran: None,
            config_changed: false,
            quiet_until: None,
        }
    }

    /// Changes the interval, which also moves the next scheduled check, and
    /// the cap on the wait between retries.
    pub fn set_interval(&mut self, interval: Duration) {
        self.interval = interval;
        if let Some(next) = &mut self.next {
            next.after = match next.trigger {
                Trigger::Retry => retry_wait(self.failures, interval),
                _ => interval,
            };
        }
    }

    /// The interval between good checks.
    pub fn interval(&self) -> Duration {
        self.interval
    }

    /// Whether a check is running.
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Check Now was pressed at `at`.
    pub fn check_now(&mut self, at: SystemTime) {
        let answered = self.running.is_some() || self.last_finish.is_some_and(|end| at <= end);
        if !answered {
            self.check_now = true;
        }
    }

    /// Alerts became allowed at `at`. A check starts at once, unless a check
    /// knew: the worker decides a check's alerts after its finish, so the
    /// running check knows, and so does the last one if it finished after
    /// `at`. A tie on the clock cannot say which came first, so it starts a
    /// check.
    pub fn alerts_allowed(&mut self, at: SystemTime) {
        let known = self.running.is_some() || self.last_finish.is_some_and(|end| at < end);
        if !known {
            self.alerts_allowed = true;
        }
    }

    /// An upgrade or install, as `verb` says, ended: a check is due at once.
    pub fn ran(&mut self, verb: Verb) {
        self.ran = Some(verb);
    }

    /// The config says something other than what the last check read: a
    /// check is due at once.
    pub fn config_changed(&mut self) {
        self.config_changed = true;
    }

    /// Homebrew changed at `at`: the quiet timer restarts from then, unless
    /// the running check or the last one started after `at`, and so saw the
    /// change. A tie on the clock cannot say which came first, so it counts.
    pub fn homebrew_changed(&mut self, at: SystemTime) {
        if self.last_start.is_some_and(|start| at < start) {
            return;
        }
        let until = at.checked_add(QUIET).unwrap_or(at);
        self.quiet_until = Some(self.quiet_until.map_or(until, |old| old.max(until)));
    }

    /// If a check is due at `now` and none is running, marks one running
    /// from `now` and says why.
    pub fn start_due(&mut self, now: SystemTime) -> Option<Trigger> {
        if self.running.is_some() {
            return None;
        }
        let trigger = self.due(now)?;
        self.running = Some(now);
        self.last_start = Some(now);
        self.check_now = false;
        self.alerts_allowed = false;
        self.ran = None;
        self.config_changed = false;
        if self
            .quiet_until
            .is_some_and(|until| quiet_expired(until, now))
        {
            self.quiet_until = None;
        }
        Some(trigger)
    }

    /// Why a check is due at `now`, if one is.
    fn due(&self, now: SystemTime) -> Option<Trigger> {
        let Some(next) = self.next else {
            return Some(Trigger::Start);
        };
        if let Some(verb) = self.ran {
            return Some(match verb {
                Verb::Upgrade => Trigger::Upgraded,
                Verb::Install => Trigger::Installed,
            });
        }
        if self.check_now {
            return Some(Trigger::CheckNow);
        }
        if self.alerts_allowed {
            return Some(Trigger::AlertsAllowed);
        }
        if self.config_changed {
            return Some(Trigger::ConfigChanged);
        }
        if next.is_due(now) {
            return Some(next.trigger);
        }
        if self
            .quiet_until
            .is_some_and(|until| quiet_expired(until, now))
        {
            return Some(Trigger::HomebrewChanged);
        }
        None
    }

    /// The running check finished at `now`: `ok` if it gave a result.
    pub fn finished(&mut self, ok: bool, now: SystemTime) {
        let started = self.running.take().unwrap_or(now);
        self.last_finish = Some(now);
        self.next = Some(if ok {
            self.failures = 0;
            Due {
                from: started,
                after: self.interval,
                trigger: Trigger::Schedule,
            }
        } else {
            self.failures = self.failures.saturating_add(1);
            Due {
                from: now,
                after: retry_wait(self.failures, self.interval),
                trigger: Trigger::Retry,
            }
        });
    }

    /// How long the worker may wait at `now` before it looks again: until
    /// the nearest of the next check and the quiet timer, zero if a check is
    /// due, and never more than [`MAX_WAIT`].
    pub fn next_wake(&self, now: SystemTime) -> Duration {
        if self.running.is_none() && self.due(now).is_some() {
            return Duration::ZERO;
        }
        [self.next.map(|next| next.at()), self.quiet_until]
            .into_iter()
            .flatten()
            .map(|at| at.duration_since(now).unwrap_or(Duration::ZERO))
            .fold(MAX_WAIT, Duration::min)
    }
}

/// Whether a quiet timer that runs until `until` has expired at `now`. A
/// timer that would run longer than [`QUIET`] from `now` has expired too:
/// the clock was moved back.
fn quiet_expired(until: SystemTime, now: SystemTime) -> bool {
    now >= until || until.duration_since(now).is_ok_and(|left| left > QUIET)
}

/// The wait before retrying after `failures` failures in a row: 1, 2, 4 …
/// min, never more than `interval`.
pub fn retry_wait(failures: u32, interval: Duration) -> Duration {
    let doublings = failures.saturating_sub(1).min(20);
    FIRST_RETRY
        .checked_mul(1 << doublings)
        .unwrap_or(interval)
        .min(interval)
}

/// Whether a check that starts at `now` refreshes Homebrew's taps: `last` is
/// the start of the last check whose refresh succeeded, if one has, and
/// `every` how long after it the next is due. A `now` earlier than `last`
/// makes it due: the clock was moved back.
pub fn refresh_due(last: Option<SystemTime>, every: Duration, now: SystemTime) -> bool {
    last.is_none_or(|last| {
        now.duration_since(last)
            .map_or(true, |passed| passed >= every)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(3600);
    const INTERVAL: Duration = Duration::from_secs(6 * 3600);

    /// A fixed point in time, plus `secs`.
    fn t(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + secs)
    }

    fn mins(m: u64) -> u64 {
        m * 60
    }

    /// A schedule whose first check started at t(0) and succeeded at t(1).
    fn after_one_good_check() -> Schedule {
        let mut schedule = Schedule::new(INTERVAL);
        assert_eq!(schedule.start_due(t(0)), Some(Trigger::Start));
        schedule.finished(true, t(1));
        schedule
    }

    #[test]
    fn a_refresh_is_due_at_first_then_once_its_interval_has_passed() {
        assert!(refresh_due(None, INTERVAL, t(0)), "none has succeeded");
        let last = Some(t(100));
        assert!(refresh_due(last, Duration::ZERO, t(100)), "every check");
        let due = 100 + INTERVAL.as_secs();
        assert!(!refresh_due(last, INTERVAL, t(100)));
        assert!(!refresh_due(last, INTERVAL, t(due - 1)));
        assert!(refresh_due(last, INTERVAL, t(due)));
        assert!(refresh_due(last, INTERVAL, t(99)), "the clock moved back");
    }

    #[test]
    fn the_start_checks_at_once() {
        let mut schedule = Schedule::new(INTERVAL);
        assert_eq!(schedule.next_wake(t(0)), Duration::ZERO);
        assert_eq!(schedule.start_due(t(0)), Some(Trigger::Start));
        assert!(schedule.is_running());
    }

    #[test]
    fn no_second_check_starts_while_one_runs() {
        let mut schedule = Schedule::new(INTERVAL);
        schedule.start_due(t(0));
        assert_eq!(schedule.start_due(t(0)), None);
        assert_eq!(schedule.start_due(t(7 * 3600)), None);
    }

    #[test]
    fn due_at_the_interval_after_the_last_start() {
        let mut schedule = after_one_good_check();
        let interval = INTERVAL.as_secs();
        assert_eq!(schedule.start_due(t(interval - 1)), None);
        assert_eq!(schedule.start_due(t(interval)), Some(Trigger::Schedule));
    }

    #[test]
    fn a_check_that_fell_due_in_sleep_runs_at_the_first_look_after() {
        let mut schedule = after_one_good_check();
        // A 9 h sleep: the first look after it is 9 h on.
        assert_eq!(schedule.start_due(t(9 * 3600)), Some(Trigger::Schedule));
    }

    #[test]
    fn a_clock_moved_back_makes_a_check_due() {
        let mut schedule = after_one_good_check();
        assert_eq!(schedule.start_due(t(0) - HOUR), Some(Trigger::Schedule));
    }

    #[test]
    fn failures_retry_at_1_2_4_min_capped_at_the_interval() {
        let mut schedule = Schedule::new(Duration::from_secs(mins(10)));
        schedule.start_due(t(0));
        let mut now = 0;
        for wait in [1, 2, 4, 8, 10, 10] {
            schedule.finished(false, t(now));
            let due = now + mins(wait);
            assert_eq!(schedule.start_due(t(due - 1)), None, "{wait} min");
            assert_eq!(
                schedule.start_due(t(due)),
                Some(Trigger::Retry),
                "{wait} min"
            );
            now = due;
        }
    }

    #[test]
    fn a_success_resets_the_backoff() {
        let mut schedule = Schedule::new(INTERVAL);
        schedule.start_due(t(0));
        schedule.finished(false, t(0));
        schedule.start_due(t(mins(1)));
        schedule.finished(false, t(mins(1)));
        schedule.start_due(t(mins(3)));
        schedule.finished(true, t(mins(3)));
        // The next failure waits 1 min again.
        let start = mins(3) + INTERVAL.as_secs();
        assert_eq!(schedule.start_due(t(start)), Some(Trigger::Schedule));
        schedule.finished(false, t(start));
        assert_eq!(schedule.start_due(t(start + mins(1) - 1)), None);
        assert_eq!(schedule.start_due(t(start + mins(1))), Some(Trigger::Retry));
    }

    #[test]
    fn retry_wait_doubles_and_saturates() {
        assert_eq!(retry_wait(1, INTERVAL), Duration::from_secs(60));
        assert_eq!(retry_wait(2, INTERVAL), Duration::from_secs(120));
        assert_eq!(retry_wait(3, INTERVAL), Duration::from_secs(240));
        assert_eq!(retry_wait(u32::MAX, INTERVAL), INTERVAL);
    }

    #[test]
    fn check_now_starts_a_check_at_once() {
        let mut schedule = after_one_good_check();
        schedule.check_now(t(100));
        assert_eq!(schedule.next_wake(t(100)), Duration::ZERO);
        assert_eq!(schedule.start_due(t(100)), Some(Trigger::CheckNow));
        schedule.finished(true, t(101));
        assert_eq!(schedule.start_due(t(102)), None);
    }

    #[test]
    fn check_now_during_a_check_gives_no_second_check() {
        let mut schedule = after_one_good_check();
        schedule.check_now(t(100));
        schedule.start_due(t(100));
        schedule.check_now(t(101));
        schedule.finished(true, t(102));
        assert_eq!(schedule.start_due(t(103)), None);
    }

    #[test]
    fn check_now_pressed_during_a_check_but_seen_after_it_gives_no_second_check() {
        // The worker reads its channel only between checks.
        let mut schedule = after_one_good_check();
        schedule.check_now(t(100));
        schedule.start_due(t(100));
        schedule.finished(true, t(110));
        schedule.check_now(t(105));
        assert_eq!(schedule.start_due(t(111)), None);
    }

    #[test]
    fn alerts_allowed_after_a_check_finished_start_a_check() {
        let mut schedule = after_one_good_check();
        schedule.alerts_allowed(t(100));
        assert_eq!(schedule.next_wake(t(100)), Duration::ZERO);
        assert_eq!(schedule.start_due(t(100)), Some(Trigger::AlertsAllowed));
        schedule.finished(true, t(101));
        assert_eq!(schedule.start_due(t(102)), None);
    }

    #[test]
    fn alerts_allowed_before_a_check_finished_are_known_to_it() {
        let mut schedule = after_one_good_check();
        schedule.alerts_allowed(t(0));
        assert_eq!(schedule.start_due(t(2)), None);
    }

    #[test]
    fn alerts_allowed_as_a_check_finished_start_a_check_though_a_press_does_not() {
        let mut schedule = after_one_good_check();
        schedule.check_now(t(1));
        assert_eq!(
            schedule.start_due(t(1)),
            None,
            "the check answers the press"
        );
        schedule.alerts_allowed(t(1));
        assert_eq!(schedule.start_due(t(1)), Some(Trigger::AlertsAllowed));
    }

    #[test]
    fn alerts_allowed_during_a_check_are_known_to_it() {
        let mut schedule = after_one_good_check();
        schedule.check_now(t(100));
        schedule.start_due(t(100));
        schedule.alerts_allowed(t(101));
        schedule.finished(true, t(110));
        assert_eq!(schedule.start_due(t(110)), None);
    }

    #[test]
    fn alerts_allowed_before_the_first_check_are_known_to_it() {
        let mut schedule = Schedule::new(INTERVAL);
        schedule.alerts_allowed(t(0));
        assert_eq!(schedule.start_due(t(0)), Some(Trigger::Start));
        schedule.finished(true, t(1));
        assert_eq!(schedule.start_due(t(1)), None);
    }

    #[test]
    fn an_upgrade_starts_a_check_at_once_even_just_after_a_check() {
        let mut schedule = after_one_good_check();
        schedule.ran(Verb::Upgrade);
        assert_eq!(schedule.next_wake(t(1)), Duration::ZERO);
        assert_eq!(schedule.start_due(t(1)), Some(Trigger::Upgraded));
        schedule.finished(true, t(2));
        assert_eq!(schedule.start_due(t(3)), None);
    }

    #[test]
    fn an_install_starts_a_check_at_once_even_just_after_a_check() {
        let mut schedule = after_one_good_check();
        schedule.ran(Verb::Install);
        assert_eq!(schedule.next_wake(t(1)), Duration::ZERO);
        assert_eq!(schedule.start_due(t(1)), Some(Trigger::Installed));
        schedule.finished(true, t(2));
        assert_eq!(schedule.start_due(t(3)), None);
    }

    #[test]
    fn a_changed_config_starts_a_check_at_once_before_the_interval() {
        let mut schedule = after_one_good_check();
        schedule.config_changed();
        assert_eq!(schedule.next_wake(t(100)), Duration::ZERO);
        assert_eq!(schedule.start_due(t(100)), Some(Trigger::ConfigChanged));
        schedule.finished(true, t(101));
        assert_eq!(schedule.next_wake(t(102)), MAX_WAIT);
        assert_eq!(schedule.start_due(t(102)), None);
    }

    #[test]
    fn a_changed_config_starts_a_check_during_a_retrys_wait() {
        let mut schedule = Schedule::new(INTERVAL);
        schedule.start_due(t(0));
        schedule.finished(false, t(0));
        assert_eq!(schedule.start_due(t(10)), None, "the retry is 1 min away");
        schedule.config_changed();
        assert_eq!(schedule.start_due(t(10)), Some(Trigger::ConfigChanged));
    }

    #[test]
    fn a_changed_config_starts_a_check_while_the_quiet_timer_runs() {
        let mut schedule = after_one_good_check();
        schedule.homebrew_changed(t(1000));
        schedule.config_changed();
        assert_eq!(schedule.start_due(t(1001)), Some(Trigger::ConfigChanged));
        schedule.finished(true, t(1002));
        assert_eq!(schedule.start_due(t(1029)), None, "the timer runs on");
        assert_eq!(schedule.start_due(t(1030)), Some(Trigger::HomebrewChanged));
    }

    #[test]
    fn check_now_pressed_during_an_upgrade_gives_one_check() {
        let mut schedule = after_one_good_check();
        // The upgrade ran from t(10) to t(100); the press at t(50) waited in
        // the worker's inputs until the check after it had finished.
        schedule.ran(Verb::Upgrade);
        assert_eq!(schedule.start_due(t(100)), Some(Trigger::Upgraded));
        schedule.finished(true, t(105));
        schedule.check_now(t(50));
        assert_eq!(schedule.start_due(t(106)), None);
    }

    #[test]
    fn a_check_that_fell_due_during_an_upgrade_runs_once_after_it() {
        let mut schedule = after_one_good_check();
        let due = INTERVAL.as_secs();
        // The upgrade ran from before the check fell due until after.
        schedule.ran(Verb::Upgrade);
        assert_eq!(schedule.start_due(t(due + 100)), Some(Trigger::Upgraded));
        schedule.finished(true, t(due + 101));
        assert_eq!(schedule.start_due(t(due + 102)), None);
        assert_eq!(
            schedule.start_due(t(due + 100 + due)),
            Some(Trigger::Schedule)
        );
    }

    #[test]
    fn events_at_t_and_t_plus_20_give_one_check_at_t_plus_50() {
        let mut schedule = after_one_good_check();
        let event = 1000;
        schedule.homebrew_changed(t(event));
        schedule.homebrew_changed(t(event + 20));
        assert_eq!(schedule.start_due(t(event + 30)), None);
        assert_eq!(schedule.start_due(t(event + 49)), None);
        assert_eq!(
            schedule.start_due(t(event + 50)),
            Some(Trigger::HomebrewChanged)
        );
        schedule.finished(true, t(event + 51));
        assert_eq!(schedule.start_due(t(event + 200)), None);
    }

    #[test]
    fn events_during_a_check_give_one_check_after_it_after_the_quiet_time() {
        let mut schedule = after_one_good_check();
        schedule.check_now(t(1000));
        schedule.start_due(t(1000));
        schedule.homebrew_changed(t(1005));
        schedule.homebrew_changed(t(1008));
        schedule.finished(true, t(1010));
        assert_eq!(schedule.start_due(t(1037)), None);
        assert_eq!(schedule.start_due(t(1038)), Some(Trigger::HomebrewChanged));
        schedule.finished(true, t(1039));
        assert_eq!(schedule.start_due(t(1100)), None);
    }

    #[test]
    fn a_check_ending_after_the_quiet_time_is_followed_by_one_at_once() {
        let mut schedule = after_one_good_check();
        schedule.check_now(t(1000));
        schedule.start_due(t(1000));
        schedule.homebrew_changed(t(1001));
        schedule.finished(true, t(1040));
        assert_eq!(schedule.start_due(t(1040)), Some(Trigger::HomebrewChanged));
    }

    #[test]
    fn a_check_started_after_the_quiet_time_answers_the_changes() {
        let mut schedule = after_one_good_check();
        schedule.homebrew_changed(t(1000));
        schedule.check_now(t(1040));
        assert_eq!(schedule.start_due(t(1040)), Some(Trigger::CheckNow));
        schedule.finished(true, t(1041));
        assert_eq!(schedule.start_due(t(1100)), None);
    }

    #[test]
    fn a_check_started_within_the_quiet_time_leaves_the_timer_running() {
        let mut schedule = after_one_good_check();
        schedule.homebrew_changed(t(1000));
        schedule.check_now(t(1010));
        assert_eq!(schedule.start_due(t(1010)), Some(Trigger::CheckNow));
        schedule.finished(true, t(1011));
        assert_eq!(schedule.start_due(t(1030)), Some(Trigger::HomebrewChanged));
    }

    /// A schedule whose first check ran from t(0) to t(1) and a second from
    /// t(100) to t(101).
    fn after_a_check_at_100() -> Schedule {
        let mut schedule = after_one_good_check();
        schedule.check_now(t(100));
        assert_eq!(schedule.start_due(t(100)), Some(Trigger::CheckNow));
        schedule.finished(true, t(101));
        schedule
    }

    #[test]
    fn a_change_from_before_the_last_check_started_gives_no_check() {
        let mut schedule = after_a_check_at_100();
        for at in [50, 60, 99] {
            schedule.homebrew_changed(t(at));
        }
        for now in [101, 200, 1000] {
            assert_eq!(schedule.start_due(t(now)), None, "at t({now})");
        }
    }

    #[test]
    fn a_change_from_before_the_running_check_started_gives_no_check() {
        let mut schedule = after_one_good_check();
        schedule.check_now(t(100));
        assert_eq!(schedule.start_due(t(100)), Some(Trigger::CheckNow));
        for at in [50, 60, 99] {
            schedule.homebrew_changed(t(at));
        }
        schedule.finished(true, t(101));
        for now in [101, 200, 1000] {
            assert_eq!(schedule.start_due(t(now)), None, "at t({now})");
        }
    }

    #[test]
    fn a_change_at_the_start_of_the_last_check_counts() {
        let mut schedule = after_a_check_at_100();
        schedule.homebrew_changed(t(100));
        assert_eq!(schedule.start_due(t(129)), None);
        assert_eq!(schedule.start_due(t(130)), Some(Trigger::HomebrewChanged));
    }

    #[test]
    fn a_backlog_from_an_upgrade_gives_no_check_after_the_upgraded_one() {
        let mut schedule = after_one_good_check();
        schedule.ran(Verb::Upgrade);
        assert_eq!(schedule.start_due(t(100)), Some(Trigger::Upgraded));
        schedule.finished(true, t(101));
        // The upgrade's changes, taken from the worker's inputs one a pass.
        for i in 0..1000 {
            schedule.homebrew_changed(t(40) + Duration::from_millis(i * 59));
            assert_eq!(schedule.start_due(t(101)), None, "change {i}");
        }
        assert_eq!(schedule.start_due(t(1000)), None);
    }

    #[test]
    fn a_quiet_timer_left_far_ahead_by_a_clock_moved_back_has_expired() {
        let mut schedule = after_one_good_check();
        schedule.homebrew_changed(t(5000));
        assert_eq!(schedule.start_due(t(1000)), Some(Trigger::HomebrewChanged));
    }

    #[test]
    fn next_wake_is_the_nearest_deadline_and_at_most_60_s() {
        let secs = Duration::from_secs;
        let interval = INTERVAL.as_secs();
        let mut schedule = after_one_good_check();
        assert_eq!(
            schedule.next_wake(t(100)),
            MAX_WAIT,
            "the schedule, hours away"
        );
        assert_eq!(
            schedule.next_wake(t(interval - 10)),
            secs(10),
            "the schedule"
        );
        schedule.homebrew_changed(t(interval - 100));
        assert_eq!(
            schedule.next_wake(t(interval - 100)),
            secs(30),
            "the quiet timer, nearer than the schedule"
        );

        let mut failing = Schedule::new(INTERVAL);
        failing.start_due(t(0));
        failing.finished(false, t(0));
        assert_eq!(failing.next_wake(t(45)), secs(15), "the first retry");
        failing.homebrew_changed(t(10));
        assert_eq!(
            failing.next_wake(t(10)),
            secs(30),
            "the quiet timer, nearer than the retry"
        );
        assert_eq!(failing.start_due(t(40)), Some(Trigger::HomebrewChanged));
        failing.finished(false, t(40));
        assert_eq!(failing.next_wake(t(40)), MAX_WAIT, "a retry 2 min away");
        assert_eq!(failing.next_wake(t(130)), secs(30), "the retry");
    }

    #[test]
    fn a_due_check_wakes_at_once() {
        let schedule = after_one_good_check();
        assert_eq!(
            schedule.next_wake(t(INTERVAL.as_secs() + 1)),
            Duration::ZERO
        );
    }

    #[test]
    fn a_shorter_interval_applies_to_the_pending_check() {
        let mut schedule = after_one_good_check();
        schedule.set_interval(HOUR);
        assert_eq!(schedule.interval(), HOUR);
        assert_eq!(schedule.start_due(t(3599)), None);
        assert_eq!(schedule.start_due(t(3600)), Some(Trigger::Schedule));
    }

    #[test]
    fn a_shorter_interval_caps_a_pending_retry() {
        let mut schedule = Schedule::new(INTERVAL);
        for (start, wait) in [(0, 1), (60, 2), (180, 4)] {
            assert!(schedule.start_due(t(start)).is_some(), "{start}");
            schedule.finished(false, t(start));
            assert_eq!(
                schedule.next_wake(t(start)),
                MAX_WAIT.min(Duration::from_secs(mins(wait)))
            );
        }
        // The third retry was 4 min away; the new interval caps it at 3.
        schedule.set_interval(Duration::from_secs(mins(3)));
        assert_eq!(schedule.start_due(t(180 + mins(3) - 1)), None);
        assert_eq!(schedule.start_due(t(180 + mins(3))), Some(Trigger::Retry));
    }
}
