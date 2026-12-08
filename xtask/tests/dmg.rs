// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Disk images made, mounted, checked and ejected by the real `diskutil`,
//! from a bundle that `tests/bundle.rs` would make: a stand-in binary (this
//! test's own) and the real sudo helper, signed ad hoc by the real
//! `codesign`, all in a temporary folder.

use std::path::{Path, PathBuf};
use xtask::Leftover;

/// The sudo helper in the workspace.
fn askpass() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask/ is inside the workspace")
        .join("resources/askpass")
}

/// Assembles and signs a bundle at `bundle`.
fn signed_bundle(bundle: &Path) {
    let binary = std::env::current_exe().expect("this test's binary");
    xtask::execute(&xtask::bundle_steps(
        &binary,
        &askpass(),
        "The notices.\n",
        bundle,
        false,
    ))
    .expect("the bundle is assembled and signed");
}

/// The names at the top of `folder`, sorted.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("list the folder")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn an_image_mounts_passes_its_check_and_is_ejected() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = dir.path().join(format!("{}.app", xtask::APP_NAME));
    signed_bundle(&bundle);
    let image = dir.path().join(xtask::image_name(xtask::VERSION, "test"));
    xtask::execute(&xtask::dmg_steps(
        &bundle,
        &dir.path().join("stage"),
        &image,
        Leftover::default(),
    ))
    .expect("the image is made");

    let mount_point = dir.path().join("mount");
    let seen = xtask::mounted(&image, &mount_point, |volume| {
        xtask::check_volume(volume).map(|()| names(volume))
    });
    assert_eq!(
        seen,
        Ok(vec![
            "Applications".to_owned(),
            "Brew Manager.app".to_owned()
        ])
    );
    assert!(!mount_point.exists(), "ejected: the mount point is gone");

    let failed = xtask::mounted(&image, &mount_point, |_| {
        Err::<(), _>("the check fails".to_owned())
    });
    assert_eq!(failed, Err("the check fails".to_owned()));
    assert!(
        !mount_point.exists(),
        "ejected after a failed check: the mount point is gone"
    );
}

#[test]
fn a_failed_attach_leaves_no_folder() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mount_point = dir.path().join("mount");
    let mut checked = false;
    let error = xtask::mounted(&dir.path().join("none.dmg"), &mount_point, |_| {
        checked = true;
        Ok(())
    })
    .expect_err("there is no image to attach");
    assert!(
        error.starts_with("`/usr/sbin/diskutil image attach --readOnly --nobrowse "),
        "{error}"
    );
    assert!(!checked, "no check ran");
    assert!(!mount_point.exists(), "the folder made for it is gone");
}

#[test]
fn the_volume_check_verifies_the_apps_signature() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = dir.path().join(format!("{}.app", xtask::APP_NAME));
    signed_bundle(&bundle);
    std::os::unix::fs::symlink(xtask::APPLICATIONS, dir.path().join("Applications"))
        .expect("the link");
    assert_eq!(xtask::check_volume(dir.path()), Ok(()));

    std::fs::write(xtask::askpass_in(&bundle), b"tampered").expect("tamper");
    let error = xtask::check_volume(dir.path()).expect_err("a tampered app");
    assert!(
        error.starts_with("`/usr/bin/codesign --verify --strict "),
        "{error}"
    );
    assert!(error.ends_with("it ended with exit status: 1"), "{error}");
}
