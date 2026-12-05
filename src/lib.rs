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

pub mod brew;
pub mod config;
pub mod sys;
