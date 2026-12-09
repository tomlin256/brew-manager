# Open Log: the app's log from its menu

Closes [#5](https://github.com/tomlin256/brew-manager/issues/5).

Status: done 2026-12-09: approved 2026-12-09 with decisions 1 to 3 as recommended, and every step has landed. Deviations, and what the Done check shows, are under Outcome.

## Goal

What the app has been up to, and any errors, are in its log, `~/Library/Logs/brew-manager.log`: a line for each check, with why it failed if it did, and for each `brew upgrade` run, dry-runs included. Open Log puts it in front of you.

- Open Log (⌘L) in the menu opens the log in Console, or in the app you chose for `.log` files (decision 1).
- The menu has it while the app logs to that file: when its LaunchAgent, Finder, `open` or Login Items start it, not when it runs from a terminal (decision 2).
- A log removed or moved while the app runs is made again, so Open Log shows the app's lines since (decision 3).
- When the log cannot be opened, an alert says why.

## What the probe found

All on 2026-12-09, on this Mac (macOS 27.2.1, arm64).

| Item | Fact |
|---|---|
| The app for `.log` | Console, `/System/Applications/Utilities/Console.app`, for the type `com.apple.log` (`NSWorkspace URLForApplicationToOpenURL:` on the real log). For a path with nothing there it names no app. Not probed, as it would open Console on your screen: whether Console follows the file as it grows |
| AppKit | with the default features the app builds with, `objc2-app-kit` 0.3.2 has `NSWorkspace` and `NSAlert`, and `objc2-foundation` 0.3.2 has `NSURL`; `openURL:`, `fileURLWithPath:` and `runModal` are safe methods. No crate to add |
| The log here | 65 lines, 4.6 KB, from 2026-12-05 to today. A failed check, dry-run or upgrade is logged with its reason, on one line |
| Where the log goes | under the agent, to the file launchd opens (`StandardErrorPath`); from Finder, `open` or Login Items, to the file the app opens itself (#2); from a terminal or with stderr on a pipe, there, and no file is made |
| A log removed or moved | each line is an `eprintln!` to stderr, a descriptor on the file, so a log removed or moved while the app runs takes the app's lines until it restarts, and nothing makes the path again |
| Places that log | 8 `eprintln!`s: 3 in `src/worker.rs`, 1 in `src/watch.rs`, 3 in `src/app/mod.rs`, 1 in `src/app/notifications.rs` |
| `eprintln!` | panics when the write fails with anything but EBADF (std 1.96, `print_to`), as on a full disk: the thread that logs ends. Pre-existing, and outside this plan: #10 |
| libtest | captures `eprintln!`, not writes to `io::stderr()`: log lines written another way would show in the gate's output |

## Design

### The menu

```text
…
Upgrade…                    ⌘U
Check Now                   ⌘R
Open Log                    ⌘L   only while the app logs to its log file
Quit Brew Manager           ⌘Q
```

Open Log is enabled in every state, a failed check included. Choosing it makes the log again if need be (below), then opens it with the app macOS opens `.log` files with, which comes to the front. If the log cannot be made again, or macOS does not open it, an alert says so: "Brew Manager cannot open its log", then the log's path and what failed, such as "Is a directory (os error 21)" or "no app opened it", with OK. The app comes to the front for the alert, as it does for the Upgrade window.

### Which log the app writes

At start the app sends stderr to the log when stderr is the null device, as now. Then, if stderr is the log file (the same device and inode as `~/Library/Logs/brew-manager.log`, a symlink there followed), it records the path: its menu then has Open Log, and it keeps the log at that path. Otherwise, as when it runs from a terminal, with stderr on a pipe, or after the log failed to open, it records nothing, and its menu has no Open Log.

### The log made again

Every log line goes through `log_file::write`, in place of the 8 `eprintln!`s; each line reads as it does now. With a path recorded, `write` first checks that stderr is still the file at that path. If not, as after the log was removed, moved or replaced, it opens the path for appending (made, with its folder, if need be), points stderr at it (`dup2`), and writes there "<time> log file made again: the one before was removed or moved". Then it writes the line with `eprintln!`, which libtest captures. It holds stderr's lock throughout, so no line is split between two files and two threads never make the log again at once. If the log cannot be made again, stderr stays where it was. With no path recorded, `write` is `eprintln!`. Open Log makes the log again the same way before it opens it.

### Tests open nothing

No test calls `NSWorkspace`. The menu's target takes what Open Log does as a closure, as the Upgrade window takes what Quit does, and the AppKit test passes one that counts its calls. `log_file`'s functions take the descriptor to point, the time and the opener, so their tests use temporary files and a stand-in opener, never the test's own stderr or Console.

### Code

| Path | Change |
|---|---|
| `src/log_file.rs` | `start` (the redirect, then the record), `is_file_at`, `reopen_if_moved`, `write`, `show` (made again, then the opener) |
| `src/worker.rs`, `src/watch.rs`, `src/app/notifications.rs` | log lines through `log_file::write` |
| `src/menu_model.rs` | `Action::OpenLog`; `Log` (`File`, `Elsewhere`), which `entries` takes; Open Log ⌘L before Quit |
| `src/app/menu.rs` | `openLog:` on the target, which runs the closure it is given; `open_in_app` (`NSWorkspace openURL:`); `log_alert` |
| `src/app/mod.rs` | `run` takes the recorded path; `Ui` gives the model its `Log`; Open Log's closure; log lines through `log_file::write`; `activate`, shared with the window |
| `src/app/window.rs` | `show` calls `activate` |
| `src/main.rs` | `log_file::start` in place of `redirect_if_null`, its record to `app::run`; `--check-once` passes `Log::Elsewhere` |
| `tests/appkit_menu.rs`, `tests/cli.rs` | as under Steps |
| `README.md`, `CLAUDE.md` | Open Log; the log made again; log lines through `log_file::write`; no test opens a file in another app |

## Steps

Each step ends with a checkpoint commit by explicit paths (`feat(#5): …`, `docs(#5): …`) once the gate is green, then a push (never force). The gate: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. Each step's tests are checked with hand-made mutants in a scratch copy, each test run alone under a watchdog; the Outcome lists them.

### Step 1: the log made again

Work: `is_file_at`, `reopen_if_moved`, `write` and `start` in `src/log_file.rs`; the 8 places that log call `write`; `main` calls `start`.

Tests:
- `log_file` unit: `is_file_at` is true for a file open on the path, directly or through a symlink, and false for another file, a pipe, a path with nothing there, and the file after it was removed or moved.
- `log_file` unit: `reopen_if_moved`, with a temporary file standing in for stderr. On the file at the path, it returns false and writes nothing. After the file was removed, it makes it again, holding the made-again line with the given time, and a write through the stand-in lands after that line. After the file was moved, the moved file keeps its lines and gets no more. With the folder removed too, it makes the folder. With a folder at the path, it fails with the error, and writes through the stand-in still reach the file it was on.
- `tests/cli.rs`: the app started with stderr on the null device writes no made-again line before the line of note, as its log, a FIFO, is the file at the path throughout.

Done: gate green.

### Step 2: Open Log

Work: `Action::OpenLog`, `Log` and the item; the target's `openLog:` and its closure; `open_in_app`, `log_alert` and `activate`; `log_file::show`; `app::run` takes the record from `main`.

Tests:
- `menu_model` unit: with `Log::File`, Open Log comes after Check Now and before Quit, enabled, with ⌘L and `Action::OpenLog`, before any check, up to date, after a failed check and during an upgrade. With `Log::Elsewhere` it is not there, and every other entry is as with `Log::File`. The menus the tests list whole gain it; `to_text` leaves it out, as it does every action.
- `log_file` unit: `show`. With the log in place, the opener gets its path and the result is Ok. With the log removed, it is made again before the opener runs. An opener that fails gives "<path>: no app opened it". A log that cannot be made again gives "<path>: <error>", and the opener does not run.
- `tests/appkit_menu.rs`: the rendered menu has Open Log, with key `l`, the action `openLog:` and the target; performing it runs the target's closure once and sends the worker nothing; `log_alert` has the message, the reason as its informative text, and one button, OK.

Done: gate green.

### Step 3: docs, and the Done check

Work:
- `README.md`: What it shows: Open Log. Files: the log is made again if it is removed or moved while the app runs, and Open Log opens it; run from a terminal, the app logs there and its menu has no Open Log.
- `CLAUDE.md`: log lines go through `log_file::write`, never `eprintln!`; no test opens a file in another app (`NSWorkspace`), which would open it on the Mac running the gate.
- Declaration comments say what the code does now.

Done check, with the gate green:
1. `cargo xtask install`: the new app replaces the installed one, and its agent restarts it.
2. You: choose Open Log; Console shows the log. Then choose Check Now: I record whether Console shows the check's line without being opened again, and the README says what it does.
3. I move the log aside, to `~/Library/Logs/brew-manager.log.before-5`; you choose Check Now. The log is there again: the made-again line, then the check's. The moved file has gained no line; it stays for you to remove.
4. I remove the log and make a folder at its path; you choose Open Log: the alert names the path and "Is a directory (os error 21)". I remove the folder; you choose Open Log: Console shows the log, made again.
5. You: `cargo run --release` from a terminal; its menu has no Open Log. Quit it.

Then the Outcome, the closing comment on #5, and #5 closed by hand.

## Self-review

| Risk | Answer | Cost |
|---|---|---|
| A test opens Console on your Mac | no test calls `NSWorkspace`: Open Log's opener is a closure, a counter in tests; CLAUDE.md says so | none |
| A line split between two files, or the log made again twice at once | `write` and Open Log hold stderr's lock while they make it again | none |
| The check before each line | an `fstat` and a `stat` per line; a check writes one or two lines | none to measure |
| Console does not follow the file as it grows | the Done check shows what it does, and the README says so | choosing Open Log again |
| The alert is modal | it shows only when the log cannot be opened; the worker goes on, and the main queue still runs while it shows | none |
| Open Log during an upgrade | Console opens; the upgrade and its window carry on | none |
| The log cannot be made: its folder cannot be made, or a folder is at its path | the alert names the path and the error; lines go to the file stderr was on | lines unseen until it is fixed |
| A log line that cannot be written panics its thread | pre-existing, #10; `write` keeps `eprintln!`, so libtest still captures lines | as now |
| Two copies run (#9) | each makes the log again at its next line, then both write to it | none |
| `start` records nothing when it should, or `write` never makes the log again | no automated test sees the real app's stderr; the Done check does | a check by hand |
| The log grows without end | as now: a line per check and per brew run | about 0.5 MB a year |

Assumptions:
- Console opens `.log` files on a stock Mac, as here.
- The main queue runs while an app-modal alert shows: it is served in the common run loop modes, which hold the modal panel mode.

Not in this plan: #3, editing the config from the menu, which can open `config.toml` the same way; a log window in the app; rotating the log; #10; a release (v0.2.0, #2, carries this if it lands first).

## Decisions for you

1. Open Log opens the log in the app macOS opens `.log` files with: Console, unless you chose another. Alternatives: always Console, whatever you chose; Show Log in Finder, which selects the file there.
2. Started from a terminal or with stderr on a pipe, the app logs there, and its menu has no Open Log. Alternative: Open Log there too, disabled.
3. Every log line, and Open Log, makes the log again when it was removed or moved: the 8 places that log go through `log_file::write`. Alternative: only Open Log makes it again; lines written since the removal go to the removed file until the app restarts.

## Outcome

Filled in as the steps land.

| Step | Commit | Deviation from the plan above |
|---|---|---|
| 1 | `feat(#5): make the log again when it is removed or moved` | `is_file_at` compares device and inode, a symlink at the path followed: nothing at the path is false, and any other failure to look there is the error, so `reopen_if_moved` returns it and makes nothing. `reopen_if_moved` writes the made-again line through the new file before it points stderr there, so a log it cannot write leaves stderr where it was. `start` records the path in a `OnceLock`, which `write` reads. Added: `clippy::print_stderr` is denied in the library and allowed only on `log_file::write`, so a log line printed any other way fails the gate, and CLAUDE.md need not say so (step 3). Added: `tests/cli.rs` `a_log_replaced_while_the_app_runs_is_made_again`. While the first check waits in the stand-in brew, the test replaces the log, a FIFO, with another, interrupts the stand-in, and reads the check's line from the log made again, after the made-again line, and no line of note from the log before. So the gate checks `start` and `write` too, not only the Done check. `first_line_of_note` also stops at a made-again line, which is how the null-device test checks there is none. Mutants, each test run alone under a 60 s watchdog, control green, all 13 killed: the inode ignored (also the folder test, as the folder is on the same device); nothing at the path taken for the log; another failure taken for not the log; the log always made again (also both FIFO tests); no made-again line; the line stamped with the time now; stderr not pointed at the new log; its folder not made; `write` not making it again; `start` recording nothing; `start` recording whatever stderr is (the piped test); `start` not redirecting (both FIFO tests hang); the check's line through `eprintln!` (the end-to-end test, and clippy fails). Ran as no mutant: the device half of the comparison, as no test has two devices to compare. Gate green, 363 tests |
| 2 | `feat(#5): Open Log in the menu` | `log_file::show` takes `stderr` by value, a lock on it in the app, and lets go of it before the opener runs, so the worker's lines never wait for Console; its test passes a stand-in that records when it is let go of. `app::run` takes the recorded path as a second argument, and `Ui` holds the `Log` it gives the model. `menu::LOG_ALERT` holds the alert's message. The model's tests check Open Log in five states, the four planned and with updates. Mutants, each test run alone under a 60 s watchdog (the AppKit test as one run, its tests in turn), control green, all 19 killed: `show` not making the log again (also the folder test); holding `stderr` while the opener runs; ignoring a log it cannot make; ignoring an opener that fails; either error without the log's path; the opener given another path; Open Log whatever the log (the `Log::Elsewhere` test); no Open Log, or Open Log before Check Now (also the five whole-menu tests and the AppKit menu test); its key, action or enabling changed (also the AppKit menu test); `openLog:` doing nothing, or also telling the worker to check; Open Log sending `checkNow:`; the alert without the reason, with a second button, or with another message. Not under test, as no test runs the app or opens a file: `app::run` giving the menu Open Log only with a path, `open_in_app`, and `activate` before the alert; the Done check covers them. Gate green, 371 tests |
| 3 | `docs(#5): README and CLAUDE.md for Open Log` | README: Open Log in What it shows, with what Console does with new lines; the log's row in Files (made again if removed or moved, opened by Open Log, no Open Log from a terminal); Development: no test opens the log in another app. CLAUDE.md says no test opens a file in another app, and the menu's target takes Open Log as a closure. It does not say that log lines go through `log_file::write`: the lint from step 1 carries that. No declaration comment needed changing, as steps 1 and 2 rewrote those they changed. Gate green, 371 tests. Done check, 2026-12-09, with the app installed by `cargo xtask install` and run by its agent: (1) the new app replaced the old one and started. (2) Open Log, between Check Now and Quit with ⌘L, opened the log in Console, and the line of a Check Now (20:42:15Z) showed there without Open Log again; Rob: "Yes, it worked". (3) With the log moved to `brew-manager.log.before-5`, Check Now made it again: "20:44:17Z log file made again: …", then the check's line; the moved file kept its 70 lines. (4) With the log removed and a folder at its path, Open Log showed "Brew Manager cannot open its log", then the log's path and "Is a directory (os error 21)", with OK; Rob: "the alert said what you predicted". With the folder removed, Open Log made the log again (20:45:31Z), and Console showed it. (5) Run by `cargo run --release` from a terminal, the app's menu had no Open Log; it quit, and the installed app ran on. `brew-manager.log.before-5` is left for Rob to remove |
