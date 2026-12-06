//! src/sandbox.rs on Windows: Landlock is Linux's, and nothing here confines a helper yet, so
//! whatever needs confining (the PS4 PKG extractor) refuses to run (docs/WINDOWS.md).

#![allow(dead_code)]

use std::path::Path;
use std::process::Command;

/// Keep this alive until the command has been spawned.
pub struct Confinement;

/// Whether this system can confine helpers: not Windows, yet.
#[cfg(test)]
pub fn available() -> bool {
    false
}

pub fn confine(_cmd: &mut Command, _writable: &[&Path]) -> Result<Confinement, String> {
    Err("helpers can't be confined on Windows yet, so the PKG extractor doesn't run".into())
}
