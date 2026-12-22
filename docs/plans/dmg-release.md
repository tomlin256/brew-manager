# A disk image for each release, built by CI

Closes [#2](https://github.com/tomlin256/brew-manager/issues/2).

Status: the image and release workflow are shipped; the remaining follow-ups are under Outcome.

## Goal

Someone with a Mac and Homebrew installs Brew Manager without Rust or a checkout: they download `Brew-Manager-<version>-arm64.dmg` from a GitHub Release, open it, drag the app to Applications, and open it.

- `cargo xtask dmg` builds the disk image: the signed app and a link to `/Applications`, checked by mounting it.
- Publishing a GitHub Release runs `.github/workflows/release.yml`, which builds the image from the release's tag on macOS and attaches it to the release.
- The app writes its own log when nothing else does, as when Finder or Login Items start it.
- The app carries the license notices of the crates built into it.
- v0.2.0 is the first release with a disk image.

## What the probe found

All on 2026-12-08, on this Mac (macOS 27.2.1, arm64, 12 cores), in the scratchpad, with the bundle `cargo xtask bundle` made from `9f6184f`.

| Item | Fact |
|---|---|
| Release build | clean, `--locked`: 16.4 s (49 s of CPU). The binary is a 1.7 MB thin arm64 Mach-O, minimum macOS 11.0 |
| `hdiutil` | deprecated in macOS 27: `create`, `attach`, `detach` and `imageinfo` each print a warning naming `diskutil image`. An HFS+ UDZO image: 5–8 s to create, 770 KB |
| `diskutil image` | `create from <folder>` makes an APFS image: ULFO (lzfse, its default) in 8.1 s, 690 KB; UDZO in 15–22 s, 705 KB. It replaces an image already at the destination. `attach --readOnly --nobrowse --mountPoint <dir>` takes 0.9 s, makes the mount point and removes it at unmount; `diskutil eject` takes 2.9 s. Third-party accounts say macOS 26, the CI runner's, has it too; no Apple page dates it |
| The image | holds `Brew Manager.app` and the `Applications` link, nothing hidden; mounted, the app passes `codesign --verify --strict` |
| Gatekeeper | `spctl --assess` rejects the app (ad hoc) and the image ("no usable signature") |
| Quarantine | an image carrying `com.apple.quarantine` mounts with the `quarantine` flag, and `ditto` and `cp -R` copies of its app carry `com.apple.quarantine`: Gatekeeper checks a downloaded image's app at its first open |
| LaunchServices | an app that Finder, `open` or Login Items start has stdin, stdout and stderr on `/dev/null` (`lsof` in a probe app). The app logs only to stderr, and the log file exists only because the agent's `StandardErrorPath` names it, so an app installed from the image keeps no log |
| The log | 63 lines, 4.5 KB, in its first 3 days here, testing included |
| CI | `macos-latest` is `macos-26-arm64` (image 20261130); a gate run takes about 40 s with its cache. The run for `3bb3649` ended after 15 min with no step: "The job was not acquired by Runner of type hosted even after multiple attempts", beside a notice that macOS arm64 jobs may queue longer. No code failure |
| Actions | `actions/checkout@v7`, `actions/cache@v6` and `actions/upload-artifact@v7` are the latest majors, each on `node24`; `upload-artifact@v7` with `archive: false` uploads one file as it is |
| Crates in the binary | `cargo tree -p brew-manager -e normal,no-proc-macro --target aarch64-apple-darwin`: 36 besides the app. Licenses: MIT, MIT OR Apache-2.0, Zlib OR Apache-2.0 OR MIT, Unlicense OR MIT, CC0-1.0, BSL-1.0. 16 of them, the objc2 family (`repository` https://github.com/madsmtm/objc2), ship no license file, and objc2, block2, objc2-encode and objc2-foundation are MIT only. `cargo metadata` resolves the whole workspace, so its graph also holds 4 crates that only `xtask`'s features bring in (equivalent, hashbrown, indexmap, objc2-io-surface); `cargo tree -p` does not |
| Repo | private: only people with access to it can download a release's files |

## Design

### The image

`cargo xtask dmg [--tag TAG]`:

1. With `--tag`, it first checks that TAG is `v` and the workspace version, and otherwise fails naming both: "the tag is v0.3.0, but [workspace.package] version in Cargo.toml is 0.2.0: set the version to 0.3.0, or tag v0.2.0".
2. `bundle`, as now, with the notices (below).
3. It stages `target/dmg/stage/`: a `ditto` copy of the bundle, which keeps its signature, and a link `Applications` to `/Applications`. A stage or an image left by an earlier run is removed first.
4. `diskutil image create from --format ULFO --volumeName "Brew Manager" target/dmg/stage target/dmg/Brew-Manager-<version>-<arch>.dmg`, where `<arch>` is the binary's: `arm64` on Apple silicon, `x86_64` on Intel; another fails.
5. The check: it attaches the image read-only, hidden from Finder, at `target/dmg/mount`; checks that its top level is exactly `Applications` and `Brew Manager.app`, that `Applications` links to `/Applications`, that the app's `Info.plist` is this version's, and that `codesign --verify --strict` passes on the app; and ejects it whatever the check found. A mount point that is there already fails the check before it attaches, naming `diskutil eject target/dmg/mount`.
6. It prints the image's path.

The image opens in Finder's default window for its two items: no background picture, no set icon places (decision 5). The image itself is not signed: an ad hoc signature on an image counts for nothing with Gatekeeper (decision 1). `cargo xtask dmg` needs `diskutil image`, which macOS 26 and 27 have.

### The release workflow

`.github/workflows/release.yml`, one job on `macos-latest`, as the gate:

| Event | What it does |
|---|---|
| A GitHub Release published (`gh release create`, or on the web) | checks out the release's tag, runs `cargo --locked xtask dmg --tag "$TAG"`, and attaches the image to the release (`gh release upload --clobber`) |
| Run by hand (`gh workflow run release.yml`) | builds the chosen branch with `cargo --locked xtask dmg` and keeps the image as the run's artifact, to try a build before a release |

- Permissions: `contents: write`, for the upload; the checkout keeps no credentials (`persist-credentials: false`).
- No cache: a clean `--locked` build from the tag, about a minute. No gate: the release commit passed it on `main` (decision 8).
- The tag reaches the script through the environment, never pasted into it.
- A release runs the workflow as it is at the release's tag, so a fix to the workflow reaches the next release only. A run that failed for want of a runner runs again as it was (`gh run rerun`); `--clobber` lets that run replace an image it had uploaded.

### The app's own log

At start, before it logs anything, the app looks at its stderr. When that is the null device, as when Finder, `open` or Login Items start the app, it opens `~/Library/Logs/brew-manager.log` for appending, making `~/Library/Logs` if need be, and points stderr at it (`dup2`, in `src/sys.rs`). Started by the agent (stderr already the log file), from a terminal, or by a test with a pipe, it changes nothing. If HOME is not set or the file will not open, stderr stays as it was: there is nowhere to say so, and the first check names a missing HOME in the menu. Only the app does this, not `--check-once`.

The agent keeps its `StandardErrorPath`, so an install by `cargo xtask install` behaves as now. The app and the agent each name `Library/Logs/brew-manager.log` under the home folder, each pinned by its own test.

### Notices

`cargo xtask bundle`, and so `install` and `dmg`, writes `Contents/Resources/Licenses.txt`, which the signature seals. It holds the app's own `LICENSE`, then, for each crate built into the binary, in name order: its name, version, license expression and repository, and the text of each license file it ships (`LICENSE*`, `LICENCE*`, `COPYING*`, `NOTICE*`, `UNLICENSE*`). The crates are those `cargo tree -p brew-manager -e normal,no-proc-macro --target <host> --locked` lists; `cargo metadata --format-version 1 --locked` gives each one's folder, license and repository. A crate that ships no license file takes the vendored notice of its repository, `resources/licenses/<repository name>.txt`: today `objc2.txt`, the objc2 repository's MIT license, for the 16 objc2 crates. A crate with neither fails the bundle, naming the crate and the file to add, so a `cargo update` that brings one in fails the gate. Reading `cargo metadata` needs `serde_json` in `xtask/Cargo.toml`; `Cargo.lock` has it already, as the app's (decision 6).

### Code

| Path | Change |
|---|---|
| `src/log_file.rs` | the log's path; whether stderr is the null device; sending stderr to the log |
| `src/sys.rs` | `redirect_stderr` (`dup2`) |
| `src/main.rs` | the app sends stderr to the log, first thing, when it is the null device |
| `xtask/src/lib.rs` | `Task::Dmg`, `--tag` and its check, the image's name, `Step::Symlink`, `dmg_steps`, `mounted`, `check_volume`; the notices; `bundle_steps` writes `Licenses.txt` |
| `xtask/src/main.rs` | `dmg`; `bundle` gathers the notices |
| `xtask/Cargo.toml` | `serde_json` |
| `resources/licenses/objc2.txt` | the objc2 repository's MIT license |
| `.github/workflows/release.yml` | the release job |
| `README.md`, `CLAUDE.md` | installing from the image and its first open, the log, releases, the notices |

## Steps

Each step ends with a checkpoint commit by explicit paths (`feat(#2): …`, `ci(#2): …`, `docs(#2): …`) once the gate is green, then a push (never force). The gate: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. The new tests run `diskutil`, `codesign`, `ditto`, `mkfifo` and `cargo`, on temporary folders and the workspace, and never a real `brew`.

### Step 1: the app's own log

Work: `src/log_file.rs`; `sys::redirect_stderr`; `main.rs` calls them for the app.

Tests:
- log_file: the path is `<home>/Library/Logs/brew-manager.log`; `/dev/null` is the null device, and a regular file, a pipe and `/dev/zero` are not.
- `tests/cli.rs`: the app started with stderr on `/dev/null`, and HOME a temporary folder whose `Library/Logs/brew-manager.log` is a FIFO, writes its first line there: the notifications-off line, which the bare binary logs at start. The test reads the FIFO, so nothing polls. The existing test, which pipes stderr, gets HOME a temporary folder and also checks that the log was not made.

Done: gate green.

### Step 2: `cargo xtask dmg`

Work: as under The image.

Tests:
- xtask unit: `dmg`, `dmg --tag v1`, `dmg --tag` with no value and `dmg --other` parse as they should; the usage names `dmg`; the tag check passes `v` and the version, and fails naming both for another version or a tag without the `v`; the arch names (`aarch64` is `arm64`, `x86_64` stays, another fails); the image's path; `dmg_steps` with nothing left over, and with a stage and an image left over; `Step::Symlink` reads as `ln -s` and makes the link; `check_volume` on temporary folders fails, naming what is wrong, for an extra item, no link, a link elsewhere, no app, and another version's `Info.plist`.
- `xtask/tests/dmg.rs`: a stand-in bundle, assembled and signed as `tests/bundle.rs` does, made into an image by the real steps in a temporary folder. `mounted` with `check_volume` passes, and the mount point is gone after; `mounted` with a check that fails returns that error and still ejects; a mount point that is there already fails before anything attaches. About 16 s more per gate here: one image, two mounts.

Done: gate green, here and on CI; `cargo xtask dmg` makes `target/dmg/Brew-Manager-0.1.0-arm64.dmg` here, and `cargo xtask dmg --tag v9.9.9` fails at once naming both versions.

### Step 3: notices

Work: as under Notices; `bundle_steps` takes the notices and writes `Contents/Resources/Licenses.txt`.

Tests:
- xtask unit, with small `cargo tree` and `cargo metadata` fixtures: the crates come from the tree's lines, the app's own line (with its path) included and a repeat (`(*)`) read once; a crate's license files are included, each under its name; a crate with none takes its repository's vendored notice; with neither, the error names the crate, its repository and the file to add; a crate the tree lists and the metadata lacks fails naming it; the app's `LICENSE` comes first, then the crates in name order; the bundle steps write `Licenses.txt`.
- `xtask/tests/notices.rs`: the real workspace gives a notice for every crate built into the binary, 36 today, the objc2 crates' from `resources/licenses/objc2.txt`.
- `xtask/tests/bundle.rs`: a bundle holds `Contents/Resources/Licenses.txt`, sealed: tampered, it fails verification.

Done: gate green; `cargo xtask bundle` writes a `Licenses.txt` naming 36 crates.

### Step 4: the release workflow

Work: `.github/workflows/release.yml`; every `uses:` in both workflows checked again (all on `node24` today).

Tests: none of its own. It runs `cargo xtask dmg`, which steps 2 and 3 test; its check is a real run.

Done:
1. `gh workflow run release.yml --ref main`: the run is green, its annotations hold nothing but the capacity notice, and its artifact `Brew-Manager-0.1.0-arm64.dmg`, fetched with `gh run download`, mounts, holds the app and the link, and its app verifies.
2. You, by hand: quit the installed app (Quit Brew Manager in its menu); download the artifact from the run's page in your browser; open it, drag the app to Applications, and open it. I record what Gatekeeper shows and what lets the app open, and the README's first-open section is written from that. Then a check's line is in `~/Library/Logs/brew-manager.log`. Last, quit that app, move `/Applications/Brew Manager.app` to the Bin, and start the installed one again (`launchctl kickstart gui/$(id -u)/io.github.tomlin256.brew-manager`).

### Step 5: docs

Work:
- `README.md`: Install leads with the disk image: download it, open it, drag the app to Applications, its first open as step 4 found it, starting at login by hand (System Settings > General > Login Items), an update as a newer image's app over the old one; Apple silicon only; one way to install, not both (#9). Building from source keeps `cargo xtask install`. Uninstall for each way. The log: the app keeps it however it starts. Development: `cargo xtask dmg`, how a release is made, and what the workflow does. License: the app carries its crates' notices in `Contents/Resources/Licenses.txt`.
- `CLAUDE.md`: a Release section: a release's image comes only from `release.yml`, built from the tag, which must be `v` and the workspace version; an image built on a Mac is never attached.
- Declaration comments say what the code does now.

Done: docs pushed.

### Step 6: release v0.2.0

With your go-ahead (decision 7):

1. `[workspace.package] version = "0.2.0"`, with `Cargo.lock`; the gate; commit `chore(#2): version 0.2.0`; push.
2. The notes, from `git log --format='%h %s' v0.1.0..HEAD` and `gh issue view` of each issue closed since: the image and its first open, the log, the notices, and what is still open (#6, #7, #9).
3. An annotated tag `v0.2.0`, pushed; `gh release create v0.2.0 --verify-tag --title v0.2.0 --notes-file … --latest`.
4. The release's run attaches `Brew-Manager-0.2.0-arm64.dmg`. Fetched with `gh release download`, it mounts, and its app verifies and says 0.2.0 in its `Info.plist`; `gh release list` shows v0.2.0 Latest, not a draft; the run's annotations are read.
5. Once the release commit's runs have finished: Outcome filled in, the closing comment posted, #2 closed by hand, and the follow-up issues of decisions 1 and 3 opened if they stand as recommended.

Done: v0.2.0 carries the image; #2 closed.

## Self-review

| Risk | Answer | Cost |
|---|---|---|
| Gatekeeper blocks a downloaded image's app at its first open: the signature is ad hoc | the README says what lets it open, as step 4 found here; `gh release download` and `curl` set no quarantine, so Gatekeeper does not check; notarization would end it (decision 1) | one step per Mac, once |
| The repo is private | a release's image is for people with access to the repo; making it public is yours to decide, outside this plan | none |
| No runner comes for the release's job, as happened today | `gh run rerun` of that run; the image follows | the image comes late |
| The CI runner lacks `diskutil image`, or it acts otherwise there | step 2's gate run on CI shows it; then `hdiutil`, which macOS 26 runs without a warning | none |
| An image made on macOS 26 does not mount on macOS 11–13 | untested: no Mac here runs them. APFS is read from 10.13 on, and the format from 10.11 | if it fails there, `hdiutil` with HFS+ for the image |
| A tag that is not `v` and the version | the job fails at once naming both; a patch release follows, as a pushed tag never moves | a release without an image |
| `cargo update` brings a crate with no license file | the gate fails naming the crate and the vendored file to add | one file |
| The log grows without end | as it does now under the agent: a line per check and per brew run | about 0.5 MB a year at this Mac's rate |
| Two copies run, one from `cargo xtask install` and one from the image | the README says to install one way; #9 tracks a guard | two icons until one quits |
| The gate mounts an image on your Mac | hidden from Finder, and ejected even when the check fails | about 16 s a gate |
| A step 1 test hangs, not fails, if the app never opens the FIFO | as the existing FIFO tests do | a hang to stop by hand |
| The release job's token can write to the repo | only `gh release upload` uses it; the checkout keeps no credentials | none |
| A rerun replaces the release's image | `--clobber`: the same commit and workflow | none |
| `diskutil`'s progress lines in the gate's output | noise only | none |

Assumptions:
- An APFS ULFO image made on macOS 26 mounts on macOS 11 and later.
- GitHub starts a workflow for `release: published` when a person makes the release (`gh release create`), never for one made with a workflow's own token.

Not in this plan: notarization (decision 1); an Open at Login item in the menu (decision 3); a universal app (decision 2); an app icon; a background picture or icon places in the image's window; a Homebrew cask, which needs the repo public and the app notarized; automatic updates; making the repo public; #9.

## Decisions for you

1. Sign ad hoc, as now: Gatekeeper blocks a downloaded image's app at its first open until you allow it, as the README will say. Alternative: Developer ID signing and notarization in the release job: an Apple Developer Program membership (US$99 a year), a Developer ID Application certificate and an App Store Connect API key as repository secrets, the hardened runtime, and `notarytool submit --wait`, minutes per release; no block at first open. As recommended, I open a follow-up issue for it.
2. arm64 only, as the app is built and tested now; the image's name says so. Alternative: a universal app: the x86_64 target in `rust-toolchain.toml` for every build and CI run, a second release build (16 s here), and `lipo`; the gate tests only the arm64 half.
3. Starting at login by hand, in System Settings, as the README will say; launchd does not restart the app after a crash, as it does under the agent. Alternative: an Open at Login item in the menu, through `SMAppService` (macOS 13 and later), in this plan: one more step, and it must not start a second copy beside the agent that `cargo xtask install` writes. As recommended, I open a follow-up issue for it.
4. The image is made when a GitHub Release is published, from its tag, and you write the notes, as for v0.1.0; a run by hand builds a branch into an artifact. Alternative: a pushed tag makes a draft release holding the image, for you to fill in and publish.
5. `diskutil image`, APFS and ULFO, in Finder's default window. Alternatives: `hdiutil` with HFS+ and UDZO, which macOS 27 calls deprecated; a background picture and set icon places, which need Finder scripted at build time, with an Automation permission, and which are known to be flaky on CI runners.
6. Notices in the app, written by `xtask`, with `serde_json` added to `xtask/Cargo.toml` (in `Cargo.lock` already); approving this decision is the go-ahead for that crate. Alternative: the first image ships without notices, and a follow-up issue tracks them.
7. v0.2.0: a new way to install, and the app's own log. Released in step 6, with your go-ahead.
8. No cache and no gate in the release job. Alternative: the gate first, in the same job: one to two minutes more of macOS time per release, built without the cache.

## Outcome

Filled in as the steps land.

Since the entries below were written:

- The [v0.2.0 release](https://github.com/tomlin256/brew-manager/releases/tag/v0.2.0) carries `Brew-Manager-0.2.0-arm64.dmg`. Its [release run](https://github.com/tomlin256/brew-manager/actions/runs/50301612889) succeeded on its second attempt, attached the image and published the cask. Later releases carry images too.
- The README now explains **Open Anyway**. The [cask trial](homebrew-cask.md#outcome) recorded the Gatekeeper warning and a successful first open of the quarantined app. The separate browser-download check in step 4, including the log check, was not recorded here; nor was a manual inspection of the v0.2.0 release image.
- Follow-up issues for Developer ID signing and notarization, and for an Open at Login menu item using `SMAppService`, are still to be opened.

| Step | Commit | Deviation from the plan above |
|---|---|---|
| 1 | `feat(#2): the app keeps its own log` | `log_file::open` makes the log and its folder and opens it for appending, with a test of its own. `sys::redirect(source, target)` points any descriptor at another's file, so its test writes through a temporary file rather than the harness's stderr; `redirect_if_null` calls it for stderr. The null device is a character device with `/dev/null`'s device number. The existing test of the notifications-off line gets HOME a temporary folder and checks that, with stderr a pipe, no log file is made; it and the FIFO test share their helpers. Mutants, each test run alone under a 60 s watchdog, control green, and each fails its test: the null device never found (the FIFO test hangs), always found (also the piped test), and any character device taken for it; no `dup2` (also the FIFO test); the log overwritten, not appended to; no folder made; the call in `main` removed (the FIFO test hangs); the null check skipped (the piped test). The character-device check alone ran as no mutant: no other device has `/dev/null`'s number to test with. Gate green, 323 tests |
| 2 | `feat(#2): cargo xtask dmg` | `parse` matches the arguments as `&str`s, so `dmg --tag TAG` is one pattern; a tag without its `v` gets an error of its own ("does not start with v"). `Leftover` says what an earlier run left, in place of two booleans; `verify_step` serves the bundle and the check; `APPLICATIONS` and `IMAGE_FORMAT` are constants. `mounted(image, mount_point, check)` takes the check as a closure, so a test runs a failing one; its error joins a failed check's and a failed eject's. The check's unit tests use plain folders laid out as a volume; its signature test runs the real `codesign`, so it is in `tests/dmg.rs`, which takes 14 s (one image, two mounts). Done check: `cargo xtask dmg` made `target/dmg/Brew-Manager-0.1.0-arm64.dmg` (691 KB) in 4 s with the binary already built, and again with `--tag v0.1.0`, replacing the stage and the image; `--tag v9.9.9` failed at once, naming both versions. Mutants, each test run alone under a 120 s watchdog, control green, and each fails its test: any tag taken; Rust's name for the arch; no arch in the name; the tag dropped; the link elsewhere (also the image test); a stale stage kept; another format; no eject after a failed check (the image test; the harness ejected the mount it left); no guard for the mount point; extra items, any link, any `Info.plist` and no signature check taken by the volume check; the copy's arguments swapped (also the image test). `--readOnly` and `--nobrowse` ran as no mutant: a ULFO image is read-only either way, and no test sees Finder. Not under test: `main` checking the tag before it builds; the Done check shows it. Gate green, 333 tests |
| 3 | `feat(#2): the app carries its crates' license notices` | `bundle` gathers the notices before the build, so a crate without one fails at once; `cargo` prints each command it runs for them, as a step does. `cargo metadata` takes `--filter-platform <triple>`, so it describes only what this Mac builds and CI fetches nothing more. `COPYRIGHT*` files count too (none of the 36 ships one). A notice taken from the repository is headed "from its repository, as the crate ships no license file". `objc2.txt` is the objc2 repository's `LICENSE-MIT.txt` as commit `ee9a7ada21` added it on 2026-03-18, after the releases built here, none of which ships it; `resources/licenses/README.md` says so. `tests/notices.rs` checks the structure, not counts, so a `cargo update` fails the gate only for a crate without a notice: a part for each crate `cargo tree` lists, the app's first with the workspace's `LICENSE`, each with a notice that is not empty, and each part taken from a repository is an objc2 crate's, holding `objc2.txt`; it also runs `output_of` (a command's output; a failed exit, a missing program, output that is not UTF-8). Done check: `cargo xtask bundle` wrote `Licenses.txt`, 195 KB: the app and 36 crates, 16 of them from `objc2.txt`, and the bundle verifies. Mutants, each test run alone, control green, all 29 killed: proc-macros kept, no `--target`, no `--filter-platform`, another triple; lines with a folder dropped, blank lines read, a version without its `v` or empty; the license read from the repository field, the manifest taken for the folder; `.git`, a trailing `/` or a scheme kept in the repository's name; license files matched by case, folders taken, unsorted, `COPYING` missed; the vendored notice named for the crate, the crate's own files ignored; the app last, no newline after a notice, no check for the app, a crate the metadata lacks skipped, the license and repository lines swapped; the vendored folder taken as the workspace; `Licenses.txt` not written, or written after the verification; any exit status taken; output read lossily. Not under test: `main` gathering them before the build (the Done check shows it); stderr passing through, and the printed command: no test sees its own process's output. Gate green, 351 tests |
| 2, fix | `fix(#2): make the mount point before attaching the image` | The release workflow's first run that got a runner (attempt 3 of its trial run, at `1ca5577`) failed at the attach: on `macos-latest`, macOS 26, `diskutil image attach --mountPoint` mounts only on a folder that is there ("Mount point … doesn't exist", exit 64), where macOS 27 makes the folder and removes it at the eject. The gate here could not see it, and every CI run since step 2 had waited 15 min for a runner and got none. `attach_steps` makes the folder first and `eject_steps` removes it after the eject with a new step, `Step::RemoveEmptyDir` (`rmdir`), which leaves a folder that holds anything; an attach that fails removes the folder too. Probe here: attach onto a folder that is there mounts it, and the eject leaves the folder. The plan's fallback, `hdiutil`, was not needed. Tests: the attach and eject steps; `rmdir` shown and done, and refused for a folder with a file in it; `tests/dmg.rs` gains a failed attach that leaves no folder. Mutants, control green, all 6 killed: no folder first; the folder left; `rmdir` recursive; a failed attach that keeps the folder; `rmdir` before the eject; `rmdir` shown as `rm -r`. Gate green, 353 tests |
| 4 | `ci(#2): the release workflow builds the disk image` | Every `uses:` in both workflows is its action's latest major, all on `node24`: `actions/checkout@v7` (v7.0.1), `actions/upload-artifact@v7` (v7.0.2), `actions/cache@v6` (v6.1.0). macOS hosted runners were short: a job that waits 15 min for one is cancelled with no step run, so such runs were rerun, hourly overnight as you asked. The trial run at `1ca5577` got a runner on its third attempt and failed at the attach (row "2, fix"). Done check 1, at `d2c717f`: run 48177882649 green on its first attempt, on `macos-26-arm64`, the job in 66 s; its only annotation is the capacity notice. Its artifact `Brew-Manager-0.1.0-arm64.dmg`, 709,632 bytes, is stored as the image itself (`archive: false`), which `gh run download` (gh 2.95.0) cannot fetch: "zip: not a valid zip file" (cli/cli#13012). Fetched with `gh api repos/…/actions/artifacts/<id>/zip`, which returns the image, its SHA-256 matches the artifact's digest; it mounts, holds only `Applications` → `/Applications` and `Brew Manager.app`, and the app verifies (ad hoc, arm64), its `Info.plist` says 0.1.0, macOS 11.0 and `LSUIElement`, its `askpass` is executable, and its `Licenses.txt` holds the app and 36 crates. CI at `d2c717f` green on its second attempt. Done check 2, your check by hand, is still to do; #2 lists it with the rest still to do |
| 5 | `docs(#2): install from the disk image` | Install gives two ways, the disk image or building from source, not both (#9). Its first-open step says only that macOS blocks the first open, as the app is signed ad hoc and not notarized: how to open it anyway is written from step 4's check 2, still to do. Login Items is Login Items & Extensions on newer macOS, and the README names both. Development also says how to fetch a run's image, as `gh run download` cannot (step 4). `NO_ASKPASS` and `NO_BUNDLE` name the bundle, `Brew Manager.app`, in place of `cargo xtask install`; `.cargo/config.toml` and xtask's description name `dmg`. Gate green, 353 tests |
