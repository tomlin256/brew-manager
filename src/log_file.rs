// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The log file, `~/Library/Logs/brew-manager.log`, and the app's log lines,
//! which go to stderr through [`write`].
//!
//! The agent that `cargo xtask install` writes has launchd send stderr to
//! this file; when Finder, `open` or Login Items start the app, stderr is the
//! null device, and [`start`] sends it to this file instead. Either way
//! `start` records the file's path, and [`write`] then makes the log again
//! before a line if it was removed, moved or replaced while the app ran, as
//! [`show`] does before Open Log opens it. Run from a terminal or with
//! stderr on a pipe, the app logs there, and no path is recorded.
//!
//! Once `start` has run, a line that cannot be written, as on a full disk,
//! is dropped, and the thread that wrote it goes on. Before it, as in tests,
//! a line is printed with `eprintln!`, which test harnesses capture.

use crate::worker::utc;
use crate::{config, sys};
use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::os::fd::AsFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

/// The log file, under the home folder.
pub const LOG: &str = "Library/Logs/brew-manager.log";

/// What the first line of a log made again says, after its time stamp.
pub const MADE_AGAIN: &str = "log file made again: the one before was removed or moved";
pub const ROLLED: &str = "log file rolled";

/// What [`start`] found, once it has run: the log file's path when stderr
/// is on that file, else `None`.
static STARTED: OnceLock<Option<PathBuf>> = OnceLock::new();

static ROTATION: Mutex<(u64, u64)> = Mutex::new((
    config::DEFAULT_LOG_MAX_SIZE_MB * 1024 * 1024,
    config::DEFAULT_LOG_KEEP,
));

/// Applies the log settings from a valid config.
pub fn configure(config: &config::Config) {
    *ROTATION.lock().unwrap_or_else(|error| error.into_inner()) =
        (config.log_max_size_mb * 1024 * 1024, config.log_keep);
}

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

/// Whether `file` is open on the file at `path`: the same device and inode,
/// a symlink at `path` followed. Nothing at `path` is `false`; any other
/// failure to look at `path` is the error.
pub fn is_file_at(file: &impl AsFd, path: &Path) -> io::Result<bool> {
    let open = File::from(file.as_fd().try_clone_to_owned()?).metadata()?;
    match std::fs::metadata(path) {
        Ok(at) => Ok(at.dev() == open.dev() && at.ino() == open.ino()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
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

/// Readies the app's log, once, at its start. With `home`, the home folder,
/// it sends stderr to the log file under `home` if it is the null device
/// (see [`redirect_if_null`]), then, if stderr is the file at that path,
/// records the path, so that [`write`] keeps the log there, and returns it.
/// Otherwise, as when stderr is a terminal or a pipe, the log could not be
/// opened, or there is no `home`, it records that stderr is elsewhere and
/// returns `None`. Either way, from then on [`write`] drops a line it cannot
/// write. A second call records nothing more and returns `None`.
pub fn start(home: Option<&Path>) -> Option<PathBuf> {
    let found = home.and_then(|home| {
        // A failure leaves stderr where it was, which the check below then
        // finds is not the log file.
        let _ = redirect_if_null(home);
        let path = path(home);
        is_file_at(&io::stderr(), &path)
            .unwrap_or(false)
            .then_some(path)
    });
    STARTED.set(found.clone()).ok().and(found)
}

/// Points `stderr` at a log file at `path` again unless it is still open on
/// the file there, as after that file was removed, moved or replaced. The
/// log is opened as [`open`] opens it, and gets a first line saying it was
/// made again, stamped `now`, before `stderr` is pointed at it. Returns
/// whether it made the log again; on an error, `stderr` is as it was.
pub fn reopen_if_moved(stderr: &impl AsFd, path: &Path, now: SystemTime) -> io::Result<bool> {
    if is_file_at(stderr, path)? {
        return Ok(false);
    }
    let mut log = open(path)?;
    log.write_all(format!("{} {MADE_AGAIN}\n", utc(now)).as_bytes())?;
    sys::redirect(&log, stderr)?;
    Ok(true)
}

/// Rolls a log at or past `max_bytes`, leaving stderr alone on failure.
fn roll_if_full(
    stderr: &impl AsFd,
    path: &Path,
    now: SystemTime,
    max_bytes: u64,
    keep: u64,
) -> io::Result<bool> {
    if File::from(stderr.as_fd().try_clone_to_owned()?)
        .metadata()?
        .len()
        < max_bytes
    {
        return Ok(false);
    }

    let folder = path.parent().unwrap_or_else(|| Path::new("."));
    let prefix = format!(
        "{}.",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if let Some(suffix) = name.strip_prefix(&prefix)
            && let Ok(number) = suffix.parse::<u64>()
            && number.to_string() == suffix
            && number >= keep.max(1)
        {
            std::fs::remove_file(entry.path())?;
        }
    }
    for number in (1..keep).rev() {
        match std::fs::rename(
            path.with_added_extension(number.to_string()),
            path.with_added_extension((number + 1).to_string()),
        ) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    let previous = path.with_added_extension("1");
    let original = stderr.as_fd().try_clone_to_owned()?;
    std::fs::rename(path, &previous)?;
    let mut created = false;
    let result = (|| {
        let mut log = OpenOptions::new()
            .append(true)
            .create_new(true)
            .open(path)?;
        created = true;
        let earlier = if keep == 0 {
            "earlier lines were discarded"
        } else {
            "earlier lines are in the rolled logs"
        };
        log.write_all(format!("{} {ROLLED}: {earlier}\n", utc(now)).as_bytes())?;
        sys::redirect(&log, stderr)
    })();
    if result.is_err() {
        if created {
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::rename(&previous, path);
    } else if keep == 0
        && let Err(error) = std::fs::remove_file(&previous)
    {
        if sys::redirect(&original, stderr).is_ok() {
            let _ = std::fs::remove_file(path);
            let _ = std::fs::rename(&previous, path);
        }
        return Err(error);
    }
    result.map(|()| true)
}

/// Opens the log at `path` with `opener`, which says whether an app opened
/// it, as Open Log does. First it makes the log again, as [`write`] does, if
/// `stderr` is no longer open on the file at `path`; then it lets go of
/// `stderr`, which may be a lock on it, before `opener` runs. The error is
/// for the person who chose Open Log: the log's path, then what failed.
pub fn show(
    stderr: impl AsFd,
    path: &Path,
    now: SystemTime,
    opener: impl FnOnce(&Path) -> bool,
) -> Result<(), String> {
    let made = reopen_if_moved(&stderr, path, now);
    drop(stderr);
    made.map_err(|error| format!("{}: {error}", path.display()))?;
    if opener(path) {
        Ok(())
    } else {
        Err(format!("{}: no app opened it", path.display()))
    }
}

/// Writes `line`, and a newline, to the log on stderr. Before [`start`] has
/// run, as in tests, it prints them with `eprintln!`, which test harnesses
/// capture. After it, it first makes the log again at the path `start`
/// recorded, if it recorded one, when the log there was removed, moved or
/// replaced (see [`reopen_if_moved`]); if it cannot, the line goes where
/// stderr is. Then it writes the line and its newline in one write (see
/// [`write_line`]), and drops the line if that fails, as on a full disk, so
/// the thread that logged goes on. It holds stderr's lock throughout, so no
/// other thread's line comes between, and no two threads make the log again
/// at once.
#[allow(clippy::print_stderr, reason = "the one place that prints a log line")]
pub fn write(line: &str) {
    let stderr = io::stderr();
    let mut locked = stderr.lock();
    let Some(recorded) = STARTED.get() else {
        eprintln!("{line}");
        return;
    };
    // The log is where a failure would be reported. A log that cannot be
    // made again leaves the line to go where stderr is, and Open Log says
    // why; a line that cannot be written is dropped.
    if let Some(path) = recorded {
        let now = SystemTime::now();
        if reopen_if_moved(&stderr, path, now).is_ok() {
            let (max_bytes, keep) = *ROTATION.lock().unwrap_or_else(|error| error.into_inner());
            let _ = roll_if_full(&stderr, path, now, max_bytes, keep);
        }
    }
    let _ = write_line(&mut locked, line);
}

/// Writes `line` and its newline to `out` as one buffer, so that stderr,
/// which is unbuffered, gets them in one write, where `eprintln!` makes two.
fn write_line(out: &mut impl io::Write, line: &str) -> io::Result<()> {
    let mut bytes = Vec::with_capacity(line.len() + 1);
    bytes.extend_from_slice(line.as_bytes());
    bytes.push(b'\n');
    out.write_all(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::os::fd::{BorrowedFd, OwnedFd};
    use std::time::Duration;

    #[test]
    fn the_log_is_under_library_logs() {
        assert_eq!(
            path(Path::new("/Users/u")),
            Path::new("/Users/u/Library/Logs/brew-manager.log")
        );
    }

    #[test]
    fn the_log_and_its_folder_are_made_then_appended_to() {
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

    /// A log, as [`open`] makes it, under a temporary home, and a file open
    /// on it that stands in for stderr.
    struct Logged {
        home: tempfile::TempDir,
        log: PathBuf,
        stderr: File,
    }

    impl Logged {
        fn new() -> Self {
            let home = tempfile::tempdir().expect("temp dir");
            let log = path(home.path());
            let stderr = open(&log).expect("the log is made");
            Self { home, log, stderr }
        }

        /// Writes `text` through the stand-in for stderr.
        fn write(&mut self, text: &str) {
            self.stderr
                .write_all(text.as_bytes())
                .expect("the write succeeds");
        }

        /// Moves the log aside, to `moved.log` in the home folder, and
        /// returns that path.
        fn moved(&self) -> PathBuf {
            let moved = self.home.path().join("moved.log");
            std::fs::rename(&self.log, &moved).expect("the log is moved");
            moved
        }
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).expect("read the file")
    }

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    /// 2026-12-09T10:00:00Z, and the made-again line stamped then.
    const T: u64 = 1_796_810_400;
    const MADE_AGAIN_AT_T: &str =
        "2026-12-09T10:00:00Z log file made again: the one before was removed or moved\n";

    #[test]
    fn a_file_is_at_the_path_it_was_opened_at_directly_or_through_a_symlink() {
        let logged = Logged::new();
        assert!(is_file_at(&logged.stderr, &logged.log).expect("stat succeeds"));
        let link = logged.home.path().join("link.log");
        std::os::unix::fs::symlink(&logged.log, &link).expect("a symlink");
        assert!(is_file_at(&logged.stderr, &link).expect("stat succeeds"));
    }

    #[test]
    fn another_file_a_pipe_and_nothing_are_not_at_the_path() {
        let logged = Logged::new();
        let other = File::create(logged.home.path().join("other.log")).expect("a file");
        assert!(
            !is_file_at(&other, &logged.log).expect("stat succeeds"),
            "a file"
        );
        let (reader, _writer) = io::pipe().expect("a pipe");
        assert!(
            !is_file_at(&reader, &logged.log).expect("stat succeeds"),
            "a pipe"
        );
        let nothing = logged.home.path().join("nothing.log");
        assert!(
            !is_file_at(&logged.stderr, &nothing).expect("no error"),
            "nothing"
        );
    }

    #[test]
    fn a_file_removed_or_moved_is_no_longer_at_its_path() {
        let logged = Logged::new();
        let moved = logged.moved();
        assert!(
            !is_file_at(&logged.stderr, &logged.log).expect("no error"),
            "moved"
        );
        assert!(
            is_file_at(&logged.stderr, &moved).expect("stat succeeds"),
            "its new path"
        );
        std::fs::remove_file(&moved).expect("the log is removed");
        assert!(
            !is_file_at(&logged.stderr, &moved).expect("no error"),
            "removed"
        );
    }

    #[test]
    fn a_path_that_cannot_be_looked_at_is_an_error() {
        let logged = Logged::new();
        let below_a_file = logged.log.join("below");
        let error = is_file_at(&logged.stderr, &below_a_file).expect_err("ENOTDIR");
        assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR), "{error}");
    }

    #[test]
    fn the_log_still_at_its_path_is_left_alone() {
        let mut logged = Logged::new();
        logged.write("one\n");
        assert!(!reopen_if_moved(&logged.stderr, &logged.log, at(T)).expect("no error"));
        logged.write("two\n");
        assert_eq!(read(&logged.log), "one\ntwo\n");
    }

    #[test]
    fn a_full_log_rolls_and_shifts_and_removes_old_logs() {
        let mut logged = Logged::new();
        logged.write("one\n");
        std::fs::write(logged.log.with_added_extension("1"), "older\n").unwrap();
        std::fs::write(logged.log.with_added_extension("2"), "oldest\n").unwrap();
        std::fs::write(logged.log.with_added_extension("8"), "too old\n").unwrap();
        assert!(roll_if_full(&logged.stderr, &logged.log, at(T), 4, 2).unwrap());
        assert!(!reopen_if_moved(&logged.stderr, &logged.log, at(T)).unwrap());
        logged.write("two\n");
        assert_eq!(read(&logged.log.with_added_extension("1")), "one\n");
        assert_eq!(read(&logged.log.with_added_extension("2")), "older\n");
        assert!(!logged.log.with_added_extension("8").exists());
        assert_eq!(
            read(&logged.log),
            "2026-12-09T10:00:00Z log file rolled: earlier lines are in the rolled logs\ntwo\n"
        );
    }

    #[test]
    fn a_log_under_the_limit_is_unchanged() {
        let mut logged = Logged::new();
        logged.write("one\n");
        assert!(!roll_if_full(&logged.stderr, &logged.log, at(T), 5, 3).unwrap());
        logged.write("two\n");
        assert_eq!(read(&logged.log), "one\ntwo\n");
        assert!(!logged.log.with_added_extension("1").exists());
    }

    #[test]
    fn keeping_no_logs_discards_the_old_log_and_backups() {
        let mut logged = Logged::new();
        logged.write("one\n");
        std::fs::write(logged.log.with_added_extension("1"), "older\n").unwrap();
        std::fs::write(logged.log.with_added_extension("4"), "oldest\n").unwrap();
        assert!(roll_if_full(&logged.stderr, &logged.log, at(T), 4, 0).unwrap());
        logged.write("two\n");
        assert!(!logged.log.with_added_extension("1").exists());
        assert!(!logged.log.with_added_extension("4").exists());
        assert_eq!(
            read(&logged.log),
            "2026-12-09T10:00:00Z log file rolled: earlier lines were discarded\ntwo\n"
        );
    }

    #[test]
    fn a_failed_roll_leaves_stderr_on_the_log() {
        let mut logged = Logged::new();
        logged.write("one\n");
        std::fs::create_dir(logged.log.with_added_extension("1")).unwrap();
        assert!(roll_if_full(&logged.stderr, &logged.log, at(T), 4, 1).is_err());
        logged.write("two\n");
        assert_eq!(read(&logged.log), "one\ntwo\n");
    }

    #[test]
    fn a_log_removed_is_made_again_and_written_after_its_first_line() {
        let mut logged = Logged::new();
        logged.write("one\n");
        std::fs::remove_file(&logged.log).expect("the log is removed");
        assert!(reopen_if_moved(&logged.stderr, &logged.log, at(T)).expect("made again"));
        logged.write("two\n");
        assert_eq!(read(&logged.log), format!("{MADE_AGAIN_AT_T}two\n"));
    }

    #[test]
    fn a_log_moved_keeps_its_lines_and_gets_no_more() {
        let mut logged = Logged::new();
        logged.write("one\n");
        let moved = logged.moved();
        assert!(reopen_if_moved(&logged.stderr, &logged.log, at(T)).expect("made again"));
        logged.write("two\n");
        assert_eq!(read(&moved), "one\n");
        assert_eq!(read(&logged.log), format!("{MADE_AGAIN_AT_T}two\n"));
    }

    #[test]
    fn a_log_removed_with_its_folder_is_made_again_in_a_new_folder() {
        let mut logged = Logged::new();
        let folder = logged.log.parent().expect("the log is in a folder");
        std::fs::remove_dir_all(folder).expect("the folder is removed");
        assert!(reopen_if_moved(&logged.stderr, &logged.log, at(T)).expect("made again"));
        logged.write("two\n");
        assert_eq!(read(&logged.log), format!("{MADE_AGAIN_AT_T}two\n"));
    }

    /// A stand-in for stderr that records when it is let go of.
    struct Held<'a> {
        file: &'a File,
        let_go: &'a Cell<bool>,
    }

    impl AsFd for Held<'_> {
        fn as_fd(&self) -> BorrowedFd<'_> {
            self.file.as_fd()
        }
    }

    impl Drop for Held<'_> {
        fn drop(&mut self) {
            self.let_go.set(true);
        }
    }

    #[test]
    fn show_lets_go_of_stderr_then_opens_the_log_at_its_path() {
        let mut logged = Logged::new();
        logged.write("one\n");
        let let_go = Cell::new(false);
        let held = Held {
            file: &logged.stderr,
            let_go: &let_go,
        };
        let mut opened = Vec::new();
        let shown = show(held, &logged.log, at(T), |path| {
            opened.push((path.to_owned(), let_go.get()));
            true
        });
        assert_eq!(shown, Ok(()));
        assert_eq!(opened, [(logged.log.clone(), true)]);
        assert_eq!(read(&logged.log), "one\n", "not made again");
    }

    #[test]
    fn show_makes_a_removed_log_again_before_it_opens_it() {
        let mut logged = Logged::new();
        std::fs::remove_file(&logged.log).expect("the log is removed");
        let mut seen = None;
        let shown = show(&logged.stderr, &logged.log, at(T), |path| {
            seen = Some(read(path));
            true
        });
        assert_eq!(shown, Ok(()));
        assert_eq!(seen.as_deref(), Some(MADE_AGAIN_AT_T));
        logged.write("two\n");
        assert_eq!(read(&logged.log), format!("{MADE_AGAIN_AT_T}two\n"));
    }

    #[test]
    fn show_names_the_log_when_no_app_opened_it() {
        let logged = Logged::new();
        let shown = show(&logged.stderr, &logged.log, at(T), |_| false);
        let expected = format!("{}: no app opened it", logged.log.display());
        assert_eq!(shown, Err(expected));
    }

    #[test]
    fn show_names_the_log_and_the_error_when_it_cannot_be_made_and_opens_nothing() {
        let logged = Logged::new();
        logged.moved();
        std::fs::create_dir(&logged.log).expect("a folder at the path");
        let mut opened = false;
        let shown = show(&logged.stderr, &logged.log, at(T), |_| {
            opened = true;
            true
        });
        let expected = format!("{}: Is a directory (os error 21)", logged.log.display());
        assert_eq!(shown, Err(expected));
        assert!(!opened, "the opener ran");
    }

    /// A stand-in for stderr that records each write it takes, after failing
    /// the first `failures` with `StorageFull` and taking nothing, as a write
    /// to a full disk does.
    #[derive(Default)]
    struct Recording {
        failures: usize,
        writes: Vec<Vec<u8>>,
    }

    impl io::Write for Recording {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.failures > 0 {
                self.failures -= 1;
                return Err(io::ErrorKind::StorageFull.into());
            }
            self.writes.push(bytes.to_vec());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_line_and_its_newline_go_in_one_write() {
        let mut out = Recording::default();
        write_line(&mut out, "2026-12-09T10:00:00Z check (Start): up to date").expect("written");
        assert_eq!(
            out.writes,
            [b"2026-12-09T10:00:00Z check (Start): up to date\n"]
        );
    }

    #[test]
    fn a_line_that_cannot_be_written_is_the_error_and_the_next_goes_whole() {
        let mut out = Recording {
            failures: 1,
            ..Recording::default()
        };
        let error = write_line(&mut out, "one").expect_err("the disk is full");
        assert_eq!(error.kind(), io::ErrorKind::StorageFull, "{error}");
        write_line(&mut out, "two").expect("written");
        assert_eq!(out.writes, [b"two\n"]);
    }

    #[test]
    fn a_folder_at_the_path_is_an_error_and_lines_still_reach_the_log_before() {
        let mut logged = Logged::new();
        logged.write("one\n");
        let moved = logged.moved();
        std::fs::create_dir(&logged.log).expect("a folder at the path");
        let error = reopen_if_moved(&logged.stderr, &logged.log, at(T)).expect_err("EISDIR");
        assert_eq!(error.raw_os_error(), Some(libc::EISDIR), "{error}");
        logged.write("two\n");
        assert_eq!(read(&moved), "one\ntwo\n");
    }
}
