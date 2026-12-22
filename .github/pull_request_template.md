## What and why

<!-- What does this change do, and why? -->

Fixes #

## How it was tested

<!-- The tests you added or changed, and anything you checked by hand. -->

## Checklist

- [ ] The gate passes: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
- [ ] New or changed behaviour has tests, and no test runs a real `brew` command that changes the install
- [ ] `README.md` is updated if what a user sees or does has changed
- [ ] No new crate dependency, or one agreed in an issue first
- [ ] I have read [CONTRIBUTING.md](https://github.com/tomlin256/brew-manager/blob/main/CONTRIBUTING.md)
