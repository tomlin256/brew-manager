# A quit from outside the app asks first during a run

Closes [#6](https://github.com/tomlin256/brew-manager/issues/6).

Status: approved 2026-12-13 with decisions 1 to 3 as recommended; Done check 4 failed, and the amendment below, with decision 3′ as recommended, approved 2026-12-13; in progress. Deviations are under Outcome.

## Goal

Quit in the status menu, and ⌘Q through the main menu, ask "Stop the upgrade and quit?" (or "Stop the install and quit?") while a run goes on (`Packages::quit` in `src/app/window.rs`). A quit from anywhere else does not. The app has no `NSApplicationDelegate`, so AppKit gives `applicationShouldTerminate:` its default answer, and a logout, a restart, a shutdown or Quit in Activity Monitor ends the app at once. brew runs in a session of its own and outlives the app, but it loses the pipe it writes its output to, and its next write ends the run part-way.

After this plan:

- A logout, a restart, a shutdown or Quit in Activity Monitor during an upgrade or install asks the same question as the app's Quit, in the packages window, which comes to the front (decision 1). macOS waits for the answer.
- Stop and Quit stops the run, as Control-C does, and the app quits once brew has ended; a logout or restart then goes on.
- Cancel keeps the run going and the app running; macOS cancels the logout or restart.
- A run that ends before the question is answered quits the app, as Stop and Quit would have (decision 2).
- With no run, every quit is at once, as now, cancelling a running check, search or plan.

## What the probe found

All on 2026-12-13, on this Mac (macOS 27.2.1, arm64), in a probe app built in the scratchpad: an accessory app, as this one is, with no window, whose delegate logged each `applicationShouldTerminate:` and answered as each step set.

| Item | Fact |
|---|---|
| An answer of later (`NSTerminateLater`) | AppKit runs the main run loop in `NSModalPanelRunLoopMode` until the app calls `replyToApplicationShouldTerminate:`. Blocks on the main queue run meanwhile, and timers in the common modes fire; those in the default mode wait. A reply of no returns from `terminate:`, and the app goes on; yes ends it: `applicationWillTerminate:`, then exit status 0 |
| A quit event | a quit Apple Event (`kAEQuitApplication`), sent by the app to itself, reaches the delegate as `terminate:` does, and waits on a later the same way. loginwindow and Activity Monitor send this event (assumption 1) |
| `terminate:` during the wait | ends the app at once: the delegate is not asked |
| A second quit event during the wait | changes nothing: the delegate is not asked, the app goes on waiting, and after a no, it runs on |
| A reply with nothing waiting | does nothing, yes or no |
| A wait begun inside a block on the main queue | no other block on the main queue runs until the wait ends |
| SIGTERM | ends the app at once (status 143): AppKit asks nothing |
| Sudden termination | off: the bundle's `Info.plist` does not set `NSSupportsSuddenTermination`, so macOS asks the app to quit rather than killing it at logout |
| The LaunchAgent | `KeepAlive` is `SuccessfulExit = false`: after a quit, which exits 0, launchd leaves the app stopped |
| objc2-app-kit 0.3.2 | `NSApplicationDelegate` with `applicationShouldTerminate:`, a safe method to call through the protocol; `NSApplicationTerminateReply`; `setDelegate:`, which AppKit holds weakly; `replyToApplicationShouldTerminate:`. No crate to add |
| The gate | green on `main` at `408e270`: 480 tests |

Not probed: a real logout or restart, or Activity Monitor's Quit, which would end other apps or need another app to send a quit event. Done checks 4, 5 and 8 cover them.

## Design

### Who asks

AppKit asks its delegate, `applicationShouldTerminate:`, before it ends the app, whatever asked it to: loginwindow's quit event on a logout, restart or shutdown, Activity Monitor's, or the app's own `terminate:`. The app gains a delegate, `app::delegate::Delegate`, which hands the question to the packages window, `Packages::should_terminate`, as the menu's target hands it Quit:

- with no run, the running check, search or plan is cancelled, and the answer is now (`NSTerminateNow`);
- during a run, the window comes to the front with the question, unless it shows already or Stop and Quit was chosen, and the answer is later (`NSTerminateLater`): AppKit waits, and the window gives it the answer (`replyToApplicationShouldTerminate:`) when the question is answered or the run ends.

The app's own Quit still goes through `Packages::quit`, which during a run asks without AppKit, and calls `terminate:` only to quit, when no run goes on: AppKit then asks the delegate, which answers now. Nothing else calls `terminate:`. During a run it must not: while AppKit waits for the app's answer, `terminate:` ends the app at once, unasked (probe).

### The answers

| When | Then |
|---|---|
| Stop and Quit | the run's brew gets SIGINT, and nothing more of the request starts, as now; once the run ends, the app answers AppKit yes if it waits, else calls `terminate:` |
| Cancel | the question goes; if AppKit waits, the app answers no: it runs on, and macOS cancels the logout or restart |
| The run ends first | the question goes, and the app quits as after Stop and Quit (decision 2) |
| Another quit while the question shows | the window comes to the front; the question is not asked twice. A second quit event while AppKit waits does not reach the app (probe) |
| A quit after Stop and Quit, while the run ends | the window comes to the front; the app quits when the run ends |
| A quit while the chicken box shows, or a plan is asked for | no run goes on: the app quits at once, as now |

### The model

`window_model::Window` holds two more facts: whether the question shows, unanswered (`asking`), and whether AppKit waits for the app's answer (`replying`).

- `quit` (the app's Quit) and `should_terminate` (AppKit's question) return what to do, `QuitAsked`: `Now`; `Ask(question)`; or `Wait`, when the question shows or Stop and Quit was chosen. `should_terminate` records that AppKit waits when it returns `Ask` or `Wait`.
- `cancel_quit` (Cancel) returns whether to answer AppKit no; `stop_and_quit` (Stop and Quit) is as now, and ends the asking.
- `take_reply` returns whether AppKit waits for a yes, once: the window calls it as it quits, to answer yes in place of calling `terminate:`.
- `ran` takes a question still showing as Stop and Quit, so `quitting` is then true, and an install's list is not searched again.

`src/app/window.rs` acts on what the model returns, and takes down a question that shows when the run ends (`endSheet:`). The sheet's handler then gets a Cancel, which finds no question and answers nothing.

### Tests ask nothing of macOS

The window's tests hold its alerts (`Display::Hold`), as now, and count what it would do: `quit`, which calls `terminate:` in the app, and `reply`, a new closure that answers AppKit in the app. The delegate's test asks it through the `NSApplicationDelegate` protocol. No test calls `terminate:` or sends a quit event.

### Code

| Path | Change |
|---|---|
| `src/window_model.rs` | `Window`'s `asking` and `replying`; `QuitAsked` (`Now`, `Ask`, `Wait`); `quit`, `should_terminate`, `cancel_quit` and `take_reply`; `stop_and_quit` ends the asking; `ran` takes a question that shows as Stop and Quit |
| `src/app/window.rs` | `Packages::new` takes `reply`; `quit` and `should_terminate` act on `QuitAsked`; `answer_quit` answers AppKit no on Cancel; `ran` takes down a question that shows; `end`, which cancels the running check, search or plan, then answers AppKit yes if it waits, else calls `quit` |
| `src/app/delegate.rs` | new: `Delegate`, the `NSApplicationDelegate` whose `applicationShouldTerminate:` returns `Packages::should_terminate` |
| `src/app/mod.rs` | `run` passes `reply` (`replyToApplicationShouldTerminate:`) and sets the delegate; `Ui` keeps the delegate, which AppKit holds weakly |
| `tests/appkit_window.rs`, `tests/appkit_menu.rs` | as under Steps; every `Packages::new` passes `reply` |
| `README.md`, `CLAUDE.md` | as under step 3 |

## Steps

Each step ends with a checkpoint commit by explicit paths (`fix(#6): …`, `docs(#6): …`) once the gate is green, then a push (never force). The gate: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. Each step's tests are checked with hand-made mutants in a scratch copy, each test run alone under a watchdog; the Outcome lists them.

### Step 1: the model

Work: as under The model.

Tests (`window_model` unit):
- With no run, in each phase but a run (browsing, planning, the chicken box, finished): `quit` and `should_terminate` are `Now`, and `take_reply` is false.
- During an upgrade: `quit` is `Ask("Stop the upgrade and quit?")`, then `Wait` while the question shows, and `take_reply` is false. `should_terminate` is the same, and `take_reply` is then true once, then false.
- `should_terminate` while the question `quit` asked shows: `Wait`, and AppKit waits.
- Cancel: `cancel_quit` is true when AppKit waits, else false; then `quit` asks again. With no question showing, `cancel_quit` is false.
- Stop and Quit: `stop_and_quit` is as now, and then `quit` and `should_terminate` are `Wait`.
- The run ends while the question shows: `quitting` is true, and after an install `ran` returns no search. With no question and no Stop and Quit, `quitting` stays false, as now.
- An install's question: "Stop the install and quit?".
- The existing quit tests hold.

Done: gate green.

### Step 2: the delegate and the window

Work: `Packages::new`'s `reply`; `Packages::quit`, `should_terminate`, `answer_quit`, `ran` and `end`; `Delegate`; `app::run` sets it.

Tests (`tests/appkit_window.rs`, whose fixture counts `quit` and records each answer `reply` gets):
- With no run: `should_terminate` is `TerminateNow`, and neither `quit` nor `reply` runs.
- An upgrade, quit by AppKit: `TerminateLater`, the question held. Asked again: `TerminateLater`, the same question. Cancel answers no, and the upgrade's stopper is not stopped. Asked again: the question; Stop and Quit stops the upgrade and answers nothing yet; the run's end answers yes once, and `quit` does not run.
- An upgrade, quit from the menu, then by AppKit: one question. Stop and Quit, then the run's end, answers yes, and `quit` does not run.
- Stop and Quit from the menu, then AppKit: `TerminateLater` with no question; the run's end answers yes.
- The run ends while AppKit's question shows: the question is gone, and the answer is yes; a Cancel after it answers nothing. Quit from the menu instead: the run's end runs `quit` once.
- An install, quit by AppKit: "Stop the install and quit?"; Stop and Quit, then the run's end, answers yes, and sends no search.
- The delegate, made with a fixture's window and asked through `NSApplicationDelegate`'s `applicationShouldTerminate:`: `TerminateNow` with no run; `TerminateLater` during an upgrade, with the question held.
- The existing quit tests hold, and so do `tests/appkit_menu.rs`' tests of Quit and ⌘Q.

Done: gate green.

### Step 3: docs, and the Done check

Work:
- `README.md`: What it shows: Quit asks first while an upgrade or install runs, and so do a logout, a restart and Quit in Activity Monitor. The window's paragraph: Cancel keeps the run going, and macOS then cancels a logout or restart; a run that ends before the answer quits the app.
- `CLAUDE.md`, AppKit section: every quit goes through `window::Packages`, the menus' through `Packages::quit` and AppKit's through the app delegate; nothing else calls `terminate:`, as while AppKit waits for the app's answer, `terminate:` ends the app at once, unasked.
- Declaration comments say what the code does now.

Done check, with the gate green. The installed app runs a stand-in brew, `<scratchpad>/done-6/bin/brew`: a script that runs `tests/fixtures/fake-brew`, whose upgrade waits until it is stopped (`FAKE_BREW_RUN_BLOCK`), so no real upgrade runs. It lists your outdated packages and their relations as your brew lists them when the check starts (`brew outdated --json=v2` and `brew info --json=v2 --installed`, run with `HOMEBREW_NO_AUTO_UPDATE=1`), so the menu, and the record of packages already reported, stay as they are.
1. `cargo xtask install`: the new app replaces the installed one, and its agent restarts it.
2. I copy your `config.toml` aside and add `brew_path` for the stand-in; within a minute the log has a `ConfigChanged` check that ran the stand-in, and the menu lists your packages as before.
3. You: Upgrade…, tick a package, Upgrade…, then Upgrade in the chicken box: the run starts, and waits.
4. You: in Activity Monitor, choose Brew Manager, then Quit (⊗), then Quit. The window comes to the front asking "Stop the upgrade and quit?". Cancel: I check that the app runs on and the stand-in still waits.
5. You: Activity Monitor's Quit again, then Stop and Quit: the app quits once the stand-in has stopped, and the log's line for the run ends `stopped`. I start the app again (`launchctl kickstart`).
6. You: start a run, then choose Quit in the menu: the question shows. I end the stand-in's run as one that finished (its child ended): the app quits with the question unanswered (decision 2), and the log's line for the run ends `finished`. I start it again.
7. I put back your config, byte for byte; within a minute a `ConfigChanged` check runs your brew.
8. You, when you choose, after this session (a logout ends the terminal it runs in): set `brew_path` to the stand-in as in 2, start a run, and choose Log Out. The question shows. Cancel, and note what macOS says. Log Out again, then Stop and Quit: the app quits once the stand-in has stopped, and the logout goes on. Then put back the config.

Then the Outcome, the closing comment on #6, and #6 closed by hand.

## Self-review

| Risk | Answer | Cost |
|---|---|---|
| loginwindow does not send its quit event to an agent app | an accessory app checks in with LaunchServices as other apps do (assumption 1); Done check 8 shows it | if not, a logout still ends a run, as now |
| macOS gives up waiting during a logout | AppKit holds the quit event's reply until the app answers; how long loginwindow waits was not probed: Done check 8 | a logout that macOS cancels itself |
| A second `terminate:` during the wait ends the app unasked | nothing but `Packages` calls `terminate:`, and only with no run, when AppKit does not wait; CLAUDE.md says so | none |
| A second quit event while the question shows | AppKit asks nothing more (probe); the first quit's answer decides | none |
| A wait begun inside a block on the main queue | it would hold back the run's end. The app's own `terminate:` comes only with no run, and AppKit then answers at once; quit events come through the event loop, not the main queue | none |
| A run's end while AppKit waits | blocks on the main queue run during the wait (probe), so `ran` reaches the window | none |
| The question while the window is closed | it comes to the front with the question, as for the menu's Quit | none |
| Cancel just as the run ends | the main thread takes one first: Cancel first, and the app runs on (a logout is cancelled); the run's end first, and the app quits | none |
| The question taken down as the run ends | its handler gets a Cancel, which finds no question and answers nothing | none |
| The app quits after a run without showing how it ended | the log has the run's line, as after Stop and Quit now | as now |
| SIGTERM (`kill`, `launchctl bootout`) | ends the app at once, as now (probe): decision 3 | a run cut short |
| Force Quit (SIGKILL) | nothing can ask | a run cut short |
| The delegate dropped | AppKit holds it weakly; `Ui` keeps it for as long as the app runs | none |
| An alert shown from a block on the main queue | Settings…' alert for a failure the editor reports later does this, holding up the worker's news while it shows; a quit event during it is not probed. Pre-existing: #12 | as #12 says |

Assumptions:
- loginwindow (logout, restart, shutdown) and Activity Monitor send the quit event the probe sent itself. Done checks 4, 5 and 8.
- AppKit dispatches the sheet's clicks during the wait, in `NSModalPanelRunLoopMode`. Done check 4.

Not in this plan: a run that survives the app's end (brew's output to a file rather than a pipe), which Force Quit would need; a question that names the logout or restart (decision 1's alternative); #10, the other issue of this milestone; #9; #12.

## Decisions for you

1. A quit from outside asks the same question, with the same buttons, as the app's Quit: "Stop the upgrade and quit?", Stop and Quit, Cancel. Alternative: name what asked, from the quit event's reason (`kAEQuitReason`), such as "Stop the upgrade and log out?".
2. A run that ends while the question shows quits the app, as Stop and Quit would have, and so lets a logout or restart go on; the menu's Quit does the same, where today its question stays. Alternative: the question stays until answered, as it does now for the menu's Quit; a logout waits on it.
3. SIGTERM, which `kill` and `launchctl bootout` send (`cargo xtask install` and `uninstall` boot the agent out), still ends the app at once. Alternative: the app catches it and asks, as for a quit; launchd kills the app 20 s after its SIGTERM whatever the answer, so the question could not hold off a bootout.

## Amendment: Quit in Activity Monitor is SIGTERM

Done check 4 failed on 2026-12-13. What it found, from launchd, the unified log and `ps`:

| Item | Fact |
|---|---|
| Quit in Activity Monitor | sends this app SIGTERM, not a quit event. As ⊗ was clicked, Activity Monitor logged `[com.apple.libquit:logging] brew-manager [68332] force quit likely`, just after LaunchServices found no app record for the app's path (`bundleID: (null)`). appleeventsd shows no quit event for the app, and RunningBoard logged its exit as `SIGTERM(15)`. Assumption 1 is false for Activity Monitor, and under decision 3 Done checks 4 and 5 cannot pass |
| After the SIGTERM | launchd started the app again at once (`last terminating signal = Terminated: 15`): an exit by a signal is not a successful exit, so `KeepAlive` restarts the app. Quit in Activity Monitor restarts the app, with or without a run |
| The run's brew | outlived the app, waiting, with launchd as its parent; I ended it |
| launchd's exit timeout | `launchctl print` gives `exit timeout = 5` for the agent: launchd kills the app 5 s after its SIGTERM, not the 20 s decision 3 says |

Decision 3, revisited:

3′. The app catches SIGTERM and takes it as the menu's Quit (recommended). With no upgrade or install running, it quits at once, cancelling a running check, search or plan, and exits 0, so launchd leaves it stopped; during a run it asks; while the question shows, after Stop and Quit, or while AppKit waits, the window comes to the front. Quit in Activity Monitor then asks during a run, and with no run quits the app rather than restarting it. Cost: a `launchctl bootout` during a run (`cargo xtask install` and `uninstall` boot the agent out) shows the question, and launchd kills the app 5 s later, cutting the run short as it does now; `kill` asks during a run, and `kill -9` ends the app unasked. Alternative: keep decision 3. Quit in Activity Monitor then ends the app unasked and launchd restarts it; the README and CLAUDE.md drop Activity Monitor, and a new issue tracks it.

With 3′:

### Design of 3′

- `sys::catch_term` (`src/sys.rs`): handles SIGTERM with a handler that does nothing, with `SA_RESTART`. A program the app starts gets SIGTERM's default action back at `exec`, so brew, and what it starts, still end on SIGTERM, as a cancelled check's brew must. `SIG_IGN`, which GCD's documentation suggests for a signal source, would pass to brew, which would then ignore the cancel.
- `app::run`: once the delegate is set, `catch_term`, then a dispatch source for SIGTERM on the main queue (`dispatch2::DispatchSource` with `_dispatch_source_type_signal`; no crate to add), whose handler calls `Packages::quit`. A SIGTERM while AppKit waits reaches `Packages::quit`, which brings the window to the front and never calls `terminate:`.

### Step 4: SIGTERM is a quit

Work: `sys::catch_term`; the source in `app::run`; the comments that say SIGTERM ends the app.

Tests (`tests/cli.rs`, which runs the app):
- The app, its first check waiting in the stand-in (`FAKE_BREW_BLOCK`), gets SIGTERM: the stand-in ends by SIGTERM, the check's cancel, and the app exits 0. Today the app ends by signal 15, and the stand-in waits on.
- The app, its first check ended, gets SIGTERM: it exits 0.

Mutants: no handler (the app ends by signal 15); `SIG_IGN` for the handler (the stand-in waits on); a source whose handler does nothing (the app runs on).

Done: gate green.

### Step 5: docs

- `README.md`: SIGTERM, as `kill` and Quit in Activity Monitor send, is a quit, and asks during a run; `kill -9` ends the app unasked.
- `CLAUDE.md`, AppKit section: SIGTERM goes through `Packages::quit` too.

### Done check, again

With the gate green, steps 1 to 3 as above, then:

4. You: Quit in Activity Monitor, then Quit: the window comes to the front asking "Stop the upgrade and quit?". Cancel: I check that the app runs on and the stand-in still waits.
5. You: Quit in Activity Monitor again, then Stop and Quit: the app quits once the stand-in has stopped, the log's line for the run ends `stopped`, and launchd leaves the app stopped (`last exit code = 0`). I start it again.
6. As before: a run, Quit in the menu, and the run ends with the question unanswered.
7. You: with no run, Quit in Activity Monitor, then Quit: the app quits at once, and launchd leaves it stopped. I start it again.
8. I put back your config, byte for byte, as before.
9. Step 8 above, the logout, as before.

## Outcome

Filled in as the steps land.

| Step | Commit | Deviation from the plan above |
|---|---|---|
| 1 | `fix(#6): the window model answers AppKit's question about quitting` | `quit_question` stays, and `quit` and `should_terminate` ask it. Mutants, each test run alone under a 20 s watchdog, control green, all 15 killed: `quit` asking while the question shows, or after Stop and Quit; `quit` recording no question; AppKit never waiting, waiting on a quit that is at once, or waiting only when asked anew; Cancel answering AppKit with no question showing, answering it twice, or leaving the question showing; Stop and Quit leaving it showing; the run's end ignoring the question, dropping it without quitting, or always quitting (also `quit_asks_only_while_an_upgrade_runs`); AppKit answered twice; an install's list searched as the app quits (also `an_upgrade_or_an_install_quit_during_searches_nothing_again`). Gate green, 490 tests |
| 2 | `fix(#6): AppKit's question about quitting goes to the window` | `ran` takes down a question that shows with `endSheet:returnCode:` and Cancel's code, so its handler hears Cancel. `Ui` keeps the delegate under `#[allow(dead_code)]`, as nothing reads it. The menu tests' windows answer AppKit with a closure that panics. Added: `a_quit_with_no_run_cancels_the_running_check`, which runs a real worker whose check waits in the stand-in, and shows that Quit and AppKit's question each cancel it when no run goes on; the window tests could not see the canceller otherwise. That worker logs two lines on stderr, which the AppKit test, having no harness, does not capture. Not covered by the gate: that `app::run` sets the delegate and that `reply` answers AppKit, and that the window comes to the front for a quit that waits, as it holds back in tests; Done checks 4 to 6 cover them. Mutants, each AppKit test binary run whole under a 60 s watchdog, control green, all 13 killed: AppKit kept waiting with no run (`appkit_ends_the_app_at_once_with_no_run`); AppKit's quit with no run cancelling nothing, or the app's end cancelling nothing (the cancel test hangs); Quit asking nothing; AppKit asking nothing, or not kept waiting during a run; Cancel not answering AppKit, or answering it with no question showing; the end never answering AppKit, or always answering it in place of quitting (also the menu's ⌘Q test); the run's end leaving the question up, or not quitting; the delegate answering now during a run. Gate green, 497 tests |
| 3 | `docs(#6): quits from outside the app in the README and CLAUDE.md` | The README names a shutdown beside a logout and a restart, as the Goal does. No declaration comment needed changing beyond step 2's. Gate green, 497 tests |
| Done check, first run | — | Steps 1 to 3 passed: the app installed, a `ConfigChanged` check ran the stand-in and found what your brew finds, and the run started and waited. Step 4 failed: Quit in Activity Monitor sent SIGTERM, and the app ended unasked; see the amendment. Steps 5 and 6 were not run; your config was put back (step 7) |
| 4 | `fix(#6): SIGTERM is a quit` | The source is made before the worker starts, not once the delegate is set, so a SIGTERM that comes once a check runs is a quit; if SIGTERM cannot be caught, the log says so and it ends the app as by default. `sys::Signal::number` gives the source SIGTERM's number, and `kill_group` uses it. One test in `tests/cli.rs`, `sigterm_with_no_run_quits_the_app_and_exits_0`: the second, with the first check ended, was dropped, as nothing tells the test the check has ended without polling, and it takes the same path; the check's cancel is `a_quit_with_no_run_cancels_the_running_check`'s. Added `tests/sigterm.rs`, a process of its own: after `catch_term` it lives through SIGTERM, and a shell it starts ends by SIGTERM. Mutants, each test binary under a 30 s watchdog, control green, all 6 killed: SIGTERM not caught (both tests); `SIG_IGN` for the handler (`tests/sigterm.rs`; the app then quits, and its stand-in ignores the cancel); a source whose handler does nothing, never activated, for SIGINT, or not made (the CLI test hangs). Not covered by the gate: SIGTERM during a run, which brings the window to the front; Done checks 4 and 5 cover it. Found on the way: #13, xtask's comment gives launchd's exit timeout as 20 s. Gate green, 499 tests |
| 5 | `docs(#6): SIGTERM is a quit, in the README and CLAUDE.md` | The README also says that `cargo xtask install` and `uninstall`, which boot the agent out, ask during a run and are ended by launchd 5 s later, that Force Quit and `kill -9` end the app unasked, and that after a quit from Activity Monitor or `kill` the app stays quit until the next login. Gate green, 499 tests |
