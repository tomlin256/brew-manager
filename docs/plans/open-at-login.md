# Open at Login: the app adds itself as a login item

Closes [#19](https://github.com/tomlin256/brew-manager/issues/19).

Status: draft 2026-12-22, awaiting approval. No code yet.

## Goal

A cask install puts `Brew Manager.app` in `/Applications` and nothing starts it at login: the cask's caveats ask you to add it under Open at Login by hand. A source install gets a LaunchAgent from `cargo xtask install`; a cask install gets nothing.

- On its first launch from a bundle, the app registers itself as a login item with `SMAppService.mainApp` (ServiceManagement, macOS 13+), unless its LaunchAgent already starts it (decisions 2 and 3).
- Its menu gets Open at Login, ticked while the app is a login item. Choosing it turns the login item off or on.
- Turning it off sticks: the app registers itself on its own only once, and never again after you turn it off, across launches and upgrades (decision 2).
- The cask's caveats say the app adds itself, and how to turn it off.

## What is known now

All on 2026-12-22, on this Mac (macOS 27.3, arm64).

| Item | Fact |
|---|---|
| The crates | `objc2` 0.6.5, `objc2-app-kit` and `objc2-foundation` 0.3.2 are in `Cargo.lock`. `objc2-service-management` 0.3.2 binds ServiceManagement for the same `objc2`; it is not in `Cargo.lock`. Rob agreed to it (option 1, 2026-12-22); it is added in step 1 |
| The minimum macOS | `xtask::MINIMUM_MACOS` is `11.0`, the bundle's `LSMinimumSystemVersion`. `SMAppService` is macOS 13+ |
| The app's state | `~/Library/Application Support/brew-manager/` holds `config.toml`, `config.toml.packages.json` and, once a notification is posted, `state.json` (`alerts::State`, `reported` only) |
| This Mac | the cask's 0.3.1 runs from `/Applications`; Rob's source install and its LaunchAgent were removed today, and `/Applications/Brew Manager.app` was added as a legacy login item through System Events |
| The signature | releases are signed ad hoc (#18 tracks Developer ID). Background Task Management keys a login item by the app's code signature; whether an ad-hoc signature that changes with each release keeps the registration across `brew upgrade` is not known yet: step 1 finds out |

## Decisions (recommendation first)

1. **Minimum macOS.** (a, recommended) Raise `MINIMUM_MACOS` to `13.0`: every call is then available, with no runtime check, and macOS 13 is from 2022. (b) Keep `11.0` and leave Open at Login out of the menu on macOS 11 and 12, behind an availability check.
2. **When the app registers on its own.** (a, recommended) Once: on the first launch from a bundle, the app registers itself, then records in `state.json` that it did (`login_item_offered: true`, absent means false in an older file). It never registers on its own again, so turning it off in the menu or in System Settings sticks. (b) On every launch while not registered: that undoes your turning it off.
3. **A source install, with its LaunchAgent.** (a, recommended) When `~/Library/LaunchAgents/io.github.tomlin256.brew-manager.plist` exists, the app does not register and its menu has no Open at Login: the LaunchAgent starts it, and restarts it after a crash. (b) Make `cargo xtask install` use `SMAppService` too, dropping the LaunchAgent and with it the restart after a crash.
4. **A login item added by hand.** `SMAppService` does not see a legacy login item, such as the one added on this Mac today, so the app would add a second; at login both start it and the single-instance guard (#9) ends the second. (a, recommended) Accept this, and say in the caveats to remove one added by hand. (b) Have the app read and remove legacy login items through System Events, which asks for Automation permission.

## Design

### The menu

```text
…
Settings…                   ⌘,
Open at Login               ✓ while the app is a login item
Quit Brew Manager           ⌘Q
```

Open at Login shows only when the app runs from a bundle and its LaunchAgent is absent. `SMAppService.mainApp.status` gives its state at each menu build:

| Status | Item |
|---|---|
| `enabled` | ticked; choosing it unregisters |
| `notRegistered`, `notFound` | not ticked; choosing it registers |
| `requiresApproval` | not ticked, titled "Open at Login (allow in System Settings)"; choosing it opens Login Items in System Settings (`openSystemSettingsLoginItems`) |

A register or unregister that fails shows an alert, "Brew Manager cannot change its login item", with the error's description, as Open Log's and Settings…' alerts do. Choosing the item also records `login_item_offered: true`, so the app does not register on its own after you have turned it off.

### Code

| Path | Change |
|---|---|
| `src/login_item.rs` (new) | pure logic, no AppKit: `LoginStatus` (`Enabled`, `NotRegistered`, `RequiresApproval`, `NotFound`), `fn first_launch(offered, bundled, agent_present, status) -> bool` (whether to register now) and `fn toggle(status) -> Toggle` (`Register`, `Unregister`, `OpenSettings`) |
| `src/alerts.rs` | `State` gains `login_item_offered: bool`, `#[serde(default)]` |
| `src/menu_model.rs` | `Action::OpenAtLogin`; `Item` gains `checked: bool`; `menu` takes `Option<LoginStatus>` (`None` hides the item) |
| `src/app/login.rs` (new) | the only caller of `SMAppService`: `status`, `register`, `unregister`, `open_settings` |
| `src/app/menu.rs` | `open_at_login:` selector; `Target` takes what Open at Login does as a closure, as it does for Open Log and Settings…; `item` sets `NSControlStateValueOn` for `checked` |
| `src/app/mod.rs` | at start, read `state.json`, call `first_launch`, register if it says so, and record `login_item_offered` |
| `xtask/src/lib.rs` | `MINIMUM_MACOS` to `13.0` (decision 1a) |
| `xtask/src/cask.rs` | caveats: the app adds itself to Open at Login on first launch; turn it off from its menu; remove a login item you added by hand. `uninstall` gains whatever step 1 finds removes the registration (`login_item:` or nothing) |
| `README.md` | the cask and source install sections, and the menu's items |

### Tests open nothing

No test calls `SMAppService`: like Open Log, the menu's target takes Open at Login's action as a closure, and the AppKit test passes one that counts its calls. `first_launch` and `toggle` are pure and tested for every input.

## Steps

Each step ends with the gate (`cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`) green, a checkpoint commit and a push.

1. **Probe and crate.** Add `objc2-service-management` 0.3.2 to the app's `Cargo.toml` (features for `SMAppService` only). In the scratchpad, a bundled, ad-hoc-signed copy of the app with a throwaway `main` calls `status`, `register` and `unregister`, and `sfltool dumpbtm` shows what Background Task Management records. Find out: whether an ad-hoc-signed app can register; whether a re-signed copy at the same path (as after `brew upgrade --cask`) stays registered; what removing the app does to the registration; whether the cask's `uninstall login_item:` reaches it. Record the answers here under "What the probe found" and change the design where they disagree with it. Done: the four answers are recorded, and the gate passes with the crate added and unused code absent.
2. **The pure logic.** `src/login_item.rs` and `State::login_item_offered`. Tests: `first_launch` for each of `offered`, `bundled`, `agent_present` and the four statuses (registers only when not offered, bundled, no agent and not `Enabled`); `toggle` for each status; `state.json` without the key reads as `false`, and the field round-trips. Done: those tests pass.
3. **The menu model.** `Action::OpenAtLogin`, `Item::checked`, and the item placed after Settings…. Tests in `menu_model`: hidden for `None`; ticked for `Enabled`; unticked for `NotRegistered` and `NotFound`; the approval title for `RequiresApproval`; its place in every state the existing order test covers; `for_first_responder` false. Done: those tests pass, and the existing menu tests are unchanged except for the new item.
4. **AppKit.** `src/app/login.rs`, the target's closure, the tick, the alert, and the first-launch registration in `src/app/mod.rs`. Tests in the `harness = false` AppKit test: choosing Open at Login calls the closure once; a ticked model item renders `NSControlStateValueOn`, an unticked one off. Done: those tests pass; nothing in the gate calls `SMAppService`.
5. **Minimum macOS, cask and docs.** `MINIMUM_MACOS` to `13.0`; the cask's caveats and `uninstall`, and the test that pins the cask whole; the README. Tests: the existing `LSMinimumSystemVersion` and whole-cask tests, updated to the new text. Done: those tests pass.
6. **Done check, with Rob.** Remove this Mac's hand-added login item. Build the bundle (`cargo xtask dmg`), quit the cask's app, and put the built app in `/Applications` in its place. Launch it: System Settings lists it under Open at Login, the menu shows Open at Login ticked, and `state.json` has `login_item_offered: true`. Untick it: System Settings no longer lists it; quit and relaunch: it stays off. Tick it again; log out and in: the app starts. Then, with Rob's go-ahead, release v0.4.0 and `brew upgrade --cask brew-manager`: the app is still a login item after the upgrade. Done: each of those holds, recorded under Outcome.

## Self-review

- **Ad-hoc signature (highest risk).** Background Task Management may treat each release's new ad-hoc signature as a new app, leaving a stale entry and dropping the registration on `brew upgrade`. Step 1 finds out before any app code; if so, the plan changes (re-register when `offered` is true but the status shows a stale entry, or wait on #18), and Rob decides.
- **"Background Items Added".** macOS posts this notice when the app registers. It is expected; the caveats mention it.
- **Two login items on this Mac.** Until the hand-added one is removed, two start at login; the single-instance guard (#9) ends one. Step 6 removes it first.
- **Bare binary.** `cargo run` and the tests run the binary outside a bundle, where `SMAppService.mainApp` has no app to register. `bundled` is false there, so the app neither registers nor shows the item.
- **Raising the minimum macOS** stops the app launching on macOS 11 and 12. Assumed nobody runs it there; decision 1b keeps them.
- **Source install.** The LaunchAgent check is by the plist's path; a LaunchAgent renamed or loaded from elsewhere would get a second login item. `cargo xtask install` only writes that path.
- **Assumption:** `objc2-service-management` 0.3.2 builds with the pinned toolchain and `objc2` 0.6.5. Step 1 checks it.

## Outcome

Not started.
