# Upgrade from the app: tick packages, confirm, run `brew upgrade`

Closes [#4](https://github.com/tomlin256/brew-manager/issues/4).

Status: done 2026-12-08: approved 2026-12-05 with each decision as recommended, and every step has landed. Deviations, and what the last Done check shows, are under Outcome.

## Goal

Upgrade… in the menu opens a window that:

- lists the outdated packages as a tree with a tick box on each; under a package, the outdated packages it needs and the outdated packages that use it (decision 2);
- on Upgrade…, asks Homebrew what it would do for the ticked packages (`brew upgrade --dry-run`) and shows that in a confirmation, the chicken box, with Upgrade and Cancel (decision 3);
- on Upgrade, runs `brew upgrade` for the ticked packages, showing brew's output as it comes, with a Stop button (decision 1). A check runs as soon as the upgrade ends, so the menu and the tree show what is left.

This ends the rule that the app never changes the install. It changes it only when you tick packages and confirm, and only through `brew upgrade`, which, as Homebrew does, can also upgrade packages they need and packages that use them, install new dependencies, and remove old versions (decisions 4 and 10). It still never installs or removes a package on its own.

## What the probe found

All on 2026-12-05, read-only: the source of Homebrew 7.0.19, `brew info`, and two `brew upgrade --dry-run`, each with `HOMEBREW_NO_AUTO_UPDATE=1`. The dry-runs fetched bottle manifests into Homebrew's cache and changed nothing else: `--dry-run` reaches every step, and cleanup returns before it removes anything (`cmd/upgrade.rb`, `install.rb`, `cleanup.rb`).

| Item | Fact |
|---|---|
| Ask mode | `brew upgrade` asks before it upgrades unless given `--yes` (`-y`, `--no-ask`) or `HOMEBREW_NO_ASK`. Without a terminal on stdin and stdout it does not ask: `Homebrew::Ask.confirm?` returns false, `Install.ask_input` ignores the answer, and the upgrade goes ahead after an extra dry-run pass (`ask.rb`, `install.rb`, `cmd/upgrade.rb`) |
| No names | `brew upgrade --formula` or `--cask` with no names upgrades every outdated formula or cask (`brew upgrade --help`) |
| What a tick brings | `--dry-run --formula zstd`: 4.9 s, exit 0; would upgrade 1 dependency (lz4), zstd, and 18 dependents, among them llvm (457.3 MB), node and python@3.14, then run `brew cleanup` (not run for 30 days). `--dry-run --formula node`: 0.5 s; 12 dependencies and node, no dependents. brew upgrades a package's dependencies, then, unless `HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK` is set, its outdated dependents that are bottled and unpinned (none for a versioned core formula such as `openssl@4`), and reinstalls dependents whose linkage broke (`upgrade.rb`: `dependants`, `check_broken_dependents`) |
| Not every need comes along | zstd needs the outdated lz4 and xz; its dry-run upgrades lz4 only. A dependency is upgraded only when the installed one is older than the version the new bottle was built against (`formula_installer.rb`, `expand_dependencies_for_formula_once`) |
| Dry-run output | On stdout: `==> Would upgrade 1 dependency:`, a row per package (`lz4 1.10.0 -> 1.11.1`), the same for the requested packages and the dependents, with download sizes. Progress (`==> Downloading bottle manifests`) on stderr |
| Stopping | Interrupted, brew links again the version it was replacing (`install.rb`, the `ensure` of `install_formula`) |
| Today's graph | 73 outdated formulae: 38 have an outdated direct dependency, 50 are a direct dependency of another, and 23 are a dependency of none. graphviz has 11 outdated direct dependencies and node 9; 5 outdated formulae list zstd. 9 have no outdated relation either way: cmake, difftastic, gh, googletest, icu4c@78, libnghttp3, libunistring, sevenzip, tailscale |
| `brew info --json=v2 --installed` | 0.48 s, 519 KB, exit 0, for 104 formulae and 5 casks. A formula has `name`, `full_name`, `dependencies` (the current version's direct runtime dependencies), `outdated` and `pinned`; a cask has `token`, `full_token`, `outdated` and `depends_on` (`formula`, `cask`, `macos`): wine-stable depends on the cask gstreamer-runtime. `info` is not one of the commands that auto-update (`utils/auto-update.sh`) |
| sudo | Of the 3 outdated casks (claude, docker-desktop, dot), docker-desktop's upgrade needs root: it links binaries into `/usr/local/bin` and `/usr/local/cli-plugins` (root:wheel, 755), and its `uninstall`, which runs on upgrade except for `signal`, deletes under `/Library/PrivilegedHelperTools` and boots out its launchd services (`cask/artifact/abstract_uninstall.rb`). The installed gstreamer-runtime is a `pkg`. brew runs `/usr/bin/sudo -A` when `SUDO_ASKPASS` is set (`system_command.rb`), and `bin/brew` keeps `SUDO_ASKPASS` in the environment it cleans |
| AppKit | objc2-app-kit 0.3.2's default features, which the app builds with, include NSWindow, NSOutlineView, NSTableColumn, NSTableCellView, NSButton, NSTextField, NSAlert, NSScrollView, NSTextView and NSProgressIndicator: no new crate. `std::io::pipe` (Rust 1.87) carries brew's stdout and stderr in one pipe |
| Repo | Labels: GitHub's defaults and the three priorities; no area labels, no milestones |

## Design

### The window

Upgrade… (⌘U) sits above Check Now in the menu. It is enabled while an unpinned package is outdated or an upgrade runs, and opens "Upgrade Homebrew Packages" in front: the app has no Dock icon, so it activates itself (`NSApplication.activate()` on macOS 14 and later, `activateIgnoringOtherApps:` before). Closing the window hides it; an upgrade carries on, and Upgrade… shows it again.

```
┌ Upgrade Homebrew Packages ───────────────────────────────────────┐
│ Package                               Installed      Available   │
│ ▾ Formulae (73)                                                  │
│   ▸ ☐ aom                             3.13.3         3.15.3      │
│   ▾ ☑ node                            26.13.0_2      26.14.0_1   │
│     ▸ Needs (9)                                                  │
│   ▾ ☐ zstd                            1.5.7_1        1.6.0       │
│     ▸ Needs (2)                                                  │
│     ▾ Used by (5)                                                │
│       ▸ ☐ libtiff                     4.7.1_1        4.7.2       │
│         …                                                        │
│ ▾ Casks (3)                                                      │
│     ☐ claude                          1.9659.2       18.35363.2  │
│ ──────────────────────────────────────────────────────────────── │
│ 1 ticked              [Select All] [Select None]     [Upgrade…]  │
└──────────────────────────────────────────────────────────────────┘
```

- A group row per kind, as the menu has; under it each outdated package by name, with its installed and available versions (a cask's cut at its first comma, as in the menu).
- Under a package, "Needs (n)" lists the outdated packages among its direct dependencies (a formula's `dependencies`, a cask's `depends_on.formula` and `depends_on.cask`), and "Used by (n)" the outdated packages that list it among theirs. Either is left out when empty. A package under Needs expands only to its own Needs, and one under Used by only to its own Used by, so the tree ends: dependencies have no cycles.
- The tree shows relations, not a forecast: brew upgrades only some of what a package needs (above), and the chicken box says what it will do.
- Every package row has a tick box, except a pinned package's, which says "(pinned)": brew does not upgrade it. The boxes of one package agree wherever it appears. Select All ticks every unpinned package; Select None clears them.
- The relations come with each check (decision 9). If `brew info` failed, each package shows "Dependencies unknown: *reason*" under it, and ticking still works.
- A new check's list replaces the tree. Ticks stay on packages still outdated; expansion stays on rows still there.

### The chicken box

Upgrade… is enabled while anything is ticked. It locks the tree and has the worker ask Homebrew: `brew upgrade --dry-run --formula <ticked formulae>`, then `brew upgrade --dry-run --cask <ticked casks>`, each only when it has names, under Homebrew's update rules as checks run, with `HOMEBREW_NO_ENV_HINTS=1` and the check's 5 min limit. The window reads "Asking Homebrew what it would upgrade…" until a sheet comes down:

```
Upgrade with Homebrew?

You ticked zstd. Homebrew would do what is listed below, which can
include packages the ticked ones need and packages that use them.
An upgrade cannot be undone.
┌──────────────────────────────────────────────────┐
│ ==> Would upgrade 1 dependency:                  │   brew's stdout as it is,
│ lz4 1.10.0 -> 1.11.1                             │   monospaced, scrolling
│ ==> Would upgrade 1 requested outdated package   │
│ zstd 1.5.7_1 -> 1.6.0 (964.1KB)                  │
│ ==> Would upgrade 18 dependents                  │
│ …                                                │
└──────────────────────────────────────────────────┘
                                  [Cancel] [Upgrade]
```

- The ticked names: up to 3, then "and N more", as notifications have.
- brew's text is shown as it is, never parsed, so a change in its wording costs nothing.
- Upgrade takes Return, Cancel takes Escape, as in macOS's own confirmations. Cancel unlocks the tree with the ticks as they were.
- A dry-run that fails shows its reason in the window, and nothing runs.

### The upgrade

On Upgrade the worker runs `brew upgrade --yes --formula <names>`, then `brew upgrade --yes --cask <names>`, each only when it has names. The casks run even after the formulae failed, and the result names each run.

- A request is never empty: `Request` cannot be built without a name, so no `brew upgrade` can run bare and upgrade everything. It also refuses a name that starts with `-`, which brew would read as an option.
- Environment: the app's own, plus `HOMEBREW_NO_AUTO_UPDATE=1`, so brew works from the package data the dry-run used and does what the box showed (decision 5); `HOMEBREW_NO_ENV_HINTS=1`; and `SUDO_ASKPASS` when the app runs from its bundle (below).
- brew starts in a session of its own (`setsid`), with no controlling terminal, so sudo never waits on one: it asks the helper or fails at once. Every brew run, checks included, starts this way. A session leader also leads its own process group, so signals reach brew and everything it started, as for checks now.
- stdin is empty. stdout and stderr share one pipe, so lines keep brew's order. Each line, split at `\n` or `\r`, goes to the window as it comes; the window keeps the last 10,000.
- No time limit: an upgrade takes as long as its downloads. Stop sends SIGINT to brew's process group, as Control-C does in Terminal, and brew links again what it was replacing; the window then reads "Stopped".
- At the end the window reads "Upgrade finished", "brew upgrade --cask exited with status 1" or "Stopped", with Done to go back to the tree. The log gets a line for each `brew upgrade` run: its names and how it ended.
- The worker then runs a check at once (`Trigger::Upgraded`), which refreshes the menu and the tree.
- Quit during an upgrade asks "Stop the upgrade and quit?". Stop and Quit sends SIGINT and quits once brew has ended (decision 7).

### sudo (decision 6)

`resources/askpass`, a sh script that `cargo xtask bundle` copies to `Contents/Resources/askpass`, where the ad hoc signature covers it. `sudo -A` runs it with its prompt. It shows an `osascript` dialog titled "Brew Manager", saying that Homebrew needs an administrator password to upgrade, with a hidden field, Cancel and OK, and prints what was typed for sudo. The password goes from the dialog to sudo; the app never sees it. Cancel makes sudo fail, and brew reports that package's failure. The app finds the script beside its executable (`../Resources/askpass`). Without it (the bare binary) the log says that sudo prompts are off, and a cask that needs sudo fails with sudo's message.

### The worker

Every brew run stays on the worker thread, one at a time, so an upgrade never meets a check:

| Input | Runs |
|---|---|
| `Plan(Request)` | the dry-runs; `Observer::planned` gets brew's text or the reason |
| `Upgrade(Request)` | the upgrades; `Observer::upgrade_output` gets each line and `Observer::upgraded` the result; `Status::upgrading` is set throughout, for the menu |

Inputs sent while brew runs wait, as now. After an upgrade a check is due at once, and a check that finished before the upgrade ended does not answer it (`Schedule::upgraded`). Check Now pressed during an upgrade is answered by that check, and a check that fell due runs once, after. The `Canceller` holds whichever run is going: Quit sends SIGTERM to a check, as now; `stop_upgrade` sends SIGINT to an upgrade.

### Checks

After a good `brew outdated` that found anything, the check runs `brew info --json=v2 --installed` and keeps each outdated package's direct dependencies among the outdated packages, matched by name or full name (a tap's formula is `user/tap/name`). If `info` fails, the check keeps its packages, carries the reason for the window, and the log line says so; the menu and the `!` are as before.

### Code

| Path | Change |
|---|---|
| `src/sys.rs` | `Signal::Int`; `new_session`, which has a command start in a session of its own (`setsid` in `pre_exec`) |
| `src/brew.rs` | `Run` starts brew in a new session; `wait` returns stdout and leaves parsing to the caller; `Run::start_lines` sends each line of stdout and stderr, merged, to a sink |
| `src/relations.rs` | `brew info --json=v2 --installed` to each outdated package's outdated direct dependencies |
| `src/upgrade.rs` | `Request`; the dry-run and upgrade commands and their environment; finding the askpass script |
| `src/window_model.rs` | the window as data: rows, ticks, phases, buttons, texts |
| `src/worker.rs`, `src/schedule.rs`, `src/status.rs` | `Input::Plan`, `Input::Upgrade`, the observer's new calls, `Trigger::Upgraded`, `Status::upgrading`, `Canceller::stop_upgrade`; `GoodCheck::relations` |
| `src/menu_model.rs` | Upgrade… (⌘U), "Upgrading…" while an upgrade runs |
| `src/app/window.rs` | the window: the outline view's data source and delegate, buttons, the output view, the chicken box sheet |
| `src/app/menu.rs`, `src/app/mod.rs` | the Upgrade… action; Quit during an upgrade |
| `resources/askpass` | the sudo helper |
| `xtask/` | bundles `Contents/Resources/askpass` |
| `tests/fixtures/fake-brew` | also takes `info --json=v2 --installed`, `upgrade --dry-run …` and `upgrade --yes …`, and still changes nothing |

## Steps

Each step ends with a checkpoint commit by explicit paths (`feat(#4): …`) once the gate is green, then a push (never force). The gate: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. No test runs a real `brew upgrade`, dry-run included; the real-brew test runs only `outdated` and `info`, with `HOMEBREW_NO_AUTO_UPDATE=1`. A real upgrade runs only in a Done check, with your go-ahead.

### Step 1: brew in a session of its own, merged lines, SIGINT

Work: `sys.rs`: `Signal::Int`, `new_session`. `brew.rs`: `Run::start` starts brew through `new_session` in place of `process_group(0)`; `Run::wait` returns stdout's bytes and `worker::check` parses them; `Run::start_lines(command, sink)`. The stand-in gains `FAKE_BREW_LINES` (a file whose `out:` and `err:` lines it writes, in order, to stdout or stderr), `FAKE_BREW_TTY` (a file it writes its `ps -o tty=` to) and, in block mode, SIGINT handling: it prints `Interrupted` and exits 130.

Tests:
- sys: SIGINT ends a sleeper in its own group; a child started through `new_session` has its own pid as its session id (`getsid`) and no controlling terminal (`ps -o tty=` prints `??`).
- run, with the stand-in: lines written alternately to stdout and stderr arrive in that order; text split by `\r` arrives as lines; invalid UTF-8 is replaced; exit 1 fails with the last 5 lines; SIGINT through the group ends a blocked run as cancelled, with the stand-in's status 130; a check's brew has no controlling terminal. The FIFO tells the test the run has started, so nothing sleeps or polls.
- Every existing test passes unchanged.

Done: gate green.

### Step 2: relations in each check

Work: `relations.rs`; `GoodCheck::relations`; `worker::check` runs `brew info --json=v2 --installed` after a good `outdated` that found anything. The fixture `info-installed.json` is this Mac's output cut to zstd, lz4, xz, node and its needs, libtiff, wine-stable and gstreamer-runtime, plus a made-up tap formula; the stand-in prints `FAKE_BREW_INFO_JSON` for `info --json=v2 --installed`.

Tests:
- relations: zstd needs lz4 and xz when both are outdated, and only lz4 when xz is not; Used by is the inverse; a dependency that is not outdated is no relation; a tap formula matches by its full name; wine-stable needs the cask gstreamer-runtime; unknown fields are ignored; a missing `dependencies` fails naming it; text that is not JSON fails with serde's line and column.
- check, with the stand-in: a check that finds packages runs `info --json=v2 --installed` once, after `outdated` (its log); one that finds none runs no `info`; an `info` that fails or prints bad JSON leaves the packages and carries the reason; the log line names it.
- real brew (`tests/real_brew.rs`): `brew info --json=v2 --installed` under `HOMEBREW_NO_AUTO_UPDATE=1` exits 0 and parses.

Done: gate green; `cargo run -- --check-once` still prints this Mac's list.

### Step 3: plans and upgrades in the worker

Work: `upgrade.rs`; in the worker `Input::Plan` and `Input::Upgrade`, `Observer::planned`, `upgrade_output` and `upgraded`, `Status::upgrading`, `Schedule::upgraded` and `Trigger::Upgraded`, `Canceller::stop_upgrade`, and the log lines. The stand-in takes `upgrade --dry-run` and `upgrade --yes`, each with `--formula` or `--cask` and names: it prints `FAKE_BREW_PLAN` or writes `FAKE_BREW_LINES`, exits with `FAKE_BREW_EXIT`, and logs its arguments and its `SUDO_ASKPASS`, `HOMEBREW_NO_AUTO_UPDATE` and `HOMEBREW_NO_ENV_HINTS`.

Tests:
- upgrade: `Request` refuses no names and a name starting with `-`; the dry-run and upgrade commands, argument by argument, and their environment; `SUDO_ASKPASS` only when a path is given.
- schedule: an upgrade's end makes a check due at once (`Trigger::Upgraded`), even just after a check; Check Now pressed during an upgrade gives one check, not two; a check that fell due during an upgrade runs once, after it.
- worker, with the stand-in and the input clock: a plan for formulae and casks runs two dry-runs, formulae first, and the observer gets both texts; a failing dry-run gives its reason and runs no upgrade; an upgrade gives each line in order, then its result, `Status::upgrading` true then false, then one check with trigger `Upgraded`; a failing formulae run still runs the casks; `stop_upgrade` on a blocked upgrade ends it "Stopped" through SIGINT, and the check follows; no `brew upgrade` ever runs without names (the stand-in's log).

Done: gate green.

### Step 4: the window model

Work: `window_model.rs`.

Tests:
- rows: the groups and their counts, packages by name, versions with a cask's cut at its comma; Needs and Used by with their counts, left out when empty; a row under Needs offers only Needs, one under Used by only Used by; a pinned row has no tick box and says "(pinned)"; "Dependencies unknown: …" when the relations failed.
- ticks: ticking a package under another's Needs ticks it everywhere; Select All skips pinned packages; the request from the ticks; a new list keeps the ticks on packages still outdated and drops the rest.
- phases: Browsing → Planning → Confirming → Upgrading → Finished → Browsing, and Planning or Confirming → Browsing on a failed plan or Cancel; Upgrade… enabled only while browsing with a tick; the buttons and the status text of each phase.
- texts: the box's for 1, 3 and 5 ticked packages; the finish texts for a success, a failed run and a stop; the output keeps the last 10,000 lines.

Done: gate green.

### Step 5: the window

Work: `src/app/window.rs`; Upgrade… in the menu model and the app; activation; Quit during an upgrade.

Tests:
- menu model: Upgrade… with ⌘U, enabled while an unpinned package is outdated or an upgrade runs; "Upgrading…" while one runs.
- `tests/appkit_window.rs` (`harness = false`, so on the main thread): a model rendered into the real window gives the outline view's rows, titles, tick states and expandability, after expanding a package too; clicking a tick box (`performClick:`) ticks that package's other rows and enables Upgrade…; output lines append to the text view; the chicken box is an `NSAlert` with the message, the informative text, the plan in its accessory view, and Upgrade (Return) then Cancel (Escape), built but not shown; each phase shows and hides the tree, the output view, the spinner and the buttons.
- `tests/appkit_menu.rs`: the menu gains Upgrade… with ⌘U.

Done: gate green. `HOMEBREW_NO_AUTO_UPDATE=1 cargo run`: Upgrade… opens the window in front, its tree matches the menu, and ticking node then Upgrade… brings the chicken box with brew's dry-run; Cancel goes back. Nothing is upgraded. You check it by eye.

### Step 6: sudo through the askpass helper

Work: `resources/askpass`; `xtask` bundles it; the app finds it and hands its path to the worker.

Tests:
- `xtask`: the bundle holds `Contents/Resources/askpass`, mode 755, the same bytes as the source, and `codesign --verify --strict` passes.
- the script passes `sh -n`.
- the app finds the script in a bundle laid out in a temporary folder, and not beside a bare binary.
- worker: an upgrade's brew gets `SUDO_ASKPASS` exactly when the path is given (the stand-in's log).

Done: gate green. With your go-ahead: `cargo xtask install`, then run the installed `Contents/Resources/askpass "Password:"` by hand: the dialog comes to the front titled Brew Manager; Cancel exits 1; OK with a dummy word (not your password) prints it.

### Step 7: real upgrades, docs, close

1. With your go-ahead, in the installed app: tick difftastic, which has no outdated relation; the box lists only it; Upgrade; its output streams; "Upgrade finished"; the check after it drops difftastic from the menu and the tree. Then tick llvm and Stop during its download: "Stopped", and `brew outdated` still lists llvm at its old version. Then tick docker-desktop, which quits Docker Desktop if it runs: the askpass dialog asks for your password and the upgrade finishes.
2. `README.md`: the Upgrade window, the chicken box, Stop, sudo, what runs and in which environment; its "never upgrades" line goes. `CLAUDE.md`: its first paragraph (the app upgrades only what you tick and confirm) and its Homebrew section (`brew upgrade` with no names upgrades everything; ask mode and `--yes`; tests never run `brew upgrade`, dry-run included; a real upgrade only in a Done check with your go-ahead).
3. Declaration comments say what the code does now. Fill in Outcome, post the closing comment, close #4 by hand.

Done: docs pushed; #4 closed.

## Self-review

| Risk | Answer | Cost |
|---|---|---|
| `brew upgrade` with no names upgrades everything | `Request` cannot be empty, and commands are built only from a `Request`; a test reads the stand-in's log | none |
| A tick upgrades far more than was ticked (zstd alone: 20 packages, llvm 457 MB among them) | the box shows brew's own dry-run, with sizes, before anything runs | 0.5–5 s per box |
| The tree read as a forecast | it shows relations; brew upgrades a need only when the installed one is too old, so the box, not the tree, says what will happen | none |
| The plan goes stale while the box is open | the upgrade runs with `HOMEBREW_NO_AUTO_UPDATE=1`, on the data the dry-run used, unless you update Homebrew yourself meanwhile | none |
| brew's wording changes | its dry-run is shown as it is, never parsed | none |
| sudo with nobody to ask | the askpass helper; brew in a session of its own, so sudo never waits on a terminal: it asks the helper or fails at once | step 6 |
| A password dialog from `osascript` looks foreign | it is titled Brew Manager and says Homebrew needs the password; the password goes from the dialog to sudo | trust |
| Stop mid-step | SIGINT, as Control-C; brew links again what it was replacing | a package may stay at its old version |
| The app crashes mid-upgrade | brew's next write to the closed pipe fails, and it stops as on Control-C; launchd restarts the app, whose first check shows what is left (decision 8) | that upgrade |
| Quit mid-upgrade | asks; stops brew; quits once brew has ended | none |
| An upgrade runs for hours | no time limit; Stop | none |
| A check falls due during an upgrade | none runs; the worker runs one brew at a time, and a check runs as soon as the upgrade ends | a scheduled check waits |
| The upgrade's own FSEvents | the quiet timer runs from the last of them, so the check after the upgrade can start within it and one more check follows about 30 s later | about 1 s, no download: the API data is fresh |
| Thousands of output lines | the window keeps the last 10,000 | none |
| An outline view does not retain its items | the window keeps every item it hands out, one object per row, so expansion survives a reload | none |
| An accessory app's window opens behind others | Upgrade… activates the app | none |
| `brew info` fails | the check keeps its packages and the `!`; the window shows the reason in place of the relations | none |
| AppKit off the main thread | objc2's `MainThreadMarker`; the window is updated through the main queue, as the menu is | none |
| A formula and a cask of one name | separate `--formula` and `--cask` runs | a second brew run when both kinds are ticked |
| `--check-once` runs `info` too | it shares `worker::check` | 0.5 s |

Assumptions:

- Homebrew 7 keeps ask mode, `--yes`, `--dry-run` and `SUDO_ASKPASS` as probed; a change shows up in the box or in the output.
- Only this app upgrades through this app: one upgrade at a time.

Not in this plan: installing or removing packages; `--greedy` casks; a notification when an upgrade ends; a choice of brew's cleanup; issues #3 and #5.

## Decisions for you

1. Run the upgrade in the app: output in the window, Stop, a check as soon as it ends. Alternative: the app opens Terminal with the `brew upgrade --yes …` lines; sudo and Control-C come free, step 6 goes and steps 1 and 3 shrink, but the window shows no output, and the list refreshes about 30 s after the upgrade, through the watch.
2. The tree: Needs and Used by under each package, every package row ticked alike wherever it appears. Alternatives: Needs only (`brew deps --tree` of the outdated formulae: 23 roots today), or a flat list with the counts.
3. The box shows brew's own dry-run of the ticks (0.5–5 s). Alternative: the ticks alone, at once, blind to what brew adds.
4. Homebrew's own rule for dependents: outdated ones upgraded, broken ones reinstalled, as the box shows. Alternative: `HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK=1`: only the ticks and what they must have, leaving dependents as they are, broken linkage included.
5. The upgrade runs with `HOMEBREW_NO_AUTO_UPDATE=1`, on the dry-run's data. Alternative: Homebrew's update rules, which refresh data older than 450 s, so a box left open for minutes can lead to newer versions than it showed.
6. sudo through the askpass dialog. Alternative: none; a cask that needs it fails naming sudo, and you upgrade it in Terminal.
7. Stop sends SIGINT without asking; Quit during an upgrade asks, then stops it and quits once brew has ended. Alternative: Quit disabled during an upgrade.
8. brew's output through a pipe, so an app crash stops the upgrade as closing Terminal would. Alternative: through a file the app follows, so brew outlives the app: a reader that looks at the file every 0.2 s and a file to manage, and whether launchd lets brew outlive the app's job is not probed.
9. Relations read in each check: +0.48 s and 519 KB, no network. Alternative: when the window opens, which then waits about 0.5 s.
10. Cleanup as Homebrew does it: old versions of what is upgraded, and of everything every 30 days, which the box says when due. Alternative: `HOMEBREW_NO_INSTALL_CLEANUP=1`.

## Outcome

Filled in as the steps land.

| Step | Commit | Deviation from the plan above |
|---|---|---|
| 1 | `feat(#4): brew in a session of its own, merged lines, SIGINT` | `CheckError` is renamed `RunError`: it is any run's error now. `Run::start_lines(command)` starts brew and `Run::wait_lines(timeouts, line)` hands the caller each line, in place of a sink passed to `start_lines`. `Run::wait` returns stdout's bytes and `brew::packages` parses them, so `worker::check` and the test helpers in `tests/brew_run.rs` and `tests/real_brew.rs` call it: the existing tests' assertions are unchanged, their helpers are not. Lines end at `\n`, `\r` or `\r\n`; invalid UTF-8 becomes U+FFFD; a line is cut at 64 KiB (`LINE_LIMIT`) and the rest follows as the next, so a line of exactly 64 KiB stays one; a failed run of lines carries the last 5 non-blank lines of the merged output. The stand-in also takes `FAKE_BREW_LINES` and `FAKE_BREW_TTY`, and in block mode on SIGINT prints `Interrupted`, ends its child (a child started with `&` ignores SIGINT) and exits 130. `brew_runs_with_no_controlling_terminal` bites only when the tests run in a terminal (this shell and CI have none), so `brew::tests::brew_leads_a_session_of_its_own` pins brew's session for `start` and `start_lines` through a test-only `sys::session_of` (`getsid`). Unit tests in `brew.rs` read lines in chunks of 1, 2 and 8192 bytes. Mutants, each test run alone under a 60 s watchdog, control green: `setsid` skipped fails both session tests; a process group without a session fails `brew_leads_a_session_of_its_own` and, under a pty, `brew_runs_with_no_controlling_terminal`, and leaves the interrupt test green; SIGINT sent as SIGTERM fails the sys SIGINT test and the interrupt test; `\r\n` read as two ends, and `\r` not an end, fail the line tests; no line limit, and a cut after the byte that reaches the limit (a blank line after a line of exactly 64 KiB), fail its test; stderr not merged fails the order test. The first harness run hung: under the `setsid` mutant the sys session test panicked before ending its sleeper, which held the harness's pipe; that test now ends its sleeper by pid, with its output to `/dev/null`, and the brew-level session test ends `sleep` by pid too |
| 2 | `feat(#4): relations in each check` | `Outcome::result` carries `Found { packages, relations }` and `Status::succeeded` takes the relations; `check`'s `started` is `FnMut`, since each run's group is handed over, `outdated`'s then `info`'s. A relations failure is a sentence that names `brew info`: "brew info failed: …" for a run that fails, "brew info printed output that does not parse: …", and "brew info does not list the formula wget, which brew outdated lists": an outdated package that `info` does not list fails the relations rather than going without. The log line adds "; dependencies unknown: *reason*". The fixture keeps node's entry with its list of dependencies but leaves out their own 17 entries, which no test needs; besides the made-up tap formulae (`example/tools/ferry` needing `example/tools/dock`) it has a made-up cask, `example-viewer`, that depends on the formula xz, as no cask here depends on a formula. `outdated-related.json` lists packages the info fixture has. The stand-in takes `FAKE_BREW_INFO_JSON` and `FAKE_BREW_INFO_EXIT`; the worker tests count checks by runs of `brew outdated` and read the whole log where they need it. The real-brew test runs `outdated` then `info` and parses the relations among this Mac's outdated packages, in 1.1 s. Done check: `HOMEBREW_NO_AUTO_UPDATE=1 cargo run -- --check-once` printed this Mac's 76 updates. Mutants, each test run alone under a 60 s watchdog, control green: no `info` run fails the three worker tests of relations; `info` run when nothing is outdated fails `a_check_that_finds_nothing_runs_no_info`; `info`'s group not handed over fails `a_check_that_finds_packages_reads_their_relations`; full names unmatched fails the tap test; a cask's formulae ignored fails the cask test; unlisted packages not named fails `an_outdated_package_brew_info_does_not_list_is_named` and the worker's failure test; kind ignored in matching fails `a_formula_and_a_cask_of_one_name_are_two_packages`; Used by computed as Needs fails its test; the log line without the reason, and the status without the relations, fail theirs |
| 3 | `feat(#4): plans and upgrades in the worker` | Stop is per upgrade, in place of `Canceller::stop_upgrade`: `Input::Upgrade(request, stopper)` carries a `worker::Stopper`, and a stop holds from when it is chosen, so Stop chosen while the upgrade waits behind a check keeps its brew from starting; one stop flag in the `Canceller` lost such a stop, and the upgrade ran in full. brew starts with the stopper locked, so a stop either comes first or finds brew's group and sends it SIGINT. The `Canceller` is Quit's, for a check's or a plan's brew only, as before. `Input::Plan(request)` and `Input::Upgrade` carry no time, and `Input` is no longer `Copy`. The observer's new calls have default bodies, and `Observer::checked` is unchanged: the worker tests count the check after an upgrade by the stand-in's runs of `brew outdated`, and the schedule's tests pin `Trigger::Upgraded`. A plan or an upgrade finds brew as a check does, from the config as it reads then; a dry-run runs under the check's limits and an upgrade under `Timeouts::NONE` (`Duration::MAX`, past `Instant`'s range, so no deadline); a dry-run's failure names its command ("brew upgrade --dry-run --formula zstd failed: brew exited with status 1" and brew's last lines). The log gets "brew upgrade --dry-run ARGS: ok" or "failed: …" and "brew upgrade --yes ARGS: finished", "stopped" or "failed: …", line breaks as " \| ". The stand-in matches its arguments one by one and logs any other form as "refused: ARGS" (exit 64), an upgrade name starting with `-` included, so the tests assert none was refused; in place of `FAKE_BREW_PLAN`, `FAKE_BREW_LINES` and `FAKE_BREW_EXIT`, which a test's checks share, its dry-run prints "Would upgrade --formula NAME…" and its upgrade writes "==> Upgrading …", a warning on stderr and "==> Upgraded …", with `FAKE_BREW_DRY_RUN_EXIT`, `FAKE_BREW_FAIL` (a kind) and `FAKE_BREW_UPGRADE_BLOCK` of their own. Mutants, each test run alone under a 60 s watchdog, control green: an empty request allowed, a name starting with `-` allowed and a batch with no names fail their `upgrade` tests; casks first fails the request test and the plan's order test; the dry-run with `HOMEBREW_NO_AUTO_UPDATE` fails its command test, and the upgrade without it, `SUDO_ASKPASS` never set and `--no-ask` for `--yes` fail theirs and the worker's upgrade test; a failed run that stops the next fails the casks test; a stop not looked at before a run fails `a_stop_chosen_before_an_upgrade_starts_holds_for_it_alone` and hangs the stop test; the run's group kept from the stopper hangs the stop test; a stop sent as SIGTERM fails the SIGINT unit test and the stop test; a stop not remembered fails both tests of a stop before the run and hangs the stop test; every stopper equal fails its test; `Status::upgrading` never set, no check after an upgrade, the schedule's flag never cleared, dry-runs going on after a failure, no lines handed over and the end not reported fail theirs. Quit's cancel reaching an upgrade takes two edits, so it ran as no mutant; the stop test calls `cancel` before the stop, and a SIGTERM that lands first ends the stand-in without its "Interrupted" |
| 4 | `feat(#4): the window model` | A failed run's line at the end is "brew upgrade --cask failed: brew exited with status 1", the reason's first line, whatever failed, in place of "brew upgrade --cask exited with status 1"; "Stopped" follows any such line. The box names the ticks formulae first, each kind by name ("lz4, zstd, wine-stable"); its plan joins the dry-runs' texts with a blank line, and reads "Homebrew listed nothing to upgrade." when brew printed nothing on stdout. "Dependencies unknown: " gives the reason's first line, as a row shows one. A failed plan's reason stands along the foot in place of "1 ticked" until the ticks change; while the box shows, the foot reads "1 ticked". A plan for another request, or one that comes when the window is not asking, changes nothing. A new list also drops the tick of a package that became pinned. `ask` and `confirm` return the request for the window to send; Stop tells the worker once (`stop` returns whether to), then the foot reads "Stopping…" and Stop is disabled; the output empties when an upgrade starts. The window keeps the upgrade's `Stopper`, not the model. A cask's version cut is `menu_model::version_shown`, shared with the menu, and `Kind::option` in `brew.rs` gives `--formula` or `--cask` to the upgrade's commands and the end's lines, in place of `Batch::kind_option`. Mutants, each test run alone under a 60 s watchdog, control green, and each fails its test: a pinned package tickable (and kept on a new list), Select All ticking a pinned package, a row under Needs offering Used by, an empty Needs shown, a cask's version uncut, a plan for another request taken, Cancel clearing the ticks, a failed plan without its reason, Stop told twice, the output unbounded, the output kept from before, "and 0 more", a stop not said, ticks taken while locked, Upgrade… enabled with nothing ticked, a tick keeping a failed plan's reason, unknown relations hidden, a tick only where it was clicked, every line of an unknown reason, an empty plan shown as it is, and a formula named as a cask (also the end's line and the dry-run command) |
| 5 | `feat(#4): the upgrade window` | What Quit does during an upgrade is the model's: `Window::quit_asks`, `stop_and_quit` (returning `Quit::Now` or `Quit::AfterUpgrade { stop }`, `stop` as `Window::stop` gives it) and `quitting`, with `QUIT_QUESTION`, `QUIT_INFORMATIVE` and `QUIT_YES`; `Button::title` gives the buttons' titles. `output_line` returns whether the oldest line was dropped, so the text view drops its first line with it and keeps the same 10,000. The menu's target holds the window, `app::window::Upgrades`, in place of the `Canceller`: Upgrade… calls `show`, and Quit goes through `Upgrades::quit`, which cancels a check or plan and quits, or, during an upgrade, asks; Stop and Quit tells the upgrade's stopper (once, as Stop does), cancels any check it waits behind, and quits when the upgrade's end comes. `Upgrades::new` takes the quit as a closure (the app's calls `terminate:`) and `Sheets::Show` or `Sheets::Hold`: under `Hold`, for the tests, an alert is not shown but waits in `Upgrades::sheet` for `answer_box` or `answer_quit`. The chicken box comes down only for the plan the window asked for, once; a plan that comes again or late brings none. Items: an `NSObject` subclass per tree position (the nodes from a group down), cached so that a row stays open across a new list; the outline view retains its items (`setStronglyReferencesItems(true)`, AppKit's default since 10.12, set anyway) and positions that leave the tree leave the cache. A status from the same check leaves the tree alone; a group new in a list opens, and a group closed stays closed. Layout by frames and autoresizing: the tree and the output share one frame, one hidden while the other shows, above a foot (an `NSStackView`) of the spinner, the status (2 lines at most) and the five buttons, each hidden or enabled as the model says; 720 × 480, at least 560 × 320; group rows bold. Rows made while the tree is locked are locked too. `Stopper::stopped` lets the tests see a stop. Tests deny `unsafe`, so `window::click` wraps `performClick:`, and `Upgrades::expand`, `collapse`, `is_expandable` and `is_expanded` the outline view's calls on an item. `tests/appkit_window.rs` has 11 tests, the output's 10,002 lines included (the whole binary runs in under 3 s); `tests/appkit_menu.rs` also drives Check Now (an `Input::CheckNow` sent) and Quit (the quit closure called) through `performActionForItemAtIndex:`. Not under test: `show` (activation), which would bring a window to the front of the desktop during each gate, the sheets shown under `Sheets::Show`, and the observer handing plans, lines and ends to the window on the main queue: the Done check and step 7 see them. The `tick:` action takes any sender and acts only on a tick box. Mutants, control green, the library's tests each run alone under a 60 s watchdog and each AppKit test binary whole under 120 s, and each fails its test: Quit always asking; Stop and Quit not marking the quit (also the window's quit test); no line said to be dropped (also the text view's 10,000 lines); Stop titled Done; Upgrade… always enabled, off while an upgrade runs, and on ⇧⌘U (also the menu test); no "Upgrading…" line; in the menu, Upgrade… sending `checkNow:` and Quit doing nothing; in the window, a box for every plan, the box or the question kept after its answer, old output kept, the upgrade not sent, its stopper not kept, Cancel not passed on, no quit after the upgrade, Quit with no upgrade not quitting (also the menu's test), Quit never asking, Stop and Quit not stopping, Cancel taken as Stop and Quit, every status reloading the tree, no group opening, every group opening on each list, every item dropped from the cache, a new item each time, a click always ticking, other rows keeping their ticks, tick boxes never locked, rows opened while locked unlocked, the tree always shown, the output never shown, the spinner always shown, every button shown, every button enabled, Stop not passed on, Upgrade… asking no plan, the oldest line kept, the window released when closed, Select All and Select None swapped, Done doing nothing, Cancel first in the box, no plan in the box, and Quit's question unsaid. Items not retained by the outline view passes, as it must: the cache holds every item in the tree, and the setting is for one the outline view keeps after it leaves; the stopper kept after the upgrade's end, and a cache never pruned, change nothing a test sees, and ran as no mutant. Gate green, 311 tests. Done check: Rob ran the window as above, by eye: "it looks good" |
| 6 | `feat(#4): sudo through the askpass helper` | The dialog reads "Homebrew needs an administrator password to upgrade." and, below it, sudo's prompt, with a caution icon, a hidden field, Cancel and OK; `activate` brings it to the front. The script runs `/usr/bin/osascript` by its full path, with sudo's prompt as an argument, never in the AppleScript's text. The app finds the helper by its binary's real path (`std::env::current_exe`, then `canonicalize`, so a link to the binary finds it too), in `Contents/Resources` beside `Contents/MacOS` only: a binary anywhere else has none, even under a folder holding `Resources/askpass`, and a folder of that name is none. With no helper, the log says "sudo prompts are off: brew-manager is not running from its bundle, which `cargo xtask install` installs, so an upgrade that needs sudo fails" at start, as it does for notifications, and the upgrade's brew gets no `SUDO_ASKPASS`: `upgrade_command` removes one the app inherited, so sudo runs no helper the app did not choose. `xtask`: `Paths` holds the workspace, for `resources/askpass`; `bundle_steps` takes the helper, copies it to `Contents/Resources/askpass` (`askpass_in`) and sets its mode with a new step, `Step::SetMode` ("chmod 755 …"), so the mode does not hang on the checkout's; a tampered helper fails verification, as a tampered `Info.plist` does. `tests/askpass.rs` also compiles the script's AppleScript with `osacompile`, which shows nothing, and checks its title, hidden field, Cancel and answer; `tests/worker.rs` gains `without_the_helper_brew_gets_no_sudo_askpass`. Mutants, control green, each test run alone under a 60 s watchdog, and each fails its test: the binary's path taken as it is; any folders above the binary taken for a bundle; a folder taken for the helper; the helper looked for under another name; an inherited `SUDO_ASKPASS` kept; the helper given removed (also the worker's upgrade test); a helper made up in the worker; the script not parsing; the AppleScript not compiling (a missing brace: `end runs` for `end run` compiles, since AppleScript reads it as `end run`); the password shown as typed; the dialog untitled; in `xtask`, the helper bundled with mode 644, not copied, a mode never set, the mode printed in decimal, and the helper put elsewhere in the bundle or taken from elsewhere in the workspace. A test binary reads the workspace's files at the path it was built in, so on the scratch copy the script's mutants ran once `tests/askpass.rs` was touched to rebuild it there. Not under test: `main` handing the helper to the worker, and the line logged at start; step 7's upgrade of docker-desktop sees them. Gate green, 317 tests. Done check: Rob installed the app with `cargo xtask install` and ran its helper by hand, as above: "outcome as expected" |
| 7 | `docs(#4): README and CLAUDE.md for upgrades from the app` | README: the intro, Upgrade… and "Upgrading…" in the menu, a section on the Upgrade window with one on passwords, a check as soon as an upgrade ends, what each run is and its environment, the log's lines, and the tests' rule. CLAUDE.md: its first paragraph, and in its Homebrew section no `brew upgrade --dry-run` in tests, a real upgrade only in a Done check, `brew upgrade` with no names, and ask mode with `--yes`. No declaration comment needed changing: each step rewrote those it changed. Gate green, 317 tests. Done check, 2026-12-08, in the installed app: `difftastic`, then `tmux`, then `tectonic`, each upgraded after its dry-run, ended "finished", and a check ran within a second of each; Rob: "I tried it, it works well". The app's log holds no stopped upgrade and no cask upgrade, so it does not show the check's other two parts, Stop during llvm's download and the password dialog during docker-desktop's upgrade. Released in v0.1.0 |
