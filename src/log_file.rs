// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The log file, `~/Library/Logs/brew-manager.log`. The app logs to stderr.
//! The agent that `cargo xtask install` writes has launchd send stderr to
//! this file; when Finder, `open` or Login Items start the app, stderr is the
//! null device, and [`redirect_if_null`] sends it to this file instead.

use crate::sys;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

/// The log file, under the home folder.
pub const LOG: &str = "Library/Logs/brew-manager.log";

/// The log file under `home`.
pub fn path(home: &Path) -> PathBuf {
    home.join(LOG)
}

/// Whether `file` is open on the null device, `/dev/null`.
pub fn is_null_device(file: &File) -> io::Result<bool> {
    let null = std::fs::metadata("/dev/null")?;
    let metadata = file.metadata()?;
    Ok(metadata.file_type().is_char_device() && metadata.rdev() == null.rdev())
}

/// Opens the log file at `path` for appending, making it, and its folder,
/// if need be.
pub fn open(path: &Path) -> io::Result<File> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    OpenOptions::new().append(true).create(true).open(path)
}

/// When this process's stderr is the null device, as when Finder, `open` or
/// Login Items start the app, sends it to the log file under `home` (see
/// [`open`]); returns whether it did. Any other stderr, such as the log file
/// launchd opens for the agent, a terminal or a pipe, stays as it is.
pub fn redirect_if_null(home: &Path) -> io::Result<bool> {
    let stderr = File::from(io::stderr().as_fd().try_clone_to_owned()?);
    if !is_null_device(&stderr)? {
        return Ok(false);
    }
    sys::redirect(&open(&path(home))?, &io::stderr())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::OwnedFd;

    #[test]
    fn the_log_is_under_library_logs() {
        assert_eq!(
            path(Path::new("/Users/u")),
            Path::new("/Users/u/Library/Logs/brew-manager.log")
        );
    }

    #[test]
    fn the_log_and_its_folder_are_made_then_appended_to() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().expect("temp dir");
        let log = path(dir.path());
        open(&log)
            .and_then(|mut file| file.write_all(b"one\n"))
            .expect("the log is made and written");
        open(&log)
            .and_then(|mut file| file.write_all(b"two\n"))
            .expect("the log is written again");
        assert_eq!(std::fs::read(&log).expect("read the log"), b"one\ntwo\n");
    }

    #[test]
    fn dev_null_is_the_null_device() {
        let null = File::open("/dev/null").expect("open /dev/null");
        assert!(is_null_device(&null).expect("fstat succeeds"));
        let null = OpenOptions::new()
            .append(true)
            .open("/dev/null")
            .expect("open /dev/null to write");
        assert!(is_null_device(&null).expect("fstat succeeds"));
    }

    #[test]
    fn a_file_a_pipe_and_another_device_are_not() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = File::create(dir.path().join("f")).expect("a file");
        assert!(!is_null_device(&file).expect("fstat succeeds"), "a file");
        let (reader, _writer) = io::pipe().expect("a pipe");
        let pipe = File::from(OwnedFd::from(reader));
        assert!(!is_null_device(&pipe).expect("fstat succeeds"), "a pipe");
        let zero = File::open("/dev/zero").expect("open /dev/zero");
        assert!(!is_null_device(&zero).expect("fstat succeeds"), "/dev/zero");
    }
}
