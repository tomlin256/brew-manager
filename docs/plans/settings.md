# Settings…: the config from the menu

Closes [#3](https://github.com/tomlin256/brew-manager/issues/3).

Status: done 2026-12-13: approved 2026-12-12 with decisions 1 to 5 as recommended. All four steps landed; Rob closed the plan after Done check 4, leaving checks 5 to 7 for later. Deviations are under Outcome.

## Goal

The config, `config.toml`, sets how often the app checks, which brew it runs and whether it posts notifications. Today you edit it by finding its path in the README and its keys there too. Settings… puts it in front of you.

- Settings… (⌘,) in the menu opens the config the app reads, in a text editor (decisions 1 and 2).
- With no config yet, it first makes one holding every key, commented out at its default, with what each does and allows.
- The editor is the app macOS opens `.toml` files with, else TextEdit (decision 3).
- A saved edit that changes what the config says gets a check of its own within a minute, so a new interval applies, and a mistake shows as `?` with its reason in the menu, without waiting for the next check (decision 4).
- A curly quote, which TextEdit types for `"` while its Smart Quotes is on, gets a reason that names it.
- When the config cannot be opened, an alert says why.

## What the probe found

All on 2026-12-12, on this Mac (macOS 27.2.1, arm64). The app lookups ask LaunchServices and open nothing.

| Item | Fact |
|---|---|
| `.toml` to macOS | no type of its own: a `.toml` file's type is dynamic (`dyn.ah62d4rv4ge81k55rru`), which conforms to `public.data` only, not to text. A Mac where no app claims `.toml` has none to open it. Here Visual Studio Code claims it (`URLForApplicationToOpenURL:`), the only app that does |
| Other files | TextEdit opens `.txt` and a file with no extension; Visual Studio Code opens `.cfg`; no app opens `config.brew-manager-test`, an extension nobody claims. `URLForApplicationWithBundleIdentifier:` gives `/System/Applications/TextEdit.app` for `com.apple.TextEdit` |
| The app for plain text, by type | `URLForApplicationToOpenContentType:` takes a `UTType`: it needs the crate `objc2-uniform-type-identifiers`, which is not in `Cargo.lock` and not a default feature of `objc2-app-kit` 0.3.2, and macOS 12 |
| AppKit | with the default features, `objc2-app-kit` 0.3.2 has `URLForApplicationToOpenURL:`, `URLForApplicationWithBundleIdentifier:` and `openURLs:withApplicationAtURL:configuration:completionHandler:` (macOS 10.15), which reports a failure to a block; `block2` is already a dependency. No crate to add |
| The config here | none: `~/Library/Application Support/brew-manager/` holds only `state.json` |
| A curly quote | `brew_path = “/opt/homebrew/bin/brew”` fails "string values must be quoted, expected literal string" (toml 1.2.3), with a caret under the value: nothing says the quotes are wrong. The error carries the value's span (`12..40`). TextEdit has no settings of its own here, so it runs as shipped |
| When an edit applies | each check reads the config as it starts (`worker::check`), and its interval moves the pending check from then on (`Schedule::set_interval`). An edit waits for the next check: up to the interval, 6 h by default, or the next retry after a failed check |
| The worker's wakes | at least once a minute on the wall clock (`schedule::MAX_WAIT`), at each input, and after each check |
| ⌘, | the key macOS apps give Settings… (Preferences… before macOS 13); no item here has it |
| The gate | green on `main` at `fd3772f`: 460 tests |

## Design

### The menus

```text
…
Upgrade…                    ⌘U
Install…                    ⌘I
Check Now                   ⌘R
Open Log                    ⌘L   only while the app logs to its log file
Settings…                   ⌘,
Quit Brew Manager           ⌘Q
```

Settings… is enabled in every state, during an upgrade or install too. The main menu, which shows while the packages window is in front, gains it in its Brew Manager menu, where macOS apps keep it (decision 5):

```text
Brew Manager   Settings…            ⌘,
               ──────────────
               Quit Brew Manager    ⌘Q
```

### The file it opens

The config the app reads: `--config PATH` when given, else `~/Library/Application Support/brew-manager/config.toml`. When nothing is at that path, Settings… makes the file, holding the template below, and makes its folder first only if the folder is missing, so a file where the folder should be gives "Not a directory". It makes the file with `create_new`, which fails if anything is at the path, so it never writes over a file, even one made a moment before. A file already there is opened as it is; a folder there is an error.

```toml
# Brew Manager's settings. Each key is shown at its default, commented out:
# remove the # before a key to set it. A saved change applies within a
# minute; Check Now applies it at once.

# Hours from the start of a good check to the next check: a whole number,
# 1 to 24.
# check_interval_hours = 6

# The brew to run, as an absolute path. Left out, Brew Manager runs
# /opt/homebrew/bin/brew, else /usr/local/bin/brew.
# brew_path = "/opt/homebrew/bin/brew"

# Whether to post a notification when packages become outdated.
# notify = true
```

`config::template()` builds it from `DEFAULT_INTERVAL_HOURS`, `INTERVAL_HOURS`, `Config::default()` and `brew::BREW_PATHS`, so it cannot drift from what the code reads: its test removes each `# ` before a key and reads the defaults back.

When Settings… cannot open the config, the app comes to the front with an alert, as Open Log does: "Brew Manager cannot open its settings", then the path and what failed, such as "Not a directory (os error 20)", with OK. With no home folder, the alert gives the reason the menu gives for a failed check: "HOME is not set; set HOME to your home folder".

### Which app opens it

The app macOS opens `.toml` files with, as a double click in Finder does: Visual Studio Code here. Else TextEdit, which every Mac has, and which a stock Mac needs, since macOS gives `.toml` no type of its own and no app that comes with it claims it. That app comes to the front with the file. The open goes through `openURLs:withApplicationAtURL:configuration:completionHandler:`, whose block hears of a failure later, on a queue of its own: the app then shows the alert on the main queue.

### A changed config gets a check

Each check records what the config said when it read it: the config, or the reason it could not be read. `Outcome.config` becomes `Result<Config, String>` to carry it. Each time the worker wakes, and after each check, it reads the config again; when what it says differs from that record, a check is due at once, logged `check (ConfigChanged)`. So within a minute of a save:

- another interval, brew or `notify` gets a check, and the interval applies from it, as now;
- a mistake gets a failed check, so the menu shows `?` and the reason; the fix gets a good one;
- a removed config gets a check if the defaults differ from what it said.

An edit to comments alone gets no check, nor does the template Settings… makes: it says what no file says. An edit saved while a check runs gets the check after it, as the record is what the check read at its start, and so does a save in two steps (emptied, then written) that a look falls between. Check Now still applies an edit at once. Reading the config is reading a file under 1 KB and parsing it, at most once a minute between inputs.

### Curly quotes

When the config is not valid TOML and the text the error points at holds a curly quote (‘ ’ “ ”), the reason gains a last line:

```text
curly quotes (‘ ’ “ ”) are not quotes to TOML: type straight ones (" or '); TextEdit types curly ones while Edit > Substitutions > Smart Quotes is on
```

The menu wraps it at 80 characters, as it wraps every line. A curly quote in a comment is valid TOML and gets nothing.

### Tests open nothing

As for Open Log, no test calls `NSWorkspace`. The menu's target takes what Settings… does as a closure, and the AppKit test passes one that counts its calls. `config::edit` takes the opener, so its tests use temporary folders and a stand-in opener.

### Code

| Path | Change |
|---|---|
| `src/config.rs` | `template()`; `edit` (makes the file if nothing is at the path, then runs the opener); the curly-quote line in `parse`'s error |
| `src/schedule.rs` | `Trigger::ConfigChanged`; `config_changed`, which makes a check due at once |
| `src/worker.rs` | `Outcome.config` as `Result<Config, String>`; the record of each check's config, and the look at each wake |
| `src/menu_model.rs` | `Action::Settings`; Settings… ⌘, before Quit in the status menu, and in the main menu's Brew Manager menu with a separator before Quit |
| `src/app/menu.rs` | `settings:` on the target, which runs the closure it is given; `open_in_editor` (the app for `.toml`, else TextEdit); `alert(message, reason)` in place of `log_alert`, with `SETTINGS_ALERT` beside `LOG_ALERT` |
| `src/app/mod.rs` | Settings…' closure: `config::edit` with `open_in_editor`, and the alert when it fails, at once or from the open's block |
| `tests/worker.rs`, `tests/watch.rs`, `tests/appkit_menu.rs` | as under Steps; `tests/watch.rs` builds an `Outcome` |
| `README.md`, `CLAUDE.md` | Settings…; the template; a changed config gets a check; curly quotes; no test opens the config in another app |

## Steps

Each step ends with a checkpoint commit by explicit paths (`feat(#3): …`, `docs(#3): …`) once the gate is green, then a push (never force). The gate: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. Each step's tests are checked with hand-made mutants in a scratch copy, each test run alone under a watchdog; the Outcome lists them.

### Step 1: a changed config gets a check

Work: `Outcome.config` as a `Result`; `Trigger::ConfigChanged` and `Schedule::config_changed`; the worker's record of each check's config and its look at each wake.

Tests:
- `schedule` unit: `config_changed` makes a check due at once with `Trigger::ConfigChanged`: before the interval, during a retry's wait, and while the quiet timer runs. `start_due` clears it, so the next look finds none due. `next_wake` is zero while it is due.
- `worker` unit: `log_line` for a `ConfigChanged` check reads `check (ConfigChanged): …`.
- `tests/worker.rs`, through an observer that writes the config when a check ends (in `checked`, on the worker's thread, so before the worker looks again), on the input clock:
  - a config set to `check_interval_hours = 1` after the first check gives a `ConfigChanged` check, and a tick an hour later a scheduled one: triggers `Start`, `ConfigChanged`, `Schedule`;
  - `notify = "yes"` after the first check gives a failed `ConfigChanged` check naming `notify`; `notify = false` after that one gives a good `ConfigChanged` check;
  - a comment added, or the template written where there was no file, gives no check, and nor does a tick before the interval;
  - a config removed after it set `notify = false` gives a check;
  - a config edited while the check's stand-in brew waits (`FAKE_BREW_BLOCK`, through a new `Stand` field; the test ends the stand-in once it has written) gives a `ConfigChanged` check after that one.
- Existing tests whose checks come only from the schedule, Check Now, Homebrew's changes and runs still see no other check.

Done: gate green.

### Step 2: the template, `config::edit`, and curly quotes

Work: `template()`, `edit` and the curly-quote line, all in `src/config.rs`.

Tests (`config` unit):
- `template()` reads as the defaults: every line is a comment or blank, and it parses to `Config::default()`.
- With the `# ` before each of `KEYS` removed, it parses to the defaults, `brew_path` `/opt/homebrew/bin/brew`; each key has one such line.
- `edit`, with nothing at the path: it makes the folder and the file, holding the template, before the opener runs; the opener gets the path; `Ok`.
- `edit`, with a file there: the opener gets the path, and the file is left byte for byte.
- `edit`, with a folder at the path, or a file where its folder should be: the error is "<path>: <error>" ("Is a directory (os error 21)", "Not a directory (os error 20)"), and the opener does not run.
- `edit`, with an opener that fails: "<path>: <the opener's reason>".
- `brew_path = “/opt/homebrew/bin/brew”` and `check_interval_hours = ‘6’` fail with the curly-quote line last; a curly quote in a comment, with the error on another line, gives no such line; a valid config with a curly quote in a comment loads.

Done: gate green.

### Step 3: Settings… in the menus

Work: `Action::Settings` and its items; the target's `settings:` and its closure; `open_in_editor`; `alert` and `SETTINGS_ALERT`; Settings…' closure in `app::run`.

Tests:
- `menu_model` unit: Settings… comes right before Quit, enabled, with ⌘, and `Action::Settings`, in every state, with the log in its file and elsewhere. The menus the tests list whole gain it; `to_text` leaves it out, as it does every action. `Action::Settings` goes to the target, not the first responder. The main menu's Brew Manager menu is Settings… ⌘,, a separator, Quit ⌘Q.
- `tests/appkit_menu.rs`: the rendered status menu has Settings…, with key `,`, the action `settings:` and the target; performing it runs the target's Settings… closure once, not Open Log's, and sends the worker nothing; the main menu has it, sending to the target; ⌘, through the main menu runs the closure once and quits nothing; `alert` with `SETTINGS_ALERT` has the message, the reason as its informative text, and one button, OK; Open Log's alert test holds through `alert(LOG_ALERT, …)`.

Done: gate green.

### Step 4: docs, and the Done check

Work:
- `README.md`: What it shows: Settings… (⌘,). Config: Settings… opens the file, making it first with each key at its default, commented out; in the app for `.toml` files, else TextEdit; a saved change gets a check within a minute, Check Now at once; curly quotes. Files: Settings… makes the config. Development: no test opens the config in another app.
- `CLAUDE.md`: no test opens a file in another app (`NSWorkspace`, `menu::open_in_app`, `menu::open_in_editor`); the menu's target takes what Open Log and Settings… do as closures.
- Declaration comments say what the code does now.

Done check, with the gate green:
1. `cargo xtask install`: the new app replaces the installed one, and its agent restarts it.
2. You: choose Settings…; Visual Studio Code opens `~/Library/Application Support/brew-manager/config.toml`. I check it holds the template, and that the log shows no check for it in the minute after.
3. You: remove the `# ` before `check_interval_hours`, set it to 3, and save. Within a minute the log has `check (ConfigChanged): …`.
4. I write `brew_path = “/opt/homebrew/bin/brew”` into the config; within a minute the menu shows `?`, and its reason ends with the curly-quote line. I put back what you saved in 3; within a minute the log has a good `ConfigChanged` check.
5. You: open the window (Upgrade…), and press ⌘,: the config comes to the front in Visual Studio Code.
6. You: `cargo run --release -- --config <scratchpad>/config.brew-manager-test` from a terminal (an extension no app claims, as a stock Mac has for `.toml`), and choose its Settings…: TextEdit opens the new file, holding the template. Type `"` in it: I record whether TextEdit curls it, and the README says what it does. Close the file, and quit that copy of the app, which ran beside the installed one with an icon of its own (#9).
7. You: run it again with `--config <scratchpad>/a-file/config.toml`, where `a-file` is a file, and choose Settings…: the alert names the path and "Not a directory (os error 20)". Quit it.

Then the Outcome, the closing comment on #3, and #3 closed by hand.

## Self-review

| Risk | Answer | Cost |
|---|---|---|
| A test opens an editor on your Mac | no test calls `NSWorkspace`: Settings…' opener is a closure, a counter in tests; CLAUDE.md says so | none |
| Settings… writes over a config | it writes only a file it made with `create_new`, which fails if anything is at the path; a test checks a file there is left byte for byte | none |
| No app opens `.toml` on a stock Mac | TextEdit, on every Mac, opens it; Done check 6 runs that path | none |
| TextEdit types curly quotes | the template's lines need only a `# ` removed, which keeps their straight quotes; a curly quote typed anew gets a reason that names it | a failed check, with the fix in the menu |
| A check for each save | a save that changes what the config says gets one check; saves within one minute's look share it. Each check refreshes Homebrew's API data if it is older than 450 s (about 4 MB) | at most a check a minute while you edit |
| The worker reads the config at each wake | under 1 KB, parsed, once a minute and at each input | none to measure |
| A save in two steps, or during a check | the record is what the check read, so a look that finds anything else gives another check | one more check |
| A config edit while an upgrade runs | the worker looks at nothing until the upgrade ends; the check that follows every upgrade then reads the edit | none |
| A config through a symlink | it is read through the link, as now, so an edit to the file it points to counts | none |
| `--config` with a relative path | it opens relative to the app's working folder, as it is read | none |
| The open fails after it started | the block hears of it on a queue of its own; the alert shows on the main queue | none |
| The alert is modal | as Open Log's: the worker goes on, and the main queue still runs while it shows | none |
| ⌘, taken elsewhere | the status menu's keys work only while it is open, the main menu's only while the window is in front; neither has ⌘, now | none |
| Two copies run (#9) | each opens the same file, and each checks after a save | as now |
| `Outcome.config` changes type | `worker.rs`, `tests/worker.rs` and `tests/watch.rs` read or build it; the compiler finds each | none |

Assumptions:
- TextEdit opens a file it is given whatever its type, as plain text when it is not rich text. Done check 6.
- `openURLs:withApplicationAtURL:configuration:completionHandler:` calls its block once, off the main thread.

Not in this plan: a Settings window with controls (decision 2's alternative); an FSEvents watch on the config, for a check within a second or two (decision 4's alternative); #9, #10, #11.

## Decisions for you

1. The item's name: Settings… (⌘,), macOS's name for it since macOS 13. Alternatives: Preferences… (⌘,), the issue's word and the name before macOS 13; Edit Config (⌘,), which says that it opens a file.
2. Settings… opens the config file in a text editor, making it first, with each key commented out at its default, when there is none. Alternative: a Settings window with a control for each key (an interval stepper, a path field, a checkbox) that writes the file: a window, its model and AppKit tests, and it would drop any comments you wrote.
3. The editor: the app macOS opens `.toml` files with (Visual Studio Code here), else TextEdit. Alternatives: always TextEdit; the app for `.toml`, else the app you chose for plain text, which needs the crate `objc2-uniform-type-identifiers` and macOS 12 (TextEdit on macOS 11).
4. A changed config gets a check within a minute: the worker reads it again each time it wakes. Alternatives: as well, an FSEvents watch on the config's folder wakes the worker, for a check within a second or two (about 80 more lines, a second watch, which can start only once the folder exists, and a test on real FSEvents); or as now: an edit applies at the next check, which Check Now brings forward.
5. Settings… in the main menu too (Brew Manager > Settings… ⌘,), for ⌘, while the window is in front. Alternative: the status menu only.

## Outcome

Filled in as the steps land.

| Step | Commit | Deviation from the plan above |
|---|---|---|
| 1 | `feat(#3): a changed config gets a check` | The worker holds the record as `read`, set from `Outcome.config` as each check ends, and looks at the top of its loop, so after each check, at each input and at each wake. `Schedule::config_changed` takes no time: the worker calls it only between checks. The test observer, `Record`, gained `edit`, run in `checked`, and `Record::new`. The template does not exist until step 2, so a file of comments written where there was none stands in for it (`comments_alone_get_no_check`); step 2's test that the template reads as the defaults covers the rest. The edit during a check: the stand-in's `FAKE_BREW_BLOCK` (a new `Stand` field, `block`) holds the first check in brew; the test writes the config, writes the stand-in again without the block, so the check after runs through, and interrupts the first. Mutants, each test run alone under a 20 s watchdog, control green, all 10 killed: `config_changed` setting nothing; `start_due` leaving it set (the schedule's tests, and four worker tests hang); `due` ignoring it; the worker not looking; the look's test inverted (the three tests of no extra check hang); the record read again after the check, not what the check read (only the test of an edit during a check); only a good record compared (only the mistake's test); no record kept; the new interval not applied (also `the_config_interval_applies_from_the_check_that_read_it`); a config that cannot be read recorded as the defaults (`check_with_a_bad_config_runs_nothing`). Gate green, 468 tests |
| 2 | `feat(#3): the config's template, config::edit, and curly quotes` | Added: a test that pins the template's whole text, as only it sees the range and the second brew in it. `edit` tries to make the file first and makes the folder only when that fails for want of it, which is what gives a file where the folder should be "Not a directory (os error 20)"; it also leaves an empty file empty. The reason a config is not valid TOML drops the parser's trailing newline, so the curly-quote line follows with no blank line between, and the log line of such a failure no longer ends in " \| ". `CURLY_QUOTES_LINE` holds the line. Mutants, each test run alone under a 20 s watchdog, control green, all 17 killed: the template's `notify`, range or brew changed, or a key's line not commented out; `edit` making nothing, or no folder, or the folder first; writing over a file there; the file made empty; a folder at the path taken for the config; either error without the path; no curly-quote line, or one for a curly quote anywhere in the text (the comment's test); the parser's newline kept (a blank line); either pair of curly quotes not counted. Gate green, 477 tests |
| 3 | `feat(#3): Settings… in the menus` | The alert for a failure the editor reports later goes through the app's `on_main`, which runs it on the main queue once the menu exists, as it does by then. `open_in_editor`'s `failed` is `Send` and `Sync`, as AppKit calls it on a queue of its own. One AppKit test performs Open Log, then Settings…, and checks after each that only its own closure ran (`open_log_and_settings_each_run_their_own_closure_and_tell_the_worker_nothing`, in place of Open Log's test), and one checks both alerts (`the_alerts_say_why_with_one_button`); the status menu's test checks each action's item sends to the target it was given, not just to one. `menu_model`'s test of Open Log's place now ends it at Settings…, and its main menu test is renamed for Settings…. `open_in_editor` and Settings…' closure in `app::run` have no test, as Open Log's have none: each would open the file on the Mac running it; Done checks 2, 5, 6 and 7 run them. Mutants, each test run alone under a 20 s watchdog (the AppKit test as one), control green, all 15 killed: Settings… with another key, after Quit, only with the log in its file, or with Open Log's action, in either menu; the main menu without it or without the separator; Settings… sent to the first responder; its selector `openLog:`; `settings:` running Open Log's closure, or its own twice; `openLog:` running Settings…' closure; the two closures swapped; `alert` always saying the log's message; another `SETTINGS_ALERT`. Gate green, 479 tests |
| 4 | `docs(#3): Settings… in the README and CLAUDE.md` | Added: the README's When it checks lists a saved change to the config, and its Command line says Settings… opens the file `--config` names; `config.rs`'s module doc says the worker reads the config between checks; a test, `the_readme_shows_the_template`, holds the README's template to `config::template`, and fails when the README's is changed (tried by hand). Gate green, 480 tests |
| Done check | none | 1: `cargo xtask install` replaced the app, and its agent restarted it (Start check 20:59:21Z). 2: Rob chose Settings… at 11:59:26Z; Visual Studio Code opened the new `config.toml`, holding the template. No check came in the 48 s before his save, but the worker looks only once a minute, so that is short of the planned minute: `the_template_reads_as_no_file_does` and `comments_alone_get_no_check` are what show the template gets no check. 3: his save of `check_interval_hours = 3` at 12:00:14Z got `check (ConfigChanged): 13 outdated` at 12:00:26Z. 4: I wrote `brew_path = “/opt/homebrew/bin/brew”` at 12:01:56Z and got `check (ConfigChanged): failed: …` at 12:02:26Z, its reason ending with the curly-quote line; `--check-once` on the file printed the menu's text, that line wrapped in two. I left the file broken while Rob was to look at the menu, and an upgrade he started from the window, which reads the config, failed on it until I put back his file, byte for byte, at 12:12:45Z; his dry-run then passed at 12:13:04Z, and `check (ConfigChanged): 13 outdated` followed at 12:13:05Z. Nobody looked at the `?` in the menu itself. 5 to 7: not run, as Rob closed the plan. So these were not seen: ⌘, opening the config from the window (the AppKit test presses ⌘, through the main menu); TextEdit opening a config of a type no app claims, and whether it saves one, as TextEdit lists `public.data` only with the role Viewer; whether TextEdit curls a typed `"`; the alert for a config whose folder is a file (`config::edit`'s test checks the error, the AppKit test the alert). For 6 and 7 I ran the copies of the app myself, each logging to a file of its own; the first ran its Start check and was stopped before its Settings… was chosen, and the second never started. Left for later: Done checks 5 to 7 |
