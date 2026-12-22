# Contributing to Brew Manager

Thanks for your interest in Brew Manager. Bug reports, ideas and pull requests are all welcome. This guide explains how to take part.

## Ground rules

This project follows the [Code of Conduct](CODE_OF_CONDUCT.md). By taking part, you agree to uphold it.

- Be kind and assume good faith. Criticise code and ideas, never people.
- Keep each issue and each pull request to one topic.
- Brew Manager changes a Mac's Homebrew install only when its user ticks packages and confirms. It never removes a package, and never upgrades or installs one on its own unless the user opted that package into Auto-update. Changes that weaken this will not be accepted.

## Reporting a bug

Search the [open issues](https://github.com/tomlin256/brew-manager/issues) first. If none matches, open a new one with:

- your macOS version, Mac (Apple silicon or Intel) and Homebrew version (`brew --version`);
- how you installed Brew Manager (Homebrew cask, disk image or source) and its version;
- what you did, what you expected and what happened instead;
- the relevant lines of the app's log (Open Log, ⌘L, in the menu). Remove anything private before you paste it.

## Suggesting a feature

Open an issue describing the problem you want solved, not only the solution. For anything larger than a small fix, please agree the approach in an issue before you write code, so your time is not wasted on a change that cannot be merged.

## Security issues

Please do not report a security problem in a public issue. Report it privately through GitHub instead: on the repository's [Security tab](https://github.com/tomlin256/brew-manager/security), choose **Report a vulnerability**. Only you and the maintainer can see the report while a fix is prepared.

## Development setup

You need macOS, [Homebrew](https://brew.sh) and [rustup](https://rustup.rs). `rust-toolchain.toml` selects the Rust toolchain, and the committed `Cargo.lock` pins the crates.

```sh
git clone https://github.com/tomlin256/brew-manager.git
cd brew-manager
cargo test --workspace
```

To build, sign and install your working copy as the running app, see [From source](README.md#from-source) in the README.

## Making a change

1. Fork the repository and create a branch from `main`.
2. Make your change, with tests (see below).
3. Update `README.md` if the change alters what a user sees or does.
4. Run the gate (below) and make sure it passes.
5. Open a pull request against `main` that says what the change does and why, and links the issue it addresses (`Fixes #123`).

Small, focused pull requests are reviewed fastest. Please do not add a crate dependency without discussing it in an issue first.

### The gate

Every commit must pass the same checks CI runs:

```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

### Tests

- Every change comes with tests. Unit tests live in the file they test, in a `#[cfg(test)] mod tests`; tests that run the binary or another real process live in `tests/`.
- Tests run the stand-in `brew` in `tests/fixtures/fake-brew`. A test must never run a real `brew` command that changes the install (`update`, `upgrade`, `install`, `uninstall`, `pin`, `cleanup`), nor `brew upgrade --dry-run` or `brew install --dry-run`. A test that runs the real `brew` sets `HOMEBREW_NO_AUTO_UPDATE=1`.
- A test must not open files in other apps or bring a window or alert to the front.

### Code conventions

- Format with `cargo fmt` and fix every Clippy warning.
- Every `.rs` file starts with the project banner (copy it from any existing file).
- Only `src/app/` calls Apple's frameworks. `unsafe` is allowed only there and in `src/sys.rs`, and each `unsafe` block carries a `// SAFETY:` comment explaining why it is sound.
- Run `brew` by absolute path, never by name: a login item does not get your shell's `PATH`.
- Comments describe what the code does and why, not its history; that belongs in the commit message.

### Commit messages

Write a short summary line in the imperative mood (`Fix crash when brew is missing`), optionally prefixed with a type such as `fix:`, `feat:` or `docs:`, then a blank line and a body explaining why when it is not obvious.

## Releases

Releases are made by the maintainer. Contributors do not need to change the version, the disk image or the Homebrew cask.

## License

By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE), the same license as the project.
