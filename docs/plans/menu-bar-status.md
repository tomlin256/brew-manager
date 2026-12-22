# Menu bar status: a `!` when Homebrew packages are outdated

Closes [#1](https://github.com/tomlin256/brew-manager/issues/1).

Status: done 2026-12-05: every step has landed and every Done check has run. Deviations are listed under Outcome.

## Goal

A macOS menu bar app, in Rust, that:

- checks Homebrew for outdated formulae and casks every 6 h (decision 3), within a minute of waking when a check fell due during sleep, and about 30 s after Homebrew installs, upgrades or pins anything;
- shows a `!` beside its menu bar icon while any unpinned package can be upgraded, and a `?` when the last check failed;
- lists the outdated packages in its menu (name, installed → current version) with the time of the last check, Check Now and Quit;
- posts one notification when packages become outdated at versions it has not reported before (decision 6);
- starts at login, with no Dock icon.

It never installs, upgrades or removes a package: upgrading stays a `brew upgrade` you run. Homebrew's own once-a-day self-update, which `brew outdated` triggers, does run (decision 2).

## What the probe found

All on 2026-12-05. Read-only, except that `brew outdated` refreshed Homebrew's API cache, as any `brew outdated` does.

| Item | Fact |
|---|---|
| Host | macOS 27.2.1, arm64. Rust 1.96.0 through rustup, with clippy and rustfmt. Command Line Tools at `/Library/Developer/CommandLineTools`. No code-signing identity in the keychain, so a bundle can only be signed ad hoc (`codesign -s -`) |
| Homebrew | 7.0.19 at `/opt/homebrew`. 104 formulae and 5 casks installed, none pinned, no third-party tap (`brew tap` prints nothing). The shell sets no `HOMEBREW_*` beyond `brew shellenv`'s three |
| `brew outdated --json=v2` | JSON only on stdout; progress (`==> Downloading Homebrew API data`) on stderr. Today 73 formulae and 3 casks, 14,061 bytes. Every entry, casks included, has `name`, `installed_versions` (a list: 9 formulae list more than one), `current_version`, `pinned` and `pinned_version`. A cask version can carry a build after a comma (`4.83.0,234302`). `--greedy` gives the same 76 today |
| Auto-update | `outdated` is one of Homebrew's auto-update commands (`Library/Homebrew/utils/auto-update.sh`): it refreshes the API data when older than `HOMEBREW_API_AUTO_UPDATE_SECS` (450 s) and runs `brew update --auto-update` when the last fetch is older than `HOMEBREW_AUTO_UPDATE_SECS` (24 h). That update reports on stderr when stdout is not a terminal (`cmd/update-report.rb`), so stdout stays JSON. Its lock is a file under `var/homebrew/locks/`; a second `brew update` while one runs stops with "already running", and the command that triggered it carries on |
| Cost | Stale API data: 1.93 s and one download of `packages.arm64_golden_gate.jws.json`, 17.3 MB on disk and 4.3 MB on the wire (Homebrew fetches it with `curl --compressed`). Fresh data: 0.64 s, no download |
| launchd's environment | `env -i HOME=$HOME PATH=/usr/bin:/bin:/usr/sbin:/sbin /opt/homebrew/bin/brew outdated --json=v2`: exit 0, the same 76 entries, 0.80 s |
| SF Symbols | `shippingbox`, `shippingbox.fill`, `mug`, `mug.fill` and `exclamationmark.triangle` all resolve through `NSImage(systemSymbolName:accessibilityDescription:)` |
| Crates | Latest on crates.io: objc2 0.6.5, objc2-foundation 0.3.2, objc2-app-kit 0.3.2, objc2-user-notifications 0.3.2, dispatch2 0.3.1, block2 0.6.2, notify 9.0.0, serde 1.0.229, serde_json 1.0.154, toml 1.2.3, plist 1.10.5, tempfile 3.27.0 |
| Repo | Private. `LICENSE` (MIT) only. Default labels, no milestones, no CI |

## Stack

Rust, as you prefer, calling AppKit directly through the `objc2` crates (decision 1):

| Option | For | Against |
|---|---|---|
| Rust + `objc2` (chosen) | A native `NSStatusItem` and `NSMenu`; SF Symbols as template images, so light and dark menu bars come free; no Dock icon, no web view; the same crate family covers notifications and main-thread dispatch | `unsafe` calls at the AppKit edge; objc2's API changes between minor versions |
| Rust + `tray-icon`/`muda` + `tao` | Safe, cross-platform API | Icons are bitmaps we would have to draw (no SF Symbols); an event-loop crate we would not otherwise need; notifications still need objc2 |
| Rust + Tauri 2 | A web UI, if richer windows come later | A web view and a JS front end for one menu |
| Swift + SwiftUI `MenuBarExtra` | Least code | Not Rust |

## Design

### The check

`<brew> outdated --json=v2`, by absolute path, under Homebrew's own update rules (decision 2), with stdout and stderr captured apart.

- `brew` is `brew_path` from the config, else the first of `/opt/homebrew/bin/brew` and `/usr/local/bin/brew` that exists. Neither is the error "brew not found at /opt/homebrew/bin/brew or /usr/local/bin/brew; set brew_path in <config file>".
- Exit 0 with stdout that parses is a result. Anything else is a failure carrying the exit status and the last 5 lines of stderr, or the parse error.
- brew runs in its own process group, its stdout and stderr each read on a thread of their own, so a full pipe never stalls it. The run ends when brew has exited and both pipes have closed. A check still running after 5 min gets SIGTERM to the whole group (brew is a shell script that runs Ruby, git and curl; SIGTERM lets git remove its lock files), then SIGKILL 10 s later, and fails "timed out after 5 min". If the pipes are still open 10 s after SIGKILL (held by a process that left the group), the run stops waiting. brew stays unreaped until the run ends, so the group's id cannot be reused while a signal may still be sent.
- A result is a list of packages: name, formula or cask, installed version (the last of `installed_versions`), current version, pinned. Unknown JSON fields are ignored; a missing one fails the check naming it.

### When it checks

The worker thread runs a pure state machine fed `(input, now)`. The thread only turns its outputs into brew runs and status updates, so tests drive the machine with explicit times.

| Trigger | Rule |
|---|---|
| Start | check at once |
| Schedule | due once the wall clock passes the last check's start by `check_interval_hours`. The wall clock, not `Instant`, which stops while the Mac sleeps; the thread waits at most 60 s between looks, so a check that fell due in sleep runs within a minute of waking. A clock that moved backwards makes a check due |
| Failure | retry after 1 min, doubling with each failure in a row (1, 2, 4 … min), capped at the interval; a success resets it. A check that runs before the network is up, at login or just after a wake, shows `?` for about a minute |
| Check Now | at once, unless a check is running: its result answers the press |
| Homebrew changed | FSEvents on `Cellar/`, `Caskroom/` and `var/homebrew/pinned/` under the prefix: the directory above the one holding `brew`, as Homebrew's `bin/brew` computes it (`/opt/homebrew`), with symlinks resolved, since FSEvents reports real paths. `pinned/` exists only after a first pin, so it is watched through `var/homebrew/` and filtered (`locks/` beside it changes on every update). The whole prefix is not watched: a service writing under `var/` (a database) would wake the app on every write. An FSEvents overflow counts as a change. The watched paths are found again after each check, so a `Caskroom/` that a first cask install makes is watched from the next check, before any cask in it can be outdated. Each event restarts a 30 s quiet timer; the check runs when it expires, so the `!` follows an upgrade you run within about 30 s of its end. Events during a check count |

A check by itself writes nothing under the watched paths, so it does not trigger itself.

### What it shows

| State | Icon | Beside it | Menu header |
|---|---|---|---|
| No result yet | `shippingbox` | | Checking… |
| Up to date, or only pinned packages outdated | `shippingbox` | | Up to date |
| Unpinned packages outdated | `shippingbox.fill` | `!` | 76 updates available |
| Last check failed | `shippingbox` | `?` | Check failed: *reason* |

The icon is a template image: macOS draws it to suit a light or dark menu bar (decision 4). The menu:

```
76 updates available
Checked 10:31                        "Checking…" while a check runs
──────────────
Formulae (73)                    ▸   ada-url 4.0.0_1 → 4.1.1_1, aom 3.13.3 → 3.15.3, …
Casks (3)                        ▸   claude 1.9659.2 → 18.35363.2, …
──────────────
Check Now                       ⌘R
Quit Brew Manager               ⌘Q
```

- Each submenu lists every package of its kind by name, and its title counts them all; a kind with none has no submenu. Package rows are information only (disabled).
- A pinned package shows "(pinned)" and does not count towards the `!` or the header's number.
- A cask's version shows the part before its first comma.
- After a failure the second line is "Last good check 10:31", and that check's lists stay; with no good check yet there is no second line.
- A failure's further lines (the last lines of brew's stderr) follow the header, before "Last good check". A line over 80 characters wraps at spaces onto more lines.
- Times are local, in the short style of `NSDateFormatter`: the time alone for today, with the date for an earlier day, since a last good check can be days old.

### Notifications (step 7)

When a check finds unpinned packages outdated at a `name` and `current_version` not reported before, it posts one notification: "3 Homebrew updates: wget, node, firefox", up to 3 names, then "and N more". The reported pairs live in `state.json` beside the config, written to a temporary file and renamed, so a restart does not repeat them; each good check drops the pairs no longer outdated, so the file stays the size of the list. Posted through `UNUserNotificationCenter`, which asks for permission the first time. It raises an exception in a process with no bundle identifier, so outside the bundle (`cargo run`) the app posts nothing and logs that notifications are off.

### Config

`~/Library/Application Support/brew-manager/config.toml`, optional, read before each check, so an edit applies at the next one:

```toml
check_interval_hours = 6   # 1 to 24
brew_path = "/opt/homebrew/bin/brew"
notify = true
```

No file, or a key left out, means the defaults: 6 h, brew found as above, notifications on. A file that does not parse, an unknown key, a value of the wrong type or out of range, or a `brew_path` that is not absolute fails the check naming the file, the key and what is allowed (`?`): never a silent default.

### Code

| Path | Holds |
|---|---|
| `src/brew.rs` | find brew; run `outdated --json=v2` in its own process group with a cancel handle and the timeout; parse the JSON into `Package`s |
| `src/config.rs` | read and validate `config.toml` |
| `src/schedule.rs` | the worker's state machine: due checks, backoff, Check Now, the quiet timer, the next deadline |
| `src/status.rs` | `Status`: the last good result, the last failure, whether a check is running |
| `src/menu_model.rs` | `Status` to menu entries (text, enabled, submenu, key equivalent) and to the icon and the text beside it |
| `src/worker.rs` | the thread: a channel in (tick, Check Now, Homebrew changed), checks run, `Status` out |
| `src/watch.rs` | FSEvents through `notify`, the path filter, events into the worker's channel |
| `src/alerts.rs` | which packages are new to report; `state.json` |
| `src/sys.rs` | safe wrappers over `libc::killpg` and `libc::waitid` (with `WNOWAIT`: wait for brew's exit without reaping it), the only `unsafe` calls outside `src/app/` |
| `src/app/` | the only code that touches AppKit: accessory activation policy, the status item, `NSMenu` from menu entries, the menu's target class, main-thread dispatch, notifications. It and `src/sys.rs` are the only code allowed `unsafe`, each block with a `// SAFETY:` comment |
| `src/main.rs` | no arguments: the app. `--check-once`: one check printed as the menu's text and exit 0, or the failure and exit 1. `--config PATH`, `--brew PATH`, `--help`, `--version` |
| `xtask/` | `cargo xtask bundle`, `install`, `uninstall` |
| `tests/` | the stand-in `brew`, JSON fixtures, CLI tests, and the AppKit test (`harness = false`, so it runs on the main thread, as AppKit requires) |

Crates, pinned by the committed `Cargo.lock`: `objc2`, `objc2-foundation`, `objc2-app-kit`, `dispatch2`, `block2` and `objc2-user-notifications` (AppKit and friends), `notify` (FSEvents), `serde`, `serde_json`, `toml`, `libc` (`killpg`); `tempfile` for tests; `plist` in `xtask`. No others without asking.

### Bundle and login

`cargo xtask bundle` builds the release binary and assembles `target/bundle/Brew Manager.app` (decision 8):

- `Contents/Info.plist`: `CFBundleIdentifier` `io.github.tomlin256.brew-manager`, `CFBundleName` `Brew Manager`, `CFBundleExecutable` `brew-manager`, `CFBundleShortVersionString` and `CFBundleVersion` from `Cargo.toml`, `LSUIElement` true (no Dock icon), `LSMinimumSystemVersion` 11.0 (the arm64 target's floor).
- `Contents/MacOS/brew-manager`.
- Signed ad hoc (`codesign --force --sign -`); `codesign --verify --strict` must pass.

`cargo xtask install` bundles; runs `launchctl bootout` on the agent if it is loaded; replaces `~/Applications/Brew Manager.app`; writes `~/Library/LaunchAgents/io.github.tomlin256.brew-manager.plist`; and runs `launchctl bootstrap gui/<uid>` on it (decision 5). The agent: `ProgramArguments` the binary inside the installed app; `RunAtLoad` true; `KeepAlive` `{SuccessfulExit = false}`, so Quit stays quit until the next login and a crash restarts it; `ProcessType` Interactive; `LimitLoadToSessionType` Aqua; stderr to `~/Library/Logs/brew-manager.log`. `uninstall` undoes each step and passes over what is already gone. macOS shows its one-time "Background Items Added" notice.

## Steps

Each step ends with a checkpoint commit by explicit paths (`feat(#1): …`) once the gate is green, then a push (never force). The gate: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. No test runs a `brew` command that changes the install; the one test that runs the real `brew` sets `HOMEBREW_NO_AUTO_UPDATE=1`.

### Step 1: workspace, toolchain, gate, CI

Work: a Cargo workspace with the `brew-manager` package (lib and bin); `xtask` and its `.cargo/config.toml` alias come with their first task in step 6; `rust-toolchain.toml` pins 1.96.0 with clippy and rustfmt; edition 2024; workspace lints deny `unsafe_code` (allowed in `src/app/` and `src/sys.rs` only) and clippy's `undocumented_unsafe_blocks`; banners; `main.rs` with `--help` and `--version`; `.github/workflows/ci.yml` runs the gate on `macos-latest` (decision 7), each `uses:` pinned to a tag whose `action.yml` runs on a supported Node; CLAUDE.md gains the gate, and that a crate is added only with your go-ahead.

Tests (`tests/cli.rs`): `--version` prints the `Cargo.toml` version; `--help` lists every flag; an unknown flag exits 2 naming it.

Done: gate green on the Mac; the CI run is read in passing.

### Step 2: find, run and parse brew

Work: `brew.rs`, `config.rs` and `sys.rs`. `tests/fixtures/fake-brew`, a POSIX sh stand-in: it prints the file named by `FAKE_BREW_JSON`, writes `FAKE_BREW_STDERR` to stderr and exits with `FAKE_BREW_EXIT`; with `FAKE_BREW_BLOCK` set it starts a child, writes both pids to a FIFO and blocks. JSON fixtures: this Mac's output from the probe, empty lists, a pinned formula, two installed versions, a cask with a comma build, an unknown extra field, an entry without `current_version`, text that is not JSON.

Tests:
- parse: each fixture gives the expected packages; the installed version is the last listed; an unknown field is ignored; a missing field fails naming it; non-JSON fails with serde's line and column.
- run, with the stand-in as a real process: exit 0 parses; exit 1 fails with the status and stderr's last lines; non-JSON stdout fails; a brew path that does not exist fails naming it. Cancelling a blocked run sends SIGTERM to the group and returns once brew has exited and stdout and stderr have closed; the stand-in's child holds both, so the return proves the child is gone too. A stand-in that ignores SIGTERM ends at the SIGKILL step. The FIFO tells the test the run has started, and the test calls the SIGKILL step itself, so nothing sleeps or polls.
- find: `brew_path` wins; else the first existing of the two prefixes (the list is a parameter); neither gives the error naming both paths and the config key.
- config: no file gives the defaults; a wrong type, an interval of 0 or 25, a relative `brew_path`, an unknown key, and a TOML syntax error each fail naming the file and the key.
- real brew: `/opt/homebrew/bin/brew outdated --json=v2` under `HOMEBREW_NO_AUTO_UPDATE=1` exits 0 and parses; where that brew is missing the test fails naming the path.

Done: gate green.

### Step 3: schedule, status and menu model

Work: `schedule.rs`, `status.rs`, `menu_model.rs`; `--check-once` in `main.rs`.

Tests:
- schedule, with explicit times and no clock: the start checks at once; not due at the interval less 1 s, due at the interval; a check started before a 9 h sleep is due at the first look after it; a clock moved back makes a check due; failures retry at 1, 2, 4 … min, capped at the interval, and a success resets the backoff; Check Now during a check gives no second check; events at t and t + 20 s give one check, at t + 50 s; events during a check give one check after it, after the quiet time; the next deadline is the nearest of the schedule, the backoff and the quiet timer, and never more than 60 s away.
- icon: each row of the state table; only pinned packages outdated gives no `!`.
- menu: the header's number leaves out pinned packages, and a submenu's title counts them; each submenu lists every package of its kind by name, with "(pinned)" where pinned and a cask's version cut at its comma; no submenu for a kind with none; "Checked 10:31" through an injected formatter, which is asked for the date as well when the check was on an earlier day; "Checking…" while a check runs; a failure keeps the last good lists under "Last good check 10:31", and a failure before any good check has no second line; Check Now with ⌘R and Quit with ⌘Q.
- CLI (`tests/cli.rs`, the real binary with `--brew` the stand-in and `--config` a temporary file): nothing outdated prints "Up to date" and exits 0; outdated prints the header and every row and exits 0; a failing brew prints "Check failed: …" and exits 1; a bad config exits 1 naming the key.

Done: gate green; `cargo run -- --check-once` prints this Mac's list.

### Step 4: the menu bar app

Work: `src/app/`: accessory policy, the status item, `NSMenu` rendering with auto-enable off, the target class (`define_class!`) for Check Now and Quit, the icon and the text beside it. `worker.rs`: the thread waits on its channel until the state machine's next deadline, runs checks, and hands each `Status` to the main queue through `dispatch2`, where the menu and icon are rendered again. CLAUDE.md gains the AppKit boundary: only `src/app/` touches AppKit, and `unsafe` lives only there and in `src/sys.rs`.

Tests:
- `tests/appkit_menu.rs` (main thread): a model rendered into a real `NSMenu` gives the titles, separators, submenus, enabled flags and key equivalents in order; rendering a shorter model after a longer one leaves no stale item; each SF Symbol the model names resolves to an image set as a template.
- worker (a real thread and the stand-in brew; the test sends the ticks): a due tick gives one check and one `Status`; Check Now gives a check; a failing brew gives a `Status` carrying the failure; dropping the channel ends the thread, which joins. Blocking receives only.

Done: gate green. `cargo run` shows the icon with `!` and this Mac's list; Check Now shows "Checking…" and then a new time; Quit exits. You check it by eye.

### Step 5: watch Homebrew

Work: `watch.rs`: the prefix from the brew path; recursive FSEvents through `notify` on whichever of `<prefix>/Cellar`, `<prefix>/Caskroom` and `<prefix>/var/homebrew` exist, found again after each check, filtered to the first two and `var/homebrew/pinned`; each event, and each overflow, reaches the worker as Homebrew changed.

Tests:
- prefix: `/opt/homebrew/bin/brew` gives `/opt/homebrew`; a brew reached through a symlinked directory gives the real path above it.
- filter: `Cellar/wget/1.25.0/bin/wget`, `Caskroom/firefox/134.0`, `var/homebrew/pinned` (made by a first pin) and `var/homebrew/pinned/wget` pass; `var/homebrew/locks/update` and `Library/Taps/x` do not; an overflow counts.
- real FSEvents on a temporary directory laid out as a prefix (under `/var`, which is `/private/var`, so the real-path rule is exercised): a file made under `var/homebrew/locks/` and then one under `Cellar/` deliver the `Cellar/` event first. FSEvents keeps order, so this proves the filter with a blocking receive and no timeout. With no `Caskroom/` at start the others are watched; once `Caskroom/` is made and the paths are found again, a file made under it is delivered.
- worker: a Homebrew-changed event and then the quiet time (ticks sent by the test) give one check.

Done: gate green. Needs your go-ahead, since it changes your install: `brew pin <formula>` then `brew unpin <formula>`; the row gains and then loses "(pinned)", each within about 30 s.

### Step 6: bundle, install, start at login

Work: `xtask`: `bundle`, `install` and `uninstall`, each built as a list of file writes and commands, then run.

Tests (`xtask`):
- Info.plist and the agent's plist, built from the Cargo metadata and parsed back with `plist`: every key above.
- a bundle assembled in a temporary directory around a stand-in binary: the tree is exactly `Contents/Info.plist` and `Contents/MacOS/brew-manager`, and the real `codesign --verify --strict` passes on it.
- the lists for a first install, for a reinstall over a loaded agent (bootout first), and for an uninstall with nothing installed (no error).

Done: gate green. After `cargo xtask install` the app is in `~/Applications` and the icon appears; `launchctl print gui/<uid>/io.github.tomlin256.brew-manager` shows it running; after a `kill -9` of its pid launchd starts it again; after Quit it stays quit; a second `cargo xtask install` replaces it cleanly; `cargo xtask uninstall` removes the app and the agent, and a last `install` puts them back. That it starts at your next login is yours to see.

### Step 7: notifications

Work: first a probe: an ad hoc signed bundle asks `UNUserNotificationCenter` for permission on macOS 27 and posts a test notification. If macOS allows it, `src/app/` posts through it. If macOS refuses ad hoc bundles, notifications go through `osascript -e 'display notification …'` (shown as from Script Editor) and the Outcome says so. Then `alerts.rs` and `notify` in the config.

Tests:
- alerts: three outdated packages on the first check are all new; the same three again, none; one at a newer version, that one; a package upgraded and then outdated again at a newer version, that one; a pinned package, never; the text for 1, 3 and 76 packages ("… and 73 more").
- `state.json`: round trip; missing reads as empty; a pair no longer outdated is dropped at the next good check, and a failed check drops nothing; corrupt fails naming the file, the menu shows the error, and nothing is posted until it is fixed or removed; a failed rename leaves the old file whole.
- `notify = false`: nothing is posted. No bundle identifier: nothing is posted, and the log says notifications are off.

Done: gate green. The installed app posts one notification for the current list, none at the next check, and none after a restart.

### Step 8: docs and close

1. `README.md`: what it does, install and uninstall, starting it again after Quit (`launchctl kickstart gui/$(id -u)/io.github.tomlin256.brew-manager`), the config keys, what it runs (`brew outdated --json=v2`) and that it never upgrades.
2. `CLAUDE.md`: the gate (step 1) and the AppKit boundary (step 4) still hold, and it holds nothing the code already carries.
3. Declaration comments say what the code does now. Fill in Outcome, post the closing comment, close #1 by hand.

Done: docs pushed; #1 closed.

## Self-review

| Risk | Answer | Cost |
|---|---|---|
| A check hangs on a stalled network | SIGTERM to the process group at 5 min, SIGKILL 10 s later; `?` with "timed out"; retry with backoff | none |
| A check runs during your `brew upgrade` | the check only reads; a package caught mid-upgrade is put right by the Homebrew-changed check about 30 s after the upgrade ends | one extra check |
| The once-a-day `brew update --auto-update` inside a check meets your own `brew update` | Homebrew's update lock: the second stops with "already running" and the command that triggered it carries on | rare, seconds |
| That self-update writes under `Cellar/` or `Caskroom/` (a migration) | one Homebrew-changed check, which finds the update done: no loop | about 1 s |
| Homebrew changes `--json=v2` | a missing field fails the check naming it (`?`); the probe's output is a fixture | a fix then |
| objc2 changes API between minor versions | versions pinned by `Cargo.lock`; an upgrade is a deliberate change | none now |
| `unsafe` misuse | `unsafe` denied outside `src/app/` and `src/sys.rs` (`killpg`); each block carries `// SAFETY:` | none |
| AppKit touched off the main thread | objc2 marks AppKit types main-thread-only: without a `MainThreadMarker` the code does not compile | none |
| macOS refuses notifications from an ad hoc bundle | probed first in step 7; `osascript` fallback; decision 6 | step 7's scope |
| A check runs before the network is up: the first at login, or one due at a wake | `?`, then retries at 1, 2, 4 … min | a `?` for about a minute |
| A service writing under `<prefix>/var/` (a database) | only `Cellar/`, `Caskroom/` and `var/homebrew/` are watched, not the whole prefix | none |
| `UNUserNotificationCenter` raises in a process with no bundle (`cargo run`) | posts only with a bundle identifier; else logs that notifications are off | none |
| launchd's bare `PATH` | brew by absolute path; probed under `env -i` | none |
| 76 outdated packages make a tall menu | one submenu per kind | none |
| Each check downloads the API data | 6 h interval: about 17 MB a day; decision 3 | bandwidth |

Assumptions:

- Homebrew lives at `/opt/homebrew` or `/usr/local`, or `brew_path` says where.
- One user: the agent, config and state are per user.
- You upgrade by hand; the app only reports.

Not in this plan: upgrading from the menu, a settings window, an in-app "Launch at Login" toggle, Developer ID signing and notarization, Intel or older macOS testing.

## Decisions for you

1. Stack: Rust with `objc2` (native AppKit, SF Symbols). Alternatives: `tray-icon`/`muda` (safe API, our own bitmap icons) or Swift.
2. Run `brew outdated --json=v2` under Homebrew's own update rules: fresh API data at every check, plus Homebrew's once-a-day self-update, which also keeps any tap you add later fresh. Alternative: `HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_FORCE_API_AUTO_UPDATE=1`: API data only, Homebrew never updates itself from the app, and a third-party tap (none today) goes stale until you run brew.
3. Check every 6 h: about 17 MB a day at 4.3 MB a check. Alternatives: 3 h (about 34 MB a day) or 1 h (about 103 MB a day). The config changes it either way.
4. Icon: SF Symbol `shippingbox`, filled and with `!` beside it when updates exist, `?` after a failed check. Alternatives: `mug`, or the count in place of `!`.
5. Start at login through a LaunchAgent written by `cargo xtask install`: works with ad hoc signing and restarts after a crash. Alternative: `SMAppService` with a "Launch at Login" menu item (not probed with an ad hoc signature).
6. Notifications (step 7) for newly outdated packages. Alternative: drop step 7; the `!` is the only alert.
7. CI on GitHub's `macos-latest`, running the full gate on each push (the AppKit test needs macOS); macOS minutes cost more than Linux minutes on a private repo. Alternatives: Linux CI for the pure modules only, or no CI and the Mac's gate alone.
8. Names: "Brew Manager", bundle id `io.github.tomlin256.brew-manager`, config and state in `~/Library/Application Support/brew-manager/`.

## Outcome

Filled in as the steps land.

| Step | Commit | Deviation from the plan above |
|---|---|---|
| 1 | `feat(#1): workspace, toolchain, gate and CI` | `xtask` and its alias move to step 6: in step 1 it would have had no task. The gate formats with `cargo fmt --all --check`, which also covers `xtask` once it joins the workspace. CI caches the Cargo registry and `target/` with `actions/cache@v6`; `actions/checkout@v7`; both run on Node 24. `rustup toolchain install` updated rustup itself from 1.29.0 to 1.29.3 on the Mac |
| 2 | `feat(#1): find, run and parse brew` | `sys.rs` also wraps `waitid` with `WNOWAIT`: brew is left unreaped until its pipes close, so no signal can reach a reused process group id. After SIGKILL the run waits 10 s more for the pipes, then stops waiting ("timed out", no exit status). `Timeouts` has three stages (`run`, `after_term`, `after_kill`) so tests drive each with zero durations against a stand-in that never exits on its own. stdout is capped at 64 MiB and the last 64 KiB of stderr kept. An empty `installed_versions` fails naming the package. The stand-in also logs its runs (`FAKE_BREW_LOG`), can start its child outside brew's group (`FAKE_BREW_ESCAPE`), and in block mode writes any early failure to the FIFO, so a test reading it never hangs |
| 3 | `feat(#1): schedule, status, menu model and --check-once` | A failure's further lines (brew's last stderr lines) show under the header, and lines over 80 characters wrap at spaces: clipping cut the key and the allowed range off a config error. Submenu rows are sorted by name. `src/app/time.rs` (Foundation's `NSDateFormatter` and current calendar, so `objc2` and `objc2-foundation` join now) and `worker::check` (read the config, find brew, run it) land here, since `--check-once` needs them. `--brew` must be absolute, as `brew_path` must. Done check: `HOMEBREW_NO_AUTO_UPDATE=1 cargo run -- --check-once` printed this Mac's 76 packages |
| 4 | `feat(#1): the menu bar app` | The worker runs each check on its own thread; each input carries the wall clock time it was sent at, so a press or a Homebrew change during a check counts from when it happened. Tests run the thread on an input clock (`Clock::Inputs`): it acts only on inputs, and a test drops the sender and joins the thread before reading every status, so nothing waits on a timer. The worker tests also cover retries at 1 then 2 min, the config's interval, a bad config, and Check Now during a check. The worker logs one line per check to stderr (UTC time, trigger, result), which the agent's log will hold. Quit sends SIGTERM to a running check's process group before the app terminates. Done check: the app started from the shell (with `HOMEBREW_NO_AUTO_UPDATE=1`) and logged its first check, 76 outdated; you saw the installed app's `!`, and your Check Now from its menu ran a check (15:08:36Z); Quit is under step 6 |
| 5 | `feat(#1): watch Homebrew` | The watch lives in the app, not the worker: the worker tells its observer about each finished check (`Observer::checked`, with the brew it ran, which `Outcome` now carries), and the app's observer keeps a `watch::Follower` on that brew's prefix. A watch inside the worker would hold a sender of the worker's own channel, which then would never close. `notify` 9 reports paths under the folder it was asked to watch, so the filter would match an unresolved prefix too; the prefix is resolved anyway, as Homebrew resolves it. The log gets "watching <prefix>: <folders>" when the folders watched change, and any error the watch reports, but not each change: an upgrade changes thousands of files. Tests add a first pin (`pinned/` made, then a symlink in it) delivered through `var/homebrew/`, the follower moving with the brew, and the worker telling its observer the brew each check ran. Mutants, each FSEvents test run alone under a 20 s watchdog: the filter widened to all of `var/homebrew/` fails the lock test; only `Cellar/` watched hangs the pin and Caskroom tests; non-recursive watches hang the pin test; a follower that sends nothing hangs its test; no symlink resolution fails every test at its layout check. The FSEvents tests passed 20 runs in a row. Done check: the app logged "watching /opt/homebrew: Cellar, Caskroom, var/homebrew" after its first check and ran no check of its own making in 75 s; with your go-ahead, `brew pin tmux` (with `HOMEBREW_NO_AUTO_UPDATE=1`) gave a check 31 s later that found 1 of the 76 pinned, and `brew unpin tmux` one 31 s later that found none |
| 6 | `feat(#1): bundle, install, start at login` | `launchctl bootout` returns before launchd lets the agent go: the first reinstall's `bootstrap` failed with error 5 and left the agent unloaded. A `bootout` is now followed by a wait (`Step::AwaitUnloaded`) until `launchctl print` finds no service (exit 113), asking every 100 ms for at most 30 s, launchd's own 20 s `ExitTimeOut` and some to spare; the wait's pause is passed in, so its tests do not sleep. Info.plist also carries `CFBundlePackageType` (`APPL`) and `CFBundleInfoDictionaryVersion` (`6.0`). Signing adds `Contents/_CodeSignature/CodeResources`, so the test checks the two files before signing and the three after, that `codesign -dv` reports the bundle id and an ad hoc signature, and that a tampered Info.plist fails `--verify --strict`. The version moves to `[workspace.package]`, which the app and `xtask` share, and `xtask` writes its own `CARGO_PKG_VERSION` into Info.plist. The build is `cargo build --release --locked`; `CARGO_TARGET_DIR` is followed. Tests that run programs (`codesign`, `true`, `false`) are in `xtask/tests/bundle.rs`. Done check: after `cargo xtask install` launchd ran the app from `~/Applications` and its first check, under launchd's `PATH`, logged 76 outdated; after `kill -9` launchd started it again within about 2 s (`runs = 2`, last terminating signal `Killed: 9`); with the wait, three reinstalls over the loaded agent ran clean; `uninstall` removed the agent and the app, a second found nothing to do, and a last `install` put both back. After your Quit launchd left the agent stopped (`last exit code = 0`, no new run) until a `launchctl kickstart`, and after the Mac restarted (15:07:46Z) launchd started the app at login, which logged its first check at 15:08:22Z |
| 7 | `feat(#1): notifications` | The probe, a Swift app in an ad hoc signed bundle with this app's Info.plist, run as launchd runs the app: the authorization was "not determined", and the request went to the user as a prompt rather than failing, so macOS did not refuse the ad hoc bundle and the app posts through `UNUserNotificationCenter`; no `osascript` fallback. No answer came within the probe's 180 s, and by 14:44 the status read "denied": the installed app's request came back "Notifications are not allowed for this application". Whether that was a click on Don't Allow is for you to say; a post reaching the screen waits on Allow in System Settings > Notifications > Brew Manager. The app asks macOS again as each check starts (macOS prompts only the first time), so a change in System Settings applies to that check, and when the answer turns to yes a check runs at once; the log gets a line when the answer changes. A state file that cannot be read or written fails the check, so the menu names it, as a bad config does. A reported package carries its kind as well as its name and version, so a formula and a cask of one name are two. Each notification has the identifier `outdated` and replaces the last. While notifications are off (no bundle, not allowed, or `notify = false`) the state file is not touched, so a later run still reports those packages. `objc2-user-notifications` is built with only the features the app uses, which leaves out CoreLocation. Done check: after your Allow, the app's first check (15:29:28Z) posted one notification, which macOS presented as a banner (`usernoted` logged one request, `outdated`, from the app), and wrote 76 records to `state.json`; the checks after `brew pin`, after `brew unpin` and after a restart posted none and left `state.json` as it was (same inode and mtime) |
| 8 | `fix(#1): a check of its own for alerts allowed after a check's alerts`, `docs(#1): README and the plan's outcome`, `fix(#1): unpinning a package does not report it again`, `docs(#1): the Done checks' results` | The comment pass found a race in step 7: a check's end was taken after its alerts were decided, so notifications allowed between the two (a preemption is enough) counted as known to that check, and the list waited for the next one, up to the interval. The end is now taken first, and an allow reaches the worker as its own input, `Input::AlertsAllowed`, which starts a check unless a check knew: the running one, or the last one if it ended strictly after the allow. `SystemTime` here has 1 µs resolution (98,288 of 100,000 back-to-back reads were equal), so a tie cannot say which came first and starts a check, where a Check Now press at the same instant is answered, as the input-clock tests need. Cost: one more `brew outdated` on such a tie; at login the answer comes during the first check and adds none. Tests added: five in `schedule.rs`; in `tests/worker.rs` an allow as a check ends, one before, and an unchanged list leaving `state.json` alone (same inode); and `tests/cli.rs` runs the bare app and reads that notifications are off, which step 7's test list asked for. Mutants for steps 7 and 8, each test run alone under a 30 s watchdog, control green: a tie counted as known, start not clearing the flag (hangs the worker test), the flag never read, the allow handled as a press, an answer logged twice, pinned packages reported, the kind left out of the key, the state saved when unchanged, `notify` ignored, an empty notification, a state error not failing the check, "and 0 more", the temporary file kept after a failed rename, a missing state as an error, and an observer that cannot post still recording, each fail the tests named for them. The running check first counted as not knowing; its mutant survived, which showed the rule backwards, and it was put right before this commit. The end taken after the alerts again survives: the input clock the worker tests use makes a check take no time, so the order is not observable there; its comment carries it. `README.md` covers what the app shows, when it checks, what it runs, notifications, install, `launchctl kickstart` after Quit (run on the running agent: exit 0, same pid), uninstall, the config, its files, `--check-once` and the gate. `CLAUDE.md` still holds (the gate, the AppKit boundary) and repeats nothing the code carries: unchanged. Reading the code for step 5's Done check showed that a good check dropped a pinned package from `state.json`, so unpinning a package already reported reported it again, against the design's "not reported before". `next_state` now keeps a pinned package's record when the state already holds it at the package's current version, and drops every other record. Tests added: three in `alerts.rs` (reported, pinned, then unpinned: not new; pinned before it was reported: new when unpinned; moved to a new version while pinned: new when unpinned) and one in `tests/worker.rs` (posted once across report, pin and unpin, through a new fixture with wget unpinned). Mutants, each test run alone under a 30 s watchdog, control green: pinned records dropped fails the first `alerts.rs` test and the worker test; every pinned package recorded fails the other two, `a_pinned_package_is_never_new` and `new_packages_are_posted_once`; the worker passing no state fails the worker test; a record kept by name alone fails the version test. The installed app runs `f6e192a`. The Done checks that needed you have run, and their results are under steps 4 to 7 |
