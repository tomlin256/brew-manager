// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The Homebrew cask that installs the app from a release's disk image, made
//! from the constants that build the app, so it cannot drift from them.

use crate::{APP_NAME, BUNDLE_ID, CONFIG_DIR, LOG, MINIMUM_MACOS, REPOSITORY, image_name};
use std::path::Path;
use std::process::{Command, Stdio};

/// The architecture the cask's image is made for: the only one released.
pub const ARCH: &str = "arm64";

/// The macOS release named `MINIMUM_MACOS`, as a cask's `depends_on macos:`
/// spells it.
fn macos_symbol(minimum: &str) -> Result<&'static str, String> {
    match minimum {
        "11.0" => Ok(":big_sur"),
        other => Err(format!(
            "no cask name for macOS {other}: teach `macos_symbol` its release's name"
        )),
    }
}

/// Checks that the image at `image` is named as the cask's URL names the
/// release's asset. The error names both sides.
pub fn check_image_name(image: &Path, version: &str) -> Result<(), String> {
    let expected = image_name(version, ARCH);
    match image.file_name().and_then(|name| name.to_str()) {
        Some(name) if name == expected => Ok(()),
        Some(name) => Err(format!(
            "the image is named {name}, but the cask's URL names {expected}: make the image \
             with `cargo xtask dmg` on an arm64 Mac, at version {version}"
        )),
        None => Err(format!(
            "the image {} has no file name; the cask's URL names {expected}",
            image.display()
        )),
    }
}

/// The SHA-256 in `line`, as `shasum -a 256` prints it: 64 hex digits, then
/// the file's name.
pub fn parse_sha256(line: &str) -> Result<String, String> {
    let digest = line.split_whitespace().next().unwrap_or("");
    if digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(digest.to_ascii_lowercase())
    } else {
        Err(format!(
            "shasum did not print a SHA-256 (64 hex digits): \"{}\"",
            line.trim()
        ))
    }
}

/// The SHA-256 of the file at `path`, from the real `shasum`.
pub fn sha256_of(path: &Path) -> Result<String, String> {
    let output = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run shasum: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "shasum failed on {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    parse_sha256(&String::from_utf8_lossy(&output.stdout))
}

/// The cask for `version`, whose image has the SHA-256 `sha256`.
pub fn cask_text(version: &str, sha256: &str) -> Result<String, String> {
    let token = APP_NAME.to_lowercase().replace(' ', "-");
    let image = image_name("#{version}", ARCH);
    let macos = macos_symbol(MINIMUM_MACOS)?;
    Ok(format!(
        r#"cask "{token}" do
  version "{version}"
  sha256 "{sha256}"

  url "{REPOSITORY}/releases/download/v#{{version}}/{image}"
  name "{APP_NAME}"
  desc "Menu bar status of outdated Homebrew packages"
  homepage "{REPOSITORY}"

  depends_on arch: :{ARCH}
  depends_on macos: ">= {macos}"

  app "{APP_NAME}.app"

  uninstall quit: "{BUNDLE_ID}"

  zap trash: [
    "~/{CONFIG_DIR}",
    "~/{LOG}",
  ]

  caveats <<~EOS
    {APP_NAME} is signed ad hoc, not notarized, so macOS blocks its first open.
    To open it anyway, try to open it once, then allow it under Open Anyway in
    System Settings > Privacy & Security.
    To start it at each login, add it under Open at Login in
    System Settings > General > Login Items & Extensions.
  EOS
end
"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn the_cask_is_pinned_whole() {
        let expected = format!(
            r##"cask "brew-manager" do
  version "0.2.0"
  sha256 "{SHA}"

  url "https://github.com/tomlin256/brew-manager/releases/download/v#{{version}}/Brew-Manager-#{{version}}-arm64.dmg"
  name "Brew Manager"
  desc "Menu bar status of outdated Homebrew packages"
  homepage "https://github.com/tomlin256/brew-manager"

  depends_on arch: :arm64
  depends_on macos: ">= :big_sur"

  app "Brew Manager.app"

  uninstall quit: "io.github.tomlin256.brew-manager"

  zap trash: [
    "~/Library/Application Support/brew-manager",
    "~/Library/Logs/brew-manager.log",
  ]

  caveats <<~EOS
    Brew Manager is signed ad hoc, not notarized, so macOS blocks its first open.
    To open it anyway, try to open it once, then allow it under Open Anyway in
    System Settings > Privacy & Security.
    To start it at each login, add it under Open at Login in
    System Settings > General > Login Items & Extensions.
  EOS
end
"##
        );
        assert_eq!(cask_text("0.2.0", SHA), Ok(expected));
    }

    #[test]
    fn the_cask_has_no_tab_and_ends_in_one_newline() {
        let text = cask_text("0.2.0", SHA).expect("the cask");
        assert!(!text.contains('\t'));
        assert!(text.ends_with("end\n") && !text.ends_with("\n\n"));
    }

    #[test]
    fn the_image_name_must_be_this_versions_arm64_dmg() {
        let ok = Path::new("/t/Brew-Manager-0.2.0-arm64.dmg");
        assert_eq!(check_image_name(ok, "0.2.0"), Ok(()));
        for wrong in [
            "/t/Brew-Manager-0.1.0-arm64.dmg",
            "/t/Brew-Manager-0.2.0-x86_64.dmg",
            "/t/Brew-Manager-0.2.0-arm64.zip",
        ] {
            let error = check_image_name(Path::new(wrong), "0.2.0").expect_err(wrong);
            assert!(error.contains(wrong.rsplit('/').next().unwrap()), "{error}");
            assert!(error.contains("Brew-Manager-0.2.0-arm64.dmg"), "{error}");
        }
        assert!(check_image_name(Path::new("/"), "0.2.0").is_err());
    }

    #[test]
    fn shasums_line_is_parsed() {
        assert_eq!(
            parse_sha256(&format!("{SHA}  image.dmg\n")),
            Ok(SHA.to_owned())
        );
        assert!(parse_sha256(&format!("{}  x", &SHA[..63])).is_err());
        assert!(parse_sha256(&format!("{}g  x", &SHA[..63])).is_err());
        assert!(parse_sha256("").is_err());
    }
}
