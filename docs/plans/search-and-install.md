# Search and install: find formulae and casks, install the ones you tick

Closes [#8](https://github.com/tomlin256/brew-manager/issues/8). Step 1 also closes [#7](https://github.com/tomlin256/brew-manager/issues/7), if decision 9 holds.

Status: done 2026-12-12: approved 2026-12-09 with each decision as recommended, and every step has landed. Rob closed #8 and #7 before some of the checks by eye had run; Outcome lists them. Deviations, and what the Done checks show, are under Outcome.

## Goal

Install… in the menu opens the packages window on its Install tab, where you:

- search Homebrew's formulae and casks by name, as `brew search` does, and see each one found with its version and description, and whether it is installed, disabled or deprecated (`brew info --json=v2`);
- tick packages that are not installed and choose Install…: the confirmation box shows what Homebrew says it would do (`brew install --dry-run`), and Install runs `brew install` for them, with its output as it comes, Stop, and a check as soon as it ends, as an upgrade has now.

The window's other tab, Upgrade, is today's upgrade tree. The app still never removes a package, and installs one only when you tick it and confirm. So that the search field takes ⌘V, ⌘C, ⌘X, ⌘A and ⌘Z, step 1 gives the app the main menu #7 asks for: without one, AppKit finds no key equivalents for a text field.

## What the probe found

All on 2026-12-09, read-only, with `HOMEBREW_NO_AUTO_UPDATE=1`: the source of Homebrew 7.0.20, and runs of `brew search`, `brew desc --search`, `brew info --json=v2`, a check's two runs, and five `brew install --dry-run`; and Homebrew's API data in `~/Library/Caches/Homebrew/api`. The formula dry-run fetched hello's bottle manifest into Homebrew's cache; nothing else changed.

| Item | Fact |
|---|---|
| `brew search TEXT`, piped | Bare names, one a line: the formulae, a blank line only when both kinds are found, then the casks. Without a terminal no name is decorated (`utils/output.rb`, `pretty_install_status`) and no header or hint is printed (`cmd/search.rb`) |
| What it matches | The text against formula names, aliases and cask tokens, ignoring case and anything but letters, digits, `@` and `+` (`search.rb`, `simplify_string`), plus fuzzy formula names and spelling-corrected cask tokens; `/…/` is a regular expression. A package that cannot load, or a formula for another platform that is not installed, is left out |
| No match, bad input | Exit 1: `Error: No formulae or casks found for "zzqqxx".`, or `Error: /[/ is not a valid regex.`, on stderr. `--` ends the options: `brew search -- -x` lists what `brew search x` does, as `-` is ignored |
| `brew search --formula -- TEXT` | That kind only: the same names as the formula group of `brew search -- TEXT` (`search.rb`, `search_names`). wget 0.46 s; "a" 1.72 s, and 1.83 s with `--cask`. None of that kind: exit 1, `Error: No formulae or casks found for "wget".` |
| Time | 0.33–0.64 s for wget, fire, go, git, node and docker; "a": 3.48 s and 8,430 names (3,591 formulae, 4,839 casks) |
| Order | Formulae by the name before any `@`, then its version, so `go` comes before `go@1.24`; then fuzzy matches. Casks by token, spelling corrections among them (`search.rb`). "go" finds 248 formulae, the formula go 81st |
| Network | `search`, `desc` and `info` are not auto-update commands: each fetches Homebrew's API data only when it is older than 7 days, and with `HOMEBREW_NO_AUTO_UPDATE` never, unless it is missing (`api.rb`, `fetch_api_files!`; `utils/auto-update.sh`). `install`, like `outdated` and `upgrade`, refreshes data older than 450 s and updates Homebrew once a day |
| `brew desc --search TEXT` | Names and descriptions in one run (0.31 s), under `==> Formulae` and `==> Casks`, exit 0 when nothing matches. But it reads a cache that here lists 124 packages since removed (97 casks, 27 formulae) and misses 206 current ones (114 casks, 92 formulae), and lists the cask trojanx, which `brew info` cannot load |
| `brew info --json=v2 --formula\|--cask NAMES` | 0.3–0.6 s for up to 200 names (622 KB). The 3,591 formulae "a" finds: 2.41 s, 11 MB, and 3,589 entries, as 17 aliases (golang, java, apache2, …) fold into the 15 formulae they name. One name it cannot load fails the whole run, exit 1 and no JSON. A formula has `full_name`, `desc`, `versions.stable`, `installed` (a list, empty if not installed), `deprecated`, `disabled`; a cask has `full_token`, `name` (a list of display names), `desc`, `version` (firefox@nightly's: `164.0a1,2026-12-09-08-51-51`), `installed` (the version, or null), `deprecated`, `disabled`. Of the 3,589, 196 are deprecated, 68 disabled, 37 installed. No `desc` is null in Homebrew's data today |
| Formula and cask of one name | No name is both (8,767 formulae, 7,902 casks), but 14 formula aliases are cask tokens: alloy, chipmunk, cutter, dash, elan, iceberg, mediainfo, mist, nova, onedrive, rio, singularity, sloth, stack. `brew info --json=v2` without a kind option sorts names into `formulae` and `casks`, and takes such a name as the formula: `brew info --json=v2 dash` gives the formula dash-shell, not the cask dash |
| A check | `brew outdated --json=v2` 0.48 s, `brew info --json=v2 --installed` 0.47 s |
| `brew install --dry-run` | `--formula hello`: 0.98 s, `==> Would install 1 formula:` then `hello 2.12.3 (54.6KB)`, having fetched the bottle manifest. `--cask firefox`: 0.38 s, `==> Would install 1 cask:` then `firefox`, nothing fetched. The disabled cask firebase-admin: exit 0, "Would install 1 cask", as if it could be. An installed cask: nothing printed. `--formula` and `--cask` in one run are refused |
| `brew install` | Ask mode as for upgrades: `--yes` (`-y`, `--no-ask`) skips the question, and without a terminal it is skipped anyway (`cmd/install.rb`). It upgrades a named package that is installed and outdated, unless `HOMEBREW_NO_INSTALL_UPGRADE`, and upgrades the outdated dependents of the formulae it installs, unless `HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK`. A formula dry-run lists those upgrades ("Would upgrade"); a cask dry-run leaves installed casks out (`print_dry_run_casks`, `include_installed: false`). Casks that install a `pkg` run `sudo`, as upgrades do |
| Taps | None besides Homebrew's own (`brew tap` lists none) |
| AppKit | objc2-app-kit 0.3.2's default features include NSSegmentedControl, NSSearchField (`setSendsWholeSearchString`: its action on Return and on clearing), NSMenu and NSMenuItem: no crate to add. The app sets no main menu (#7) |

## Design

### The window

One window, two tabs (decision 1). A segmented control at its top chooses Upgrade or Install; the title follows it: "Upgrade Homebrew Packages" or "Install Homebrew Packages". The foot, the output view and the run phases are shared, so one upgrade or install runs at a time, by the window's own state as well as the worker's.

```text
┌ Install Homebrew Packages ───────────────────────────────────────────────┐
│                          [ Upgrade | Install ]                           │
│ 🔍 fire                                                                  │
│ Package                          Version   Description                   │
│ ▾ Formulae (6)                                                           │
│     ☐ arrayfire                  3.10.1    General purpose GPU library   │
│     ☐ firebase-cli               15.38.1   Firebase command-line tools   │
│       …                                                                  │
│ ▾ Casks (16)                                                             │
│       firebase-admin (disabled)  1.0.1     (Firebase Admin) Admin user … │
│     ☐ firefly-shimmer (deprecated) 2.2.2   (Firefly Shimmer) Official w… │
│     ☐ firefox                    162.0     (Mozilla Firefox) Web browser │
│       …                                                                  │
│ ──────────────────────────────────────────────────────────────────────── │
│ 1 ticked                                       [Select None] [Install…]  │
└──────────────────────────────────────────────────────────────────────────┘
```

- Upgrade… (⌘U) and Install… (⌘I) in the status menu open the window on their tab and bring it to the front. They switch tabs only while the window is browsing; during a dry-run, with the box showing, or during a run, they bring it to the front as it is.
- Each tab keeps its own ticks. The Upgrade tab's foot is as now: Select All, Select None, Upgrade…. The Install tab's is Select None and Install… (decision 7: no Select All, as a search can find hundreds).
- During a run the output takes the place of both tabs, as it takes the tree's now; Done brings back the tab the run came from.

### Searching

Return in the search field sends its text to the worker, trimmed; an empty text sends nothing and empties the list and its ticks. While a search runs, the foot reads "Searching Homebrew for “fire”…" with the spinner. The worker runs, one at a time with everything else (decision 8):

1. `brew search -- TEXT`, with `HOMEBREW_NO_AUTO_UPDATE=1` (decision 4), under the check's 5 min limit. `--` keeps a text that starts with `-` from being read as an option.
2. Its names: with a blank line, formulae before it and casks after. Without one they are all of one kind, and `brew search --formula -- TEXT` tells which: the same names and exit 0 if formulae, nothing on stdout and exit 1 if casks; anything else fails the search, naming what it printed. `brew info` without a kind option cannot tell: it takes dash, a cask token and a formula alias, as the formula. A line holding a space, or a third group, fails the search as output that does not parse, so a change in brew's format shows rather than misleads.
3. In each kind, a name equal to the text (ignoring case, or the last part of a tap's full name) moves to the front; then the first 100 are kept and the count of all is kept beside them (decision 3).
4. `brew info --json=v2 --formula NAMES` and `brew info --json=v2 --cask NAMES`, each when it has names, with `HOMEBREW_NO_AUTO_UPDATE=1`. The list shows what `brew info` returns, in its order: canonical names, so an alias that `brew search` gave (golang) shows as the formula it stands for (go).

A search that exits 1 shows the last line of its reason along the foot, which is brew's own: `Error: No formulae or casks found for "zzqqxx".` or `Error: /[/ is not a valid regex.`; an `info` that fails shows "brew info failed: …" the same way. The log gets a line for each search: "brew search -- fire: 6 formulae, 16 casks", or "failed: …". Quit cancels a running search as it cancels a check.

A search's results replace the list only if they are for the text last sent; an older search's are dropped. Ticks stay on packages that the new list holds and that can still be ticked; the rest drop (decision 10).

### The Install tab's list

- A group per kind found: "Formulae (6)", "Casks (16)", the count of all found; under it the packages kept. When more were found than kept, the group ends with "3,491 more not shown: a longer text narrows the search".
- Columns: Package, Version (a formula's stable version, a cask's version cut at its first comma, as the menu shows it), and Description (`desc`; a cask's display names come first in brackets, as `brew desc` prints them: "(Mozilla Firefox) Web browser").
- An installed package says "(installed)" and a disabled one "(disabled)", and neither has a tick box: `brew install` would only say it is installed, and a disabled one's dry-run passes while its install fails. A deprecated one says "(deprecated)" and has a tick box: brew installs it with a warning (decision 5).
- When an install ends, the window sends the same text again, so the list shows what is now installed (decision 11).

### Installing

As an upgrade, with the verb `install` (decision 6). Install… asks the worker for `brew install --dry-run --formula NAMES`, then `--cask NAMES`, each when it has names, under Homebrew's update rules, with `HOMEBREW_NO_ENV_HINTS=1` and the 5 min limit. The box:

```text
Install with Homebrew?

You ticked hello, firefox. Homebrew would do what is listed below, which
can include packages the ticked ones need and upgrades of installed
packages. Brew Manager does not uninstall: to remove a package, run
brew uninstall in Terminal.
┌──────────────────────────────────────────────┐
│ ==> Would install 1 formula:                 │
│ hello 2.12.3 (54.6KB)                        │
│                                              │
│ ==> Would install 1 cask:                    │
│ firefox                                      │
└──────────────────────────────────────────────┘
                                [Cancel] [Install]
```

Install runs `brew install --yes --formula NAMES`, then `--cask NAMES`, the casks even after the formulae failed, with `HOMEBREW_NO_AUTO_UPDATE=1`, `HOMEBREW_NO_ENV_HINTS=1` and `SUDO_ASKPASS` as for upgrades, no time limit, Stop by SIGINT, and the last 10,000 lines of output. The foot reads "Installing…", then "Install finished", or a line for each run that failed ("brew install --cask failed: …"), then "Stopped" if Stop ended one. A check runs as soon as it ends (`Trigger::Installed`). Quit during an install asks "Stop the install and quit?". The menu's second line reads "Installing…" meanwhile, and Upgrade… stays enabled, as the window shows the run.

### The worker

The upgrade's request, commands and results take a verb, `Verb::Upgrade` or `Verb::Install`, so installs run on the code upgrades run on:

| Now | Becomes |
|---|---|
| `src/upgrade.rs` | `src/request.rs`, holding `Verb` too |
| `Request::new(keys)` | `Request::new(verb, keys)`; still never empty, and still refuses a name that is empty or starts with `-` |
| `Batch::upgrade_command` | `Batch::run_command`; it and `dry_run_command` build `brew <verb> …` |
| `Upgraded`, `Input::Upgrade` | `Ran`, `Input::Run` |
| `Observer::upgrade_output`, `upgraded` | `run_output`, `ran` |
| `Status::upgrading: bool` | `Status::changing: Option<Verb>` |
| `Phase::Upgrading` | `Phase::Running` |
| `Schedule::upgraded()` | `Schedule::ran(verb)`: `Trigger::Upgraded` or `Trigger::Installed` |

New: `Input::Search(Query)` and `Observer::searched(&Search)`.

### The main menu (#7, decision 9)

Set at start; macOS sends a key window's ⌘ keys through it:

- Brew Manager: Quit Brew Manager (⌘Q), through the status menu's `quit:`, so it asks during a run.
- File: Close (⌘W), `performClose:`.
- Edit: Undo (⌘Z), Redo (⇧⌘Z), Cut (⌘X), Copy (⌘C), Paste (⌘V), Select All (⌘A), AppKit's standard actions.

Close and the Edit items have no target, so the first responder answers them, and their menus enable them by AppKit's validation; the status menu still enables its items as its model says.

### The status menu

```text
…
Upgrade…                    ⌘U
Install…                    ⌘I   always enabled
Check Now                   ⌘R
Open Log                    ⌘L
Quit Brew Manager           ⌘Q
```

### Code

| Path | Change |
|---|---|
| `src/menu_model.rs` | the main menu's entries; `Action::Install` and the first responder's actions; Install… ⌘I; "Installing…" |
| `src/app/menu.rs` | the main menu rendered, Close and the Edit items with no target; `install:` on the target |
| `src/upgrade.rs` → `src/request.rs` | `Verb`; requests, commands and results by verb, as under The worker |
| `src/search.rs` | new: `Query`; the `brew search` and `brew info` commands; parsing their output; the kind check; the order and the cap; `Search`, `Results`, `Available` |
| `src/worker.rs`, `src/schedule.rs`, `src/status.rs` | `Input::Search`, `Observer::searched` and the renames; `Status::changing`; `Trigger::Installed`; the log lines |
| `src/window_model.rs` | tabs; the Install tab's search, list and ticks; every text by verb |
| `src/app/window.rs` | `Packages`, was `Upgrades`: the segmented control, the search field, the results outline, Install… |
| `src/app/mod.rs` | the main menu at start; the observer hands searches to the window |
| `tests/fixtures/fake-brew` | also takes `search [--formula] -- TEXT`, `info --json=v2 --formula\|--cask NAMES` and `install --dry-run\|--yes --formula\|--cask NAMES`, and still changes nothing |
| `tests/fixtures/` | `search-fire.txt`, `search-wget.txt`, `search-go.txt` and `info-found.json`: this Mac's output, the last cut down |
| `README.md`, `CLAUDE.md` | as in step 6 |

## Steps

Each step ends with a checkpoint commit by explicit paths (`feat(#7): …`, `feat(#8): …`, `docs(#8): …`) once the gate is green, then a push (never force). The gate: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. Each step's tests are checked with hand-made mutants in a scratch copy, each test run alone under a watchdog; the Outcome lists them. No test runs a real `brew install`, dry-run included; the real-brew test adds only `brew search` and `brew info`, with `HOMEBREW_NO_AUTO_UPDATE=1`. A real install runs only in step 6's Done check, with your go-ahead.

### Step 1: the main menu (#7)

Work: `menu_model::main_menu`; `Action::Close`, `Undo`, `Redo`, `Cut`, `Copy`, `Paste` and `SelectAll`, which `menu::selector` maps to `performClose:`, `undo:`, `redo:`, `cut:`, `copy:`, `paste:` and `selectAll:`, set with no target; `menu::render_main`; `app::run` sets the main menu.

Tests:
- `menu_model` unit: the main menu's three menus, their items in order, each with its key (`Z` for Redo, which AppKit reads as ⇧⌘Z) and its action.
- `tests/appkit_menu.rs`: the rendered main menu has those items and key equivalents; Quit's action is `quit:` with the target, and performing it runs the target's quit closure once; every other item's action is AppKit's selector, with no target; the main menu's menus enable by validation and the status menu's do not.

Done: gate green. Then, with `HOMEBREW_NO_AUTO_UPDATE=1 cargo run`: Upgrade… opens the window; ⌘W closes it; Upgrade… again, then ⌘Q quits. You check it by eye, and I record whether the menu bar shows the app's menus while its window is in front.

### Step 2: installs in the worker

Work: `Verb` and the renames under The worker; `Request::new(verb, keys)`; commands by verb; `Trigger::Installed`; log lines that name the verb; "Installing…" in the menu; the finish texts by verb in the window model. The stand-in takes `install --dry-run` and `install --yes` as it takes `upgrade` ("Would install --cask NAMES", "==> Installing …", "==> Installed …", the same failure and block settings), and refuses `install` with no names or with a name starting with `-`.

Tests:
- request: an install request for nothing fails "there is no package to install", and one with a name starting with `-` is refused; the dry-run (`install --dry-run --formula hello`, `HOMEBREW_NO_ENV_HINTS=1`) and the run (`install --yes --cask firefox`, `HOMEBREW_NO_AUTO_UPDATE=1`, `HOMEBREW_NO_ENV_HINTS=1`, `SUDO_ASKPASS` given or removed), argument by argument.
- schedule: an install's end makes a check due at once, with `Trigger::Installed`, even just after a check.
- worker, with the stand-in and the input clock: an install plan runs `install --dry-run --formula …` then `--cask …`, and the observer gets both texts; an install hands over each line in order, then its result, with `Status::changing` `Some(Install)` then `None`, then one check with trigger `Installed`; a failing formula install still runs the casks; a stop ends a blocked install "Stopped" through SIGINT; the stand-in refused nothing.
- menu model: "Installing…" during an install, and Upgrade… enabled then.
- window model: "Install finished", "brew install --cask failed: …".
- Every existing test passes, changed only by the renames.

Done: gate green.

### Step 3: searches in the worker

Work: `src/search.rs`; `Input::Search`, `Observer::searched`, the search's groups in the `Canceller`, the log line. The stand-in takes `search -- TEXT` and `search --formula -- TEXT` (a search without `--` is refused), printing the file `FAKE_BREW_SEARCH` or `FAKE_BREW_SEARCH_FORMULA` names, or, when that is unset, writing `Error: No formulae or casks found for "TEXT".` on stderr and exiting 1; and `info --json=v2 --formula|--cask NAMES`, printing `FAKE_BREW_INFO_FOUND` and exiting with `FAKE_BREW_INFO_FOUND_EXIT`. It logs each search's and info's `HOMEBREW_NO_AUTO_UPDATE`. Fixtures: `search-fire.txt` (two groups), `search-wget.txt` (one) and `search-go.txt` (go 81st of 248 formulae) are this Mac's output; `info-found.json` is this Mac's `brew info --json=v2` cut to arrayfire, gh (installed), go, firefox, firefox@nightly (a version with a comma), claude (installed), firebase-admin (disabled) and firefly-shimmer (deprecated).

Tests:
- search unit: a blank text is no query; the commands `search -- TEXT` and `search --formula -- TEXT`, the text one argument, and `info --json=v2 --formula NAMES` and `--cask NAMES`, each with `HOMEBREW_NO_AUTO_UPDATE=1`; two groups give formulae and casks, one group names of a kind still to be told, trailing blank lines nothing; a line with a space, and a third group, fail naming the line; the kind check: the same names are formulae, exit 1 with nothing printed casks, other names or other output a failure naming them; go moves from 81st to first, and a `/…/` text keeps brew's order; the cap keeps 100 of each kind and the count of all; the info fixture's rows: version, description with a cask's names first, installed, disabled, deprecated, a null `desc` as no description; unknown fields ignored, a missing one named, text that is not JSON failing with serde's line and column.
- worker, with the stand-in: a search runs `search -- fire`, then `info --json=v2 --formula …`, then `info --json=v2 --cask …`, each with `HOMEBREW_NO_AUTO_UPDATE=1`, and the observer hears its results; a one-group search runs `search --formula -- TEXT`, then `info` with `--formula` when that printed the same names and with `--cask` when it exited 1 printing nothing; a search that finds nothing gives brew's error as the reason and runs nothing more; an `info` that fails gives "brew info failed: …"; `cancel` ends a blocked search as cancelled; the log lines.
- real brew (`tests/real_brew.rs`, whose module comment then speaks of two tests): the search code for "wget", run against the real brew under `HOMEBREW_NO_AUTO_UPDATE=1`: its three runs exit 0 and parse, with wget among the formulae.

Done: gate green.

### Step 4: the window model

Work: `window_model.rs`: `Tab` and the tab's ticks; the Install tab's query, search state and list; its nodes and rows; `search`, `searched`, `open`; requests by tab; buttons and statuses by tab; every text by verb; after an install, the text to search again.

Tests:
- tabs: Upgrade first; `open(Install)` switches while browsing, and not while asking, with the box up, or during a run.
- list: a group per kind found with the count of all; packages in the order given; "N more not shown: a longer text narrows the search" when more were found than kept; version and description columns; "(installed)" and "(disabled)" without a tick box, "(deprecated)" with one.
- search: a blank text sends nothing and empties the list and its ticks; a text is sent once and shows "Searching Homebrew for “fire”…"; an older search's results change nothing; a failure shows its reason's last line; a new list keeps ticks only on packages it holds that can be ticked.
- ticks and requests: each tab's ticks apart; Install… asks with an install request of the Install tab's ticks; Select None clears that tab's ticks only; the Install tab has no Select All.
- an install's phases: its status while asking, the box's message and informative text for 1, 3 and 5 ticks, "Installing…", the finish texts, Quit's question; when an install ends, the text to search again.
- Every upgrade test passes, changed only by the renames.

Done: gate green.

### Step 5: the window

Work: `src/app/window.rs`: `Upgrades` becomes `Packages`; the segmented control; the Install tab's search field and its outline view (Package, Version, Description), whose data source and delegate is the window's target, which tells the two outline views apart; Install… in the foot; titles by tab; the search field focused when the Install tab shows. Install… in the status menu; the observer hands searches to the window; after an install the window sends the search again.

Tests:
- `tests/appkit_window.rs`: the segmented control's two segments, and choosing Install shows the search field and the results, hides the tree, and retitles the window; the search field's action sends `Input::Search` with the trimmed text, and shows the spinner and "Searching Homebrew for “fire”…"; `searched` fills the results outline with its groups, rows, columns and tick boxes, "(installed)" without one; a tick enables Install… and Select None; Install… sends `Input::Plan` with an install request; the box's texts, then Install (Return) and Cancel (Escape); Install sends `Input::Run`; output lines append; the end's text, then `Input::Search` with the same text; Done brings back the Install tab; Quit during an install asks "Stop the install and quit?". The existing window tests pass, changed only by the renames and where the tree now sits.
- `tests/appkit_menu.rs`: Install… with ⌘I after Upgrade…, enabled before any check, with the action `install:` and the target.

Done: gate green. With `HOMEBREW_NO_AUTO_UPDATE=1 cargo run`: Install… opens the window on the Install tab, the search field focused; "wget" and Return lists wget and its relatives; ⌘V pastes into the field and ⌘A selects its text; ticking hello and Install… brings the box with brew's dry-run; Cancel goes back. Nothing is installed. You check it by eye.

### Step 6: real installs, docs, close

1. With your go-ahead, `cargo xtask install`, then in the installed app: search "hello", tick hello, Install…: the box lists hello; Install: its output streams, "Install finished", the check runs, and the list shows "hello (installed)". Then a cask you choose, such as `font-fira-code` (a few MB, no sudo). You remove both afterwards with `brew uninstall`, as the app removes nothing.
2. `README.md`: the intro; Install… and "Installing…" in What it shows; a section on installing; a check as soon as an install ends; what a search and an install run, and their environments; the log's search and install lines; the tests' rule. `CLAUDE.md`: its first paragraph (the app installs only what you tick and confirm, and removes nothing); in its Homebrew section, that tests never run `brew install`, dry-run included, and a real install only in a Done check; that `brew install` asks unless given `--yes`; and that piped `brew search` prints bare names, with a blank line between kinds only when both are found, and exits 1 when nothing matches.
3. Declaration comments say what the code does now. Fill in Outcome, post the closing comments, and close #8 and #7 by hand.

Done: docs pushed; #8 and #7 closed.

## Self-review

| Risk | Answer | Cost |
|---|---|---|
| A short text finds thousands | the first 100 of each kind get details and rows, an exact match first, with the count of all | "a": 3.5 s, then about 0.6 s of `brew info` |
| A package found cannot be installed | a disabled one has no tick box; for any other, the dry-run or the install says why, in brew's words | none |
| The search's data is as old as the last check | the dry-run refreshes it before an install, by Homebrew's rules | at most the check interval, 6 h unless `check_interval_hours` says otherwise |
| `brew search` changes its piped format | a line with a space or a third group fails the search as output that does not parse, naming the line | a failed search until fixed |
| One group, so the kind is unknown | `brew search --formula -- TEXT` tells which, and `brew info` runs with that kind, so the cask dash stays the cask and does not become dash-shell, the formula its alias names | one more run when one kind is found, 0.3–0.5 s |
| `brew info` cannot load a name `brew search` listed | the search fails with brew's reason; `brew search` leaves out what cannot load, so this needs a package that loads for one and not the other | that search shows no list |
| `brew desc --search` would also match descriptions | not used: its cache here lists 124 removed packages and misses 206 current ones | descriptions are shown, not searched |
| An install brings more than was ticked | the box shows brew's own dry-run: dependencies, upgrades of outdated dependencies and dependents | 0.4–1 s per box |
| A disabled cask's dry-run passes | disabled packages have no tick box | none |
| An install needs sudo | the askpass helper, as for upgrades | none |
| Searching during a run | the output covers both tabs, so the field cannot be used; search after Done | waiting for the run |
| A search waits behind a check | the spinner shows; a check takes about 1 s | about 1 s |
| Ticks out of sight | a new list drops ticks on packages it does not hold; the foot counts the ticks | re-ticking after a new search |
| A tab switch under the box | the menu items switch tabs only while browsing | none |
| An accessory app's main menu not taking ⌘ keys | step 1's Done check shows it; if it does not, the window takes them itself, overriding `performKeyEquivalent:` to send the Edit and Close actions to the first responder | a window subclass |
| Quit during an install | asks, then stops it and quits once brew has ended, as during an upgrade | none |
| The renames touch many tests | mechanical: no assertion changes but the names | one step's diff |
| The log grows by a line per search | as for checks | about 80 bytes a search |

Assumptions:

- Homebrew 7 keeps `brew search`'s piped format, `brew info --json=v2`, `brew install --dry-run` and `--yes`, and `SUDO_ASKPASS`, as probed.
- macOS sends an accessory app's key window's ⌘ keys through its main menu, as for any app; step 1 checks it.

Not in this plan: uninstalling, reinstalling, a chosen version or `--HEAD`, adding taps, searching descriptions, #3, #6, #9 and #10.

## Decisions for you

1. One window, two tabs (Upgrade, Install), sharing the foot, the output and one run at a time. Alternative: a second window, Install Homebrew Packages; then each window must know of the other's run, and Quit must ask about both.
2. Install… (⌘I) in the status menu, after Upgrade…, always enabled. Alternative: "Search…" with ⌘F.
3. Details and rows for the first 100 found of each kind, a name equal to the text first, and the count of all. Alternatives: 50; or all, which for "a" adds 2.4 s and 11 MB of `brew info`.
4. Searches run with `HOMEBREW_NO_AUTO_UPDATE=1`: no network unless Homebrew has no API data at all, so they work offline, on the data the last check fetched; the dry-run refreshes it before an install. Alternative: Homebrew's own rule, which fetches the API data (about 17 MB) when it is older than 7 days.
5. Installed and disabled packages have no tick box; deprecated ones have one. Alternative: installed ones tickable, so `brew install` upgrades an outdated one or says it is up to date.
6. An install runs as an upgrade does: the box with brew's dry-run, then `--yes` with `HOMEBREW_NO_AUTO_UPDATE=1`, the askpass helper, Stop, a check as soon as it ends, and Quit asking first. Alternative: `HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK=1`, so an install upgrades no outdated dependents.
7. No Select All on the Install tab. Alternative: Select All there too.
8. Searches run on the worker, one brew at a time, so a search waits behind a running check. Alternative: a thread of their own, which keeps a search from waiting but breaks the one-brew-at-a-time rule the README states.
9. Step 1 gives the app #7's main menu, with Cut, Paste and Undo too, since the search field needs ⌘V; it closes #7. Alternative: #7 on its own plan first; or later, with the field taking typing only meanwhile.
10. A new search keeps ticks only on packages it lists. Alternatives: each search clears every tick; or ticks kept across searches, shown in a group of their own.
11. When an install ends, the window searches again for the same text, so the list shows what is now installed. Alternative: the list stays as it was until you search again.

## Outcome

Filled in as the steps land.

| Step | Commit | Deviation from the plan above |
|---|---|---|
| 1 | `feat(#7): the main menu, for ⌘Q, ⌘W and the Edit keys` | `Action::for_first_responder` tells AppKit's actions (Close and the Edit items) from the app's own. `menu::render` and `menu::main_menu` share `fill`, which sets `autoenablesItems` as an `Enabling` says (as modelled for the status menu, by validation for the main menu) and gives an item the target only for the app's own actions. Added: `command_q_through_the_main_menu_quits_once` sends ⌘W, ⌘Z, ⌘X, ⌘C, ⌘V and ⌘A, then ⌘Q, to the main menu as key events (`NSMenu::performKeyEquivalent`): only ⌘Q quits, once, and the worker hears nothing. The validation test checks that with no window in front only Quit is enabled, and that the status menu keeps Upgrade… disabled as modelled though the target answers `upgrade:`. Mutants, each test run alone under a 60 s watchdog (the AppKit test as one run, its tests in turn), control green, all 13 killed: Close sent to the target; Quit sent to the first responder; the main menu, the status menu or the submenus enabled the other way; Redo without ⇧; Close sending `close:`; Cut and Copy swapped; no separator in Edit; no Select All; Quit on W; Quit opening the window; AppKit's actions given the target. Not under test: `app::run` setting the main menu, as no test runs the app. The Done check by eye runs with step 5's, which needs the app running too. Gate green, 376 tests |
| 2 | `feat(#8): installs in the worker` | `Observer::checked` hears the check's `Trigger`, so the worker tests see that the check after an install is `Installed` and after an upgrade `Upgraded`: the trigger shows nowhere else but the log; the app's observer ignores it. `Batch::dry_run_text` and `Batch::run_text` give the command as the log and a failed plan name it ("brew install --dry-run --formula hello"), unit-tested. The window's own names follow the worker's: `Window::ran`, and `Upgrades::run_output` and `ran`; `Quit::AfterUpgrade` and Quit's question wait for step 4, which makes every text by verb. The stand-in's `FAKE_BREW_UPGRADE_BLOCK` is `FAKE_BREW_RUN_BLOCK`, for both verbs, and its install says "Would install …", "==> Installing …", "Warning: a stand-in installs nothing", "Error: the install failed" and "==> Installed …". The worker tests that installs repeat (a plan; a run, then a check; the casks after the formulae fail; a stop) share their bodies with the upgrade tests through helpers, their assertions unchanged but for the check's trigger, and the stop test's check that the stand-in refused nothing; `change_runs` and `change_args`, were `upgrade_runs` and `upgrade_args`, list both verbs' runs. Added too: `a_failing_install_dry_run_names_its_command`, `the_ticks_make_an_upgrade_request` (the window model), `a_request_keeps_its_verb_in_each_batch`. `NO_ASKPASS` says "an upgrade or install that needs sudo fails"; `CLAUDE.md` names `request::Request`. Mutants, each test run alone under a 60 s watchdog, control green, all 19 killed: install's command `upgrade`; commands always `upgrade`; batches losing the verb; an empty request always "to upgrade"; the texts always `upgrade`; the run's text `--dry-run`; the check after every run `Upgraded`, or every run `Installed`; the status saying upgrade during an install; the status never clearing; `checked` hearing `Start` for every check; a failed plan naming the run; an install's check `Upgraded` in the schedule; a run's check never cleared; "Upgrading…" during an install; Upgrade… enabled during upgrades only; an install's end "Upgrade finished"; a failed install naming `brew upgrade`; the ticks making an install. Not under test: that the run's log line uses `Batch::run_text`, as no test reads the worker's log. Gate green, 389 tests |
| 3 | `feat(#8): searches in the worker` | `brew::Run::wait_exited` gives how brew exited whatever its status (`Exited`: its status, stdout and stderr), so the kind check reads `brew search --formula`'s exit 1 with nothing printed; `wait`, `wait_lines` and `wait_exited` share `finish`, which returns a private `Finished`. `worker::search` is public, as `check` is, so `tests/real_brew.rs` runs it. A line of `brew search` output fails the search if it holds any whitespace, not only a space, or starts with `-`. A text names a package by its whole name too, so "user/tap/go" moves that tap's go first; a `/…/` text needs no check of its own, as it names no package. The stand-in's `FAKE_BREW_SEARCH_BLOCK`, a FIFO as `FAKE_BREW_RUN_BLOCK` is, blocks a search for the cancel test. `search_log_line` gives a search's log line, unit-tested. Added too: `a_formulas_flags_are_its_own`; the missing-field test covers all four fields that may be null; `wait_exited` tests in `tests/brew_run.rs`; worker tests for `brew search` output and `brew info` output that do not parse. Mutants, each test run alone under a 60 s watchdog, control green, all 53 killed: the text not trimmed; a blank text a query; names matched with case; a full name not naming its package; a tap name's first part naming it; the search without `--`; the kind check asking for casks; no `HOMEBREW_NO_AUTO_UPDATE`; `info` always `--formula`; the search's and the kind check's texts losing `--` or `--formula`; blank lines at the end counted; a third group restarting the second; a name holding whitespace, a tab or a leading `-`; one group taken as formulae; exit 1 taken as casks whatever it printed; as many names taken as the same names; the kind check's order having to match; the named one last; no cap; a cap of 99; the count of those kept only; a cask's names not shown, joined by a space, as empty brackets, or alone giving no description; no cask or no formula installed; a cask's or a formula's flags swapped; a formula with no version; each of the four fields that may be null read as null when missing; casks never described; the summary always plural; the log line with no counts or no command; one group's kind swapped either way; `brew info`'s failure not named; the search not heard; a search's group not handed over (the cancel test hangs to the watchdog); `brew info` run with no names; output that does not parse not named, from `brew search` or `brew info`; casks described as formulae; `wait_exited` dropping stdout or stderr; every exit status succeeding. Not under test: that `run_search` writes its log line, as no test reads the worker's log; and that it clears the search's group from `running` when the search ends, as a check and a plan do, since nothing shows a group that is no longer running. Gate green, 426 tests |
| 4 | `feat(#8): the window model's Install tab` | The Install tab's rows have types of their own, `Found` (a group, a package, or the row that says how many more were found) and `FoundRow` (title, version, description, tick), beside the Upgrade tab's `Node` and `Row`. `Controls::tree` is `list`, and the new `Controls::tabs` says whether the tabs and the search field take clicks and text: while browsing. `Confirmation::yes` is the box's yes button, "Upgrade" or "Install"; `Window::quit_question` gives Quit's question by verb in place of `QUIT_QUESTION`, and `quit_asks` is private; `Quit::AfterUpgrade` is `Quit::AfterRun`; the box's text for a plan brew printed nothing for names the verb, in place of `NOTHING_LISTED`. `Window::ran` returns the text to search for again after an install; the app's window ignores it until step 5, as nothing in it opens the Install tab before then. While a new search runs, the list shows the last answer's; a failed search empties the list and its ticks, and the foot shows the reason's last line that is not blank; Return with the text of the search still running sends nothing. A search sent, a blank text and a tab switch clear a failed plan's reason. A package found names one state, the first that holds of installed, disabled and deprecated, so firebase-admin, deprecated and disabled, says "(disabled)", as the design shows it. The Install tab's counts have commas: "Formulae (3,591)". In the app, only what the model's changes need: Upgrade… and Install… send `askAboutTicked:`, was `upgradeTicked:`; Install… joins the foot's buttons, hidden on the Upgrade tab; the box's yes button and Quit's question come from the model; `tests/appkit_window.rs` checks an install box's button and Quit's install question. Mutants, each test run alone under a 60 s watchdog (the AppKit test as one run), control green, all 59 killed: a tab switching in any phase; opening the tab showing clearing a failed plan's reason, or a switch keeping it; a new check filtering the Upgrade tab's ticks by the tab showing; a blank text keeping the list or the reason; an answered text never sent again, or a running one sent again; a search sent not running, or keeping the reason; the search field working in any phase; any answer taken; an answer leaving its search running; a failure keeping the list, or a list keeping the failure; a new list keeping every tick; a kind found none having a group; a group that lists all having a "more" row; counts without commas, or with a leading one; a cask's version not cut; no description; every package found having a tick box; "more" counting all; deprecated named before disabled; a disabled or an installed package tickable; the Install tab ticking the tree's packages; Select All on the Install tab; Select None clearing the Upgrade tab's ticks; every request an upgrade; the Install tab's verb or title the Upgrade tab's; an upgrade, or an install quit during, searching again; the search after an install not running; a late end searching again; Quit always asking about an upgrade; a failed plan not shown; the asking status, the run status, the box's message or its nothing-listed text always about an upgrade; the tabs never taking clicks, or taking them after a run; the Upgrade tab showing the search; a failure not shown, or its first or a blank line shown; Install… taking clicks with nothing ticked; Select All taking clicks while asking; the Install tab counting the Upgrade tab's ticks; every key finding the first package; formulae listed as casks; Install… titled Upgrade…; the app's box always saying Upgrade, Quit's box always asking about an upgrade, or about an install during an upgrade; the tree hiding while asking. Gate green, 452 tests |
| 5 | `feat(#8): the window's Install tab` | `Upgrades` is `Packages`, as planned. `Sheets` is `Display`: `Display::Hold` also keeps the window from coming to the front, so a test can choose Install… and Upgrade… in the status menu (`install_and_upgrade_open_the_window_on_their_tabs`, in `tests/appkit_menu.rs`) with no window showing on the Mac that runs it; the menu's target calls `Packages::open(tab)`, and `show` is private. `TITLE` is gone: the title follows the tab, and the new `Tab::label` names the segments, "Upgrade" and "Install". The tabs' control is an `NSSegmentedControl` centred along the top, its segments 100 pt wide; under it the Upgrade tab's tree, or the Install tab's search field with its list under it; a run's output covers both. The search field is an `NSSearchField` that sends its text on Return, and when its cancel button empties it, not as each key is typed (`sendsWholeSearchString`); it shows "Search formulae and casks" while empty. Choosing a tab, by the control or the menu, while browsing gives the keys to the Install tab's search field or to the Upgrade tab's tree; while the tabs take no clicks (asking, the box, a run) the search field takes no text and gives up the keys, keeping the text typed. In the Install tab's list a group starts open and stays as it was across a new answer, a group's title is bold, the row that says how many more were found is grey, and a long description ends in "…". The window's Stop and Done send `stopRun:` and `doneWithRun:`, were `stopUpgrade:` and `doneWithUpgrade:`. `window::send_action` sends a control's action as a click on a segment or Return in the field does, for tests. Added too: `install_comes_after_upgrade_and_is_enabled_in_every_state` (menu model); in `tests/appkit_window.rs` a layout test (the tabs' control centred above both tabs' lists, the search field over the Install tab's list, which ends where the tree does) and the check that Upgrade… during a run leaves the keys where they are. Mutants, each test run alone under a 60 s watchdog (each AppKit test binary as one run), control green, all 42 killed: Install… on J, disabled until a run, before Upgrade…, opening the Upgrade tab, or sent to the first responder; `install:` opening the Upgrade tab, `upgrade:` the Install tab; Install… sending `upgrade:`; the Install segment saying Upgrade; the Install tab's outline listing the tree; the version column showing the description, or titled Installed; a long description not cut short; the list's tick boxes sending `tick:`, rows made while asking taking clicks, a tick looked for in the tree, a tick box that only ticks; every segment choosing Upgrade; the Install tab giving the keys to its list, the Upgrade tab to the hidden list; the keys moved while not browsing; Return sending nothing; a blank text leaving the list shown; an answer not shown; every group opening on each answer; groups starting closed; no search after an install; the title always the Upgrade tab's; the control not showing the tab; the tabs always taking clicks; the search field, or the Install tab's list, on the Upgrade tab; the tree on the Install tab; the search field keeping the keys while asking, always taking text, or losing the text typed as it gives up the keys; the list's tick boxes not redrawn, or read from the tree; no placeholder; the Install tab's list over the search field; the tabs not centred; the lists over the tabs. The keys moved while not browsing survived its first run, as AppKit gives no keys to a disabled field; the phases test then checked Upgrade… during a run, which killed it. Not under test: that the app's observer hands searches to the window, as no test runs the app; that the field sends nothing as keys are typed, as no test types; the bold group, the grey "more" row and the segments' width; that the items of rows that leave the list are dropped, as nothing shows a dropped item; and that `Display::Show` brings the window to the front, which a test would do on the Mac that runs it. The Done check by eye, with step 1's, waits for you. Gate green, 460 tests |
| 6 | `docs(#8): searching and installing in the README and CLAUDE.md`; this Outcome, `docs(#8): the plan's outcome` | `README.md` also has a section on the window: its two tabs, the confirmation and run output they share, tabs that switch only while the window shows a tab's list, Done going back to the tab the run came from, closing that hides the window, Quit's question, and its keys. `CLAUDE.md` also says that no test brings a window or alert to the front, as tests build the packages window with `window::Display::Hold`. Declaration comments: `Worker::canceller` and `Canceller` say they stop a search too. Gate green, 460 tests. Done check, 2026-12-12, in the app installed on 2026-12-10 by `cargo xtask install` with Rob's go-ahead: Rob searched for hello, ticked it and installed it, and the log reads "brew search -- hello: 3 formulae, 3 casks", "brew install --dry-run --formula hello: ok", "brew install --yes --formula hello: finished", "check (Installed): 18 outdated, 0 of them pinned", then the same search again; `brew list --versions hello` gives 2.12.3. His first search seemed to do nothing: he had not pressed Return, and the field sends its text only on Return. From the Upgrade tab he then upgraded ollama, gh, tailscale and z3 one at a time, each followed by a check within 1 s. Not run, as Rob chose to close #8 and #7 on what he had seen ("it seems fine; if later it turns out not so i will open new issue"): the cask install, the box's Cancel, wget's search, ⌘V and ⌘A in the search field, ⌘W and ⌘Q through the main menu, and whether the menu bar shows the app's menus while its window is in front. Found outside the plan, not fixed here: #11 (bug, checks, priority: normal; the repo has no milestones), checks back to back, one a second for 4 minutes, after the app's upgrade of fmt, googletest and libtiff on 2026-12-10 |
