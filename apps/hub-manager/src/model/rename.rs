//! Renaming a display. Its name is only the hub's: the display itself never shows it.

use super::*;

/// The Rename dialog.
#[derive(Debug)]
pub struct Rename {
    /// The display's id.
    pub id: String,
    pub name: Field,
}

impl Model {
    /// Whether the hub can rename a display. An older one can't, so the app doesn't offer it.
    pub fn can_rename(&self) -> bool {
        self.hub_at_least(DISPLAYS_HUB)
    }

    /// "Rename…" in a display's menu.
    pub fn open_rename(&mut self, id: &str) {
        let Some(d) = self.displays().iter().find(|d| d.id == id) else {
            return;
        };
        let mut name = Field::new(48);
        name.set(&d.name);
        let id = d.id.clone();
        self.clear_said();
        self.rename = Some(Rename { id, name });
    }

    /// Closes the dialog, and with it what was wrong with the name.
    pub fn close_rename(&mut self) {
        self.rename = None;
        self.drop_form_notice();
    }

    /// "Rename": asks the hub to. The dialog closes once it has, so a name it refuses is still there to change.
    pub fn save_rename(&mut self) -> Option<Op> {
        let rename = self.rename.as_ref()?;
        if self.busy.is_some() {
            return None;
        }
        let id = rename.id.clone();
        let Some(name) = clean_title(rename.name.trimmed()) else {
            return self.wrong(FieldId::DisplayName, NAME_A_DISPLAY);
        };
        if self.displays().iter().any(|d| d.id == id && d.name == name) {
            self.close_rename();
            return None;
        }
        self.start_asked(Busy::RenamingDisplay, Op::RenameDisplay { id, name })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{connected, display};
    use super::*;

    fn opened() -> (Model, Instant) {
        let (mut m, now) = connected(vec![]);
        let hub = m.last.as_mut().unwrap();
        hub.status.version = "0.2.0".into();
        hub.displays = vec![display("d", "Desk"), display("k", "Kitchen")];
        m.open_rename("d");
        assert_eq!(m.rename.as_ref().unwrap().name.text, "Desk");
        (m, now)
    }

    fn name(m: &mut Model, name: &str) {
        m.rename.as_mut().unwrap().name.set(name);
    }

    #[test]
    fn a_display_is_renamed_once_and_the_dialog_closes_when_the_hub_has_it() {
        let (mut m, now) = opened();
        name(&mut m, "  Study ");
        let Some(Op::RenameDisplay { id, name }) = m.save_rename() else {
            panic!("a rename")
        };
        assert_eq!((id.as_str(), name.as_str()), ("d", "Study"));
        assert!(m.rename.is_some(), "not before the hub has it");
        assert!(m.save_rename().is_none(), "one at a time");
        m.finish(Ok(Outcome::DisplayRenamed { refresh: None }), now);
        assert!(m.rename.is_none() && m.busy.is_none());
    }

    #[test]
    fn a_name_that_cant_be_used_is_said_at_the_field_and_the_same_name_isnt_sent() {
        let (mut m, _) = opened();
        name(&mut m, "  ");
        assert!(m.save_rename().is_none() && m.busy.is_none());
        assert_eq!(m.form_error().unwrap().at, Some(FieldId::DisplayName));
        m.close_rename();
        assert!(m.rename.is_none() && m.form_error().is_none());
        m.open_rename("d");
        assert!(m.save_rename().is_none() && m.busy.is_none());
        assert!(m.rename.is_none(), "nothing to change");
    }

    #[test]
    fn a_rename_that_fails_leaves_the_name_there_to_try_again() {
        let (mut m, now) = opened();
        name(&mut m, "Study");
        m.save_rename().unwrap();
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        assert_eq!(m.rename.as_ref().unwrap().name.text, "Study");
        assert!(m.notice.is_some());
        m.busy = None;
        assert!(m.save_rename().is_some());
    }

    #[test]
    fn only_a_hub_that_can_rename_is_asked_to() {
        let (mut m, _) = opened();
        assert!(m.can_rename());
        m.last.as_mut().unwrap().status.version = "0.1.1".into();
        assert!(!m.can_rename());
        m.close_rename();
        m.open_rename("gone");
        assert!(m.rename.is_none());
    }
}
