# brew-manager

macOS menu bar app: checks Homebrew for outdated formulae and casks on a schedule, shows a `!` beside its menu bar icon while any can be upgraded, and lists them in its menu; its window also searches Homebrew for packages to install. It changes the install only by running `brew upgrade` or `brew install` for the packages you tick in its window and confirm, or opt into Auto-update; it never removes a package, and never upgrades or installs any other on its own, beyond what the `brew update` before a check does itself (below).

Written in Rust.

## Homebrew

- Tests run a stand-in `brew` script, never a real `brew` command that changes the install (`update`, `upgrade`, `install`, `uninstall`, `pin`, `cleanup`), and never `brew upgrade --dry-run` or `brew install --dry-run`, which fetch bottle manifests into Homebrew's cache. A test or probe that runs the real `brew` sets `HOMEBREW_NO_AUTO_UPDATE=1`, so it neither updates Homebrew nor refreshes its API data. A real upgrade or install runs only in a plan's Done check, with Rob's go-ahead.
- `brew upgrade --formula` or `--cask` with no names upgrades every outdated package of that kind. An upgrade's or install's command is built only from a `request::Request`, which holds at least one name and none that starts with `-`.
- `brew upgrade` and `brew install` ask before they go ahead unless given `--yes`; with no terminal they do not wait for an answer, and `brew upgrade` goes ahead after an extra dry-run pass (Homebrew 7.0.19: `ask.rb`, `install.rb`; 7.0.20: `cmd/install.rb`). The app passes `--yes`.
- `brew search`, piped, prints bare names, one a line: the formulae, a blank line only when both kinds are found, then the casks. It exits 1 when nothing matches (Homebrew 7.0.20: `cmd/search.rb`, `utils/output.rb`).
- A check runs plain `brew update` when `refresh_interval_hours` makes it due. Not `--auto-update`, nor `HOMEBREW_AUTO_UPDATE_SECS`, which leads to it: that hides a tap whose fetch failed and exits 0. Rarely, `brew update` installs: `pkgconf` again after a macOS upgrade, or a cask from the tap it moved to (Homebrew 7.0.22: `cmd/update.sh`, `cmd/update-report.rb`).
- `brew outdated` auto-updates: it refreshes the API data when that is older than 450 s, and runs `brew update --auto-update` once a day. With stdout piped, that update reports on stderr, so stdout holds only the JSON (Homebrew 7.0.19: `Library/Homebrew/utils/auto-update.sh`, `cmd/update-report.rb`).
- A login item gets launchd's `PATH` (`/usr/bin:/bin:/usr/sbin:/sbin`): run `brew` by absolute path, never by name.

## Conventions

Every `.rs` file starts with this banner, before any attribute or `use`:

```rust
// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================
```

Unit tests live in the file they test (`#[cfg(test)] mod tests`). Tests that run the binary or another real process live in `tests/`.

## AppKit and `unsafe`

Only `src/app/` calls Apple's frameworks (AppKit, Foundation, UserNotifications) through `objc2`. `unsafe` is denied everywhere else except `src/sys.rs` (libc), and each `unsafe` block carries a `// SAFETY:` comment. AppKit objects stay on the main thread: the worker thread hands each `Status` to the main queue. Every quit goes through `window::Packages`: the menus' and SIGTERM's (`kill`, Quit in Activity Monitor) through `Packages::quit`, and AppKit's, for a logout, a restart or a shutdown, through the app delegate. Nothing else calls `terminate:`: while AppKit waits for the app's answer, `terminate:` ends the app at once, unasked. Tests that need AppKit go in a `harness = false` test, whose `main` is on the main thread. No test opens a file in another app (`NSWorkspace`, `menu::open_in_app`, `menu::open_in_editor`): it would open on the Mac running the gate. Nor does one bring a window or alert to the front: tests build the packages window with `window::Display::Hold`. The menu's target takes what Open Log and Settings… do as closures, so tests pass ones that count.

## Build and install

For a source install, run:

```sh
PATH="$HOME/.cargo/bin:$PATH" cargo xtask install
```

`rustup` must be installed; `rust-toolchain.toml` selects the toolchain. Some non-login shells omit `~/.cargo/bin` from `PATH`, so prefixing the command as above makes Cargo available. This builds and signs the app, installs it in `~/Applications`, and loads its LaunchAgent, which starts the app immediately and at login. It does not make a release disk image.

## Gate

Every commit passes it, on the Mac and in CI (`.github/workflows/ci.yml`, on `macos-latest`):

```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

`rust-toolchain.toml` pins the toolchain and the committed `Cargo.lock` pins the crates. A crate is added to a `Cargo.toml` only with Rob's go-ahead.

## Release

A release's disk image comes only from `.github/workflows/release.yml`, which builds it from the release's tag when the release is published; an image built on a Mac (`cargo xtask dmg`) is never attached to a release. The tag is `v` and `[workspace.package] version`, or the job fails before it builds.

A release's Homebrew cask comes only from `release.yml`, from the image the release carries (`cargo xtask cask`), and nothing else edits its version or checksum.
