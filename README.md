# Brew Manager

A macOS menu bar app that runs `brew outdated` on a schedule, lists outdated packages in its menu and notifies you about updates. Its Upgrade tab shows what each package needs and what uses it. Choose packages to upgrade manually, ignore their alerts, or opt individual packages into automatic upgrades. Its Install tab searches Homebrew's formulae and casks for packages to install. Brew Manager changes your packages only through `brew upgrade` and `brew install` (and what `brew update` itself does: see [What it runs](#what-it-runs)), which can also install or upgrade dependencies, upgrade packages that use them, and remove old versions. It never uninstalls a package.

## What it shows

| State | Icon | Beside it | Menu header |
|---|---|---|---|
| No result yet | `shippingbox` | | Checking… |
| Up to date, or only pinned or ignored packages outdated | `shippingbox` | | Up to date |
| Updates not pinned or ignored | `shippingbox.fill` | `!` | 76 updates available |
| Last check failed | `shippingbox` | `?` | Check failed: *reason* |

Below the header come the time of the last good check ("Upgrading…" while an upgrade runs, "Installing…" while an install runs) and a Formulae and a Casks submenu, which list each outdated package as `name installed → current`, with "(pinned)" beside a pinned one. Upgrade… (⌘U) opens the window on its Upgrade tab even when everything is up to date; Install… (⌘I) opens it on its Install tab, ready to search; Check Now (⌘R) checks at once; Open Log (⌘L) opens the app's log (see [Files](#files)) in Console, which shows each new line as the app writes it, or in the app you chose for `.log` files, and an alert says why if it cannot; Settings… (⌘,) opens the config (see [Config](#config)) in a text editor, and an alert says why if it cannot; Quit Brew Manager (⌘Q) quits, and asks first while an upgrade or install runs, and so do a logout, a restart, a shutdown and Quit in Activity Monitor.

About Brew Manager… in the status menu or the app's main menu shows the running version and executable path, a link to the repository, and the app's and its crates' licences.

## The window

The window has two tabs, chosen by the control along its top: Upgrade (Upgrade Homebrew Packages) and Install (Install Homebrew Packages). They share one confirmation and one run's output, so one upgrade or install runs at a time, and the window switches tabs only while it shows a tab's list: not while it asks Homebrew, with the confirmation up, or during a run. Done after a run goes back to the tab it came from.

Closing the window hides it, and an upgrade or install carries on; Upgrade… or Install… shows it again. A quit during an upgrade or install, from the menu, from macOS or from `kill`, asks first, in the window, which comes to the front. Stop and Quit stops the run and quits once Homebrew has ended, and a logout, restart or shutdown then goes on. Cancel keeps the run going, and macOS cancels the logout, restart or shutdown. A run that ends before you answer quits the app, as Stop and Quit would have. Force Quit and `kill -9` end the app unasked, cutting a run short. While the window is in front, ⌘W closes it, ⌘Q quits, and its search field takes ⌘X, ⌘C, ⌘V, ⌘A, ⌘Z and ⇧⌘Z.

## Upgrading

The Upgrade tab lists the outdated formulae and casks, each with its installed and available versions and a tick box; a pinned package has none, as `brew upgrade` leaves it alone. Under a package, Needs lists the outdated packages it depends on, and Used by the outdated packages that depend on it. These are relations, not a forecast: Homebrew upgrades a dependency only when the installed one is older than the new version was built against. Select All ticks every visible unpinned outdated package; Select None clears the ticks.

- **Show All** adds up-to-date installed formulae and casks below the outdated ones in each group. You can set Ignore and Auto-update in advance. Current packages have no upgrade tick box and Select All skips them.
- **Hide Ignored** is on by default and remembered across restarts. It hides ignored packages from the menu and Upgrade tab, even with Show All on, and clears their manual upgrade ticks. Turn it off to see them, upgrade them manually or clear Ignore.
- **Ignore** excludes a package from the `!`, update count and notifications. For an app like Claude that updates itself, tick Ignore and leave Auto-update off. This does not pin it in Homebrew.
- **Auto-update** asks once per package. After a successful check while the window is idle, Brew Manager runs `brew upgrade --yes` for opted-in, outdated, unpinned names only, without another preview or confirmation. Homebrew may change related packages or ask for a password. Stop and Quit work as for manual upgrades. A failed or stopped automatic run isn't retried for the same available version during that session; you can still upgrade manually. `--check-once` never upgrades anything.

Ignore and Auto-update are independent and apply separately to formulae and casks. Changing either starts a check. Hide Ignored does not affect Auto-update. Upgrade… stays enabled while you have saved choices. Packages no longer reported as outdated appear as “(saved)” with no manual upgrade box, so you can clear their choices.

Upgrade… in the window asks Homebrew what it would do for the ticked packages (`brew upgrade --dry-run`), and shows Homebrew's answer, as it printed it, in a confirmation with Upgrade and Cancel. Homebrew can bring along packages the ticked ones need and packages that use them, and an upgrade cannot be undone: read the list before you choose Upgrade.

Upgrade runs `brew upgrade` for the ticked packages and shows its output as it comes, keeping the last 10,000 lines. Stop interrupts it as Control-C does in Terminal: what is upgraded stays upgraded, and Homebrew links again the version it was replacing. At the end the window reads "Upgrade finished", or a line for each `brew upgrade` that failed, then "Stopped" if Stop ended it, and a check runs at once, so the menu and the list show what is left; Done goes back to the list.

## Installing

The Install tab searches Homebrew as `brew search` does: type a name, or part of one, in its search field and press Return; a text between slashes, such as `/^fire/`, is a regular expression. The list shows what the search found in a Formulae and a Casks group, each with the count of all it found. A group lists the first 100, the package the text names first, and then how many more it found: a longer text narrows the search. Each package shows its version and its description, a cask's display names first in brackets. An installed package says "(installed)" and a disabled one "(disabled)", and neither has a tick box; a deprecated one says "(deprecated)" and has one. A new search keeps the ticks on packages it lists that can still be ticked. Select None clears the ticks; there is no Select All, as a search can find hundreds.

A search does not refresh Homebrew's package data, which each check refreshes, so it works offline. Install… asks Homebrew what it would do for the ticked packages (`brew install --dry-run`), which refreshes that data by Homebrew's rules, and shows Homebrew's answer, as it printed it, in a confirmation with Install and Cancel. Homebrew can bring along packages the ticked ones need and upgrade installed packages; Brew Manager uninstalls nothing: to remove a package, run `brew uninstall` in Terminal.

Install runs `brew install` for the ticked packages, with its output, Stop and Done as for an upgrade. At the end the window reads "Install finished", or a line for each `brew install` that failed, then "Stopped" if Stop ended it; a check runs at once, and the window searches again for the same text, so the list shows what is now installed.

### Passwords

Some casks need an administrator's password to upgrade or install, Docker Desktop among them. Homebrew then runs `sudo`, which runs the app's helper, `Contents/Resources/askpass` in `Brew Manager.app`: a dialog titled Brew Manager asks for the password, and the helper hands what you type to `sudo`, so the app never sees it. Cancel fails that cask's upgrade or install. The bare binary (`cargo run`) has no helper: it logs that sudo prompts are off, and an upgrade or install that needs `sudo` fails.

## When it checks

- When it starts.
- 6 h after the last good check started (`check_interval_hours`), by the wall clock, so a check that fell due while the Mac slept runs within a minute of waking.
- About 30 s after Homebrew installs, upgrades, removes or pins anything: it watches `Cellar`, `Caskroom` and `var/homebrew/pinned` under Homebrew's prefix.
- Within a minute of a saved change to what the config says (see [Config](#config)).
- On Check Now.
- As soon as an upgrade or install from the window ends.
- After a failed check: 1 min later, then 2, 4 … min, up to the interval.

## What it runs

`brew` by absolute path: `brew_path` from the config, else `/opt/homebrew/bin/brew`, else `/usr/local/bin/brew`. Each run has a session of its own and no terminal, and the app runs one at a time.

- A check: first `brew update`, which updates Homebrew, its package data and your taps, so the check sees what they hold now. It runs on every check, or as often as `refresh_interval_hours` says (see [Config](#config)), whatever `HOMEBREW_NO_AUTO_UPDATE` says. If it fails (offline, or a tap that cannot be fetched) or is still running after 5 min, the log says why and the check goes on with the data Homebrew has. `brew update` itself can, rarely, install something: it reinstalls `pkgconf` after a macOS upgrade, and installs a cask again from the tap it has moved to.

  Then `brew outdated --json=v2`, under Homebrew's own update rules, so between refreshes it still updates the package data when that is older than 450 s (about 4 MB to download), and Homebrew itself once a day. It then runs `brew info --json=v2 --installed` for Show All and dependencies; if that fails, the check keeps its outdated packages, and the Upgrade tab shows why. A `brew outdated` still running after 5 min is stopped, and the check fails.
- A search: `brew search -- <text>`. When it finds packages of one kind only, `brew search --formula -- <text>` tells which. Then `brew info --json=v2 --formula <formulae>` and `brew info --json=v2 --cask <casks>`, for the first 100 of each kind, each only when it found some. Each runs with `HOMEBREW_NO_AUTO_UPDATE=1`, so it neither updates Homebrew nor refreshes its package data unless that is missing, under the 5 min limit. A search that starts while a check runs waits for it.
- The confirmation: `brew upgrade --dry-run --formula <ticked formulae>`, then `brew upgrade --dry-run --cask <ticked casks>`, each only when something of its kind is ticked, under the same update rules as a check and its 5 min limit, with `HOMEBREW_NO_ENV_HINTS=1`. On the Install tab, `brew install --dry-run` the same way.
- The upgrade: `brew upgrade --yes --formula <ticked formulae>`, then `brew upgrade --yes --cask <ticked casks>`, the casks even when the formulae failed, with no time limit. It runs with `HOMEBREW_NO_AUTO_UPDATE=1`, so Homebrew works from the package data the confirmation used, `HOMEBREW_NO_ENV_HINTS=1`, and `SUDO_ASKPASS` set to the helper (above). The install: `brew install --yes` the same way.

## Notifications

When a check finds packages outdated at versions it has not reported before, it posts one notification, such as "3 Homebrew updates: wget, node, firefox": up to three names, then "and N more". Pinned and ignored packages are not reported. The packages reported are kept in `state.json`, so a restart does not report them again.

The first time the installed app runs, macOS asks whether it may post. To change the answer later, use System Settings > Notifications > Brew Manager; the app asks macOS again at each check, so the change applies at the next one (Check Now applies it at once). Only the installed app can post: the bare binary (`cargo run`) logs that notifications are off.

## Install

Needs macOS 11 or later on Apple silicon, and Homebrew. Choose one installation method: Homebrew, the disk image, or source. If Brew Manager is already running, a second launch logs that fact and exits without starting another menu bar icon or Homebrew check. This also applies to `cargo run`; `--check-once` still works independently.

### With Homebrew

Install from [the tap](https://github.com/tomlin256/homebrew-tap):

```sh
brew install --cask tomlin256/tap/brew-manager
```

This taps `tomlin256/homebrew-tap` and installs `Brew Manager.app` from the release's disk image into `/Applications`. After `brew tap tomlin256/tap` and `brew trust --cask tomlin256/tap/brew-manager`, `brew install brew-manager` works too. The app is signed ad hoc, not notarized, so macOS blocks its first open: allow it under Open Anyway in System Settings > Privacy & Security. To start it at each login, add it under Open at Login in System Settings > General > Login Items & Extensions.

Open Brew Manager from Applications to see its menu bar icon; installation alone doesn't start it. A terminal upgrade (`brew upgrade --cask brew-manager`) reopens the app if it was running. If you update Brew Manager from its own Upgrade tab, quit and reopen it to run the new version. `brew uninstall --cask brew-manager` quits and removes it; `--zap` also removes its config, state and log.

### From the disk image

1. Download `Brew-Manager-<version>-arm64.dmg` from the [latest release](https://github.com/tomlin256/brew-manager/releases/latest).
2. Open it, and drag Brew Manager to Applications.
3. Open Brew Manager from Applications. It is signed ad hoc, not notarized. If macOS says Apple could not verify the app, dismiss the warning, then choose **Open Anyway** in System Settings > Privacy & Security if you trust the download.
4. To start it at each login, add it under Open at Login in System Settings > General > Login Items & Extensions (Login Items on older macOS).

After Quit, open it again from Applications. To update, quit it, drag the newer image's Brew Manager to Applications, choose Replace, and open it.

### From source

Needs, besides, the Xcode Command Line Tools and [rustup](https://rustup.rs): `rust-toolchain.toml` picks the Rust version.

```sh
cargo xtask install
```

This builds the release binary, bundles it with its sudo helper as `Brew Manager.app`, signed ad hoc, copies that to `~/Applications`, and loads a LaunchAgent (`~/Library/LaunchAgents/io.github.tomlin256.brew-manager.plist`) that starts the app now and at each login, with no Dock icon. macOS shows a one-time "Background Items Added" notice. launchd restarts the app after a crash. Running `cargo xtask install` again replaces the app and restarts it. It, and `cargo xtask uninstall`, stop the app with `launchctl bootout`: during an upgrade or install the app asks first, as for Quit, but launchd ends it 5 s later, cutting the run short.

After a quit, from the menu, from Activity Monitor or from `kill`, the app stays quit until your next login. To start it again:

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

Either way, its config, state and logs stay: remove `~/Library/Application Support/brew-manager/` and `~/Library/Logs/brew-manager.log` and its numbered rolls by hand if you want them gone.

## Config

`~/Library/Application Support/brew-manager/config.toml` is optional. Settings… (⌘,) opens it in the app you chose for `.toml` files, else in TextEdit, and when there is no file, it first makes one that shows each key at its default, commented out:

```toml
# Brew Manager's settings. Each key is shown at its default, commented out:
# remove the # before a key to set it. A saved change applies within a
# minute; Check Now applies it at once.

# Hours from the start of a good check to the next check: a whole number,
# 1 to 24.
# check_interval_hours = 6

# Hours before a check refreshes Homebrew's taps again, by running brew
# update: a whole number, 0 to 24; 0 refreshes them on every check. A check
# between refreshes may miss new versions in third-party taps.
# refresh_interval_hours = 0

# The brew to run, as an absolute path. Left out, Brew Manager runs
# /opt/homebrew/bin/brew, else /usr/local/bin/brew.
# brew_path = "/opt/homebrew/bin/brew"

# Whether to post a notification when packages become outdated.
# notify = true

# Size in MB at which the log rolls: the log becomes brew-manager.log.1, the
# one before becomes .2, and so on. A whole number, 1 to 1024.
# log_max_size_mb = 10

# How many rolled logs to keep beside the current one; older ones are
# removed. A whole number, 0 to 20; 0 keeps none.
# log_keep = 3
```

The app reads the config at each check, and between checks once a minute: a saved change to what it says gets a check, which applies it, within a minute, and Check Now applies it at once. A change to its comments alone gets none.

A key left out takes the default shown. A file that does not parse, an unknown key, a value of the wrong type or out of range, or a `brew_path` that is not absolute fails the check (`?`), and the menu names the file, the key and what is allowed. TOML takes only straight quotes, `"` or `'`: when the mistake is a curly one (‘ ’ “ ”), which TextEdit types in place of a straight one while Edit > Substitutions > Smart Quotes is on, the reason ends with a line that says so.

## Files

| Path | Holds |
|---|---|
| `~/Library/Application Support/brew-manager/config.toml` | the config, if you write one, or once you choose Settings…, which makes it |
| `~/Library/Application Support/brew-manager/config.toml.packages.json` | Ignore, Auto-update and Hide Ignored choices, saved beside the config with `.packages.json` appended to its name |
| `~/Library/Application Support/brew-manager/state.json` | the packages already reported; remove it, and the next check reports every outdated package again |
| `~/Library/Logs/brew-manager.log` | a line for each check, each search ("brew search -- fire: 6 formulae, 16 casks", or why it failed), and each `brew upgrade` and `brew install` run, dry-runs included, in UTC, and lines for what the app watches, whether it may post, and, from the bare binary, that sudo prompts are off. The app writes it whether Finder, Login Items or its LaunchAgent starts it, makes it again if it is removed or moved while the app runs, and opens it on Open Log. It rolls before a line when at or past `log_max_size_mb`; a line may take it past the limit. A failed roll or line write is dropped, and the app goes on. Run from a terminal, the app logs there without rolling, and its menu has no Open Log |
| `~/Library/Logs/brew-manager.log.1` … `.N` | older logs, newest first, up to `log_keep` |

## Command line

```sh
cargo run --release -- --check-once
```

prints what the menu would show, then exits 0, or 1 after a failed check. `--config PATH` reads another config file, which Settings… then opens, `--brew PATH` runs another brew, and `--help` lists the options.

## Development

Contributions are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md).

The gate, which CI runs on `macos-latest` for each push:

```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

The tests run a stand-in `brew` (`tests/fixtures/fake-brew`), and none runs the real `brew upgrade` or `brew install`, `--dry-run` included; the two tests that run the real brew, a check (`brew outdated`, then `brew info`) and a search for wget (`brew search`, then `brew info`), set `HOMEBREW_NO_AUTO_UPDATE=1`. The helper's dialog is compiled in a test, never shown; the window's tests hold it back, so it never comes to the front; and no test opens the log or the config in another app: the tests of Open Log and Settings… count their calls. A test makes a disk image and mounts it, hidden from Finder, then ejects it.

### Disk image and releases

```sh
cargo xtask dmg
```

bundles the app and makes `target/dmg/Brew-Manager-<version>-arm64.dmg`, holding the app and a link to `/Applications`. It then checks the image: it mounts it, hidden from Finder, checks what it holds and that the app's signature verifies, and ejects it.

To release, set `[workspace.package] version` in `Cargo.toml`, commit and push it, tag that commit `v<version>` and push the tag, then publish a GitHub Release for it (`gh release create v<version> --verify-tag`). Publishing runs `.github/workflows/release.yml`, which builds the image from the tag on macOS and attaches it to the release; it fails before it builds if the tag is not `v` and the version. Run by hand (`gh workflow run release.yml --ref <branch>`), it builds the branch and keeps the image, not zipped, as the run's artifact: download it from the run's page. `gh run download` cannot fetch an artifact that is not a zip ([cli/cli#13012](https://github.com/cli/cli/issues/13012)); `gh api repos/tomlin256/brew-manager/actions/artifacts/<id>/zip > image.dmg` writes the image itself, with the id from `gh api repos/tomlin256/brew-manager/actions/runs/<run>/artifacts`.

A release also renders the Homebrew cask: after attaching the image, the workflow downloads it back, runs `cargo xtask cask <image> --tag <tag>` (which writes `target/cask/brew-manager.rb` with the image's version and SHA-256), checks it with `brew style` and `brew audit --cask --strict --online`, and pushes it to `tomlin256/homebrew-tap` with the deploy key in the secret `TAP_DEPLOY_KEY`. Run by hand, it renders and prints the cask and pushes nothing.

## License

MIT: see [LICENSE](LICENSE). The app carries the licenses of the crates built into it in `Brew Manager.app/Contents/Resources/Licenses.txt`.
