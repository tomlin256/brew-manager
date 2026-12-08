// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Steps that run real programs: a bundle assembled in a temporary folder
//! around a stand-in binary (this test's own), the real sudo helper and
//! stand-in notices, signed and verified by the real `codesign`.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use xtask::{CODESIGN, Step};

/// Every file under `dir`, relative to it, sorted.
fn tree(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, base: &Path, files: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("read a folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                walk(&path, base, files);
            } else {
                let relative = path.strip_prefix(base).expect("under the base");
                files.push(relative.display().to_string());
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, dir, &mut files);
    files.sort();
    files
}

/// The bundle's place in a temporary folder, as `target/bundle/` holds it.
fn bundle_in(dir: &Path) -> PathBuf {
    dir.join(format!("{}.app", xtask::APP_NAME))
}

fn stand_in() -> PathBuf {
    std::env::current_exe().expect("this test's binary")
}

/// The sudo helper in the workspace.
fn askpass() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask/ is inside the workspace")
        .join("resources/askpass")
}

/// Stand-in license notices.
const NOTICES: &str = "The notices.\n";

/// The steps that assemble, sign and verify a bundle at `bundle`.
fn steps(bundle: &Path, exists: bool) -> Vec<Step> {
    xtask::bundle_steps(&stand_in(), &askpass(), NOTICES, bundle, exists)
}

/// The files of a signed bundle.
const SIGNED: [&str; 5] = [
    "Contents/Info.plist",
    "Contents/MacOS/brew-manager",
    "Contents/Resources/Licenses.txt",
    "Contents/Resources/askpass",
    "Contents/_CodeSignature/CodeResources",
];

/// Whatever `codesign -dv` says about `bundle` (it writes to stderr).
fn described(bundle: &Path) -> String {
    let output = Command::new(CODESIGN)
        .arg("-dv")
        .arg(bundle)
        .output()
        .expect("codesign runs");
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_bundle_is_its_four_files_and_signed_ad_hoc() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = bundle_in(dir.path());
    let steps = steps(&bundle, false);
    let signing = steps
        .iter()
        .position(
            |step| matches!(step, Step::Command { program, .. } if program == Path::new(CODESIGN)),
        )
        .expect("a codesign step");

    xtask::execute(&steps[..signing]).expect("the bundle is assembled");
    assert_eq!(tree(&bundle), SIGNED[..4]);
    assert_eq!(
        std::fs::read_to_string(xtask::licenses_in(&bundle)).expect("the notices"),
        NOTICES
    );
    let helper = xtask::askpass_in(&bundle);
    assert_eq!(
        std::fs::read(&helper).expect("the helper"),
        std::fs::read(askpass()).expect("the workspace's helper")
    );
    let mode = std::fs::metadata(&helper)
        .expect("the helper")
        .permissions()
        .mode();
    assert_eq!(mode & 0o7777, 0o755, "{mode:o}");

    // Signing seals Info.plist, the helper, the notices and the binary in
    // CodeResources; the verification is the last step.
    xtask::execute(&steps[signing..]).expect("codesign signs and verifies the bundle");
    assert_eq!(tree(&bundle), SIGNED);
    let description = described(&bundle);
    assert!(
        description.contains(&format!("Identifier={}\n", xtask::BUNDLE_ID)),
        "{description}"
    );
    assert!(description.contains("Signature=adhoc\n"), "{description}");
    let info = std::fs::read(bundle.join("Contents/Info.plist")).expect("Info.plist");
    assert_eq!(info, xtask::xml(&xtask::info_plist()));
}

#[test]
fn a_second_bundle_replaces_the_first() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = bundle_in(dir.path());
    xtask::execute(&steps(&bundle, false)).expect("the first bundle");
    std::fs::write(bundle.join("Contents/stale"), b"").expect("a stale file");
    xtask::execute(&steps(&bundle, true)).expect("the second bundle");
    assert_eq!(tree(&bundle), SIGNED);
}

#[test]
fn a_tampered_bundle_fails_verification() {
    for file in [
        "Contents/Info.plist",
        "Contents/Resources/askpass",
        "Contents/Resources/Licenses.txt",
    ] {
        let dir = tempfile::tempdir().expect("temp dir");
        let bundle = bundle_in(dir.path());
        let steps = steps(&bundle, false);
        let (verify, sign) = steps.split_last().expect("steps");
        xtask::execute(sign).expect("the bundle is signed");
        std::fs::write(bundle.join(file), b"tampered").expect("tamper");
        let error = xtask::execute(std::slice::from_ref(verify)).expect_err(file);
        assert!(error.contains("--verify --strict"), "{file}: {error}");
        assert!(
            error.ends_with("it ended with exit status: 1"),
            "{file}: {error}"
        );
    }
}

#[test]
fn a_command_must_exit_0() {
    let none: [&str; 0] = [];
    assert_eq!(Step::command("/usr/bin/true", none).execute(), Ok(()));
    let error = Step::command("/usr/bin/false", none)
        .execute()
        .expect_err("false fails");
    assert_eq!(error, "it ended with exit status: 1");
    let error = Step::command("/nonexistent/program", none)
        .execute()
        .expect_err("no such program");
    assert!(error.starts_with("cannot run it: "), "{error}");
}
