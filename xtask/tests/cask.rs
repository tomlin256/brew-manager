// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The cask's checksum, from the real `shasum` on a stand-in image.

use xtask::cask;

#[test]
fn the_cask_carries_the_images_real_sha256() {
    let dir = tempfile::tempdir().expect("temp dir");
    let image = dir
        .path()
        .join(xtask::image_name(xtask::VERSION, cask::ARCH));
    std::fs::write(&image, b"abc").expect("write the stand-in image");

    let sha256 = cask::sha256_of(&image).expect("shasum runs");
    assert_eq!(
        sha256,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    cask::check_image_name(&image, xtask::VERSION).expect("the name is right");
    let text = cask::cask_text(xtask::VERSION, &sha256).expect("the cask");
    assert!(text.contains(&format!("version \"{}\"", xtask::VERSION)));
    assert!(text.contains(&format!("sha256 \"{sha256}\"")));
}

#[test]
fn a_missing_image_fails() {
    let dir = tempfile::tempdir().expect("temp dir");
    assert!(cask::sha256_of(&dir.path().join("missing.dmg")).is_err());
}
