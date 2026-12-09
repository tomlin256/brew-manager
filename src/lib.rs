// =============================================================================
// brew-manager — macOS menu bar status for outdated Homebrew packages
//
// Copyright (c) 2026 Rob Tomlin
//
// Licensed under the MIT License. See LICENSE file in the project root for
// full license information.
// =============================================================================

//! The parts of brew-manager that the binary, its tests and the bundle tasks
//! share. The binary (`src/main.rs`) parses the command line and runs them.

// Log lines go through `log_file::write`, which keeps the log at its path.
#![deny(clippy::print_stderr)]

pub mod alerts;
pub mod app;
pub mod brew;
pub mod config;
pub mod log_file;
pub mod menu_model;
pub mod relations;
pub mod request;
pub mod schedule;
pub mod search;
pub mod status;
pub mod sys;
pub mod watch;
pub mod window_model;
pub mod worker;
