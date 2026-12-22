# Checks refresh Homebrew's taps, as often as the config says

Closes [#24](https://github.com/tomlin256/brew-manager/issues/24).

Status: 2026-12-22. Approved by Rob, with a release and its cask to follow. Done, and released as 0.5.0. Results are under Outcome.

## Goal

- A check runs `brew update` before `brew outdated`, so it sees a new version in a third-party tap at once.
- A new key, `refresh_interval_hours`, says how often: a whole number, 0 to 24. The default, 0, refreshes on every check. N refreshes at the first check at least N hours after the check that last refreshed.
- A refresh that fails or times out is logged, and the check goes on from the local data.

## What the probe found

Read-only, on 2026-12-22, in Homebrew 7.0.22-10-ga0c65db. No `brew update` was run.

| Item | Fact |
|---|---|
| `HOMEBREW_AUTO_UPDATE_SECS` | makes `brew outdated` run `brew update --auto-update` when `FETCH_HEAD` of Homebrew's own repository is older than that (`utils/auto-update.sh`) |
| `--auto-update` hides a failed fetch | a tap whose `git fetch` fails is skipped with no message and no effect on the exit status (`cmd/update.sh`: "Don't output errors if HOMEBREW_UPDATE_AUTO is set") |
| `brew update` reports it | writes "Fetching DIR failed!" on stderr and exits 1, after updating what it could (`cmd/update.sh`, `Homebrew.failed` in `cmd/update-report.rb`) |
| Two at once | the second exits 1 at once: "Another `brew update` process is already running" (`utils/lock.sh`) |
| Cost when nothing is new | GitHub is asked for each repository's latest commit, and the package data is requested conditionally, so an unchanged file is not downloaded again |
| It can install, rarely | it reinstalls `pkgconf` when that was built for another macOS version, and can run `brew install --overwrite` for a cask that its tap moved elsewhere. Homebrew's daily auto-update, which checks already trigger, runs the same code |
| The watch | `brew update` locks under `var/homebrew/locks`, which `watch::is_relevant` drops |

Not measured: how long `brew update` takes. That needs a real run, so it is in the Done check.

## Design

**Run plain `brew update` as a run of its own.** `HOMEBREW_AUTO_UPDATE_SECS` is one environment variable and no new run, but it cannot meet the issue's "with the failure logged", and an update that hangs would use up the time limit of `brew outdated` and fail the check.

- **Order.** Config, find brew, `brew update` if due, `brew outdated`, `brew info`. `brew outdated` keeps its arguments and environment. Its own auto-update finds a fresh `FETCH_HEAD` and does nothing.
- **Due.** `schedule::refresh_due(last, every, now)`: true with no `last`, when `now` is at or past `last + every`, or when `now` is before `last` (the clock was moved back). The worker keeps `last` in memory: the start of the last check whose refresh succeeded. So equal check and refresh intervals refresh on every scheduled check, a failed refresh is tried again at the next check, and an app start refreshes.
- **Failure.** `Outcome` gets `refresh: Option<Result<(), String>>`, `None` when none ran. A failure leaves the check's result alone and gets a log line of its own: `<UTC> brew update: failed: <reason on one line>`, as the other runs' lines read. The menu does not show it.
- **Cancelled.** A refresh cancelled by Quit fails the check as cancelled, and no other brew starts.
- **Time limit.** The refresh has the check's `Timeouts`, 5 min, to itself. A hung refresh delays the check's answer by up to 5 min and does not fail it.
- **`--check-once`.** Has no memory of a last refresh, so it always refreshes. A failure goes to stderr, and the exit status still follows the check.

## Steps

Each step ends with a checkpoint commit by explicit paths, pushed once the gate is green: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`.

### Step 1: the setting and when a refresh is due

- `src/config.rs`: `refresh_interval_hours` in `KEYS`, `Config`, `parse` (through `whole_number`) and `template`, after `check_interval_hours`.
- `src/schedule.rs`: `refresh_due`.

Tests:
- `config`: the default is 0; `every_key_is_read` covers the key; 0 and 24 are accepted; 25, -1, 1.5 and "1" fail, naming the key and "0 to 24"; the template tests cover the new key.
- `schedule`: due with no last refresh; with 0, always due; with 6 h, not due 1 s before, due exactly at 6 h; due after the clock moves back.

Done: gate green.

### Step 2: the refresh in a check

- `src/brew.rs`: `update_command`, which is `<brew> update`.
- `src/worker.rs`: the refresh in `check_with_config`, `Outcome::refresh`, `last` in `run`, and the log line. `src/main.rs`: the stderr line.
- `tests/fixtures/fake-brew`: accepts `update`, with `FAKE_BREW_UPDATE_EXIT`, `FAKE_BREW_UPDATE_STDERR` and `FAKE_BREW_UPDATE_BLOCK`.

Tests, all with the stand-in:
- `tests/worker.rs`:
  - A check runs `update`, `outdated`, `info`, in that order, and hands over each run's group.
  - By default each check refreshes: scheduled, and Check Now.
  - With 6, a Check Now 1 h later does not refresh, and one at 6 h does.
  - A failed refresh keeps the packages found, carries its reason, and is tried again at the next check even with 6.
  - A refresh past a short time limit still gives a good check.
  - A cancelled refresh fails the check, and `outdated` never runs.
- `worker` unit: the failed refresh's log line, on one line.
- `tests/cli.rs`: `--check-once` with a failed refresh prints the packages, writes the reason on stderr and exits 0.
- Existing tests that count runs or groups are updated for the added run; none is weakened.

Done: gate green.

### Step 3: docs

- `README.md`: When it checks, What it runs (the refresh, its limit, that a set `HOMEBREW_NO_AUTO_UPDATE` does not stop it, and the two rare installs above), and Config.
- `CLAUDE.md`, Homebrew: a check runs plain `brew update`, because `--auto-update` hides a failed fetch; and the opening paragraph's "never upgrades or installs one on its own" gets the exception for what `brew update` itself does.

Done: gate green.

### Step 4: Done check, on Rob's Mac

Needs Rob's go-ahead, since it runs the real `brew update`.

1. `time brew update` twice: the second is the cost when nothing is new. Both go in the Outcome. If the second takes over 30 s, stop and revisit the default with Rob.
2. `cargo xtask install`, then Check Now: the log shows a good check with no `brew update: failed` line, and no `check (HomebrewChanged)` line in the 2 min after, so a refresh does not set off another check.
3. With a third-party tap installed and its clone behind its remote, Check Now brings the clone up to date. No tap is installed on this Mac now, so Rob taps `tomlin256/tap` first or this waits.

Then the Outcome, and a closing comment on #24.

## Self-review

- **Assumption: `brew update` is quick when nothing is new.** Unmeasured until step 4, which has a stop condition.
- **Homebrew itself updates more often**, on every check in place of once a day. That comes with `brew update`; Homebrew has no command that refreshes only the taps. A longer interval reduces it.
- **`HOMEBREW_NO_AUTO_UPDATE` in the user's `brew.env` does not stop the refresh**, since it applies only to auto-updates. The key has no "never"; 24 is the least often.
- **Overlap with the user's own `brew update`.** The refresh fails on the lock, is logged, and the check goes on, perhaps on data the other run is still replacing. The next check corrects it.
- **SIGTERM during an update** (time limit, Quit) can leave a half-done fetch. The next `brew update` fetches again.
- **GitHub's limit on unauthenticated API requests.** At one check an hour it is far off. When it is reached, `brew update` goes on to `git fetch`.

## Outcome

All on 2026-12-22. Steps 1 to 3 landed with the gate green, and so did the version commit, on the Mac and in CI.

| Done check | Result |
|---|---|
| 1. `brew update`, timed | 2.1 s for a run that updated Homebrew, then 0.5 s with nothing new, both with no tap installed. The default of 0 stays |
| 2. The installed app | the first check after `cargo xtask install` refreshed (`FETCH_HEAD` was touched) and was good. No check followed it for 18 min, so a refresh does not set off another. Check Now itself was not clicked: this was the start's check |
| 3. A tap behind its remote | the clone of `tomlin256/tap` was one commit behind, without the 0.5.0 cask. One `--check-once` of the installed app, in 3.2 s, brought it up to date |

- **The release.** The workflow's first five attempts ended with no step run, because GitHub had no macOS runner to give. The sixth attached the disk image and pushed the cask, 0.5.0, whose checksum is the image's.
- **Deviation.** The log line reads `brew update: failed: <reason>`, like the other runs' lines.
- **Left out.** The menu shows nothing about a failed refresh, as designed.
- **Raised, not fixed here.** Python writing `.pyc` files into its Cellar folder starts checks: https://github.com/tomlin256/brew-manager/issues/25.
