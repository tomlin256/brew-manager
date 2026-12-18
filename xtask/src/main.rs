// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! `cargo xtask bundle | dmg | install | uninstall | cask`: the tasks that the
//! library builds as lists of steps, run against this Mac.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use xtask::{Paths, Task};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let task = match xtask::parse(&args) {
        Ok(Task::Help) => {
            print!("{}", xtask::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(task) => task,
        Err(message) => {
            eprintln!("cargo xtask: {message}\n\n{}", xtask::USAGE);
            return ExitCode::from(2);
        }
    };
    let result = Paths::from_env().and_then(|paths| match task {
        Task::Bundle => bundle(&paths),
        Task::Dmg { tag } => dmg(&paths, tag.as_deref()),
        Task::Install => install(&paths),
        Task::Uninstall => uninstall(&paths),
        Task::Cask { image, tag } => cask(&paths, &image, tag.as_deref()),
        Task::Help => Ok(()),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("cargo xtask: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Gathers the license notices, so a crate without one fails before the
/// build; builds the release binary; and assembles the signed bundle.
fn bundle(paths: &Paths) -> Result<(), String> {
    let cargo = std::env::var_os("CARGO")
        .map(PathBuf::from)
        .ok_or("CARGO is not set: run this as `cargo xtask`, which sets it")?;
    let notices = xtask::gather_notices(&cargo, &paths.workspace)?;
    xtask::execute(&[xtask::build_step(&cargo)])?;
    let binary = paths.release_binary();
    if !binary.is_file() {
        return Err(format!(
            "the build left no binary at {}; if Cargo builds elsewhere, set \
             CARGO_TARGET_DIR to its target folder",
            binary.display()
        ));
    }
    let bundle = paths.bundle();
    let exists = bundle.symlink_metadata().is_ok();
    xtask::execute(&xtask::bundle_steps(
        &binary,
        &paths.askpass(),
        &notices,
        &bundle,
        exists,
    ))?;
    println!("Bundled {}", bundle.display());
    Ok(())
}

/// Checks the tag, if given, before anything is built; bundles; makes the
/// disk image; and checks it.
fn dmg(paths: &Paths, tag: Option<&str>) -> Result<(), String> {
    if let Some(tag) = tag {
        xtask::check_tag(tag, xtask::VERSION)?;
    }
    let arch = xtask::arch_name(std::env::consts::ARCH)?;
    bundle(paths)?;
    let stage = paths.stage();
    let image = paths.image(arch);
    let left = xtask::Leftover {
        stage: stage.symlink_metadata().is_ok(),
        image: image.symlink_metadata().is_ok(),
    };
    xtask::execute(&xtask::dmg_steps(&paths.bundle(), &stage, &image, left))?;
    xtask::mounted(&image, &paths.mount_point(), xtask::check_volume)?;
    println!("Made {}", image.display());
    Ok(())
}

/// Bundles, then installs the app and its LaunchAgent and loads it.
fn install(paths: &Paths) -> Result<(), String> {
    bundle(paths)?;
    let uid = xtask::uid()?;
    let installed = xtask::probe(paths, uid)?;
    xtask::execute(&xtask::install_steps(paths, installed, uid))?;
    println!(
        "Installed {}; it runs now and at each login, and logs to {}",
        paths.app().display(),
        paths.log().display()
    );
    Ok(())
}

/// Stops the app and removes its LaunchAgent and the app.
fn uninstall(paths: &Paths) -> Result<(), String> {
    let uid = xtask::uid()?;
    let installed = xtask::probe(paths, uid)?;
    let steps = xtask::uninstall_steps(paths, installed, uid);
    if steps.is_empty() {
        println!("Nothing to uninstall");
    }
    xtask::execute(&steps)?;
    println!(
        "The config and state in ~/Library/Application Support/brew-manager/ and the \
         log {} stay",
        paths.log().display()
    );
    Ok(())
}

/// Checks the tag, if given, and the image's name, before anything is
/// written; then writes the cask with the image's SHA-256.
fn cask(paths: &Paths, image: &Path, tag: Option<&str>) -> Result<(), String> {
    if let Some(tag) = tag {
        xtask::check_tag(tag, xtask::VERSION)?;
    }
    xtask::cask::check_image_name(image, xtask::VERSION)?;
    let text = xtask::cask::cask_text(xtask::VERSION, &xtask::cask::sha256_of(image)?)?;
    let path = paths.cask();
    let folder = path.parent().ok_or("the cask has no folder")?;
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(&path, text))
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    println!("{}", path.display());
    Ok(())
}
