# Brew Manager

A macOS menu bar app that tells you when Homebrew packages can be upgraded, and upgrades the ones you choose. It runs `brew outdated` on a schedule, shows a `!` beside its menu bar icon while any formula or cask is outdated, lists them in its menu, and posts a notification when packages become outdated. Its Upgrade window lists them as a tree, with what each needs and what uses it: tick packages, confirm what Homebrew says it would do, and it runs `brew upgrade` for them. It changes your install only then, and only through `brew upgrade`, which, as Homebrew does, can also upgrade packages the ticked ones need and packages that use them, install new dependencies, and remove old versions.

## What it shows

| State | Icon | Beside it | Menu header |
|---|---|---|---|
| No result yet | `shippingbox` | | Checking… |
| Up to date, or only pinned packages outdated | `shippingbox` | | Up to date |
| Unpinned packages outdated | `shippingbox.fill` | `!` | 76 updates available |
| Last check failed | `shippingbox` | `?` | Check failed: *reason* |

Below the header come the time of the last good check ("Upgrading…" while an upgrade runs) and a Formulae and a Casks submenu, which list each outdated package as `name installed → current`, with "(pinned)" beside a pinned one. Upgrade… (⌘U) opens the Upgrade window, and is enabled while an unpinned package is outdated or an upgrade runs; Check Now (⌘R) checks at once; Open Log (⌘L) opens the app's log (see [Files](#files)) in Console, which shows each new line as the app writes it, or in the app you chose for `.log` files, and an alert says why if it cannot; Quit Brew Manager (⌘Q) quits, and asks first while an upgrade runs.

## Upgrading

The Upgrade window, Upgrade Homebrew Packages, lists the outdated formulae and casks, each with its installed and available versions and a tick box; a pinned package has none, as `brew upgrade` leaves it alone. Under a package, Needs lists the outdated packages it depends on, and Used by the outdated packages that depend on it. These are relations, not a forecast: Homebrew upgrades a dependency only when the installed one is older than the new version was built against. Select All ticks every unpinned package; Select None clears the ticks.

Upgrade… in the window asks Homebrew what it would do for the ticked packages (`brew upgrade --dry-run`), and shows Homebrew's answer, as it printed it, in a confirmation with Upgrade and Cancel. Homebrew can bring along packages the ticked ones need and packages that use them, and an upgrade cannot be undone: read the list before you choose Upgrade.

Upgrade runs `brew upgrade` for the ticked packages and shows its output as it comes, keeping the last 10,000 lines. Stop interrupts it as Control-C does in Terminal: what is upgraded stays upgraded, and Homebrew links again the version it was replacing. At the end the window reads "Upgrade finished", or a line for each `brew upgrade` that failed, then "Stopped" if Stop ended it, and a check runs at once, so the menu and the list show what is left; Done goes back to the list.

Closing the window hides it, and an upgrade carries on; Upgrade… shows it again. Quit during an upgrade asks first: Stop and Quit stops the upgrade and quits once Homebrew has ended.

### Passwords

Some casks need an administrator's password to upgrade, Docker Desktop among them. Homebrew then runs `sudo`, which runs the app's helper, `Contents/Resources/askpass` in `Brew Manager.app`: a dialog titled Brew Manager asks for the password, and the helper hands what you type to `sudo`, so the app never sees it. Cancel fails that cask's upgrade. The bare binary (`cargo run`) has no helper: it logs that sudo prompts are off, and an upgrade that needs `sudo` fails.

## When it checks

- When it starts.
- 6 h after the last good check started (`check_interval_hours`), by the wall clock, so a check that fell due while the Mac slept runs within a minute of waking.
- About 30 s after Homebrew installs, upgrades, removes or pins anything: it watches `Cellar`, `Caskroom` and `var/homebrew/pinned` under Homebrew's prefix.
- On Check Now.
- As soon as an upgrade from the Upgrade window ends.
- After a failed check: 1 min later, then 2, 4 … min, up to the interval.

## What it runs

`brew` by absolute path: `brew_path` from the config, else `/opt/homebrew/bin/brew`, else `/usr/local/bin/brew`. Each run has a session of its own and no terminal, and the app runs one at a time.

- A check: `brew outdated --json=v2`, under Homebrew's own update rules, so it refreshes Homebrew's package data when that is older than 450 s (about 4 MB to download), and once a day Homebrew updates itself. When it finds outdated packages, it then runs `brew info --json=v2 --installed` for their dependencies; if that fails, the check keeps its packages, and the Upgrade window shows why in place of the dependencies. A check still running after 5 min is stopped and fails.
- The confirmation: `brew upgrade --dry-run --formula <ticked formulae>`, then `brew upgrade --dry-run --cask <ticked casks>`, each only when something of its kind is ticked, under the same update rules and 5 min limit, with `HOMEBREW_NO_ENV_HINTS=1`.
- The upgrade: `brew upgrade --yes --formula <ticked formulae>`, then `brew upgrade --yes --cask <ticked casks>`, the casks even when the formulae failed, with no time limit. It runs with `HOMEBREW_NO_AUTO_UPDATE=1`, so Homebrew works from the package data the confirmation used, `HOMEBREW_NO_ENV_HINTS=1`, and `SUDO_ASKPASS` set to the helper (above).

## Notifications

When a check finds packages outdated at versions it has not reported before, it posts one notification, such as "3 Homebrew updates: wget, node, firefox": up to three names, then "and N more". A pinned package is never reported. The packages reported are kept in `state.json`, so a restart does not report them again.

The first time the installed app runs, macOS asks whether it may post. To change the answer later, use System Settings > Notifications > Brew Manager; the app asks macOS again at each check, so the change applies at the next one (Check Now applies it at once). Only the installed app can post: the bare binary (`cargo run`) logs that notifications are off.

## Install

Needs macOS 11 or later on Apple silicon, and Homebrew. Install it one way, from the disk image or from source, not both: each way starts its own copy, and two copies show two icons.

### From the disk image

1. Download `Brew-Manager-<version>-arm64.dmg` from the [latest release](https://github.com/tomlin256/brew-manager/releases/latest).
2. Open it, and drag Brew Manager to Applications.
3. Open Brew Manager from Applications. It is signed ad hoc, not notarized, so macOS blocks its first open.
4. To start it at each login, add it under Open at Login in System Settings > General > Login Items & Extensions (Login Items on older macOS).

After Quit, open it again from Applications. To update, quit it, drag the newer image's Brew Manager to Applications, choose Replace, and open it.

### From source

Needs, besides, the Xcode Command Line Tools and [rustup](https://rustup.rs): `rust-toolchain.toml` picks the Rust version.

```sh
cargo xtask install
```

This builds the release binary, bundles it with its sudo helper as `Brew Manager.app`, signed ad hoc, copies that to `~/Applications`, and loads a LaunchAgent (`~/Library/LaunchAgents/io.github.tomlin256.brew-manager.plist`) that starts the app now and at each login, with no Dock icon. macOS shows a one-time "Background Items Added" notice. launchd restarts the app after a crash. Running `cargo xtask install` again replaces the app and restarts it.

After Quit the app stays quit until your next login. To start it again:

```sh
launchctl kickstart gui/$(id -u)/io.github.tomlin256.brew-manager
```

## Uninstall

Installed from the disk image: quit the app, remove it from Open at Login if you added it there, and move `/Applications/Brew Manager.app` to the Bin.

Installed from source:

```sh
cargo xtask uninstall
```

This stops the app and removes it and its LaunchAgent.

Either way, its config, state and log stay: remove `~/Library/Application Support/brew-manager/` and `~/Library/Logs/brew-manager.log` by hand if you want them gone.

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
| `~/Library/Logs/brew-manager.log` | a line for each check and each `brew upgrade` run, dry-runs included, in UTC, and lines for what the app watches, whether it may post, and, from the bare binary, that sudo prompts are off. The app writes it whether Finder, Login Items or its LaunchAgent starts it, makes it again if it is removed or moved while the app runs, and opens it on Open Log. Run from a terminal, the app logs there, and its menu has no Open Log |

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

The tests run a stand-in `brew` (`tests/fixtures/fake-brew`), and none runs the real `brew upgrade`, `--dry-run` included; the one test that runs the real brew (`brew outdated`, then `brew info`) sets `HOMEBREW_NO_AUTO_UPDATE=1`. The helper's dialog is compiled in a test, never shown, and no test opens the log in another app: Open Log's tests count its calls. A test makes a disk image and mounts it, hidden from Finder, then ejects it.

### Disk image and releases

```sh
cargo xtask dmg
```

bundles the app and makes `target/dmg/Brew-Manager-<version>-arm64.dmg`, holding the app and a link to `/Applications`. It then checks the image: it mounts it, hidden from Finder, checks what it holds and that the app's signature verifies, and ejects it.

To release, set `[workspace.package] version` in `Cargo.toml`, commit and push it, tag that commit `v<version>` and push the tag, then publish a GitHub Release for it (`gh release create v<version> --verify-tag`). Publishing runs `.github/workflows/release.yml`, which builds the image from the tag on macOS and attaches it to the release; it fails before it builds if the tag is not `v` and the version. Run by hand (`gh workflow run release.yml --ref <branch>`), it builds the branch and keeps the image, not zipped, as the run's artifact: download it from the run's page. `gh run download` cannot fetch an artifact that is not a zip ([cli/cli#13012](https://github.com/cli/cli/issues/13012)); `gh api repos/tomlin256/brew-manager/actions/artifacts/<id>/zip > image.dmg` writes the image itself, with the id from `gh api repos/tomlin256/brew-manager/actions/runs/<run>/artifacts`.

## License

MIT: see [LICENSE](LICENSE). The app carries the licenses of the crates built into it in `Brew Manager.app/Contents/Resources/Licenses.txt`.
