//! The pure half of shuck: log parsing, distillation, action pins, rendering.
//!
//! Text and structs in, text and structs out: no network and no clock. Only
//! [`files`] touches the file system, and only [`pins::workflow_files`] and
//! [`pins::repository`] read a checkout through it. A port of the Go packages
//! of the same names.

pub mod action;
pub mod classify;
pub mod distil;
pub mod files;
pub mod flags;
pub mod golang;
pub mod jsonout;
pub mod logs;
pub mod model;
pub mod names;
mod num;
pub mod pins;
pub mod plain;
pub mod render;
pub mod security;
pub mod semver;

/// The crate's one error: a message, already worded for the person reading it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    /// An error saying `message`.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self(message)
    }
}
