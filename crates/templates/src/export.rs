//! Writes a page as a template file, without its figures or anyone's answers.

use hub_core::Source;
use serde_json::Value;

use crate::Template;

/// The page to write.
#[derive(Clone, Copy, Debug)]
pub struct ExportPage<'a> {
    pub title: &'a str,
    pub kind: &'a str,
    pub source: Source,
    pub feed: Option<&'a str>,
}

/// The page as a template file's JSON. `template` is the one it was made from, if this computer has it, and
/// `sample` the made-up figures to use when that has none. The error is a sentence.
pub fn export(
    _page: ExportPage<'_>,
    _template: Option<&Template>,
    _sample: Option<Value>,
) -> Result<String, String> {
    // Step 5 contract: filled in with the format.
    Err("Exporting isn't ready yet.".into())
}
