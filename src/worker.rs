// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! Running checks: one check as the app and `--check-once` both run it.

use crate::brew::{self, Package, Run, Timeouts};
use crate::config::{self, Config};
use std::path::Path;

/// What one check found.
#[derive(Debug)]
pub struct Outcome {
    /// The config the check read, if it could; its interval and `notify`
    /// apply from this check on.
    pub config: Option<Config>,
    /// The outdated packages, or why the check failed.
    pub result: Result<Vec<Package>, String>,
}

/// One check: reads the config at `config_file`, finds brew (`brew_override`,
/// else the config's `brew_path`, else Homebrew's standard paths), and runs
/// `brew outdated --json=v2` under `timeouts`. `started` gets the run's
/// process group as soon as brew starts, so the caller can cancel it.
pub fn check(
    config_file: &Path,
    brew_override: Option<&Path>,
    timeouts: Timeouts,
    started: impl FnOnce(brew::Group),
) -> Outcome {
    let config = match config::load(config_file) {
        Ok(config) => config,
        Err(error) => {
            return Outcome {
                config: None,
                result: Err(error),
            };
        }
    };
    let configured = brew_override.or(config.brew_path.as_deref());
    let result = brew::find(configured, &brew::standard_paths(), config_file)
        .and_then(|brew| Run::start(brew::outdated_command(&brew)))
        .and_then(|run| {
            started(run.group());
            run.wait(timeouts)
        })
        .map_err(|error| error.to_string());
    Outcome {
        config: Some(config),
        result,
    }
}
