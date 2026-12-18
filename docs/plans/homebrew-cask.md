# A Homebrew cask installs Brew Manager

Closes [#14](https://github.com/tomlin256/brew-manager/issues/14).

Status: [#15](https://github.com/tomlin256/brew-manager/pull/15) merged the cask generator, release workflow changes and install instructions. Both repositories are now public:

| Repository | What it holds | What remains to do |
|---|---|---|
| `tomlin256/brew-manager` | The app's source code and releases. Homebrew downloads the app from here. | Publish the first release with the app and its install recipe (step 6). |
| [`tomlin256/homebrew-tap`](https://github.com/tomlin256/homebrew-tap) | The install recipe, called a *cask*. It tells Homebrew which release to download and how to install it. | The publishing key is ready. The first recipe arrives with the release (step 6). |

Making the app repo public does not create the tap or publish the recipe. Check the install on a Mac with your go-ahead (step 4), confirm the first-open instructions (step 5), then publish the first Homebrew release (step 6).

## Goal

Someone with a Mac and Homebrew installs Brew Manager with one command, without Rust, a checkout or a drag to Applications:

```sh
brew install --cask tomlin256/tap/brew-manager
```

- The cask installs `Brew Manager.app` from the release's disk image into `/Applications`, as dragging it from the image does.
- `brew upgrade --cask brew-manager` upgrades it, and so does the app's Upgrade tab, which lists it as it lists any cask. `brew uninstall --cask brew-manager` quits and removes it, and `--zap` also removes its config, state and log.
- Each release's workflow puts its version and checksum in the cask. Nothing is done by hand.
- `brew install brew-manager`, as the issue words it, works on a Mac that has run `brew tap tomlin256/tap` and `brew trust --cask tomlin256/tap/brew-manager`. With no tap it works only for `homebrew/cask`, which takes neither this app nor any ad hoc signed one (the probe, below).

## What the probe found

All on 2026-12-18, read-only, on this Mac (macOS 27.2.1, arm64): Homebrew 7.0.21's own docs and source in `/opt/homebrew`, `brew search` and `brew info` with `HOMEBREW_NO_AUTO_UPDATE=1`, `gh` and `git`.

| Item | Fact |
|---|---|
| The repo at the time of the probe | `tomlin256/brew-manager` was private, MIT, with 0 stars and 0 forks. v0.1.0, then the only release, had no assets. The first disk image is planned for v0.2.0 (#2, step 6, which waits for #9 and for your Done check 2) |
| The name | `brew search brew-manager` lists `brew-gem` and `remanager`; `brew info brew-manager` and `brew info --cask brew-manager` find nothing. No formula or cask of that name exists |
| The bare name | With no tap, Homebrew looks only in `homebrew/core` and `homebrew/cask`. `homebrew/cask` takes an app its owner submits only at 90 forks, 90 watchers or 225 stars, and only if it passes Gatekeeper, which means Developer ID signed and notarized (`Package-Acceptance-Policy.md`, `Acceptable-Casks.md`). This repo has none of the counts, and the app is ad hoc signed |
| A tap | `brew tap user/repo` clones `https://github.com/user/homebrew-repo`, and its casks sit in `Casks/` (`Taps.md`, `How-to-Create-and-Maintain-a-Tap.md`) |
| Tap trust | Since Homebrew 6.0.0 a non-official tap's items load only when trusted. `brew install --cask user/repo/cask` taps it and trusts that cask alone, writing it into the trust store (`trust.rb`: `trust_fully_qualified_items!`, called by `cmd/install.rb` and `cmd/upgrade.rb`), so later `brew outdated` and `brew upgrade` load the cask by its token. A cask by its short name needs `brew trust --cask` after `brew tap` (`Tap-Trust.md`) |
| A private repo | A cask's download of a private repo's release needs a token that Homebrew does not pass to release URLs: "Automatic retrieval is not used for custom download strategies or other hosts" (`FAQ.md`), and a token for Git or the API "does not automatically authenticate arbitrary release URLs" (`Homebrew-Fleet-Management.md`). The image downloads for everyone only from a public repo |
| Quarantine | Homebrew sets `com.apple.quarantine` on a cask's download, so Gatekeeper checks the app at its first open, as for the image downloaded in a browser (`Homebrew-Security-and-Supply-Chain.md`, `cask/quarantine.rb`). The ad hoc app is blocked until you allow it. For a tap that is not official, `brew audit --cask` checks signing only with `--signing` (`cask/audit.rb`) |
| Mounting | Homebrew mounts a cask's image with `diskutil image attach` from macOS 27.2, and with `hdiutil attach` before it (`extend/os/mac/unpack_strategy/dmg.rb`). This Mac runs 27.2.1; no Mac here runs an older one |
| `uninstall quit:` | Sends the quit Apple Event on uninstall and on upgrade (`Cask-Cookbook.md`). Homebrew skips an app that hosts the running `brew`, found by walking its parent processes' bundle IDs, and reopens an app it quit after an upgrade (`cask/artifact/abstract_uninstall.rb`: `hosting_brew?`, `bundle_ids_to_reopen`; `cask/upgrade.rb`) |
| App Management | An upgrade checks the macOS permission only for an app the user does not own; an app a cask moved into `/Applications` is the user's (`cask/installer.rb`: `start_upgrade`) |
| What the app sees | `brew outdated --json=v2` names a cask by its token (`cask/cask.rb`: `outdated_info`), so the Upgrade tab lists `brew-manager` as it lists any cask |
| Scheduled workflows | GitHub disables a public repo's scheduled workflows after 60 days without activity ([Disabling and enabling a workflow](https://docs.github.com/actions/managing-workflow-runs/disabling-and-enabling-a-workflow)) |
| The history | 63 of the 65 commits carry your personal email address; 2 carry GitHub's noreply address. The tree and the history name no private repo (`flywheel`, `ai_assistants`), and the tree holds no path of a real user |

## Design

### The tap

`tomlin256/homebrew-tap`, a new public repo (decision 2), holds:

- `Casks/brew-manager.rb`, which the release workflow writes and nothing else edits;
- `README.md`: the commands, what the cask does, and that the workflow updates it;
- `LICENSE`, MIT, as this repo's;
- `.github/workflows/ci.yml`: on each push and pull request, on `macos-latest`, `brew style` and `brew audit --cask --strict` on each cask in `Casks/`.

It has no code of its own: the cask is `cargo xtask cask`'s output.

### The cask

What `cargo xtask cask` writes for 0.2.0, the checksum being the image's:

```ruby
cask "brew-manager" do
  version "0.2.0"
  sha256 "<SHA-256 of Brew-Manager-0.2.0-arm64.dmg>"

  url "https://github.com/tomlin256/brew-manager/releases/download/v#{version}/Brew-Manager-#{version}-arm64.dmg"
  name "Brew Manager"
  desc "Menu bar status of outdated Homebrew packages"
  homepage "https://github.com/tomlin256/brew-manager"

  depends_on arch: :arm64
  depends_on :macos

  app "Brew Manager.app"

  uninstall quit: "io.github.tomlin256.brew-manager"

  zap trash: [
    "~/Library/Application Support/brew-manager",
    "~/Library/Logs/brew-manager.log",
  ]

  caveats <<~EOS
    Brew Manager is signed ad hoc, not notarized, so macOS blocks its first open.
    <the way past it, as step 4 finds>
    To start it at each login, add it under Open at Login in
    System Settings > General > Login Items & Extensions.
  EOS
end
```

- The stanzas follow the Cask Cookbook's order. The final text is whatever passes `brew style` and `brew audit --cask --strict`, which may add or move a stanza.
- `depends_on arch: :arm64` rules out Intel Macs. Homebrew treats the bundle's minimum (Big Sur, 11.0) as a redundant lower bound and expects `depends_on :macos`.
- `uninstall quit:` ends the running app on `brew uninstall`, and on `brew upgrade` from a terminal, which then reopens it. From the app's own window Homebrew skips the quit, as the app hosts `brew`, so the running copy goes on until it is quit. Step 4 measures both.
- No `postflight` touches the quarantine (decision 3).

### `cargo xtask cask`

`cargo xtask cask IMAGE [--tag TAG]` writes `target/cask/brew-manager.rb` and prints its path.

- Its facts come from the constants that build the app: `APP_NAME`, `BUNDLE_ID`, `MINIMUM_MACOS`, `VERSION`, the repository URL (`CARGO_PKG_REPOSITORY`), `image_name`, and the log's and the config folder's paths under the home folder. The cask cannot drift from the app.
- The checksum is `shasum -a 256` of IMAGE, so no crate is added.
- It fails, naming both sides, when IMAGE is not named `Brew-Manager-<version>-arm64.dmg` for this version, as the cask's URL names that asset, and, with `--tag`, when TAG is not `v<version>`, as `dmg` does.

### The release workflow

After "Attach it to the release", for a published release only, `release.yml`:

1. downloads the image back from the release (`gh release download`), so the checksum is of the bytes people download;
2. runs `cargo --locked xtask cask <image> --tag "$TAG"`;
3. checks out the tap with a deploy key (`actions/checkout`, `ssh-key: ${{ secrets.TAP_DEPLOY_KEY }}`);
4. copies the cask in and runs `brew style` and `brew audit --cask --strict --online` on it, and a failure stops the run before the push;
5. commits `brew-manager <version>` and pushes, and does nothing when the cask is unchanged, as on a rerun.

Run by hand, the workflow renders and prints the cask for the image it just built and pushes nothing. Only the published-release path runs `brew style` and `brew audit` in this workflow; step 4 checks the cask locally before release.

- The release token keeps `contents: write` for the upload. The tap's key can write the tap and nothing else. This repo's checkout keeps no credentials, and the tap's checkout keeps the key only for its push.
- The key is made once: `ssh-keygen -t ed25519` in the scratchpad, its public half added to the tap as a deploy key with write access (`gh repo deploy-key add`), its private half set as the secret `TAP_DEPLOY_KEY` (`gh secret set`), and the file removed. It is listed under Settings > Deploy keys on the tap, and removing it there ends its access.
- A release runs the workflow as it is at the release's tag. For v0.2.0's own run to publish the first cask, steps 1–5 land before v0.2.0 is tagged (decision 5).

### Code

| Path | Change |
|---|---|
| `xtask/src/cask.rs` | new: `cask_text`, `check_image_name`, `sha256_of` and its parse of `shasum`'s line |
| `xtask/src/lib.rs` | `Task::Cask { image, tag }`, `parse`, `USAGE`, `Paths::cask`, the constants it needs, and the module |
| `xtask/src/main.rs` | `cask` |
| `.github/workflows/release.yml` | the cask steps |
| `README.md`, `CLAUDE.md` | installing and uninstalling with Homebrew, and how a release reaches the cask |
| `tomlin256/homebrew-tap` | new repo: README, LICENSE, `ci.yml`, and later the cask |

## Steps

Each step ends with a checkpoint commit by explicit paths (`feat(#14): …`, `ci(#14): …`, `docs(#14): …`) once the gate is green, then a push (never force). The gate: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. The new tests run `shasum` on temporary files, and never a real `brew`.

### Step 1: `cargo xtask cask`

Work: as under `cargo xtask cask`.

Tests:
- xtask unit:
  - `cask IMAGE`, `cask IMAGE --tag v1`, `cask`, `cask IMAGE --tag` and `cask IMAGE extra` parse as they should, and the usage names `cask`;
  - `Paths::cask` is `target/cask/brew-manager.rb`;
  - the image's name passes for this version and arm64, and fails, naming both sides, for another version, another arch and another extension;
  - `cask_text` for a sample version and checksum equals the text above, pinned whole; each fact in it comes from its constant; the stanzas are in the Cookbook's order; it has no tab and ends in one newline;
  - `sha256_of`'s parse of `shasum`'s line: valid; too short; not hex; empty.
- `xtask/tests/cask.rs`:
  - a stand-in image, correctly named and holding known bytes, goes through the real `shasum`, and the written cask carries that SHA-256 and this version's `version` and `url`;
  - a wrongly named image and a wrong `--tag` fail before anything is written.
- Mutants, each test run alone, control green, as for #2. They go in the Outcome.

Done: gate green. `cargo xtask dmg`, then `cargo xtask cask target/dmg/Brew-Manager-0.1.0-arm64.dmg`, prints `target/cask/brew-manager.rb` here, and its `sha256` equals `shasum -a 256` of that image.

### Step 2: the tap

Work: `gh repo create tomlin256/homebrew-tap --public`, with the README, the LICENSE and `ci.yml`, pushed. Your approval of this plan is the go-ahead for it. `ci.yml` skips when `Casks/` holds no cask yet.

Tests: none of its own, as it has no code. Its CI is its check.

Done: the repo is there, and its first CI run is read (not waited for).

### Step 3: the release workflow

Work: the cask steps in `release.yml`, and the deploy key and secret as under The release workflow. I ask you once more before I make the key, as it is a credential.

Tests: none of its own. It runs `cargo xtask cask`, which step 1 tests. Its check is a real run.

Done:
1. While the key's file still exists, a push of a throwaway branch to the tap with it works, and the branch is deleted; then the file is removed.
2. `gh workflow run release.yml --ref main` is green: the log holds the cask and the tap has no new commit. This run does not verify the cask's style or audit.
3. The first push to the tap's `main` waits for a release (step 6).

### Step 4: the Done check on this Mac, with the real image

Needs your go-ahead, as it installs a real cask into `/Applications`.

Setup:
- set `HOMEBREW_NO_AUTO_UPDATE=1`, `HOMEBREW_NO_INSTALL_CLEANUP=1` and `HOMEBREW_NO_AUTOREMOVE=1` for the trial commands and trial app; skipping install cleanup alone does not prevent uninstall from removing unrelated dependencies;
- a throwaway local tap, `rt/trial`, in the scratchpad: step 1's cask for the image `cargo xtask dmg` makes here, its `url` changed to the image's `file://`;
- a second image, 0.1.1, from a scratch copy of this repo, never from the working tree;
- the installed app quit first (Quit Brew Manager in its menu), and `~/Library/Application Support/brew-manager` and the log backed up outside the scratchpad before the zap check;
- each part restored at the end of the check that needed it, not at the end of them all: the backup, the untap, and the installed app started again (`launchctl kickstart gui/$(id -u)/io.github.tomlin256.brew-manager`).

Checks:
1. `brew style` and `brew audit --cask --strict` pass on the cask, offline.
2. `brew install --cask rt/trial/brew-manager` mounts the image with Homebrew's own code and moves the app into `/Applications`. The app verifies (`codesign --verify --strict`), and I record its quarantine (`xattr`) and what `spctl --assess` says.
3. By you, by hand: open the app, and say what Gatekeeper shows and what lets it open. #2's Done check 2 asks the same of the image, and the README's first-open text and the cask's `caveats` are written from the answer.
4. With the tap at 0.1.1, `brew outdated --cask --json=v2` lists `brew-manager`, installed 0.1.0, current 0.1.1.
5. With the app running, `brew upgrade --cask brew-manager` from a terminal: Homebrew quits the app, installs 0.1.1 and reopens it.
6. `brew uninstall --cask brew-manager` with the app running quits and removes it.
7. Install 0.1.0 again. By you, by hand: in the app's Upgrade tab, tick `brew-manager` and confirm. I record what the window shows, the log's lines, whether Homebrew skips the quit, and whether the running copy goes on. After you quit it and open it again, it is 0.1.1.
8. `brew uninstall --zap --cask brew-manager` trashes what the zap names. `find ~/Library -iname '*brew-manager*' -o -iname '*io.github.tomlin256*'` before and after shows that the zap leaves nothing the app made.
9. With an app already at `/Applications/Brew Manager.app`, as after a drag from the image, `brew install --cask` refuses and leaves it as it was, or I record what it does.

Done: each check is in the Outcome with what it showed. A defect found is closed by a design, with its measured cost, not parked.

### Step 5: docs

Work:
- `README.md`: Install leads with Homebrew: the command, what the first run trusts, the bare name after `brew tap` and `brew trust`, the first open as step 4 finds it, starting at login by hand, updating (from a terminal and from the Upgrade tab, as step 4 recorded), and one way to install, not two: Homebrew, the image or source. Uninstall gives `brew uninstall --cask brew-manager` and `--zap`. Development says how a release reaches the cask, and what `cargo xtask cask` does.
- `CLAUDE.md`, in Release: a release's cask comes only from `release.yml`, from the image the release carries, and nothing else edits its version or checksum.
- Declaration comments say what the code does now.

Done: docs pushed.

### Step 6: the first real release

Before tagging v0.2.0, confirm that `tomlin256/brew-manager` is public and the tap and its write key are ready. Release with your go-ahead under #2's step 6 (#9 first, as the milestone says). The release's run attaches the image to the app repo and then pushes the cask to the tap.

Done:
1. The run is green and its annotations are read. The tap holds the commit `brew-manager 0.2.0`, and `brew style` and `brew audit --cask --strict --online` pass on its cask.
2. With your go-ahead, on this Mac, with the installed app quit first and started again after: `brew install --cask tomlin256/tap/brew-manager` installs v0.2.0 from GitHub, `brew trust` lists the cask, `brew outdated` loads it, and `brew uninstall --cask brew-manager` removes it.
3. The Outcome is filled in, the closing comment is posted, and #14 is closed by hand.

## Self-review

| Risk | Answer | Cost |
|---|---|---|
| The release is published before the app repo is public | check the app repo's visibility before tagging (step 6) | Homebrew users cannot download a private release anonymously |
| Public means anyone reads the commits' author address | decision 1: GitHub's noreply address covers new commits, and a history rewrite, which would cover old ones, is not proposed | the address stays in 63 old commits |
| Gatekeeper blocks the first open (ad hoc signature, Homebrew's quarantine) | `caveats` and the README say what lets it open, as step 4 finds it; notarization ends it (the #2 follow-up); decision 3 | one step per Mac |
| A Mac that has not tapped the repo cannot `brew install brew-manager` | the README gives the qualified name, which taps and trusts in one command | none |
| The release's cask step fails (key removed, tap down, a new audit rule) | the image is attached before it, the run is red, and `gh run rerun` repeats it | the cask lags until the rerun |
| A rerun rebuilds the image, so its checksum changes | the same run renders the cask again from the replaced image and pushes it; a Mac that installs between the two steps fails the checksum and tries again | a minute |
| A broken cask reaches the tap | `brew style` and `brew audit --cask --strict --online` run on the file before the push, and the tap's CI runs them on every push | none |
| The deploy key leaks, or the GitHub account is taken | the key writes the tap and nothing else; whoever writes a tap can ship code to every Mac that trusts it (`Tap-Trust.md`), so a tap's users trust its owner; Settings > Deploy keys ends the key | as for any tap |
| A new release shows in the app late | its check runs `brew outdated`, which updates Homebrew, taps included, at most once a day | up to a day |
| The app upgrades itself from its own window | Homebrew skips the quit of an app that hosts `brew`, so the running copy goes on until it is quit; step 4 measures it | a restart by hand |
| Homebrew's rules change (a stanza, an audit) | the release step and the tap's CI run the Homebrew they find; a failure is loud, and the fix is in `cask_text` | a patch release |
| The image does not mount on a macOS before 27.2, where Homebrew uses `hdiutil` | the same unknown as #2: untested, as no Mac here runs one | the cask fails there; #2's fallback is an HFS+ image |
| Two copies run: the cask's in `/Applications`, and one from `cargo xtask install`, which has the same bundle ID | the README says to install one way; `uninstall quit:` quits both; #9 tracks a guard | two icons until one quits |
| The zap leaves files the app made | step 4's `find` before and after | a line in `zap` |

Assumptions:
- What is read above from Homebrew 7.0.21 holds for the Homebrew a user runs. Before 6.0.0 there is no tap trust, and the skip for an app that hosts `brew` is read in 7.0.21 only.
- GitHub starts a workflow for `release: published` when a person makes the release, as #2 assumed.

Not in this plan: notarization (the #2 decision 1 follow-up), which would end the first-open block and is the other half of what `homebrew/cask` needs; a submission to `homebrew/cask`; an Open at Login item; an Intel or universal app; a formula that builds from source, as it would install the bare binary, which has no notifications and no sudo helper, and the app needs its bundle.

## Planning assumption and design decisions

1. **Completed:** you made the existing `tomlin256/brew-manager` repo public so anyone can download its releases without signing in. Its commit history is public too.
2. The tap is `tomlin256/homebrew-tap`, so the command is `brew install --cask tomlin256/tap/brew-manager`, with room for other casks. Alternatives: `tomlin256/homebrew-brew-manager`, whose command is `brew install --cask tomlin256/brew-manager/brew-manager`; or this repo as the tap, with a `Casks/` folder here: no new repo and no deploy key, but a Mac taps it by its URL first (`brew tap tomlin256/brew-manager https://github.com/tomlin256/brew-manager`), a release's workflow commits to `main`, and every `brew update` fetches this repo.
3. Leave the quarantine alone: Gatekeeper blocks the first open as for the image, and `caveats` and the README say how to go past it. Alternative: a `postflight` that removes `com.apple.quarantine`: no block, but the cask then bypasses Gatekeeper for everyone who installs it, which Homebrew refuses for its own casks.
4. The release workflow pushes the cask, with a deploy key. Alternatives: by hand after each release, from `cargo xtask cask`'s output: no secret, but a forgotten step leaves `brew install` on the old release; or a schedule in the tap that pulls the latest release: no secret, but it lags by its period, and GitHub disables a public repo's scheduled workflows after 60 days without activity, so it can stall unseen after a quiet spell.
5. This plan lands before v0.2.0 is tagged, so v0.2.0's own run publishes the first cask, and v0.2.0 waits for steps 1–5. Alternative: tag v0.2.0 first, as #2 and the milestone have it. Its run, from its tag, has no cask step, and the first cask comes with the next release.

## Outcome

Filled in as the steps land.

| Step | Commit | Deviation from the plan above |
|---|---|---|
| 2 | [tap `342ced8`](https://github.com/tomlin256/homebrew-tap/commit/342ced8) | Public tap created with README, MIT license and CI. The [first CI run](https://github.com/tomlin256/homebrew-tap/actions/runs/50290387702) passed with no casks yet. |
| 3 | [#15](https://github.com/tomlin256/brew-manager/pull/15) | Verified the tap's write key with a temporary branch push and deletion, stored `TAP_DEPLOY_KEY`, and removed the local key files. The [nonpublishing rehearsal](https://github.com/tomlin256/brew-manager/actions/runs/50290536282) passed: it rendered the cask and kept `Brew-Manager-0.1.0-arm64.dmg` as a run artifact. The tap stayed at `342ced8`; the cask audit and real install remain for step 4. |
| 4 | Local trial | Style and strict audit passed by qualified cask name after correcting the recipe. Homebrew installed 0.1.0 in `/Applications`; signature verification passed, quarantine was present, and `spctl` rejected it. Finder showed “Apple could not verify ‘Brew Manager’ is free of malware that may harm your Mac or compromise your privacy.” Open Anyway in Privacy & Security worked; the menu bar icon appeared. Homebrew listed the 0.1.1 update, upgraded from the terminal, and reopened the app. Uninstall quit and removed the trial. It also autoremoved `python@3.14`; the same 3.14.11 interpreter was restored and verified. |
| 4 (in-app upgrade and cleanup) | Local trial | The Upgrade tab upgraded only `brew-manager`; its log reported success and zero outdated packages. The original process stayed running, and a manual restart launched the installed 0.1.1 bundle. Zap removed the app, settings directory and log. With an existing app in `/Applications`, install refused and left the bundle unchanged. Restored and compared the original settings and log, removed the trial tap and trust entry, and restarted the source-installed app. |
| 5 | README | Documented the first launch and the difference between terminal and in-app upgrades. Public installation still waits for step 6. |
