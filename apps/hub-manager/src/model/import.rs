//! Importing a template file, the imported templates kept on this computer, and exporting a page as one.

use hub_templates::Imported;

use super::*;
use crate::templates_store::{ReadRefusal, Saved};

/// Where importing a template file has got to, in the New page dialog.
// Step 5 contract: removed by the lane that fills this in.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub enum ImportStep {
    /// The file can't be used. `file` is its name, already through [`hub_templates::quoted`].
    Refused { file: String, why: ReadRefusal },
    /// A different template with its id is kept here already: which one stays?
    Replace(Box<Imported>),
    /// Checked, and ready to add.
    Ready(Box<Imported>),
}

// Step 5 contract: removed by the lane that fills this in.
#[allow(dead_code)]
impl Model {
    /// Starts with the imported templates kept on this computer, after those that come with the app.
    pub fn with_imported(mut self, saved: Saved) -> Self {
        self.add.imported = saved.templates.iter().map(|t| t.id.clone()).collect();
        self.add.templates.extend(saved.templates);
        self.add.left_out = saved.left_out;
        self
    }

    /// "Keep mine": the file is left, and the list of templates shows again.
    pub fn keep_mine(&mut self) {
        self.add.import = None;
    }

    /// "Replace template": goes on with the file.
    pub fn replace_template(&mut self) {
        self.add.import = match self.add.import.take() {
            Some(ImportStep::Replace(t)) => Some(ImportStep::Ready(t)),
            other => other,
        };
    }

    /// "Next feed": the next feed's steps show. After the last one there is
    /// nothing left to show.
    // Step 5 contract: removed by the lane that fills this in.
    #[allow(dead_code)]
    pub fn next_feed(&mut self) {
        if !self.add.feed.is_empty() {
            self.add.feed.remove(0);
        }
    }

    /// Asks before removing an imported template.
    pub fn ask_remove_template(&mut self, id: &str) {
        if !self.is_imported(id) {
            return;
        }
        if let Some(t) = self.add.templates.iter().find(|t| t.id == id) {
            self.confirm = Some(Confirm::RemoveTemplate {
                id: t.id.clone(),
                name: t.name.clone(),
            });
        }
    }

    /// Whether this template was imported, rather than coming with the app.
    pub fn is_imported(&self, id: &str) -> bool {
        self.add.imported.iter().any(|i| i == id)
    }

    /// The operation that keeps a template just used on this computer, if one is waiting.
    pub fn save_template_due(&mut self) -> Option<Op> {
        None
    }

    /// The page with this id as a template file.
    pub fn export_json(&self, _page: &str) -> Result<String, Guidance> {
        Err(Guidance {
            tone: Tone::Problem,
            title: "The page can't be exported".into(),
            detail: "Exporting isn't ready yet.".into(),
            next: Next::None,
        })
    }
}
