//! Reads a template file someone was given, which nothing about is trusted.

use crate::Template;

/// A template read from a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Imported {
    /// Its `setup` is always `None`: a command from someone else's file is never shown or kept.
    pub template: Template,
    /// The file had a `setup`, which was left out.
    pub had_setup: bool,
}

/// Why a file can't be used. Any text from the file has been through [`quoted`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    TooBig {
        bytes: u64,
    },
    NotATemplate,
    /// Its `format` is newer than [`crate::FORMAT`].
    NewerFormat,
    /// It has hidden characters: where, and which.
    Hidden(String),
    /// Its id is a built-in template's.
    BuiltInId(String),
    TooManyPages(usize),
    /// A page's kind isn't one this app knows.
    UnknownKind(String),
    /// Any other mistake, in words for its maker.
    Mistake(String),
}

/// Reads and checks a template file.
pub fn import(_bytes: &[u8]) -> Result<Imported, Refusal> {
    // Step 5 contract: filled in with the format.
    Err(Refusal::Mistake("importing isn't ready yet".into()))
}

/// Text from a file that may be hostile, cleaned to be shown as plain text and cut to `max` characters.
pub fn quoted(text: &str, max: usize) -> String {
    // Step 5 contract: filled in with the format. Until then only plain ASCII gets through.
    text.chars()
        .take(max)
        .map(|c| if c == ' ' || c.is_ascii_graphic() { c } else { '?' })
        .collect()
}
