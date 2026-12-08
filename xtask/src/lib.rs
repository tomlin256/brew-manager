// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! `cargo xtask`: bundles brew-manager as `Brew Manager.app`, signed ad hoc;
//! makes a disk image of it for a release; and installs it in
//! `~/Applications` with a LaunchAgent that starts it at login, or
//! uninstalls both.
//!
//! Each task is a list of [`Step`]s, built from what is on disk and what
//! launchd has loaded, then run in order. The lists are what the unit tests
//! check; `tests/bundle.rs` runs a bundle's list for real, and `tests/dmg.rs`
//! an image's.

use plist::{Dictionary, Value};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The app's bundle identifier, which is also the LaunchAgent's label.
pub const BUNDLE_ID: &str = "io.github.tomlin256.brew-manager";

/// The app's name, as Finder shows it.
pub const APP_NAME: &str = "Brew Manager";

/// The binary, in `target/release/` and inside the bundle.
pub const EXECUTABLE: &str = "brew-manager";

/// The oldest macOS the bundle runs on: the arm64 target's floor.
pub const MINIMUM_MACOS: &str = "11.0";

/// The app's version, which the workspace gives the app and this task alike.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The log the agent sends the app's stderr to, under the home folder.
pub const LOG: &str = "Library/Logs/brew-manager.log";

pub const CODESIGN: &str = "/usr/bin/codesign";
pub const DISKUTIL: &str = "/usr/sbin/diskutil";
pub const DITTO: &str = "/usr/bin/ditto";
pub const LAUNCHCTL: &str = "/bin/launchctl";
pub const ID: &str = "/usr/bin/id";

/// `launchctl print` exits with this for a service it cannot find.
pub const LAUNCHCTL_NOT_FOUND: i32 = 113;

/// The disk image's format: compressed with lzfse, read-only, which macOS
/// 10.11 and later open.
pub const IMAGE_FORMAT: &str = "ULFO";

/// Where the disk image's link to the Applications folder points.
pub const APPLICATIONS: &str = "/Applications";

/// What the command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Task {
    Help,
    Bundle,
    /// The disk image; with a tag, only if it is `v` and the version.
    Dmg {
        tag: Option<String>,
    },
    Install,
    Uninstall,
}

pub const USAGE: &str = "\
Usage: cargo xtask bundle | dmg [--tag TAG] | install | uninstall | help

  bundle     Build the release binary and assemble it as
             target/bundle/Brew Manager.app, signed ad hoc
  dmg        Bundle, then make the disk image
             target/dmg/Brew-Manager-<version>-<arch>.dmg, holding the app
             and a link to /Applications, and check it by mounting it.
             With --tag, first check that TAG is v<version>
  install    Bundle, then install the app in ~/Applications with a
             LaunchAgent that starts it now and at each login
  uninstall  Stop the app, and remove the LaunchAgent and the app; the
             config, the state and the log stay
";

/// Parses the arguments after `cargo xtask`. The error names what is wrong.
pub fn parse(args: &[String]) -> Result<Task, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => Err("no task given".to_owned()),
        ["dmg", "--tag"] => Err("`--tag` needs a tag, such as v0.2.0".to_owned()),
        ["dmg", "--tag", tag] => Ok(Task::Dmg {
            tag: Some((*tag).to_owned()),
        }),
        ["dmg", "--tag", _, extra, ..] | [_, extra, ..] => {
            Err(format!("unexpected argument `{extra}`"))
        }
        [task] => match *task {
            "bundle" => Ok(Task::Bundle),
            "dmg" => Ok(Task::Dmg { tag: None }),
            "install" => Ok(Task::Install),
            "uninstall" => Ok(Task::Uninstall),
            "help" | "--help" => Ok(Task::Help),
            other => Err(format!("unknown task `{other}`")),
        },
    }
}

/// Checks that `tag` is `v` and `version`, as a release's tag must be for
/// its disk image. The error names both, and what to change.
pub fn check_tag(tag: &str, version: &str) -> Result<(), String> {
    match tag.strip_prefix('v') {
        Some(tagged) if tagged == version => Ok(()),
        Some(tagged) => Err(format!(
            "the tag is {tag}, but [workspace.package] version in Cargo.toml is {version}: \
             set the version to {tagged}, or tag v{version}"
        )),
        None => Err(format!(
            "the tag is {tag}, which does not start with v: a release's tag is v and \
             [workspace.package] version in Cargo.toml, v{version}"
        )),
    }
}

/// The disk image's name for the architecture `arch`, as Rust names it
/// (`std::env::consts::ARCH`): Apple's name, `arm64` or `x86_64`.
pub fn arch_name(arch: &str) -> Result<&'static str, String> {
    match arch {
        "aarch64" => Ok("arm64"),
        "x86_64" => Ok("x86_64"),
        other => Err(format!(
            "no disk image for the architecture {other}: Macs are arm64 or x86_64"
        )),
    }
}

/// The disk image's file name, as a release carries it.
pub fn image_name(version: &str, arch: &str) -> String {
    format!("{}-{version}-{arch}.dmg", APP_NAME.replace(' ', "-"))
}

/// Where the tasks read and write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// The workspace's folder, which holds `resources/`.
    pub workspace: PathBuf,
    /// The workspace's target folder.
    pub target: PathBuf,
    /// The user's home folder.
    pub home: PathBuf,
}

impl Paths {
    /// The paths for a workspace at `workspace`, with the target folder at
    /// `target_dir` (Cargo's `CARGO_TARGET_DIR`, relative to `current_dir`)
    /// if set, else `<workspace>/target`, and the home folder at `home`.
    /// Both must be UTF-8, since the LaunchAgent's plist names them.
    pub fn new(
        workspace: &Path,
        current_dir: &Path,
        target_dir: Option<OsString>,
        home: Option<OsString>,
    ) -> Result<Self, String> {
        let home = PathBuf::from(home.ok_or("HOME is not set; set HOME to your home folder")?);
        if !home.is_absolute() {
            return Err(format!(
                "HOME is \"{}\", which is not an absolute path; set HOME to your home folder",
                home.display()
            ));
        }
        let target = match target_dir {
            Some(dir) => current_dir.join(dir),
            None => workspace.join("target"),
        };
        for (name, path) in [("HOME", &home), ("the target folder", &target)] {
            if path.to_str().is_none() {
                return Err(format!(
                    "{name} ({}) is not UTF-8, which a plist needs",
                    path.display()
                ));
            }
        }
        Ok(Self {
            workspace: workspace.to_path_buf(),
            target,
            home,
        })
    }

    /// The paths from the environment `cargo xtask` runs in.
    pub fn from_env() -> Result<Self, String> {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask/ is inside the workspace");
        let current_dir = std::env::current_dir()
            .map_err(|error| format!("cannot read the current folder: {error}"))?;
        Self::new(
            workspace,
            &current_dir,
            std::env::var_os("CARGO_TARGET_DIR"),
            std::env::var_os("HOME"),
        )
    }

    /// The release binary that `bundle` builds.
    pub fn release_binary(&self) -> PathBuf {
        self.target.join("release").join(EXECUTABLE)
    }

    /// The sudo helper that `bundle` puts in the app.
    pub fn askpass(&self) -> PathBuf {
        self.workspace.join("resources/askpass")
    }

    /// The bundle that `bundle` assembles.
    pub fn bundle(&self) -> PathBuf {
        self.target.join("bundle").join(format!("{APP_NAME}.app"))
    }

    /// What `dmg` puts in the disk image, staged.
    pub fn stage(&self) -> PathBuf {
        self.target.join("dmg/stage")
    }

    /// The disk image that `dmg` makes, for the architecture `arch` (Apple's
    /// name for it).
    pub fn image(&self, arch: &str) -> PathBuf {
        self.target.join("dmg").join(image_name(VERSION, arch))
    }

    /// Where `dmg` mounts the image to check it.
    pub fn mount_point(&self) -> PathBuf {
        self.target.join("dmg/mount")
    }

    /// The installed app.
    pub fn app(&self) -> PathBuf {
        self.home
            .join("Applications")
            .join(format!("{APP_NAME}.app"))
    }

    /// The installed LaunchAgent.
    pub fn agent(&self) -> PathBuf {
        self.home
            .join("Library/LaunchAgents")
            .join(format!("{BUNDLE_ID}.plist"))
    }

    /// The app's log.
    pub fn log(&self) -> PathBuf {
        self.home.join(LOG)
    }
}

/// The binary inside the bundle at `app`.
pub fn binary_in(app: &Path) -> PathBuf {
    app.join("Contents/MacOS").join(EXECUTABLE)
}

/// The sudo helper inside the bundle at `app`, where the app looks for it.
pub fn askpass_in(app: &Path) -> PathBuf {
    app.join("Contents/Resources/askpass")
}

/// The bundle's `Info.plist`.
pub fn info_plist() -> Value {
    let mut info = Dictionary::new();
    for (key, value) in [
        ("CFBundleIdentifier", BUNDLE_ID),
        ("CFBundleName", APP_NAME),
        ("CFBundleExecutable", EXECUTABLE),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleInfoDictionaryVersion", "6.0"),
        ("CFBundleShortVersionString", VERSION),
        ("CFBundleVersion", VERSION),
        ("LSMinimumSystemVersion", MINIMUM_MACOS),
    ] {
        info.insert(key.to_owned(), value.into());
    }
    // An agent app: no Dock icon and no menu bar of its own.
    info.insert("LSUIElement".to_owned(), true.into());
    Value::Dictionary(info)
}

/// The LaunchAgent: it starts the installed app at load and at each login,
/// starts it again if it crashes, and leaves it stopped after Quit, which
/// exits with status 0.
pub fn agent_plist(paths: &Paths) -> Value {
    let mut keep_alive = Dictionary::new();
    keep_alive.insert("SuccessfulExit".to_owned(), false.into());
    let mut agent = Dictionary::new();
    agent.insert("Label".to_owned(), BUNDLE_ID.into());
    agent.insert(
        "ProgramArguments".to_owned(),
        Value::Array(vec![path_value(&binary_in(&paths.app()))]),
    );
    agent.insert("RunAtLoad".to_owned(), true.into());
    agent.insert("KeepAlive".to_owned(), keep_alive.into());
    agent.insert("ProcessType".to_owned(), "Interactive".into());
    agent.insert("LimitLoadToSessionType".to_owned(), "Aqua".into());
    agent.insert("StandardErrorPath".to_owned(), path_value(&paths.log()));
    Value::Dictionary(agent)
}

/// `path` as a plist string. [`Paths::new`] makes sure every path here is
/// UTF-8, so nothing is lost.
fn path_value(path: &Path) -> Value {
    path.to_string_lossy().into_owned().into()
}

/// `value` as an XML plist.
pub fn xml(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    value
        .to_writer_xml(&mut out)
        .expect("a plist of strings, booleans, arrays and dictionaries writes to memory");
    out
}

/// One thing a task does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Make a folder, and any missing folders above it.
    CreateDir(PathBuf),
    /// Copy a file, with its permissions.
    Copy { from: PathBuf, to: PathBuf },
    /// Write a file.
    Write { path: PathBuf, contents: Vec<u8> },
    /// Set a file's permissions to `mode`, as `chmod` does.
    SetMode { path: PathBuf, mode: u32 },
    /// Make a symbolic link at `link` to `target`.
    Symlink { link: PathBuf, target: PathBuf },
    /// Remove a file.
    RemoveFile(PathBuf),
    /// Remove a folder and everything in it.
    RemoveDir(PathBuf),
    /// Run a program, which must exit with status 0.
    Command {
        program: PathBuf,
        args: Vec<OsString>,
    },
    /// Wait until launchd no longer has this service loaded. `launchctl
    /// bootout` returns before launchd lets the service go, and a
    /// `bootstrap` before then fails with error 5.
    AwaitUnloaded(String),
}

impl Step {
    /// Runs `program` with `args`.
    pub fn command<A: AsRef<OsStr>>(
        program: impl Into<PathBuf>,
        args: impl IntoIterator<Item = A>,
    ) -> Self {
        Self::Command {
            program: program.into(),
            args: args
                .into_iter()
                .map(|arg| arg.as_ref().to_owned())
                .collect(),
        }
    }

    /// Does the step.
    pub fn execute(&self) -> Result<(), String> {
        let io = |result: std::io::Result<()>| result.map_err(|error| error.to_string());
        match self {
            Self::CreateDir(path) => io(std::fs::create_dir_all(path)),
            Self::Copy { from, to } => io(std::fs::copy(from, to).map(drop)),
            Self::Write { path, contents } => io(std::fs::write(path, contents)),
            Self::SetMode { path, mode } => io(std::fs::set_permissions(
                path,
                std::fs::Permissions::from_mode(*mode),
            )),
            Self::Symlink { link, target } => io(std::os::unix::fs::symlink(target, link)),
            Self::RemoveFile(path) => io(std::fs::remove_file(path)),
            Self::RemoveDir(path) => io(std::fs::remove_dir_all(path)),
            Self::Command { program, args } => {
                let status = Command::new(program)
                    .args(args)
                    .status()
                    .map_err(|error| format!("cannot run it: {error}"))?;
                if status.success() {
                    Ok(())
                } else {
                    Err(format!("it ended with {status}"))
                }
            }
            Self::AwaitUnloaded(service) => await_unloaded(
                service,
                UNLOAD_PAUSES,
                UNLOAD_PAUSE,
                || is_loaded(service),
                std::thread::sleep,
            ),
        }
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CreateDir(path) => write!(f, "mkdir -p {}", shown(path.as_os_str())),
            Self::Copy { from, to } => {
                write!(
                    f,
                    "cp {} {}",
                    shown(from.as_os_str()),
                    shown(to.as_os_str())
                )
            }
            Self::Write { path, .. } => write!(f, "write {}", shown(path.as_os_str())),
            Self::SetMode { path, mode } => {
                write!(f, "chmod {mode:o} {}", shown(path.as_os_str()))
            }
            Self::Symlink { link, target } => write!(
                f,
                "ln -s {} {}",
                shown(target.as_os_str()),
                shown(link.as_os_str())
            ),
            Self::RemoveFile(path) => write!(f, "rm {}", shown(path.as_os_str())),
            Self::RemoveDir(path) => write!(f, "rm -r {}", shown(path.as_os_str())),
            Self::Command { program, args } => {
                write!(f, "{}", shown(program.as_os_str()))?;
                args.iter().try_for_each(|arg| write!(f, " {}", shown(arg)))
            }
            Self::AwaitUnloaded(service) => write!(f, "wait until launchd lets {service} go"),
        }
    }
}

/// `text` as a shell would need it: in single quotes if it holds a space.
fn shown(text: &OsStr) -> String {
    let text = text.to_string_lossy();
    if text.contains(char::is_whitespace) {
        format!("'{text}'")
    } else {
        text.into_owned()
    }
}

/// Runs `steps` in order, printing each first. Stops at the first that
/// fails, with an error naming it.
pub fn execute(steps: &[Step]) -> Result<(), String> {
    steps.iter().try_for_each(|step| {
        println!("{step}");
        step.execute()
            .map_err(|error| format!("`{step}` failed: {error}"))
    })
}

/// `cargo build` of the release binary, with the committed `Cargo.lock`.
pub fn build_step(cargo: &Path) -> Step {
    Step::command(
        cargo,
        ["build", "--release", "--locked", "--package", EXECUTABLE],
    )
}

/// What `bundle` does once the binary is built: assemble the app around
/// `binary` at `bundle` (replacing one that `exists` there), with the sudo
/// helper `askpass` in its resources, mode 755, sign it ad hoc, and verify
/// the signature, which covers the helper too.
pub fn bundle_steps(binary: &Path, askpass: &Path, bundle: &Path, exists: bool) -> Vec<Step> {
    let mut steps = Vec::new();
    if exists {
        steps.push(Step::RemoveDir(bundle.to_path_buf()));
    }
    steps.push(Step::CreateDir(bundle.join("Contents/MacOS")));
    steps.push(Step::Write {
        path: bundle.join("Contents/Info.plist"),
        contents: xml(&info_plist()),
    });
    steps.push(Step::Copy {
        from: binary.to_path_buf(),
        to: binary_in(bundle),
    });
    steps.push(Step::CreateDir(bundle.join("Contents/Resources")));
    steps.push(Step::Copy {
        from: askpass.to_path_buf(),
        to: askpass_in(bundle),
    });
    steps.push(Step::SetMode {
        path: askpass_in(bundle),
        mode: 0o755,
    });
    steps.push(Step::command(
        CODESIGN,
        [
            OsStr::new("--force"),
            OsStr::new("--sign"),
            OsStr::new("-"),
            bundle.as_os_str(),
        ],
    ));
    steps.push(verify_step(bundle));
    steps
}

/// Verifies the signature of the bundle at `bundle`, which covers every file
/// in it.
pub fn verify_step(bundle: &Path) -> Step {
    Step::command(
        CODESIGN,
        [
            OsStr::new("--verify"),
            OsStr::new("--strict"),
            bundle.as_os_str(),
        ],
    )
}

/// What an earlier `dmg` left behind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Leftover {
    pub stage: bool,
    pub image: bool,
}

/// What `dmg` does once the bundle at `bundle` is made: stage a copy of it,
/// which keeps its signature, and a link to the Applications folder, in
/// `stage`, and make the disk image at `image` from them, replacing what an
/// earlier run `left`.
pub fn dmg_steps(bundle: &Path, stage: &Path, image: &Path, left: Leftover) -> Vec<Step> {
    let mut steps = Vec::new();
    if left.stage {
        steps.push(Step::RemoveDir(stage.to_path_buf()));
    }
    if left.image {
        steps.push(Step::RemoveFile(image.to_path_buf()));
    }
    steps.extend([
        Step::CreateDir(stage.to_path_buf()),
        Step::command(
            DITTO,
            [bundle.to_path_buf(), stage.join(format!("{APP_NAME}.app"))],
        ),
        Step::Symlink {
            link: stage.join("Applications"),
            target: PathBuf::from(APPLICATIONS),
        },
        Step::command(
            DISKUTIL,
            [
                OsStr::new("image"),
                OsStr::new("create"),
                OsStr::new("from"),
                OsStr::new("--format"),
                OsStr::new(IMAGE_FORMAT),
                OsStr::new("--volumeName"),
                OsStr::new(APP_NAME),
                stage.as_os_str(),
                image.as_os_str(),
            ],
        ),
    ]);
    steps
}

/// Attaches the disk image at `image` read-only, hidden from Finder, at
/// `mount_point`, which must not be there yet; runs `check` on the mounted
/// volume; and ejects it whatever the check found. The error is the check's,
/// the eject's, or both.
pub fn mounted<T>(
    image: &Path,
    mount_point: &Path,
    check: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    if mount_point.symlink_metadata().is_ok() {
        let shown = shown(mount_point.as_os_str());
        return Err(format!(
            "{shown} is there already: if a check that did not end left an image mounted \
             there, eject it with `{DISKUTIL} eject {shown}`, else remove it"
        ));
    }
    execute(&[Step::command(
        DISKUTIL,
        [
            OsStr::new("image"),
            OsStr::new("attach"),
            OsStr::new("--readOnly"),
            OsStr::new("--nobrowse"),
            OsStr::new("--mountPoint"),
            mount_point.as_os_str(),
            image.as_os_str(),
        ],
    )])?;
    let checked = check(mount_point);
    let ejected = execute(&[Step::command(
        DISKUTIL,
        [OsStr::new("eject"), mount_point.as_os_str()],
    )]);
    match (checked, ejected) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(eject)) => Err(format!("{error}; then {eject}")),
    }
}

/// Checks the disk image mounted at `volume`: it holds the app and a link to
/// the Applications folder, nothing else; the app's `Info.plist` is this
/// version's; and the app's signature verifies.
pub fn check_volume(volume: &Path) -> Result<(), String> {
    let app = format!("{APP_NAME}.app");
    let mut names = std::fs::read_dir(volume)
        .and_then(|entries| {
            entries
                .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(|error| format!("cannot list {}: {error}", volume.display()))?;
    names.sort();
    if names != ["Applications", app.as_str()] {
        return Err(format!(
            "the image holds {names:?}, not [\"Applications\", \"{app}\"]"
        ));
    }
    let link = volume.join("Applications");
    match std::fs::read_link(&link) {
        Ok(target) if target == Path::new(APPLICATIONS) => {}
        Ok(target) => {
            return Err(format!(
                "{} links to {}, not {APPLICATIONS}",
                link.display(),
                target.display()
            ));
        }
        Err(error) => return Err(format!("{} is no link: {error}", link.display())),
    }
    let info = volume.join(&app).join("Contents/Info.plist");
    let found =
        std::fs::read(&info).map_err(|error| format!("cannot read {}: {error}", info.display()))?;
    if found != xml(&info_plist()) {
        return Err(format!(
            "{} is not the Info.plist of version {VERSION}",
            info.display()
        ));
    }
    execute(&[verify_step(&volume.join(&app))])
}

/// What is installed, and whether launchd has the agent loaded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Installed {
    pub app: bool,
    pub agent: bool,
    pub loaded: bool,
}

/// launchd's domain for the user's GUI session.
pub fn domain(uid: u32) -> String {
    format!("gui/{uid}")
}

/// launchd's name for the agent.
pub fn service(uid: u32) -> String {
    format!("gui/{uid}/{BUNDLE_ID}")
}

/// Stops the agent and waits until launchd has let it go.
fn stop(uid: u32) -> [Step; 2] {
    [
        Step::command(LAUNCHCTL, ["bootout".to_owned(), service(uid)]),
        Step::AwaitUnloaded(service(uid)),
    ]
}

/// How often [`Step::AwaitUnloaded`] asks launchd.
pub const UNLOAD_PAUSE: Duration = Duration::from_millis(100);

/// How many pauses [`Step::AwaitUnloaded`] waits through: 30 s, which is
/// launchd's own 20 s `ExitTimeOut` (after which it kills the app) and some
/// to spare.
pub const UNLOAD_PAUSES: u32 = 300;

/// Asks `loaded` until it says no, calling `sleep` with `pause` between
/// asks, at most `pauses` times. The error names `service`.
pub fn await_unloaded(
    service: &str,
    pauses: u32,
    pause: Duration,
    mut loaded: impl FnMut() -> Result<bool, String>,
    mut sleep: impl FnMut(Duration),
) -> Result<(), String> {
    let mut paused = 0;
    while loaded()? {
        if paused == pauses {
            return Err(format!(
                "launchd still has {service} loaded {} s after `bootout`",
                (pause * pauses).as_secs()
            ));
        }
        sleep(pause);
        paused += 1;
    }
    Ok(())
}

/// What `install` does once the bundle is built: stop the agent if it is
/// loaded, replace the app, write the agent, and load it, which starts the
/// app.
pub fn install_steps(paths: &Paths, installed: Installed, uid: u32) -> Vec<Step> {
    let mut steps = Vec::new();
    if installed.loaded {
        steps.extend(stop(uid));
    }
    if installed.app {
        steps.push(Step::RemoveDir(paths.app()));
    }
    let agent = paths.agent();
    steps.extend([
        Step::CreateDir(paths.home.join("Applications")),
        Step::command(DITTO, [paths.bundle(), paths.app()]),
        Step::CreateDir(
            agent
                .parent()
                .expect("the agent is in a folder")
                .to_path_buf(),
        ),
        Step::Write {
            path: agent.clone(),
            contents: xml(&agent_plist(paths)),
        },
        Step::command(
            LAUNCHCTL,
            [
                OsString::from("bootstrap"),
                OsString::from(domain(uid)),
                agent.into_os_string(),
            ],
        ),
    ]);
    steps
}

/// What `uninstall` does: stop the agent if it is loaded, and remove the
/// agent and the app, passing over whatever is already gone.
pub fn uninstall_steps(paths: &Paths, installed: Installed, uid: u32) -> Vec<Step> {
    let mut steps = Vec::new();
    if installed.loaded {
        steps.extend(stop(uid));
    }
    if installed.agent {
        steps.push(Step::RemoveFile(paths.agent()));
    }
    if installed.app {
        steps.push(Step::RemoveDir(paths.app()));
    }
    steps
}

/// What is installed now, and whether the agent is loaded.
pub fn probe(paths: &Paths, uid: u32) -> Result<Installed, String> {
    let there = |path: PathBuf| path.symlink_metadata().is_ok();
    Ok(Installed {
        app: there(paths.app()),
        agent: there(paths.agent()),
        loaded: is_loaded(&service(uid))?,
    })
}

/// Whether launchd has the agent loaded, from `launchctl print`'s status.
fn is_loaded(service: &str) -> Result<bool, String> {
    let status = Command::new(LAUNCHCTL)
        .args(["print", service])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| format!("cannot run {LAUNCHCTL}: {error}"))?;
    loaded_from(status.code()).ok_or_else(|| {
        format!(
            "`{LAUNCHCTL} print {service}` ended with {status}, not 0 (loaded) or \
             {LAUNCHCTL_NOT_FOUND} (not loaded)"
        )
    })
}

/// Whether `launchctl print` exiting with `code` means loaded, if it says.
pub fn loaded_from(code: Option<i32>) -> Option<bool> {
    match code {
        Some(0) => Some(true),
        Some(LAUNCHCTL_NOT_FOUND) => Some(false),
        _ => None,
    }
}

/// The user's id, from `id -u`.
pub fn uid() -> Result<u32, String> {
    let output = Command::new(ID)
        .arg("-u")
        .stderr(Stdio::inherit())
        .output()
        .map_err(|error| format!("cannot run {ID}: {error}"))?;
    if !output.status.success() {
        return Err(format!("`{ID} -u` ended with {}", output.status));
    }
    parse_uid(&output.stdout)
}

/// The user id that `id -u` printed.
pub fn parse_uid(stdout: &[u8]) -> Result<u32, String> {
    std::str::from_utf8(stdout)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .ok_or_else(|| {
            format!(
                "`{ID} -u` printed {:?}, not a user id",
                String::from_utf8_lossy(stdout)
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> Paths {
        Paths {
            workspace: PathBuf::from("/w"),
            target: PathBuf::from("/w/target"),
            home: PathBuf::from("/Users/u"),
        }
    }

    fn args(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    fn parsed(bytes: &[u8]) -> Dictionary {
        Value::from_reader_xml(bytes)
            .expect("the plist parses")
            .into_dictionary()
            .expect("a dictionary")
    }

    fn string<'a>(dict: &'a Dictionary, key: &str) -> &'a str {
        dict.get(key)
            .and_then(Value::as_string)
            .unwrap_or_else(|| panic!("no string {key}"))
    }

    fn boolean(dict: &Dictionary, key: &str) -> bool {
        dict.get(key)
            .and_then(Value::as_boolean)
            .unwrap_or_else(|| panic!("no boolean {key}"))
    }

    #[test]
    fn each_task_parses() {
        assert_eq!(parse(&args(&["bundle"])), Ok(Task::Bundle));
        assert_eq!(parse(&args(&["dmg"])), Ok(Task::Dmg { tag: None }));
        assert_eq!(
            parse(&args(&["dmg", "--tag", "v0.2.0"])),
            Ok(Task::Dmg {
                tag: Some("v0.2.0".to_owned())
            })
        );
        assert_eq!(parse(&args(&["install"])), Ok(Task::Install));
        assert_eq!(parse(&args(&["uninstall"])), Ok(Task::Uninstall));
        assert_eq!(parse(&args(&["help"])), Ok(Task::Help));
        assert_eq!(parse(&args(&["--help"])), Ok(Task::Help));
    }

    #[test]
    fn a_bad_command_line_is_named() {
        assert_eq!(parse(&args(&[])), Err("no task given".to_owned()));
        assert_eq!(
            parse(&args(&["deploy"])),
            Err("unknown task `deploy`".to_owned())
        );
        assert_eq!(
            parse(&args(&["install", "now"])),
            Err("unexpected argument `now`".to_owned())
        );
        assert_eq!(
            parse(&args(&["dmg", "--tag"])),
            Err("`--tag` needs a tag, such as v0.2.0".to_owned())
        );
        assert_eq!(
            parse(&args(&["dmg", "--sign"])),
            Err("unexpected argument `--sign`".to_owned())
        );
        assert_eq!(
            parse(&args(&["dmg", "--tag", "v0.2.0", "now"])),
            Err("unexpected argument `now`".to_owned())
        );
        assert_eq!(
            parse(&args(&["bundle", "--tag", "v0.2.0"])),
            Err("unexpected argument `--tag`".to_owned())
        );
    }

    #[test]
    fn usage_names_each_task() {
        for task in ["bundle", "dmg [--tag TAG]", "install", "uninstall", "help"] {
            assert!(USAGE.contains(task), "usage lacks {task}");
        }
    }

    #[test]
    fn a_release_tag_is_v_and_the_version() {
        assert_eq!(check_tag("v0.2.0", "0.2.0"), Ok(()));
        assert_eq!(
            check_tag("v0.3.0", "0.2.0"),
            Err(
                "the tag is v0.3.0, but [workspace.package] version in Cargo.toml is 0.2.0: \
                 set the version to 0.3.0, or tag v0.2.0"
                    .to_owned()
            )
        );
        assert_eq!(
            check_tag("0.2.0", "0.2.0"),
            Err(
                "the tag is 0.2.0, which does not start with v: a release's tag is v and \
                 [workspace.package] version in Cargo.toml, v0.2.0"
                    .to_owned()
            )
        );
        assert!(check_tag("v0.2.0-rc.1", "0.2.0").is_err());
        assert!(check_tag("V0.2.0", "0.2.0").is_err());
    }

    #[test]
    fn an_image_is_named_for_its_version_and_architecture() {
        assert_eq!(arch_name("aarch64"), Ok("arm64"));
        assert_eq!(arch_name("x86_64"), Ok("x86_64"));
        assert_eq!(
            arch_name("powerpc"),
            Err("no disk image for the architecture powerpc: Macs are arm64 or x86_64".to_owned())
        );
        assert_eq!(image_name("0.2.0", "arm64"), "Brew-Manager-0.2.0-arm64.dmg");
        let paths = paths();
        assert_eq!(
            paths.image("arm64"),
            PathBuf::from(format!("/w/target/dmg/Brew-Manager-{VERSION}-arm64.dmg"))
        );
        assert_eq!(paths.stage(), Path::new("/w/target/dmg/stage"));
        assert_eq!(paths.mount_point(), Path::new("/w/target/dmg/mount"));
    }

    /// The steps that stage the bundle and make the image, after any
    /// removals.
    fn imaging(stage: &Path, image: &Path) -> Vec<Step> {
        vec![
            Step::CreateDir(stage.to_path_buf()),
            Step::command(
                DITTO,
                [
                    "/w/target/bundle/Brew Manager.app",
                    "/w/target/dmg/stage/Brew Manager.app",
                ],
            ),
            Step::Symlink {
                link: PathBuf::from("/w/target/dmg/stage/Applications"),
                target: PathBuf::from("/Applications"),
            },
            Step::command(
                DISKUTIL,
                [
                    OsStr::new("image"),
                    "create".as_ref(),
                    "from".as_ref(),
                    "--format".as_ref(),
                    "ULFO".as_ref(),
                    "--volumeName".as_ref(),
                    "Brew Manager".as_ref(),
                    stage.as_os_str(),
                    image.as_os_str(),
                ],
            ),
        ]
    }

    #[test]
    fn an_image_is_made_from_a_staged_copy_and_a_link() {
        let paths = paths();
        let (stage, image) = (paths.stage(), paths.image("arm64"));
        assert_eq!(
            dmg_steps(&paths.bundle(), &stage, &image, Leftover::default()),
            imaging(&stage, &image)
        );
        let shown: Vec<_> = imaging(&stage, &image)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            shown[1..],
            [
                "/usr/bin/ditto '/w/target/bundle/Brew Manager.app' \
                 '/w/target/dmg/stage/Brew Manager.app'"
                    .to_owned(),
                "ln -s /Applications /w/target/dmg/stage/Applications".to_owned(),
                format!(
                    "/usr/sbin/diskutil image create from --format ULFO --volumeName \
                     'Brew Manager' /w/target/dmg/stage {}",
                    image.display()
                ),
            ]
        );
    }

    #[test]
    fn a_new_image_replaces_what_an_earlier_run_left() {
        let paths = paths();
        let (stage, image) = (paths.stage(), paths.image("arm64"));
        let mut expected = vec![
            Step::RemoveDir(stage.clone()),
            Step::RemoveFile(image.clone()),
        ];
        expected.extend(imaging(&stage, &image));
        let both = Leftover {
            stage: true,
            image: true,
        };
        assert_eq!(dmg_steps(&paths.bundle(), &stage, &image, both), expected);
        let only_image = Leftover {
            image: true,
            ..Leftover::default()
        };
        assert_eq!(
            dmg_steps(&paths.bundle(), &stage, &image, only_image),
            expected[1..]
        );
    }

    /// A folder laid out as a mounted image's top level: the app, holding
    /// only `info` as its Info.plist, and a link to the Applications folder.
    fn volume(info: &[u8]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        let contents = dir.path().join("Brew Manager.app/Contents");
        std::fs::create_dir_all(&contents).expect("the app's folders");
        std::fs::write(contents.join("Info.plist"), info).expect("Info.plist");
        std::os::unix::fs::symlink("/Applications", dir.path().join("Applications"))
            .expect("the link");
        dir
    }

    #[test]
    fn a_volume_holding_anything_else_fails_the_check() {
        let extra = volume(&xml(&info_plist()));
        std::fs::write(extra.path().join(".DS_Store"), b"").expect("an extra file");
        assert_eq!(
            check_volume(extra.path()),
            Err(
                "the image holds [\".DS_Store\", \"Applications\", \"Brew Manager.app\"], \
                 not [\"Applications\", \"Brew Manager.app\"]"
                    .to_owned()
            )
        );

        let no_app = volume(&xml(&info_plist()));
        std::fs::remove_dir_all(no_app.path().join("Brew Manager.app")).expect("remove");
        assert_eq!(
            check_volume(no_app.path()),
            Err(
                "the image holds [\"Applications\"], not [\"Applications\", \
                 \"Brew Manager.app\"]"
                    .to_owned()
            )
        );
    }

    #[test]
    fn a_volume_whose_link_is_wrong_fails_the_check() {
        let elsewhere = volume(&xml(&info_plist()));
        let link = elsewhere.path().join("Applications");
        std::fs::remove_file(&link).expect("remove the link");
        std::os::unix::fs::symlink("/Users", &link).expect("a link elsewhere");
        assert_eq!(
            check_volume(elsewhere.path()),
            Err(format!(
                "{} links to /Users, not /Applications",
                link.display()
            ))
        );

        let folder = volume(&xml(&info_plist()));
        let link = folder.path().join("Applications");
        std::fs::remove_file(&link).expect("remove the link");
        std::fs::create_dir(&link).expect("a folder in its place");
        let error = check_volume(folder.path()).expect_err("a folder is no link");
        assert!(
            error.starts_with(&format!("{} is no link: ", link.display())),
            "{error}"
        );
    }

    #[test]
    fn a_mount_point_in_the_way_fails_before_anything_attaches() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mount_point = dir.path().join("mount");
        std::fs::create_dir(&mount_point).expect("a folder in the way");
        let mut checked = false;
        let result = mounted(&dir.path().join("none.dmg"), &mount_point, |_| {
            checked = true;
            Ok(())
        });
        let shown = mount_point.display();
        assert_eq!(
            result,
            Err(format!(
                "{shown} is there already: if a check that did not end left an image \
                 mounted there, eject it with `/usr/sbin/diskutil eject {shown}`, else \
                 remove it"
            ))
        );
        assert!(!checked, "no check ran");
    }

    #[test]
    fn a_volume_with_another_versions_app_fails_the_check() {
        let other = volume(b"<plist/>");
        assert_eq!(
            check_volume(other.path()),
            Err(format!(
                "{} is not the Info.plist of version {VERSION}",
                other
                    .path()
                    .join("Brew Manager.app/Contents/Info.plist")
                    .display()
            ))
        );
    }

    #[test]
    fn paths_follow_home_and_the_target_folder() {
        let paths = Paths::new(
            Path::new("/w"),
            Path::new("/cwd"),
            None,
            Some("/Users/u".into()),
        )
        .expect("paths");
        assert_eq!(paths.target, Path::new("/w/target"));
        assert_eq!(paths.askpass(), Path::new("/w/resources/askpass"));
        assert_eq!(
            askpass_in(&paths.app()),
            Path::new("/Users/u/Applications/Brew Manager.app/Contents/Resources/askpass")
        );
        assert_eq!(
            paths.release_binary(),
            Path::new("/w/target/release/brew-manager")
        );
        assert_eq!(
            paths.bundle(),
            Path::new("/w/target/bundle/Brew Manager.app")
        );
        assert_eq!(
            paths.app(),
            Path::new("/Users/u/Applications/Brew Manager.app")
        );
        assert_eq!(
            paths.agent(),
            Path::new("/Users/u/Library/LaunchAgents/io.github.tomlin256.brew-manager.plist")
        );
        assert_eq!(
            paths.log(),
            Path::new("/Users/u/Library/Logs/brew-manager.log")
        );
        assert_eq!(
            binary_in(&paths.app()),
            Path::new("/Users/u/Applications/Brew Manager.app/Contents/MacOS/brew-manager")
        );
    }

    #[test]
    fn cargo_target_dir_moves_the_target_folder() {
        let at = |dir: &str| {
            Paths::new(
                Path::new("/w"),
                Path::new("/cwd"),
                Some(dir.into()),
                Some("/Users/u".into()),
            )
            .expect("paths")
            .target
        };
        assert_eq!(at("/elsewhere"), Path::new("/elsewhere"));
        assert_eq!(at("relative"), Path::new("/cwd/relative"));
    }

    #[test]
    fn home_must_be_set_and_absolute() {
        let with = |home: Option<&str>| {
            Paths::new(
                Path::new("/w"),
                Path::new("/cwd"),
                None,
                home.map(Into::into),
            )
        };
        assert_eq!(
            with(None),
            Err("HOME is not set; set HOME to your home folder".to_owned())
        );
        assert_eq!(
            with(Some("Users/u")),
            Err(
                "HOME is \"Users/u\", which is not an absolute path; set HOME to your home folder"
                    .to_owned()
            )
        );
    }

    #[test]
    fn paths_must_be_utf8() {
        use std::os::unix::ffi::OsStringExt;
        let home = OsString::from_vec(b"/Users/\xff".to_vec());
        let error = Paths::new(Path::new("/w"), Path::new("/cwd"), None, Some(home))
            .expect_err("not UTF-8");
        assert!(error.starts_with("HOME ("), "{error}");
        assert!(
            error.ends_with(") is not UTF-8, which a plist needs"),
            "{error}"
        );
    }

    #[test]
    fn info_plist_has_every_key() {
        let info = parsed(&xml(&info_plist()));
        assert_eq!(
            string(&info, "CFBundleIdentifier"),
            "io.github.tomlin256.brew-manager"
        );
        assert_eq!(string(&info, "CFBundleName"), "Brew Manager");
        assert_eq!(string(&info, "CFBundleExecutable"), "brew-manager");
        assert_eq!(string(&info, "CFBundlePackageType"), "APPL");
        assert_eq!(string(&info, "CFBundleInfoDictionaryVersion"), "6.0");
        assert_eq!(string(&info, "CFBundleShortVersionString"), VERSION);
        assert_eq!(string(&info, "CFBundleVersion"), VERSION);
        assert_eq!(string(&info, "LSMinimumSystemVersion"), "11.0");
        assert!(boolean(&info, "LSUIElement"));
        assert_eq!(info.len(), 9, "{info:?}");
    }

    #[test]
    fn the_app_and_this_task_share_the_workspace_version() {
        // Each manifest starts with its [package] section.
        let package = |manifest: &'static str| manifest.split("\n[").next().unwrap_or("");
        for (name, manifest) in [
            ("Cargo.toml", include_str!("../../Cargo.toml")),
            ("xtask/Cargo.toml", include_str!("../Cargo.toml")),
        ] {
            assert!(
                package(manifest).contains("\nversion.workspace = true\n"),
                "{name} does not take its version from [workspace.package]"
            );
        }
    }

    #[test]
    fn agent_plist_has_every_key() {
        let agent = parsed(&xml(&agent_plist(&paths())));
        assert_eq!(string(&agent, "Label"), "io.github.tomlin256.brew-manager");
        let program: Vec<_> = agent
            .get("ProgramArguments")
            .and_then(Value::as_array)
            .expect("ProgramArguments")
            .iter()
            .map(|arg| arg.as_string().expect("a string"))
            .collect();
        assert_eq!(
            program,
            ["/Users/u/Applications/Brew Manager.app/Contents/MacOS/brew-manager"]
        );
        assert!(boolean(&agent, "RunAtLoad"));
        let keep_alive = agent
            .get("KeepAlive")
            .and_then(Value::as_dictionary)
            .expect("KeepAlive");
        assert!(!boolean(keep_alive, "SuccessfulExit"));
        assert_eq!(keep_alive.len(), 1);
        assert_eq!(string(&agent, "ProcessType"), "Interactive");
        assert_eq!(string(&agent, "LimitLoadToSessionType"), "Aqua");
        assert_eq!(
            string(&agent, "StandardErrorPath"),
            "/Users/u/Library/Logs/brew-manager.log"
        );
        assert_eq!(agent.len(), 7, "{agent:?}");
    }

    #[test]
    fn a_bundle_is_assembled_signed_and_verified() {
        let bundle = Path::new("/w/target/bundle/Brew Manager.app");
        let steps = bundle_steps(
            Path::new("/w/target/release/brew-manager"),
            Path::new("/w/resources/askpass"),
            bundle,
            false,
        );
        assert_eq!(
            steps,
            [
                Step::CreateDir(bundle.join("Contents/MacOS")),
                Step::Write {
                    path: bundle.join("Contents/Info.plist"),
                    contents: xml(&info_plist()),
                },
                Step::Copy {
                    from: PathBuf::from("/w/target/release/brew-manager"),
                    to: bundle.join("Contents/MacOS/brew-manager"),
                },
                Step::CreateDir(bundle.join("Contents/Resources")),
                Step::Copy {
                    from: PathBuf::from("/w/resources/askpass"),
                    to: bundle.join("Contents/Resources/askpass"),
                },
                Step::SetMode {
                    path: bundle.join("Contents/Resources/askpass"),
                    mode: 0o755,
                },
                Step::command(
                    CODESIGN,
                    [
                        OsStr::new("--force"),
                        "--sign".as_ref(),
                        "-".as_ref(),
                        bundle.as_os_str()
                    ]
                ),
                Step::command(
                    CODESIGN,
                    [
                        OsStr::new("--verify"),
                        "--strict".as_ref(),
                        bundle.as_os_str()
                    ]
                ),
            ]
        );
    }

    #[test]
    fn a_new_bundle_replaces_the_old() {
        let bundle = Path::new("/w/target/bundle/Brew Manager.app");
        let steps = bundle_steps(Path::new("/b"), Path::new("/a"), bundle, true);
        assert_eq!(steps[0], Step::RemoveDir(bundle.to_path_buf()));
        assert_eq!(
            steps[1..],
            bundle_steps(Path::new("/b"), Path::new("/a"), bundle, false)
        );
    }

    #[test]
    fn the_build_is_the_locked_release_binary() {
        assert_eq!(
            build_step(Path::new("/c/cargo")).to_string(),
            "/c/cargo build --release --locked --package brew-manager"
        );
    }

    /// The steps after the bootout and the removal of the old app.
    fn installing(paths: &Paths) -> Vec<Step> {
        vec![
            Step::CreateDir(PathBuf::from("/Users/u/Applications")),
            Step::command(
                DITTO,
                [
                    "/w/target/bundle/Brew Manager.app",
                    "/Users/u/Applications/Brew Manager.app",
                ],
            ),
            Step::CreateDir(PathBuf::from("/Users/u/Library/LaunchAgents")),
            Step::Write {
                path: paths.agent(),
                contents: xml(&agent_plist(paths)),
            },
            Step::command(
                LAUNCHCTL,
                [
                    "bootstrap",
                    "gui/501",
                    "/Users/u/Library/LaunchAgents/io.github.tomlin256.brew-manager.plist",
                ],
            ),
        ]
    }

    #[test]
    fn a_first_install_copies_the_app_writes_the_agent_and_loads_it() {
        let paths = paths();
        assert_eq!(
            install_steps(&paths, Installed::default(), 501),
            installing(&paths)
        );
    }

    #[test]
    fn a_reinstall_stops_the_loaded_agent_first() {
        let paths = paths();
        let everything = Installed {
            app: true,
            agent: true,
            loaded: true,
        };
        let mut expected = vec![
            Step::command(
                LAUNCHCTL,
                ["bootout", "gui/501/io.github.tomlin256.brew-manager"],
            ),
            Step::AwaitUnloaded("gui/501/io.github.tomlin256.brew-manager".to_owned()),
            Step::RemoveDir(PathBuf::from("/Users/u/Applications/Brew Manager.app")),
        ];
        expected.extend(installing(&paths));
        assert_eq!(install_steps(&paths, everything, 501), expected);
    }

    #[test]
    fn an_uninstall_with_nothing_installed_does_nothing() {
        assert_eq!(uninstall_steps(&paths(), Installed::default(), 501), []);
    }

    #[test]
    fn an_uninstall_undoes_each_step() {
        let everything = Installed {
            app: true,
            agent: true,
            loaded: true,
        };
        assert_eq!(
            uninstall_steps(&paths(), everything, 501),
            [
                Step::command(
                    LAUNCHCTL,
                    ["bootout", "gui/501/io.github.tomlin256.brew-manager"]
                ),
                Step::AwaitUnloaded("gui/501/io.github.tomlin256.brew-manager".to_owned()),
                Step::RemoveFile(PathBuf::from(
                    "/Users/u/Library/LaunchAgents/io.github.tomlin256.brew-manager.plist"
                )),
                Step::RemoveDir(PathBuf::from("/Users/u/Applications/Brew Manager.app")),
            ]
        );
        let only_app = Installed {
            app: true,
            ..Installed::default()
        };
        assert_eq!(
            uninstall_steps(&paths(), only_app, 501),
            [Step::RemoveDir(PathBuf::from(
                "/Users/u/Applications/Brew Manager.app"
            ))]
        );
    }

    #[test]
    fn steps_read_as_shell_commands() {
        let shown: Vec<_> = uninstall_steps(
            &paths(),
            Installed {
                app: true,
                agent: true,
                loaded: true,
            },
            501,
        )
        .iter()
        .map(ToString::to_string)
        .collect();
        assert_eq!(
            shown,
            [
                "/bin/launchctl bootout gui/501/io.github.tomlin256.brew-manager",
                "wait until launchd lets gui/501/io.github.tomlin256.brew-manager go",
                "rm /Users/u/Library/LaunchAgents/io.github.tomlin256.brew-manager.plist",
                "rm -r '/Users/u/Applications/Brew Manager.app'",
            ]
        );
        assert_eq!(
            Step::Copy {
                from: PathBuf::from("/a b"),
                to: PathBuf::from("/c")
            }
            .to_string(),
            "cp '/a b' /c"
        );
        assert_eq!(
            Step::Write {
                path: PathBuf::from("/f"),
                contents: Vec::new()
            }
            .to_string(),
            "write /f"
        );
        assert_eq!(
            Step::CreateDir(PathBuf::from("/d")).to_string(),
            "mkdir -p /d"
        );
        assert_eq!(
            Step::SetMode {
                path: PathBuf::from("/a b"),
                mode: 0o755
            }
            .to_string(),
            "chmod 755 '/a b'"
        );
    }

    /// A probe that answers "loaded" `times` times, then "not loaded",
    /// counting the asks.
    fn loaded_for(times: u32, asks: &mut u32) -> impl FnMut() -> Result<bool, String> + '_ {
        move || {
            *asks += 1;
            Ok(*asks <= times)
        }
    }

    const PAUSE: Duration = Duration::from_millis(250);

    #[test]
    fn waiting_ends_once_launchd_lets_go() {
        let mut asks = 0;
        let mut slept = Vec::new();
        let result = await_unloaded("s", 4, PAUSE, loaded_for(3, &mut asks), |pause| {
            slept.push(pause);
        });
        assert_eq!(result, Ok(()));
        assert_eq!(asks, 4);
        assert_eq!(slept, [PAUSE; 3]);

        let mut asks = 0;
        let mut slept = Vec::new();
        let result = await_unloaded("s", 4, PAUSE, loaded_for(0, &mut asks), |pause| {
            slept.push(pause);
        });
        assert_eq!(result, Ok(()));
        assert_eq!((asks, slept), (1, vec![]), "not loaded at once: no pause");
    }

    #[test]
    fn waiting_gives_up_naming_the_service() {
        let mut asks = 0;
        let mut slept = Vec::new();
        let result = await_unloaded(
            "gui/501/x",
            4,
            PAUSE,
            loaded_for(u32::MAX, &mut asks),
            |pause| slept.push(pause),
        );
        assert_eq!(
            result,
            Err("launchd still has gui/501/x loaded 1 s after `bootout`".to_owned())
        );
        assert_eq!(asks, 5, "before and after each of the 4 pauses");
        assert_eq!(slept, [PAUSE; 4]);
    }

    #[test]
    fn a_failed_ask_ends_the_wait() {
        let result = await_unloaded(
            "s",
            4,
            PAUSE,
            || Err("launchctl is missing".to_owned()),
            |_| panic!("no pause after a failed ask"),
        );
        assert_eq!(result, Err("launchctl is missing".to_owned()));
    }

    #[test]
    fn the_real_wait_is_30_s() {
        assert_eq!(UNLOAD_PAUSE * UNLOAD_PAUSES, Duration::from_secs(30));
    }

    #[test]
    fn launchctl_print_says_loaded_or_not_found() {
        assert_eq!(loaded_from(Some(0)), Some(true));
        assert_eq!(loaded_from(Some(113)), Some(false));
        assert_eq!(loaded_from(Some(1)), None);
        assert_eq!(loaded_from(None), None, "ended by a signal");
    }

    #[test]
    fn the_uid_is_what_id_printed() {
        assert_eq!(parse_uid(b"501\n"), Ok(501));
        assert_eq!(
            parse_uid(b""),
            Err("`/usr/bin/id -u` printed \"\", not a user id".to_owned())
        );
        assert!(parse_uid(b"rob\n").is_err());
        assert!(parse_uid(b"-1\n").is_err());
    }

    #[test]
    fn a_failed_step_is_named() {
        let dir = tempfile::tempdir().expect("temp dir");
        let missing = dir.path().join("missing");
        let steps = [
            Step::CreateDir(dir.path().join("made")),
            Step::RemoveFile(missing.clone()),
            Step::CreateDir(dir.path().join("never")),
        ];
        let error = execute(&steps).expect_err("the removal fails");
        assert!(
            error.starts_with(&format!("`rm {}` failed: ", missing.display())),
            "{error}"
        );
        assert!(dir.path().join("made").is_dir());
        assert!(
            !dir.path().join("never").exists(),
            "it stops at the failure"
        );
    }

    #[test]
    fn file_steps_do_what_they_say() {
        let dir = tempfile::tempdir().expect("temp dir");
        let folder = dir.path().join("a/b");
        let file = folder.join("f");
        let copy = folder.join("g");
        execute(&[
            Step::CreateDir(folder.clone()),
            Step::Write {
                path: file.clone(),
                contents: b"text".to_vec(),
            },
            Step::Copy {
                from: file.clone(),
                to: copy.clone(),
            },
        ])
        .expect("the steps run");
        assert_eq!(std::fs::read(&copy).expect("the copy"), b"text");
        let mode = |path: &Path| {
            std::fs::metadata(path)
                .expect("the file")
                .permissions()
                .mode()
                & 0o7777
        };
        for set in [0o755, 0o600] {
            execute(&[Step::SetMode {
                path: copy.clone(),
                mode: set,
            }])
            .expect("the mode is set");
            assert_eq!(mode(&copy), set, "{set:o}");
        }
        let link = folder.join("Applications");
        execute(&[Step::Symlink {
            link: link.clone(),
            target: PathBuf::from("/Applications"),
        }])
        .expect("the link is made");
        assert_eq!(
            std::fs::read_link(&link).expect("a link"),
            Path::new("/Applications")
        );
        execute(&[
            Step::RemoveFile(file.clone()),
            Step::RemoveDir(dir.path().join("a")),
        ])
        .expect("the removals run");
        assert!(!dir.path().join("a").exists());
    }
}
