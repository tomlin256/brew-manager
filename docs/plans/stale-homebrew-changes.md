# A Homebrew change a check already saw gets no check

Closes [#11](https://github.com/tomlin256/brew-manager/issues/11).

Status: 2026-12-18. Rob asked for the plan to be written and carried out without his review. Decision 1 is taken as recommended. Steps 1 and 2 have landed, and Done checks 1 and 2 pass. Done check 3 waits for the next real upgrade; Rob had #11 closed before it, on 2026-12-18. Deviations are under Outcome.

## Goal

The watch sends one `Input::HomebrewChanged(at)` for every relevant FSEvents event. While a run or a check blocks the worker loop, those inputs queue up. Each one is stamped with the time of its event. After the run, the loop takes them one at a time. Each was stamped more than `QUIET` (30 s) before the moment it is taken, so its quiet timer has already expired, and each one starts its own check (#11).

After this plan:

- A change stamped before the start of the last check, or of the running one, is ignored, because that check saw it.
- A change stamped at or after that start restarts the quiet timer, as now. A tie counts, because the clock cannot tell which came first.
- So a backlog gives at most one extra check, not one check per event. The changes made by an upgrade or install from the app get no check beyond the `Upgraded` or `Installed` one.

## What the probe found

All on 2026-12-18, read-only, on the installed app's log and `/opt/homebrew`.

| Item | Fact |
|---|---|
| The log | 6,471 `check (HomebrewChanged)` lines after `brew upgrade --yes` of 18 formulae and 2 casks (blender, docker-desktop), which finished at 2026-12-17T20:44:23Z. The checks were 0–2 s apart, in 56 bursts: 1,420 checks right after the upgrade, bursts of 2–79 about every 15 min overnight, and 3,677 from 08:57 until the app was quit at 09:18 |
| The cause | the backlog of the upgrade's events. The Mac slept overnight, so the worker drained the backlog only while the Mac was awake |
| The checks do not feed it | no file under `Cellar`, `Caskroom` or `var/homebrew` changed in the 30 min before 09:18, while checks ran about 3 a second |
| The code | `Schedule::homebrew_changed` (`src/schedule.rs`) sets `quiet_until = at + QUIET` whatever `at` is. `quiet_expired` counts a timer already past as expired, so `due` returns `HomebrewChanged` at once |

## Design

`Schedule` gets `last_start: Option<SystemTime>`, the start of the running check or of the last check that ran. `start_due` sets it. `homebrew_changed(at)` returns without doing anything when `at < last_start`. Nothing else changes: the worker, the watch and the quiet timer stay as they are.

Draining the channel (design 2 in #11) is not needed. Once a stale input is ignored, the worker spends one loop pass on it and runs no check.

### Code

| Path | Change |
|---|---|
| `src/schedule.rs` | `last_start`; `start_due` sets it; `homebrew_changed` ignores a change from before it; the module doc's rule for Homebrew changes |

## Steps

Each step ends with a checkpoint commit by explicit paths (`fix(#11): …`, `docs(#11): …`), made once the gate is green: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`.

### Step 1: ignore a change the last check saw

Work: as under Design.

Tests:
- `schedule` unit:
  - `a_change_from_before_the_last_check_started_gives_no_check`: one good check from t(0) to t(1), then a check from t(100) to t(101). Changes stamped t(50), t(60) and t(99), taken after it, start no check at t(101), t(200) or t(1000).
  - `a_change_from_before_the_running_check_started_gives_no_check`: the same, with the changes taken while the check runs.
  - `a_change_at_the_start_of_the_last_check_counts`: a change stamped exactly at the check's start gives a `HomebrewChanged` check 30 s later.
  - `a_backlog_from_an_upgrade_gives_no_check_after_the_upgraded_one`: `ran(Upgrade)`, then the `Upgraded` check from t(100) to t(101), then 1,000 changes stamped t(40)..t(99). No check is due afterwards.
- The existing quiet-timer tests hold unchanged. Each one stamps its changes at or after the start of the last check.
- `tests/worker.rs` `homebrew_changes_from_before_a_check_give_no_check_and_later_ones_one`: on the input clock, `Tick(after(100))` and `Input::Run` of one formula give the `Upgraded` check at after(100). Then `HomebrewChanged` stamped after(60) to after(64) and after(99) start no check by `Tick(after(200))`. Then `HomebrewChanged(after(300))` gives one check at `Tick(after(330))`. The triggers are `[Start, Upgraded, HomebrewChanged]`, and the stand-in ran 3 checks. Before the fix this test fails: the stale changes give 5 extra checks.
- Mutants, in a scratch copy of the fix:
  - `<` replaced by `<=`: the tie test fails.
  - The check removed: the backlog tests fail.
  - `last_start` set at `finished` instead of `start_due`: the running-check test fails.

Done: gate green.

### Step 2: the Outcome, and the Done check

Done check, with the gate green:
1. `cargo xtask install`: the new app replaces the installed one, its agent starts it, and the log gets its `check (Start)` line.
2. The log over the next 2 minutes has no `check (HomebrewChanged)` line. Nothing changes under the watched folders meanwhile.
3. The next real upgrade from the app gives one `Upgraded` check and no `HomebrewChanged` check after it. That needs packages to be outdated and Rob's go-ahead, so it waits for Rob. Today nothing is outdated.

Then the Outcome, and a closing comment on #11.

## Self-review

| Risk | Answer | Cost |
|---|---|---|
| A real change is ignored | only a change stamped before a check started, and that check ran `brew outdated` after it happened. FSEvents can report a change late, but its stamp is the time it was delivered, which is later still, so the change counts | none |
| The clock moved back | for a short time after, a real change's stamp can fall before `last_start`. A clock moved back makes the scheduled check due at the next look, within `MAX_WAIT` (60 s), so `last_start` moves back too and that check covers the change | at most 60 s without a check that was due |
| A change during a check | its stamp is at or after the start, so it counts, as now (`events_during_a_check_give_one_check_after_it_after_the_quiet_time`) | none |
| A burst while no check runs | the quiet timer merges it into one check, as now | none |
| A long backlog | each stale input is still taken from the channel, one loop pass each, which is cheap next to a check | microseconds per event |

Assumptions:
- The watch stamps each change when its callback runs (`SystemTime::now()` in `Follower::follow`). That is never earlier than the change itself.

Not in this plan: draining the channel (#11, design 2); a check that runs during a quiet timer still leaves the timer running (`a_check_started_within_the_quiet_time_leaves_the_timer_running`), as now.

## Decisions

1. Ignore a change stamped before the last check's start (#11, design 1), and count a tie. Alternative: also drain the channel before each look (design 2). That adds code to the worker loop and changes nothing a user can see.

## Outcome

Filled in as the steps land.

| Step | Commit | Deviation from the plan above |
|---|---|---|
| 1 | `fix(#11): a Homebrew change a check already saw gets no check` | The worker test reads the result of the last check from the last status the observer heard, not through `assert_checks`, which expects only the statuses of checks, and a run adds two more. Before the fix, the worker test heard 9 checks, not 3: 5 for the changes stamped after(60)–after(64), 1 for after(99), whose timer expired by the tick at after(200), and 1 for after(300). The 3 unit tests of stale changes failed too. Mutants, in a scratch copy, all 3 killed: `<=` for `<` (`a_change_at_the_start_of_the_last_check_counts`); the check removed (both stale-change unit tests, the backlog test and the worker test); `last_start` set in `finished` instead of `start_due` (`a_change_from_before_the_running_check_started_gives_no_check`). Gate green |
| 2 | `docs(#11): the plan's outcome` | No README change: its line about checks "about 30 s after Homebrew installs, upgrades, removes or pins anything" still holds. Done check 1: `cargo xtask install` at 09:22:00Z, and the log got `check (Start): 0 outdated`. Done check 2: from 09:22:01Z to 09:24:07Z the log had no `check (HomebrewChanged)` line. Before the fix, the old app ran 3 such checks a second until it was quit at 09:18:07Z. Done check 3 waits for the next upgrade from the app. #11 was closed at Rob's request before that check, with a closing comment |
