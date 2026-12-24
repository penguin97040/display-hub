//! The imported templates kept on this computer, and reading a template file someone chose.

use std::path::Path;

use hub_templates::{Imported, Refusal, Template};

/// What was in the folder of imported templates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    pub templates: Vec<Template>,
    pub left_out: Vec<LeftOut>,
}

/// A saved template that can't be used any more. Both have been through [`hub_templates::quoted`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftOut {
    pub file: String,
    pub why: String,
}

/// Why a chosen file wasn't taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadRefusal {
    CantOpen,
    Refused(Refusal),
}

/// Reads the imported templates kept in the settings folder `dir`.
pub fn load(_dir: &Path) -> Saved {
    Saved::default()
}

/// Keeps an imported template, in place of any with its id.
pub fn save(_dir: &Path, _t: &Template) -> Result<(), String> {
    Err("keeping templates isn't ready yet".into())
}

/// Removes the imported template with this id.
pub fn remove(_dir: &Path, _id: &str) -> Result<(), String> {
    Err("removing templates isn't ready yet".into())
}

/// Reads and checks a template file.
pub fn read_file(_path: &Path) -> Result<Imported, ReadRefusal> {
    Err(ReadRefusal::CantOpen)
}
