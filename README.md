# Brew Manager

A macOS menu bar app that tells you when Homebrew packages can be upgraded. It runs `brew outdated` on a schedule, shows a `!` beside its menu bar icon while any formula or cask is outdated, lists them in its menu, and posts a notification when packages become outdated. It never installs, upgrades or removes a package: upgrading stays a `brew upgrade` you run.

## What it shows

| State | Icon | Beside it | Menu header |
|---|---|---|---|
| No result yet | `shippingbox` | | Checking… |
| Up to date, or only pinned packages outdated | `shippingbox` | | Up to date |
| Unpinned packages outdated | `shippingbox.fill` | `!` | 76 updates available |
| Last check failed | `shippingbox` | `?` | Check failed: *reason* |

Below the header come the time of the last good check and a Formulae and a Casks submenu, which list each outdated package as `name installed → current`, with "(pinned)" beside a pinned one. Check Now (⌘R) checks at once; Quit Brew Manager (⌘Q) quits.

## When it checks

- When it starts.
- 6 h after the last good check started (`check_interval_hours`), by the wall clock, so a check that fell due while the Mac slept runs within a minute of waking.
- About 30 s after Homebrew installs, upgrades, removes or pins anything: it watches `Cellar`, `Caskroom` and `var/homebrew/pinned` under Homebrew's prefix.
- On Check Now.
- After a failed check: 1 min later, then 2, 4 … min, up to the interval.

## What it runs

`brew outdated --json=v2`, by absolute path: `brew_path` from the config, else `/opt/homebrew/bin/brew`, else `/usr/local/bin/brew`. It runs under Homebrew's own update rules, so a check refreshes Homebrew's package data when that is older than 450 s (about 4 MB to download), and once a day Homebrew updates itself. A check still running after 5 min is stopped and fails.

## Notifications

When a check finds packages outdated at versions it has not reported before, it posts one notification, such as "3 Homebrew updates: wget, node, firefox": up to three names, then "and N more". A pinned package is never reported. The packages reported are kept in `state.json`, so a restart does not report them again.

The first time the installed app runs, macOS asks whether it may post. To change the answer later, use System Settings > Notifications > Brew Manager; the app asks macOS again at each check, so the change applies at the next one (Check Now applies it at once). Only the installed app can post: the bare binary (`cargo run`) logs that notifications are off.

## Install

Needs macOS 11 or later (built and tested on Apple silicon), Homebrew, the Xcode Command Line Tools, and [rustup](https://rustup.rs): `rust-toolchain.toml` picks the Rust version.

```sh
cargo xtask install
```

This builds the release binary, bundles it as `Brew Manager.app` signed ad hoc, copies that to `~/Applications`, and loads a LaunchAgent (`~/Library/LaunchAgents/io.github.tomlin256.brew-manager.plist`) that starts the app now and at each login, with no Dock icon. macOS shows a one-time "Background Items Added" notice. launchd restarts the app after a crash. Running `cargo xtask install` again replaces the app and restarts it.

After Quit the app stays quit until your next login. To start it again:

```sh
launchctl kickstart gui/$(id -u)/io.github.tomlin256.brew-manager
```

## Uninstall

```sh
cargo xtask uninstall
```

This stops the app and removes it and its LaunchAgent. Its config, state and log stay: remove `~/Library/Application Support/brew-manager/` and `~/Library/Logs/brew-manager.log` by hand if you want them gone.

## Config

`~/Library/Application Support/brew-manager/config.toml` is optional, and is read before each check, so an edit applies at the next one:

```toml
check_interval_hours = 6               # 1 to 24
brew_path = "/opt/homebrew/bin/brew"   # an absolute path; found as above if left out
notify = true                          # post notifications
```

A key left out takes the default shown. A file that does not parse, an unknown key, a value of the wrong type or out of range, or a `brew_path` that is not absolute fails the check (`?`), and the menu names the file, the key and what is allowed.

## Files

| Path | Holds |
|---|---|
| `~/Library/Application Support/brew-manager/config.toml` | the config, if you write one |
| `~/Library/Application Support/brew-manager/state.json` | the packages already reported; remove it, and the next check reports every outdated package again |
| `~/Library/Logs/brew-manager.log` | a line for each check, in UTC, and lines for what the app watches and whether it may post |

## Command line

```sh
cargo run --release -- --check-once
```

prints what the menu would show, then exits 0, or 1 after a failed check. `--config PATH` reads another config file, `--brew PATH` runs another brew, and `--help` lists the options.

## Development

The gate, which CI runs on `macos-latest` for each push:

```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

The tests run a stand-in `brew` (`tests/fixtures/fake-brew`); the one test that runs the real `brew outdated` sets `HOMEBREW_NO_AUTO_UPDATE=1`.

## License

MIT: see [LICENSE](LICENSE).
