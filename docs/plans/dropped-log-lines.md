# Log lines that cannot be written are dropped

Closes [#10](https://github.com/tomlin256/brew-manager/issues/10).

Status: approved 2026-12-13 with decision 1 as recommended; in progress. Deviations are under Outcome.

## Goal

Every log line goes through `log_file::write`, which prints it with `eprintln!`. `eprintln!` panics when the write fails with anything but EBADF, as on a full disk, past a quota, or on a pipe nothing reads, and the panic ends the thread that logged:

- the main thread, which logs at start that notifications and sudo prompts are off when the app runs without its bundle: the app ends;
- the worker thread, which logs each check, search, dry-run and run: nothing runs again, and the menu keeps its last status, which can be "Checking…";
- the thread `notify` calls back on: Homebrew's changes no longer get a check;
- a notification's completion handler, a block macOS calls: the panic unwinds into the framework that called it.

After this plan:

- A line that cannot be written is dropped, and the thread that wrote it goes on.
- Each line goes to the log in one write, its newline with it, so a failure never leaves a line without its newline for the next line to run on from.
- Lines that can be written read as now, and the log is still made again when it is removed or moved (#5).
- The lines the in-process tests log are still captured by the test harness, so the gate's output stays quiet.

## What the probe found

All on 2026-12-13, on this Mac (macOS 27.2.1, arm64), with Rust 1.96.0, in programs in the scratchpad.

| Item | Fact |
|---|---|
| `eprintln!` | a thread's `eprintln!` to a pipe whose reading end is closed panics: its `join` is `Err` (std 1.96: `print_to`) |
| A write of stderr's own | `writeln!(io::stderr().lock(), …)` to that pipe returns the error, `BrokenPipe` (os error 32), and the thread goes on |
| A full disk | an 8 MB APFS disk image filled with `dd`: a 100-byte write to a 4,000-byte file on it fails with `StorageFull` (os error 28) and writes nothing, as does each after it. `df` still shows 1,008 KB free, which APFS holds back |
| A file size limit | under `ulimit -f 1` (1,024 bytes), SIGXFSZ ignored: a write that starts below the limit is written whole, past it; each after fails with `FileTooLarge` (os error 27) and writes nothing |
| `eprintln!`'s writes | std's formatting writes a line and its newline in two writes (`writeln!` to a writer that counts them), so a failure between the two leaves a line without its newline |
| Who calls `log_file::start` | `main`, before the app logs anything, and only when `HOME` is set. No test calls it. `--check-once` logs nothing |
| libtest | captures `eprintln!`, not writes to `io::stderr()`. `tests/worker.rs` and `tests/watch.rs` run the worker and the watch in the test process, and both log |
| The bare app | logs two lines on the main thread at start: notifications are off, and sudo prompts are off (`request::NO_ASKPASS`, as no askpass helper is beside the bare binary) |
| The gate | green on `main` at `ab6e8f8`: 480 tests |

## Design

### Two ways to write a line

`log_file::start` runs once, in `main`, before the app logs anything. It records what it found: the log file's path, when stderr is on that file, as now; or that stderr is elsewhere, as when it is a terminal or a pipe, or when `HOME` is not set. `write` goes by that record:

- Before `start`, as in every in-process test, `write` prints with `eprintln!`, as now, which libtest captures. A write to the harness's capture never fails.
- After `start`, as in the app, `write` first makes the log again at its path if `start` recorded one and the log was removed, moved or replaced, as now. Then it writes the line and its newline to stderr in one write, while it holds stderr's lock. If the write fails, the line is dropped and the thread goes on: the log is where a failure would be reported. A closed stderr (EBADF) counts as written, as it does for `eprintln!`.

So the app never panics on a log line, and the tests stay quiet. The record becomes `STARTED: OnceLock<Option<PathBuf>>` in place of `RECORDED: OnceLock<PathBuf>`: unset before `start`, then the log's path or `None`. `start` takes the home folder as an `Option`, so `main` calls it when `HOME` is not set too, and then it records `None`.

### Code

| Path | Change |
|---|---|
| `src/log_file.rs` | `STARTED` in place of `RECORDED`; `start(home: Option<&Path>)` records `None` as well as a path; `write` writes straight to stderr after `start`, through `write_line`, which writes a line and its newline in one write; `write` drops a line `write_line` fails to write |
| `src/main.rs` | `log_file::start(config::home().ok().as_deref())` |
| `tests/cli.rs` | the app with stderr on a pipe nothing reads, with `HOME` set and without it |
| `README.md` | the log's row in Files: a line that cannot be written, as on a full disk, is dropped, and the app goes on |

## Steps

Each step ends with a checkpoint commit by explicit paths (`fix(#10): …`, `docs(#10): …`) once the gate is green, then a push (never force). The gate: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. Each step's tests are checked with hand-made mutants in a scratch copy, each test run alone under a watchdog; the Outcome lists them.

### Step 1: drop a line that cannot be written

Work: as under Design.

Tests:
- `log_file` unit: `write_line` writes the line and its newline in one write (a stand-in writer that records each write). With a stand-in writer that fails once with `StorageFull`, `write_line` returns that error, and the next line goes whole in one write.
- `tests/cli.rs` `a_log_line_that_cannot_be_written_is_dropped_and_the_app_goes_on`, run with `HOME` set and again without it: the bare app, with stderr on a pipe whose reading end the test closed before the app started, so each line it logs fails with EPIPE, and the stand-in brew waiting in each check (`FAKE_BREW_BLOCK`). The first check waits in the stand-in, so the main thread got past its two failed lines. The test then writes a config that changes the interval, and interrupts the stand-in: the check fails, and its line cannot be written. The check the changed config brings waits in the stand-in too, so the worker got past its failed line. The test interrupts that one and stops the app.
- The existing tests of the log hold, as lines that can be written arrive as before: `the_bare_app_logs_that_notifications_are_off` (stderr on a pipe), `the_app_started_with_stderr_on_the_null_device_logs_to_its_file` and `a_log_replaced_while_the_app_runs_is_made_again` (the log file).

Done: gate green.

### Step 2: docs, and the Done check

Work:
- `README.md`: the log's row in Files says a line that cannot be written, as on a full disk, is dropped, and the app goes on.
- Declaration comments say what the code does now: `log_file`'s module doc, `start`, `write`.

Done check, with the gate green:
1. `cargo xtask install`: the new app replaces the installed one, its agent restarts it, and the log gets its Start check's line.
2. You: run `cargo build --release`, then `target/release/brew-manager 2>&1 | head -1`, in a terminal. `head` prints the app's first line, notifications are off, and exits, so the app's later lines cannot be written. Choose Check Now in that copy's menu (its icon is beside the installed app's, #9): its menu shows the time of that check. Quit it.

Then the Outcome, the closing comment on #10, and #10 closed by hand.

## Self-review

| Risk | Answer | Cost |
|---|---|---|
| A dropped line goes unseen | the log is where it would be reported; the gap in the times shows lines are missing. Decision 1 | lines lost while the disk is full |
| A test calls `start` | that test binary's lines would then go to stderr uncaptured: noise in the gate's output, not a failure. No test calls it, and this plan adds none: the end-to-end test runs the binary | none |
| `eprintln!` still panics in tests | only before `start`, where libtest captures, and a write to the capture never fails. The AppKit tests, which have no harness, run no worker and log nothing | none |
| A regression in `write` or `start` | the end-to-end test hangs rather than failing: its reads wait for the stand-in, which an app or worker that died never runs, as in the other FIFO tests. The mutants run under a watchdog | a gate hung until CI's 30 min timeout |
| A line cut short | one write per line; a full APFS disk took none of a 100-byte write (probe). A write the system takes only part of, then fails, could still leave part of a line: a pipe in non-blocking mode could, which nothing here sets | none |
| `HOME` not set | `start(None)` records that stderr is elsewhere: lines go straight to stderr, and the menu has no Open Log, as now | none |
| Two copies of the app (#9) | each writes a line and its newline in one write, so one copy's line no longer falls between the other's line and its newline, as `eprintln!`'s two writes let it | none |
| The made-again line | `reopen_if_moved` writes it with one `write_all`, as now; a failure leaves stderr where it was, as now | none |

Assumptions:
- A full APFS disk takes a small write whole or not at all, as it did in the probe for 100 bytes; the log's lines are under a few KB.

Not in this plan: counting dropped lines (decision 1's alternative); `main`'s usage message, which is not a log line and still prints with `eprintln!`; #6, the other issue of this milestone.

## Decisions for you

1. A line that cannot be written is dropped, and nothing records that it was, as #10 asks. Alternative: count the lines dropped, and once a line can be written again, log "N log lines could not be written" before it: a counter beside `STARTED`, about 15 lines and a unit test.

## Outcome

Filled in as the steps land.

| Step | Commit | Deviation from the plan above |
|---|---|---|
| 1 | `fix(#10): a log line that cannot be written is dropped` | The end-to-end test is three tests, which share `checks_go_on_past_lines_not_written`: stderr on a pipe nothing reads, with HOME set (`a_log_line_that_cannot_be_written_is_dropped_and_the_app_goes_on`) and unset (`a_log_line_that_cannot_be_written_is_dropped_with_home_unset_too`), and, added, the log file under HOME, as Finder starts the app, with a file size limit of 0 and SIGXFSZ ignored (`/bin/sh`'s `ulimit -f 0`), so each write fails with EFBIG and writes nothing, as on a full disk (`a_line_the_log_file_cannot_take_is_dropped_and_the_app_goes_on`). That one covers a log whose path `start` recorded, which the pipe tests do not, and checks the log took no line. The pipe is a FIFO whose reading end the test closes before the app starts: on macOS, std's `io::pipe` sets close-on-exec only after `pipe()`, so a process another test starts meanwhile could hold an anonymous pipe's reading end open. The second check's stand-in is ended with SIGTERM to its group, so its child cannot outlive it. `bare_app` is split into `app`, `app_with_no_room` and `as_tested`, and `stand_in_pid` reads the stand-in's pid, for `a_log_replaced_while_the_app_runs_is_made_again` too. The declaration comments, which step 2 listed, changed with the code: `log_file`'s module doc, `start`, `write` and `main`'s. Mutants, each test run alone under a 20 s watchdog, control green, 10 of 11 killed: `write` after `start` printing with `eprintln!`, or panicking on a failed line (the three end-to-end tests hang); `main` starting the log only with HOME set, or `start` recording nothing without it (only the test with HOME unset); the line and its newline in two writes (both unit tests); `write_line` hiding the failure (the failing writer's test); a recorded log's lines printed with `eprintln!` (only the log file's test); `start` recording no path (`a_log_replaced_while_the_app_runs_is_made_again`); the log file's test without its limit (it fails: the log took four lines); the code before this step (the three end-to-end tests hang). The survivor, by design: lines logged before `start` written past the harness's capture fail no test, but put 113 lines in the output of `tests/worker.rs`, against none in the control, so the gate's quiet output shows it. Gate green, 485 tests |
| 2 | `docs(#10): dropped log lines in the README` | Only the README's row for the log changed here: the declaration comments changed with the code in step 1. Gate green, 485 tests |
