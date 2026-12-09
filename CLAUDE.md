# brew-manager

macOS menu bar app: checks Homebrew for outdated formulae and casks on a schedule, shows a `!` beside its menu bar icon while any can be upgraded, and lists them in its menu. It changes the install only by running `brew upgrade` for the packages you tick in its Upgrade window and confirm; it never installs or removes a package on its own.

Written in Rust.

## Homebrew

- Tests run a stand-in `brew` script, never a real `brew` command that changes the install (`update`, `upgrade`, `install`, `uninstall`, `pin`, `cleanup`), and never `brew upgrade --dry-run`, which fetches bottle manifests into Homebrew's cache. A test or probe that runs the real `brew` sets `HOMEBREW_NO_AUTO_UPDATE=1`, so it neither updates Homebrew nor refreshes its API data. A real upgrade runs only in a plan's Done check, with Rob's go-ahead.
- `brew upgrade --formula` or `--cask` with no names upgrades every outdated package of that kind. An upgrade's or install's command is built only from a `request::Request`, which holds at least one name and none that starts with `-`.
- `brew upgrade` asks before it upgrades unless given `--yes`; with no terminal it does not wait for an answer, but goes ahead after an extra dry-run pass (Homebrew 7.0.19: `ask.rb`, `install.rb`). The app passes `--yes`.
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

Only `src/app/` calls Apple's frameworks (AppKit, Foundation, UserNotifications) through `objc2`. `unsafe` is denied everywhere else except `src/sys.rs` (libc), and each `unsafe` block carries a `// SAFETY:` comment. AppKit objects stay on the main thread: the worker thread hands each `Status` to the main queue. Tests that need AppKit go in a `harness = false` test, whose `main` is on the main thread. No test opens a file in another app (`NSWorkspace`, `menu::open_in_app`): it would open on the Mac running the gate. The menu's target takes what Open Log does as a closure, so tests pass one that counts.

## Gate

Every commit passes it, on the Mac and in CI (`.github/workflows/ci.yml`, on `macos-latest`):

```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

`rust-toolchain.toml` pins the toolchain and the committed `Cargo.lock` pins the crates. A crate is added to a `Cargo.toml` only with Rob's go-ahead.

## Release

A release's disk image comes only from `.github/workflows/release.yml`, which builds it from the release's tag when the release is published; an image built on a Mac (`cargo xtask dmg`) is never attached to a release. The tag is `v` and `[workspace.package] version`, or the job fails before it builds.
