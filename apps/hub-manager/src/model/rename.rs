//! Renaming a display.

use super::*;

/// The Rename dialog.
#[derive(Debug)]
pub struct Rename {
    /// The display's id.
    #[allow(dead_code)] // Not read yet.
    pub id: String,
    pub name: Field,
}

impl Model {
    /// "Rename": asks the hub to.
    pub fn save_rename(&mut self) -> Option<Op> {
        // Not written yet: nothing opens the dialog.
        None
    }
}
