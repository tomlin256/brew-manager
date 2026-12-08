# Vendored license notices

`cargo xtask bundle` writes `Contents/Resources/Licenses.txt` into the app: the license files of each crate built into it. A crate that ships no license file takes the notice of its repository from this folder, `<repository name>.txt`, where the repository is the one its `Cargo.toml` names. A crate with neither fails the bundle, naming the file to add here.

| File | Source | Crates |
|---|---|---|
| `objc2.txt` | `LICENSE-MIT.txt` of [madsmtm/objc2](https://github.com/madsmtm/objc2/blob/ee9a7ada2131f5944b8750428e265c15632f2a19/LICENSE-MIT.txt), as commit `ee9a7ada21` added it | block2, dispatch2, objc2 and the `objc2-*` crates. objc2, block2, objc2-encode and objc2-foundation are MIT only; the others are Zlib, Apache-2.0 or MIT, at the user's option (the repository's `LICENSE.md`) |
