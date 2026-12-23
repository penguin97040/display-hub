//! Editing a page: what the editor on Pages holds, how it keeps in step with the hub, and what saving
//! it sends.
//!
//! The hub's page can change while it is being edited: from another computer, or by a save of its own.
//! So the editor holds a page in four units (the title, the source, the template's answers and the
//! typed-in content), each compared on its own with what the hub last said. [`EditPage`] has the rule.

use std::time::Instant;

use hub_core::api::{NewPage, PageChange, PageContentInput, PageView};
use hub_core::model::{clean_title, Settings, StoredContent};
use hub_core::Source;
use hub_protocol::limits::MAX_TITLE_LEN;
use hub_protocol::{DataQuality, Timestamp};
use hub_templates::Template;

use super::{Busy, Confirm, Model, Op, Refresh, Section};
use crate::field::{refill, Field, FieldId};
use crate::forms::{ContentEdit, FormError, TemplateForm};
use crate::guidance::{Guidance, Next, Tone};

/// How the editor's boxes read, to tell what was changed. Spaces round the words don't count.
#[derive(Clone, Debug, PartialEq)]
struct EditState {
    title: String,
    source: Source,
    answers: Option<Settings>,
    texts: Vec<String>,
}

/// The parts of a page that are edited, saved and kept in step on their own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Units {
    title: bool,
    source: bool,
    answers: bool,
    content: bool,
}

impl Units {
    fn any(self) -> bool {
        self.title || self.source || self.answers || self.content
    }

    fn both(self, other: Units) -> Units {
        self.with(other, |a, b| a && b)
    }

    fn or(self, other: Units) -> Units {
        self.with(other, |a, b| a || b)
    }

    fn but_not(self, other: Units) -> Units {
        self.with(other, |a, b| a && !b)
    }

    fn with(self, other: Units, f: fn(bool, bool) -> bool) -> Units {
        Units {
            title: f(self.title, other.title),
            source: f(self.source, other.source),
            answers: f(self.answers, other.answers),
            content: f(self.content, other.content),
        }
    }
}

impl EditState {
    /// The units that read differently.
    fn differs(&self, other: &EditState) -> Units {
        Units {
            title: self.title != other.title,
            source: self.source != other.source,
            answers: self.answers != other.answers,
            content: self.texts != other.texts,
        }
    }
}

/// The units in which two pages differ. Of the content, only what someone typed in counts.
fn page_differs(a: &PageView, b: &PageView) -> Units {
    let settings = |p: &PageView| p.settings.clone().unwrap_or_default();
    Units {
        title: a.title != b.title,
        source: a.source != b.source,
        answers: settings(a) != settings(b),
        content: typed_in(a) != typed_in(b),
    }
}

const ALL: Units = Units {
    title: true,
    source: true,
    answers: true,
    content: true,
};

/// A save: one under way, or one that failed.
#[derive(Clone, Debug, PartialEq)]
pub struct Saving {
    pub id: String,
    /// The page's title before it, to name it if the save fails.
    title: String,
    /// What the editor held.
    sent: EditState,
    /// The units that went.
    units: Units,
    /// The page as the hub has it once this works.
    page: PageView,
}

impl Saving {
    /// The units it sets on the hub. A new source also decides the content, as the hub drops what came
    /// from the old one.
    fn sets(&self) -> Units {
        Units {
            content: self.units.content || self.units.source,
            ..self.units
        }
    }

    /// The units that read differently now from when it was sent. Content that its new source took away
    /// is wanted again once another source is chosen.
    fn typed_since(&self, now: &EditState) -> Units {
        let mut since = now.differs(&self.sent);
        since.content |= self.units.source && (since.source || since.answers);
        since
    }
}

/// A page being edited.
///
/// Three things are kept about the hub, each the only record of what it says. `base` is the page as
/// the hub last had it. `shown` is how the boxes read when they were filled from that, as what is
/// typed can't always be compared with what is stored (a reset time reads as "2 h" and then "1 h
/// 59 min"). `failed` is every save since then whose outcome isn't known: a lost answer looks just
/// like a lost request, so the hub may have what any of them sent, or none of it.
///
/// A unit is changed when its boxes differ from `shown`, or when a failed save sent it: it is then
/// **unsettled**, as there is nothing sure to compare it with. Saving sends every changed unit, and an
/// unsettled one whatever it says, even what `base` has: sending the hub what it already has does no
/// harm, and leaving it out could leave the failed save's words there.
///
/// The next refresh settles everything, unit by unit. With One as the base, Four sent by a save that
/// failed, and *typed* what is in the box now:
///
/// | the hub has | typed | then |
/// | --- | --- | --- |
/// | Four: it got there | Four | as after a good save: in step |
/// | Four | One, or anything else | kept, and changed, compared with Four |
/// | One: it didn't | One | in step |
/// | One | Four, or anything else | kept, and changed, compared with One |
/// | Two: neither | anything but Two | kept, and changed, and another computer did that |
///
/// So `base` becomes the hub's page, and what is typed is kept even where it equals the old base: it
/// may have been typed to put that back. The four units, and a save of several:
///
/// - **Title, source and content** go by the table. A save sends the page's title, source and settings
///   together and then its content, so the first can get there without the second: the title is then in
///   step while the content is still changed, which falls out of settling each unit alone.
/// - **A source** takes the content with it: the hub drops what came from the old source. So once a
///   source is unsettled the content may be gone, and it is sent too if it is to be typed in; and the
///   hub having no content after a source sent from here is no other computer's doing.
/// - **A template's answers** decide the source and often the title, so one change to them can send
///   three units. All three are unsettled if it fails, and saving the old answers again sends the old
///   title and source with them. Neither has a box of its own then, so once settled they follow the hub.
///
/// A good save is the first row of the table without the wait: `base` becomes the page it made, and
/// only what was typed since is a change. A unit that isn't changed follows the hub, and one that is
/// changed and moves on the hub, to something no save from here sent, was changed elsewhere.
#[derive(Clone, Debug)]
pub struct EditPage {
    base: PageView,
    shown: EditState,
    failed: Vec<Saving>,
    /// The units another computer changed under changes here: saving replaces what it did.
    elsewhere: Units,
    /// The last save failed, and there are still changes to save.
    not_saved: bool,
    pub id: String,
    /// The settings form of the template the page was made from, when the app has that.
    pub form: Option<TemplateForm>,
    pub title: Field,
    /// Where the content comes from, for a page with no settings form to say.
    pub source: Source,
    /// An editor for typed-in content, for the four shapes.
    pub content: Option<ContentEdit>,
    /// What the last save found wrong with what was entered.
    pub error: Option<FormError>,
}

/// The content someone typed in, which is all of it that the editor holds: a helper's isn't edited.
/// `None` where there is nothing in it.
fn typed_in(p: &PageView) -> Option<(Option<&serde_json::Value>, Option<&str>)> {
    p.content
        .as_ref()
        .filter(|c| c.quality == DataQuality::Manual)
        .map(|c| (c.data.as_ref(), c.note.as_deref()))
        .filter(|(data, note)| data.is_some() || note.is_some())
}

impl EditPage {
    fn open(p: &PageView, template: Option<Template>, hub_now: Option<Timestamp>) -> Self {
        let form = template.map(|t| TemplateForm::new(t, Some(&p.settings.clone().unwrap_or_default())));
        let mut title = Field::new(MAX_TITLE_LEN * 4);
        title.set(&p.title);
        let mut edit = Self {
            shown: EditState {
                title: String::new(),
                source: p.source,
                answers: None,
                texts: Vec::new(),
            },
            failed: Vec::new(),
            elsewhere: Units::default(),
            not_saved: false,
            content: ContentEdit::for_page(p, hub_now),
            error: None,
            id: p.id.clone(),
            form,
            title,
            source: p.source,
            base: p.clone(),
        };
        edit.shown = edit.state();
        edit
    }

    fn state(&self) -> EditState {
        EditState {
            title: self.title.trimmed().to_string(),
            source: self.source,
            answers: self.form.as_ref().map(TemplateForm::answers),
            texts: self.content.as_ref().map(ContentEdit::texts).unwrap_or_default(),
        }
    }

    pub fn kind(&self) -> &str {
        &self.base.kind
    }

    pub fn feed(&self) -> Option<&str> {
        self.base.feed.as_deref()
    }

    /// The template the page was made from, if it has one.
    pub fn template_id(&self) -> Option<&str> {
        self.base.template.as_deref()
    }

    /// Whether the hub's page is the one this was opened on. An id can be used again once its page is
    /// removed, and a page never changes any of these.
    fn is_for(&self, hub: &PageView) -> bool {
        let made_as = |p: &PageView| (p.kind.clone(), p.feed.clone(), p.template.clone());
        self.id == hub.id && made_as(&self.base) == made_as(hub)
    }

    /// The units a failed save sent, and the content if that save's source may have taken it away.
    fn unsettled(&self) -> Units {
        let sent = self
            .failed
            .iter()
            .fold(Units::default(), |all, s| all.or(s.units));
        Units {
            content: sent.content || (sent.source && self.effective_source() == Source::Manual),
            ..sent
        }
    }

    /// The units that aren't as the hub has them, whether or not the content's boxes show.
    fn touched(&self) -> Units {
        let differs = self.state().differs(&self.shown);
        // The answers say these for a page with a form.
        let differs = Units {
            title: differs.title && self.has_title_box(),
            source: differs.source && self.form.is_none(),
            ..differs
        };
        differs.or(self.unsettled())
    }

    /// The units that saving is for.
    fn changed(&self) -> Units {
        let touched = self.touched();
        Units {
            // Its boxes don't show, and it isn't sent, while the content comes from elsewhere.
            content: touched.content && self.effective_source() == Source::Manual,
            ..touched
        }
    }

    /// Whether saving moves the page off typed-in content: the hub then deletes what it has of that.
    fn drops_content(&self) -> bool {
        let changed = self.changed();
        (changed.source || changed.answers)
            && self.base.source == Source::Manual
            && self.effective_source() != Source::Manual
    }

    /// Whether anything here differs from what the hub has, or may.
    pub fn is_changed(&self) -> bool {
        self.changed().any()
    }

    /// Whether closing the editor would lose something: a change, or words typed into boxes that a
    /// choice since has hidden.
    pub fn holds_changes(&self) -> bool {
        self.touched().any()
    }

    /// Whether saving would replace something another computer changed meanwhile.
    pub fn changed_elsewhere(&self) -> bool {
        self.elsewhere.both(self.changed()).any() || (self.elsewhere.content && self.drops_content())
    }

    /// Whether saving deletes content that was typed in, here or on the hub, by its new source.
    pub fn deletes_typing(&self) -> bool {
        self.drops_content()
            && (typed_in(&self.base).is_some() || self.content.as_ref().is_some_and(|c| !c.is_blank()))
    }

    /// Whether a save failed, and what it was to send is still here.
    pub fn not_saved(&self) -> bool {
        self.not_saved && self.is_changed()
    }

    /// Where the content will come from once saved: the template's answers decide, when it has a form.
    pub fn effective_source(&self) -> Source {
        self.form
            .as_ref()
            .and_then(|f| f.check().ok())
            .and_then(|made| pick_page(made, &self.base))
            .map_or(self.source, |p| p.source)
    }

    /// The sources to offer for a page with no settings form.
    pub fn source_choices(&self) -> Vec<Source> {
        let mut out = vec![Source::Manual];
        if self.feed().is_some() {
            out.push(Source::Helper);
        }
        // Sample figures only exist for usage pages.
        if self.base.source == Source::Demo || usage::usage_service(&self.base).is_some() {
            out.push(Source::Demo);
        }
        out.push(Source::None);
        if !out.contains(&self.source) {
            out.push(self.source);
        }
        out
    }

    /// Whether the title is its own box. A template that asks for a title in its form has it there.
    pub fn has_title_box(&self) -> bool {
        self.form
            .as_ref()
            .is_none_or(|f| f.template.field("title").is_none())
    }

    /// Takes the page as the hub has it now. What wasn't changed here follows it, and what was stays,
    /// to be compared with it from now on.
    fn follow(&mut self, hub: &PageView, hub_now: Option<Timestamp>) {
        let mine = self.state();
        let mut landed = Units::default();
        // What the hub has that no save from here sent.
        let mut theirs = page_differs(&self.base, hub);
        for s in &self.failed {
            let same = ALL.but_not(page_differs(&s.page, hub));
            let got = same.both(s.sets());
            landed = landed.or(got.but_not(s.typed_since(&mine)));
            theirs = theirs.but_not(same);
            // Whatever another computer had done to these, that save replaced.
            self.elsewhere = self.elsewhere.but_not(got);
        }
        let kept = self.touched().but_not(landed);
        self.rebase(hub, kept, hub_now);
        if theirs.content && self.drops_content() {
            // What the new source here would delete isn't what it was when that was chosen.
            theirs.source |= self.form.is_none();
            theirs.answers |= self.form.is_some();
        }
        self.elsewhere = self.elsewhere.or(theirs).both(self.touched());
        self.not_saved &= self.is_changed();
    }

    /// The hub has taken what was sent. Anything typed since then is a change to that.
    fn saved(&mut self, done: &Saving, hub_now: Option<Timestamp>) {
        let (touched, sets) = (self.touched(), done.sets());
        let since = done.typed_since(&self.state());
        let hidden = touched.content && !sets.content && self.effective_source() != Source::Manual;
        let kept = Units {
            // Words in boxes that don't show weren't sent, and are still here.
            content: since.content || hidden,
            ..since
        };
        self.rebase(&done.page, kept, hub_now);
        self.elsewhere = self.elsewhere.but_not(sets);
        self.not_saved = false;
    }

    /// Makes this the hub's page, which settles whatever was in doubt. The units in `kept` stay as they
    /// are typed, and the others become the hub's. A box that says the same keeps its caret.
    fn rebase(&mut self, hub: &PageView, kept: Units, hub_now: Option<Timestamp>) {
        let template = self.form.as_ref().map(|f| f.template.clone());
        let fresh = Self::open(hub, template, hub_now);
        // Following another computer to a source other than typed in would take away boxes that
        // someone is typing in. The changed source is one to settle by saving or discarding.
        let hold = kept.content
            && self.effective_source() == Source::Manual
            && fresh.effective_source() != Source::Manual;
        // Only when there is something new: reset times read differently as time passes.
        let renew = page_differs(&self.base, hub).content || (self.touched().content && !kept.content);
        self.base = fresh.base;
        self.failed.clear();
        self.shown.title = fresh.shown.title;
        self.shown.source = fresh.shown.source;
        self.shown.answers = fresh.shown.answers;
        if !kept.title || !self.has_title_box() {
            refill(&mut self.title, fresh.title);
        }
        if !kept.source && !hold {
            self.source = fresh.source;
        }
        if !kept.answers && !hold {
            match (&mut self.form, fresh.form) {
                (Some(old), Some(new)) => old.take(new),
                (old, new) => *old = new,
            }
        }
        if renew {
            self.shown.texts = fresh.shown.texts;
            if !kept.content || self.state().texts == self.shown.texts {
                match (&mut self.content, fresh.content) {
                    (Some(old), Some(new)) => old.take(new),
                    (old, new) => *old = new,
                }
            }
        }
    }

    /// The hub may or may not have what was sent, until it says.
    fn save_failed(&mut self, tried: &Saving) {
        self.failed.push(tried.clone());
        self.not_saved = true;
    }

    /// Back to what the hub last had. If a failed save got there after all, the next refresh brings
    /// that, and it is still known for this editor's own doing.
    fn discard(&mut self, hub_now: Option<Timestamp>) {
        let template = self.form.as_ref().map(|f| f.template.clone());
        let mut failed = std::mem::take(&mut self.failed);
        for s in &mut failed {
            s.units = Units::default();
        }
        *self = Self::open(&self.base, template, hub_now);
        self.failed = failed;
    }

    /// Works out what saving sends, or what is wrong with it: the changed units and nothing else, so
    /// that a page renamed on another computer keeps its new name when only its text is changed here.
    /// An unsettled unit goes even where it is the same as `base`.
    fn plan(&self, hub_now: Option<Timestamp>) -> Result<Plan, FormError> {
        let (page, changed, unsettled) = (&self.base, self.changed(), self.unsettled());
        let mut change = PageChange::default();
        if changed.title {
            let typed = self.title.trimmed();
            let title = clean_title(typed).filter(|_| typed.chars().count() <= MAX_TITLE_LEN);
            change.title = Some(title.ok_or_else(bad_title)?);
        }
        let mut source = page.source;
        match self.form.as_ref().filter(|_| changed.answers) {
            Some(form) => {
                let made = form.check().map_err(|e| form.wrong(FieldId::edit_setting, e))?;
                let stored = page.settings.clone().unwrap_or_default();
                let mine = pick_page(made, page).ok_or_else(|| {
                    let at = form.only_change(&stored).map(FieldId::edit_setting);
                    FormError::new(at, KIND_CHANGE_TEXT)
                })?;
                // The title follows the settings only when they change it: a page that was renamed
                // by hand keeps its name through an edit that doesn't touch what names it.
                let before = form
                    .template
                    .make_pages(&stored)
                    .ok()
                    .and_then(|m| pick_page(m, page))
                    .map(|p| p.title);
                let retitled = self.title.trimmed() != self.shown.title;
                if !retitled && before.as_deref() != Some(mine.title.as_str()) && mine.title != page.title {
                    change.title = Some(mine.title);
                }
                change.settings =
                    Some(mine.settings.unwrap_or_default()).filter(|s| unsettled.answers || *s != stored);
                source = mine.source;
            }
            None if changed.source || changed.content => source = self.effective_source(),
            None => {}
        }
        change.source = Some(source).filter(|s| unsettled.source || *s != page.source);
        Ok(Plan {
            content: self.plan_content(source, unsettled.content, hub_now)?,
            change,
        })
    }

    fn plan_content(
        &self,
        source: Source,
        unsettled: bool,
        hub_now: Option<Timestamp>,
    ) -> Result<Option<PageContentInput>, FormError> {
        let Some(editor) = self.content.as_ref().filter(|_| source == Source::Manual) else {
            return Ok(None);
        };
        let page = &self.base;
        let kept = page.content.as_ref().filter(|_| page.source == Source::Manual);
        let stored = kept.is_some_and(|c| c.data.is_some());
        // Content is only rebuilt when something was typed (the boxes show rounded text, so
        // rebuilding an untouched page would alter it), or when the page's content now comes
        // from the editor. A page with nothing typed in yet and a blank editor stays as it is, and is
        // put back to that if a failed save may have filled it.
        if !stored && editor.is_blank() {
            return Ok(unsettled.then(PageContentInput::default));
        }
        if let Some(kept) = kept.filter(|_| editor.texts() == self.shown.texts) {
            return Ok(unsettled.then(|| PageContentInput {
                data: kept.data.clone(),
                note: kept.note.clone(),
            }));
        }
        let built = editor.build(hub_now)?;
        let unchanged = kept.is_some_and(|c| c.data == built.data && c.note == built.note);
        Ok((unsettled || !unchanged).then_some(built))
    }
}

/// What saving an edit sends.
struct Plan {
    change: PageChange,
    content: Option<PageContentInput>,
}

impl Plan {
    fn is_empty(&self) -> bool {
        !self.units().any()
    }

    fn units(&self) -> Units {
        Units {
            title: self.change.title.is_some(),
            source: self.change.source.is_some(),
            answers: self.change.settings.is_some(),
            content: self.content.is_some(),
        }
    }

    /// The page as it is once the hub has this.
    fn applied(&self, page: &PageView, hub_now: Option<Timestamp>) -> PageView {
        let mut p = page.clone();
        if let Some(title) = &self.change.title {
            p.title.clone_from(title);
        }
        if let Some(settings) = &self.change.settings {
            p.settings = Some(settings.clone());
        }
        if let Some(source) = self.change.source {
            // The hub drops what came from the old one.
            p.source = source;
            p.stale_after_seconds = source.stale_after_seconds();
            p.content = None;
        }
        if let Some(content) = &self.content {
            p.content = Some(StoredContent {
                quality: DataQuality::Manual,
                updated_at: hub_now,
                data: content.data.clone(),
                note: content.note.clone(),
            });
        }
        p
    }
}

const KIND_CHANGE_TEXT: &str =
    "These settings would change what kind of page this is, or the feed that fills it. \
     A page's kind and feed can't be changed, so remove this page and add it again from the template.";

/// The page the template's answers make for an existing page: the one of the same kind and feed.
/// Where a template makes several like it, the one with the page's title, else the first.
fn pick_page(made: Vec<NewPage>, page: &PageView) -> Option<NewPage> {
    let mut same: Vec<NewPage> = made
        .into_iter()
        .filter(|p| p.kind == page.kind && p.feed == page.feed)
        .collect();
    // New pages are numbered when a title is taken ("Temp 2"), so match the title without that too.
    let unnumbered = page
        .title
        .rsplit_once(' ')
        .filter(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        .map(|(base, _)| base);
    let at = same
        .iter()
        .position(|p| p.title == page.title)
        .or_else(|| unnumbered.and_then(|base| same.iter().position(|p| p.title == base)));
    match at {
        Some(at) => Some(same.swap_remove(at)),
        None if same.is_empty() => None,
        None => Some(same.remove(0)),
    }
}

fn bad_title() -> FormError {
    FormError::new(
        Some(FieldId::EditTitle),
        format!("Titles are 1 to {MAX_TITLE_LEN} characters. Plain text only."),
    )
}

/// Something that went wrong with one page's changes. It stays until it is dismissed or settled, apart
/// from the window's own notice, which the next thing done would replace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditNotice {
    pub page: String,
    pub words: Guidance,
}

impl Model {
    fn being_saved(&self, id: &str) -> Option<&Saving> {
        match &self.busy {
            Some(Busy::SavingPage { saving, .. }) if saving.id == id => Some(saving),
            _ => None,
        }
    }

    /// The page in the editor is being saved.
    pub fn saving_edit(&self) -> bool {
        self.edit
            .as_ref()
            .is_some_and(|e| self.being_saved(&e.id).is_some())
    }

    /// The editor for a page, whether it is the one showing or one kept aside.
    fn editor(&mut self, id: &str) -> Option<&mut EditPage> {
        self.edit
            .iter_mut()
            .chain(self.unsaved.iter_mut())
            .find(|e| e.id == id)
    }

    /// Whether a page holds changes that a save failed to send.
    pub(super) fn has_unsaved(&self, id: &str) -> bool {
        self.edit
            .iter()
            .chain(&self.unsaved)
            .any(|e| e.id == id && e.not_saved())
    }

    pub(super) fn drop_edit_notice(&mut self, id: &str) {
        self.edit_notices.retain(|n| n.page != id);
    }

    fn add_edit_notice(&mut self, page: &str, words: Guidance) {
        self.drop_edit_notice(page);
        self.edit_notices.push(EditNotice {
            page: page.to_string(),
            words,
        });
    }

    /// Keeps a page in the editor while there is one: the page last selected, else the one now in its
    /// place, else the last. Pages calls this each time it is drawn.
    pub fn keep_selected(&mut self, now: Instant) {
        let place = |id: &str| self.pages().iter().position(|p| p.id == id);
        if let Some(e) = &self.edit {
            if let Some(at) = place(&e.id) {
                self.selected = Some((e.id.clone(), at));
                return;
            }
        }
        let at = self
            .selected
            .as_ref()
            .map_or(0, |(id, at)| place(id).unwrap_or(*at));
        self.edit = None;
        let last = self.pages().len().saturating_sub(1);
        if let Some(id) = self.pages().get(at.min(last)).map(|p| p.id.clone()) {
            self.begin_edit(&id, now);
        }
    }

    /// Puts the editor back to what the hub has. Not while it is being saved: what was sent can't be
    /// taken back.
    pub fn discard_edit(&mut self, now: Instant) {
        if self.saving_edit() {
            return;
        }
        let hub_now = self.hub_now(now);
        if let Some(e) = self.edit.as_mut() {
            e.discard(hub_now);
            let id = e.id.clone();
            self.drop_edit_notice(&id);
        }
    }

    /// Selects a page. Asks first if that would lose changes to another.
    pub fn select_page(&mut self, id: &str, now: Instant) {
        let Some(e) = &self.edit else {
            return self.begin_edit(id, now);
        };
        if e.id == id {
            return;
        }
        // What is being saved isn't lost: `begin_edit` keeps it until the hub has it.
        let sent = self.being_saved(&e.id).is_some_and(|s| s.sent == e.state());
        if e.holds_changes() && !sent {
            self.confirm = Some(Confirm::DiscardEdit {
                title: e.base.title.clone(),
                then: id.to_string(),
            });
            return;
        }
        self.begin_edit(id, now);
    }

    /// The answer to that question: `then` is opened when Pages is next drawn.
    pub(super) fn discard_and_select(&mut self, then: String) {
        self.leave_editor();
        self.selected = Some((then, 0));
    }

    /// Empties the editor. A page being saved is kept aside, for if that fails.
    fn leave_editor(&mut self) {
        let Some(e) = self.edit.take() else { return };
        if self.being_saved(&e.id).is_some() {
            self.unsaved.push(e);
        } else {
            self.drop_edit_notice(&e.id);
        }
    }

    /// Opens a page in the editor, with the changes to it that couldn't be saved, if there are any.
    /// Changes to the page that was open go. See [`Model::select_page`], which asks.
    pub fn begin_edit(&mut self, id: &str, now: Instant) {
        let Some(at) = self.pages().iter().position(|p| p.id == id) else {
            return;
        };
        self.leave_editor();
        self.selected = Some((id.to_string(), at));
        if let Some(kept) = self.unsaved.iter().position(|e| e.id == id) {
            self.edit = Some(self.unsaved.remove(kept));
            return;
        }
        let p = &self.pages()[at];
        let template = p
            .template
            .as_deref()
            .and_then(|id| self.add.templates.iter().find(|t| t.id == id))
            .cloned();
        self.edit = Some(EditPage::open(p, template, self.hub_now(now)));
    }

    /// Checks the edit and saves what was changed.
    pub fn save_edit(&mut self, now: Instant) -> Option<Op> {
        if self.busy.is_some() {
            return None;
        }
        let hub_now = self.hub_now(now);
        let e = self.edit.as_mut()?;
        let plan = match e.plan(hub_now) {
            Ok(p) => p,
            Err(wrong) => {
                e.error = Some(wrong);
                return None;
            }
        };
        if plan.is_empty() {
            // Such as "42.0" typed over "42".
            e.discard(hub_now);
            return None;
        }
        let page = plan.applied(&e.base, hub_now);
        let saving = Saving {
            id: e.id.clone(),
            title: e.base.title.clone(),
            sent: e.state(),
            units: plan.units(),
            page,
        };
        let id = saving.id.clone();
        let done = format!("Saved {}. {}", saving.page.title, self.next_poll_text());
        self.notice = None;
        self.drop_edit_notice(&id);
        self.start(
            Busy::SavingPage {
                done,
                saving: Box::new(saving),
            },
            Op::SaveEdit {
                id,
                change: plan.change,
                content: plan.content,
            },
        )
    }

    /// The hub has a page's changes. Its own list says so from now on too, for a refresh that doesn't
    /// come.
    pub(super) fn edit_saved(&mut self, done: &Saving, now: Instant) {
        let hub_now = self.hub_now(now);
        if let Some(e) = self.editor(&done.id) {
            e.saved(done, hub_now);
        }
        // One kept aside has done its work.
        self.unsaved.retain(|e| e.id != done.id);
        self.drop_edit_notice(&done.id);
        if let Some(r) = self.last.as_mut() {
            if let Some(p) = r.pages.iter_mut().find(|p| p.id == done.id) {
                *p = done.page.clone();
            }
        }
    }

    /// A save failed. What it was to send stays in the editor. If another page was opened meanwhile, it
    /// is kept aside for when its own is selected again: someone may be typing in the open one.
    pub(super) fn edit_failed(&mut self, tried: &Saving, why: &Guidance) {
        if let Some(e) = self.editor(&tried.id) {
            e.save_failed(tried);
        }
        let aside = self.unsaved.iter().any(|e| e.id == tried.id);
        let reason = if why.next == Next::PairAgain {
            "The hub didn't accept this computer.".to_string()
        } else {
            format!("{}. {}", why.title, why.detail)
        };
        let kept = if aside {
            "Your changes are kept: select the page to see them."
        } else {
            "Your changes are still in the editor."
        };
        self.add_edit_notice(
            &tried.id,
            Guidance {
                tone: why.tone,
                title: format!("{} wasn't saved", tried.title),
                detail: format!("{} {kept}", reason.trim_end()),
                next: match why.next {
                    Next::PairAgain => Next::None,
                    next => next,
                },
            },
        );
    }

    /// The hub no longer has a page that was removed here.
    pub(super) fn page_removed(&mut self, id: &str) {
        if self.edit.as_ref().is_some_and(|e| e.id == id) {
            self.edit = None;
        }
        self.unsaved.retain(|e| e.id != id);
        self.drop_edit_notice(id);
        if let Some(r) = self.last.as_mut() {
            r.pages.retain(|p| p.id != id);
        }
    }

    /// Forgets everything being edited, and the hub's pages: another hub's are no part of this one.
    pub(super) fn forget_pages(&mut self) {
        self.edit = None;
        self.unsaved.clear();
        self.edit_notices.clear();
        self.selected = None;
        self.tick_changes.clear();
        self.last = None;
    }

    /// What a refresh means for the pages being edited: each follows the hub (see [`EditPage`]).
    /// If one has gone, its changes went with it, and that is said. So it is if its id is a different
    /// page's by now, which the editor then opens on when Pages is next drawn.
    pub(super) fn follow_edited_pages(&mut self, new: &Refresh) {
        let hub_now = Some(new.status.now);
        let showing = self.edit.take();
        let was_showing = showing.is_some();
        let kept = std::mem::take(&mut self.unsaved);
        for (i, mut e) in showing.into_iter().chain(kept).enumerate() {
            let named = new.pages.iter().find(|p| p.id == e.id);
            let Some(page) = named.filter(|p| e.is_for(p)) else {
                self.drop_edit_notice(&e.id);
                if e.holds_changes() {
                    let what = if named.is_some() {
                        "A different page has taken its place."
                    } else {
                        "It may have been removed from another computer."
                    };
                    self.add_edit_notice(
                        &e.id,
                        Guidance {
                            tone: Tone::Problem,
                            title: format!("{} is no longer on the hub", e.base.title),
                            detail: format!("{what} Your changes to it weren't saved."),
                            next: Next::None,
                        },
                    );
                }
                continue;
            };
            let failed = e.not_saved;
            e.follow(page, hub_now);
            if failed && !e.not_saved {
                // The hub has it after all.
                self.drop_edit_notice(&e.id);
            }
            if i == 0 && was_showing {
                self.edit = Some(e);
            } else if e.holds_changes() {
                self.unsaved.push(e);
            }
        }
    }

    /// The hub is back. The editor says by its Save button that its changes aren't saved, so that needs
    /// no notice any more, unless it isn't in view.
    pub(super) fn drop_retry_notices(&mut self) {
        if self.section != Section::Pages || self.new_page_shown() {
            return;
        }
        let showing = self.edit.as_ref().map(|e| e.id.clone());
        self.edit_notices
            .retain(|n| n.words.next != Next::Retry || Some(&n.page) != showing.as_ref());
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{connected, display, page, refresh, with_content};
    use super::*;
    use crate::model::{EnrolStage, InstallStage, PendingKeys};
    use crate::model::{Failure, Outcome};
    use hub_client::ClientError;
    use serde_json::json;

    fn note(title: &str, text: &str) -> PageView {
        let mut p = page("bins", Source::Manual);
        p.title = title.into();
        with_content(
            p,
            DataQuality::Manual,
            "2026-11-10T19:00:00Z",
            json!({ "text": text }),
        )
    }

    fn type_text(m: &mut Model, words: &str) {
        let e = m.edit.as_mut().unwrap();
        e.content.as_mut().unwrap().text_mut().unwrap().set(words);
    }

    fn words(m: &Model) -> String {
        let mut content = m.edit.as_ref().unwrap().content.clone().unwrap();
        content.text_mut().unwrap().text.clone()
    }

    fn hub_has(m: &mut Model, pages: Vec<PageView>, now: Instant) {
        m.finish(Ok(Outcome::Refreshed(Some(refresh(pages)))), now);
        m.keep_selected(now);
    }

    fn sent(op: Option<Op>) -> (Option<String>, Option<serde_json::Value>) {
        let Some(Op::SaveEdit { change, content, .. }) = op else {
            panic!("saves")
        };
        (change.title, content.and_then(|c| c.data))
    }

    #[test]
    fn a_typing_back_what_the_page_said_first_is_a_change_once_the_hub_has_moved_on() {
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        type_text(&mut m, "Three");
        hub_has(&mut m, vec![note("Bins", "Two")], now);
        assert_eq!(words(&m), "Three");
        type_text(&mut m, "One");
        assert!(m.edit.as_ref().unwrap().is_changed(), "the hub has Two");
        let (_, content) = sent(m.save_edit(now));
        assert_eq!(content, Some(json!({ "text": "One" })), "and One is what is sent");
        hub_has(&mut m, vec![note("Bins", "One")], now);
        assert_eq!(words(&m), "One");
        assert!(!m.edit.as_ref().unwrap().is_changed());
    }

    #[test]
    fn b_typing_back_the_old_text_after_a_save_is_a_change() {
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        type_text(&mut m, "Four");
        assert!(m.save_edit(now).is_some());
        type_text(&mut m, "Four and more");
        hub_has(&mut m, vec![note("Bins", "Four")], now);
        assert_eq!(words(&m), "Four and more");
        type_text(&mut m, "One");
        assert!(m.edit.as_ref().unwrap().is_changed(), "the hub has Four");
        let (_, content) = sent(m.save_edit(now));
        assert_eq!(content, Some(json!({ "text": "One" })));
    }

    #[test]
    fn c_the_old_text_typed_again_before_the_hub_answers_is_kept() {
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        type_text(&mut m, "Four");
        assert!(m.save_edit(now).is_some());
        type_text(&mut m, "One");
        hub_has(&mut m, vec![note("Bins", "Four")], now);
        assert_eq!(words(&m), "One");
        assert!(m.edit.as_ref().unwrap().is_changed());
    }

    #[test]
    fn b2_saving_new_text_leaves_a_title_changed_on_another_computer() {
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        type_text(&mut m, "Two");
        hub_has(&mut m, vec![note("Rubbish", "One")], now);
        let (title, content) = sent(m.save_edit(now));
        assert_ne!(title.as_deref(), Some("Bins"), "the old name isn't put back");
        assert_eq!(content, Some(json!({ "text": "Two" })));
    }

    #[test]
    fn a_title_that_wasnt_touched_follows_the_hub_and_isnt_sent() {
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        type_text(&mut m, "Two");
        hub_has(&mut m, vec![note("Rubbish", "One")], now);
        let e = m.edit.as_ref().unwrap();
        assert_eq!(e.title.text, "Rubbish");
        assert!(!e.changed_elsewhere(), "not the part being changed here");
        assert_eq!(sent(m.save_edit(now)).0, None);
    }

    #[test]
    fn a_change_to_the_same_part_on_another_computer_is_said_and_our_own_save_isnt_one() {
        let elsewhere = |m: &Model| m.edit.as_ref().unwrap().changed_elsewhere();
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        type_text(&mut m, "Three");
        hub_has(&mut m, vec![note("Bins", "Two")], now);
        assert!(elsewhere(&m));
        hub_has(&mut m, vec![note("Bins", "Two")], now);
        assert!(elsewhere(&m), "until it is settled");
        m.discard_edit(now);
        assert_eq!((words(&m).as_str(), elsewhere(&m)), ("Two", false));

        type_text(&mut m, "Four");
        m.save_edit(now).unwrap();
        type_text(&mut m, "Four and more");
        hub_has(&mut m, vec![note("Bins", "Four")], now);
        assert!(m.edit.as_ref().unwrap().is_changed() && !elsewhere(&m));

        // The same words on both sides are no change at all.
        hub_has(&mut m, vec![note("Bins", "Four and more")], now);
        assert!(!m.edit.as_ref().unwrap().is_changed() && !elsewhere(&m));
    }

    #[test]
    fn a_save_whose_answer_was_lost_is_settled_by_what_the_hub_then_has() {
        let lost = || Err(Failure::Client(ClientError::Timeout));
        let begin = || {
            let (mut m, now) = connected(vec![note("Bins", "One")]);
            m.keep_selected(now);
            type_text(&mut m, "Four");
            m.save_edit(now).unwrap();
            (m, now)
        };
        // The hub has it after all.
        let (mut m, now) = begin();
        m.finish(lost(), now);
        assert!(m.edit.as_ref().unwrap().not_saved());
        assert_eq!(m.edit_notices.len(), 1);
        hub_has(&mut m, vec![note("Bins", "Four")], now);
        assert!(!m.edit.as_ref().unwrap().is_changed());
        assert!(m.edit_notices.is_empty(), "nothing went wrong in the end");

        // It has, and the old words were typed again meanwhile: those are a change to it.
        let (mut m, now) = begin();
        type_text(&mut m, "One");
        m.finish(lost(), now);
        hub_has(&mut m, vec![note("Bins", "Four")], now);
        let e = m.edit.as_ref().unwrap();
        assert!(e.is_changed() && !e.changed_elsewhere());
        assert_eq!(words(&m), "One");

        // It hasn't, and they were.
        let (mut m, now) = begin();
        type_text(&mut m, "One");
        m.finish(lost(), now);
        hub_has(&mut m, vec![note("Bins", "One")], now);
        assert!(!m.edit.as_ref().unwrap().is_changed());
    }

    #[test]
    fn content_being_typed_isnt_taken_away_by_a_new_source_on_another_computer() {
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        type_text(&mut m, "Two");
        hub_has(&mut m, vec![page("bins", Source::None)], now);
        let e = m.edit.as_ref().unwrap();
        assert_eq!(e.effective_source(), Source::Manual);
        assert!(e.changed_elsewhere());
        let Some(Op::SaveEdit {
            change,
            content: Some(_),
            ..
        }) = m.save_edit(now)
        else {
            panic!("saves")
        };
        assert_eq!(change.source, Some(Source::Manual));

        // With nothing typed, it follows.
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        hub_has(&mut m, vec![page("bins", Source::None)], now);
        assert_eq!(m.edit.as_ref().unwrap().effective_source(), Source::None);
    }

    #[test]
    fn saving_something_that_says_the_same_sends_nothing() {
        let mut p = page("n", Source::Manual);
        p.kind = "big_number".into();
        let p = with_content(
            p,
            DataQuality::Manual,
            "2026-11-10T19:00:00Z",
            json!({ "value": 42.0, "decimals": 0 }),
        );
        let (mut m, now) = connected(vec![p]);
        m.keep_selected(now);
        assert!(
            m.save_edit(now).is_none(),
            "nothing changed, though Enter was pressed"
        );
        let content = |m: &mut Model| m.edit.as_mut().unwrap().content.clone().unwrap();
        let mut c = content(&mut m);
        c.big_number_mut().unwrap().0.set("+42");
        m.edit.as_mut().unwrap().content = Some(c);
        assert!(m.edit.as_ref().unwrap().is_changed());
        assert!(m.save_edit(now).is_none() && m.busy.is_none());
        assert!(!m.edit.as_ref().unwrap().is_changed());
        assert_eq!(content(&mut m).big_number_mut().unwrap().0.text, "42");
    }

    fn two() -> Vec<PageView> {
        vec![note("Bins", "One"), page("other", Source::Manual)]
    }

    #[test]
    fn opening_another_page_asks_before_it_loses_changes() {
        let (mut m, now) = connected(two());
        m.keep_selected(now);
        m.select_page("other", now);
        assert_eq!(m.edit.as_ref().unwrap().id, "other", "nothing to lose");
        m.select_page("bins", now);
        type_text(&mut m, "Two");
        m.select_page("bins", now);
        assert!(m.confirm.is_none(), "it is the one that is open");
        m.select_page("other", now);
        assert!(m.confirm.as_ref().unwrap().question().0.contains("Bins"));
        m.confirm_no();
        assert_eq!(words(&m), "Two");
        m.select_page("other", now);
        assert!(m.confirm_yes().is_none());
        m.keep_selected(now);
        assert_eq!(m.edit.as_ref().unwrap().id, "other");
        m.select_page("bins", now);
        assert_eq!(words(&m), "One", "they are gone");
    }

    #[test]
    fn a_failed_save_of_a_page_that_was_left_keeps_it_aside_and_names_it() {
        let fail = |m: &mut Model, now| m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        let (mut m, now) = connected(two());
        m.keep_selected(now);
        type_text(&mut m, "Two");
        m.save_edit(now).unwrap();
        m.select_page("other", now);
        assert!(m.confirm.is_none(), "it is being saved, not lost");
        assert_eq!(m.edit.as_ref().unwrap().id, "other");
        fail(&mut m, now);
        m.keep_selected(now);
        // The page that is open stays open: someone may be about to type in it.
        assert_eq!(m.edit.as_ref().unwrap().id, "other");
        assert!(m.page_rows(now)[0].unsaved);
        assert_eq!(m.edit_notices[0].words.title, "Bins wasn't saved");
        assert!(m.edit_notices[0].words.detail.contains("select the page"));
        m.select_page("bins", now);
        assert_eq!(words(&m), "Two");

        // The same with changes on the page it was left for.
        m.save_edit(now).unwrap();
        assert!(m.edit_notices.is_empty(), "trying again");
        m.select_page("other", now);
        m.edit.as_mut().unwrap().title.set("Another");
        fail(&mut m, now);
        hub_has(&mut m, two(), now);
        assert_eq!(m.edit.as_ref().unwrap().title.text, "Another");
        assert!(m.edit_notices[0].words.detail.contains("select the page"));
        assert!(m.page_rows(now)[0].unsaved);
        m.discard_edit(now);
        m.select_page("bins", now);
        assert_eq!(words(&m), "Two");
        assert!(m.edit.as_ref().unwrap().not_saved());

        // One that works leaves nothing behind.
        m.save_edit(now).unwrap();
        m.select_page("other", now);
        hub_has(
            &mut m,
            vec![note("Bins", "Two"), page("other", Source::Manual)],
            now,
        );
        assert_eq!(m.edit.as_ref().unwrap().id, "other");
        assert!(!m.page_rows(now)[0].unsaved && m.edit_notices.is_empty());
    }

    #[test]
    fn a_saved_page_never_shows_its_old_words_again_when_the_hub_drops_out() {
        let miss = || Err(Failure::Client(ClientError::Timeout));
        let (mut m, now) = connected(two());
        m.keep_selected(now);
        type_text(&mut m, "Two");
        m.save_edit(now).unwrap();
        m.finish(Ok(Outcome::Refreshed(None)), now);
        m.keep_selected(now);
        m.refresh_due(now).expect("due at once");
        m.finish(miss(), now);
        m.keep_selected(now);
        assert_eq!(words(&m), "Two");
        assert!(!m.edit.as_ref().unwrap().is_changed());
        m.select_page("other", now);
        m.select_page("bins", now);
        assert_eq!(words(&m), "Two", "nor when it is opened again");
        type_text(&mut m, "Three");
        m.discard_edit(now);
        assert_eq!(words(&m), "Two", "nor from Discard changes");
    }

    #[test]
    fn a_page_that_went_with_changes_is_said_whatever_else_there_is_to_say() {
        let gone = "Bins is no longer on the hub";
        let start = || {
            let (mut m, now) = connected(two());
            m.section = Section::Pages;
            m.keep_selected(now);
            type_text(&mut m, "Two");
            (m, now)
        };
        let left = || vec![page("other", Source::Manual)];
        let (mut m, now) = start();
        m.move_page("bins", 1).unwrap();
        hub_has(&mut m, left(), now);
        assert!(m.notice.as_ref().unwrap().title.contains("Order saved"));
        assert_eq!(m.edit_notices[0].words.title, gone);

        // Nor does the New page dialog hide it or clear it.
        let (mut m, now) = start();
        m.refresh().unwrap();
        m.open_new_page();
        hub_has(&mut m, left(), now);
        m.pick_template(0);
        m.close_new_page();
        assert_eq!(m.edit_notices[0].words.title, gone);

        // A failed save is as lasting.
        let (mut m, now) = start();
        m.save_edit(now).unwrap();
        m.open_new_page();
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        m.pick_template(0);
        m.close_new_page();
        assert_eq!(m.edit_notices[0].words.title, "Bins wasn't saved");
        // Back in the editor, that says so itself once the hub is there again.
        m.refresh().unwrap();
        hub_has(&mut m, two(), now);
        assert!(m.edit_notices.is_empty() && m.edit.as_ref().unwrap().not_saved());
    }

    #[test]
    fn a_page_being_removed_keeps_its_changes_until_the_hub_has_removed_it() {
        let (mut m, now) = connected(two());
        m.keep_selected(now);
        type_text(&mut m, "Two");
        m.ask_remove_page("bins");
        m.confirm_yes().unwrap();
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        hub_has(&mut m, two(), now);
        assert_eq!(words(&m), "Two", "it is still there, and so are they");
        m.ask_remove_page("bins");
        m.confirm_yes().unwrap();
        m.finish(Ok(Outcome::Refreshed(None)), now);
        m.keep_selected(now);
        assert_eq!(m.edit.as_ref().unwrap().id, "other");
        assert!(m.edit_notices.is_empty(), "that was asked for");
        assert_eq!(m.pages().len(), 1);
    }

    #[test]
    fn no_dialog_outlives_a_refused_computer() {
        let refused = || {
            Err(Failure::Client(ClientError::Status {
                status: 401,
                body: Some(hub_protocol::ErrorBody::new(
                    hub_protocol::ErrorCode::TokenRevoked,
                    "revoked",
                )),
            }))
        };
        let installed = |m: &mut Model| {
            let (loaded, _) = crate::firmware::tests::usb_package("esp32s3", false);
            m.open_enrol();
            m.enrol.bundle = Some(
                serde_json::from_str(include_str!(
                    "../../../../protocol/v1/examples/device/provisioning-bundle.json"
                ))
                .unwrap(),
            );
            m.enrol.stage = EnrolStage::Ready;
            m.pending_firmware = Some(PendingKeys {
                name: "Desk".into(),
                firmware: crate::firmware::bundle_firmware(&loaded.checked),
                port: "COM5".into(),
                keys: loaded.trusted_keys(&[]),
                include: true,
                unsure: false,
                known: Vec::new(),
            });
        };
        let install = |m: &mut Model| {
            let (loaded, _) = crate::firmware::tests::usb_package("esp32s3", false);
            m.open_install();
            m.take_loaded(loaded);
            m.fw.install.ssid.set("Home");
            m.fw.install.password.set("correct horse");
        };
        let open: [&dyn Fn(&mut Model); 12] = [
            &|m| m.open_new_page(),
            &|m| m.open_helper_page(),
            &|m| m.open_helper(),
            &|m| m.open_enrol(),
            &|m| m.open_install(),
            &|m| m.open_publisher(),
            &|m| m.ask_remove_page("bins"),
            &|m| {
                m.forget();
            },
            &installed,
            // Asking whether to leave that display.
            &|m| {
                installed(m);
                m.escape();
            },
            &install,
            // Asking whether to erase the display.
            &|m| {
                install(m);
                m.ask_install("COM5");
                assert!(m.confirm.is_some());
            },
        ];
        let nothing_open = |m: &Model| {
            assert!(!m.add.open && m.add.form.is_none() && m.add.helper_page.is_none());
            assert!(!m.helper.open && !m.enrol.open && !m.fw.install.open && !m.fw.publisher_open);
            assert!(m.confirm.is_none());
            // Nor is anything left that was made with the old pairing.
            assert!(m.enrol.bundle.is_none() && m.pending_firmware.is_none());
            assert!(m.enrol.stage == EnrolStage::Form && m.fw.install.stage == InstallStage::Choose);
            assert!(m.fw.install.loaded.is_none() && m.fw.install.password.text.is_empty());
        };
        for open in open {
            let (mut m, now) = connected(two());
            m.section = Section::Pages;
            m.refresh().unwrap();
            open(&mut m);
            let left = m.pending_firmware.is_some();
            m.finish(refused(), now);
            assert!(!m.connected());
            let n = m.notice.as_ref().unwrap();
            assert_eq!(n.next, Next::PairAgain, "and it says why");
            assert_eq!(
                n.detail.contains("Desk's firmware is installed, but"),
                left,
                "and how a display was left: {}",
                n.detail
            );
            nothing_open(&m);

            // Paired again, whatever was still open then.
            let (mut m, now) = connected(two());
            open(&mut m);
            m.needs_pairing = true;
            let hub = m.hub.clone().unwrap();
            m.finish(Ok(Outcome::Paired { hub, refresh: None }), now);
            assert!(m.connected());
            nothing_open(&m);

            // Disconnected.
            let (mut m, now) = connected(two());
            open(&mut m);
            m.finish(Ok(Outcome::Forgotten), now);
            nothing_open(&m);
        }
        // Changes to a page that couldn't be saved are still there afterwards.
        let (mut m, now) = connected(two());
        m.keep_selected(now);
        type_text(&mut m, "Two");
        m.save_edit(now).unwrap();
        m.finish(refused(), now);
        assert_eq!(m.notice.as_ref().unwrap().next, Next::PairAgain);
        assert_eq!(words(&m), "Two");
        assert_eq!(m.edit_notices[0].words.title, "Bins wasn't saved");
    }

    // ---- after a save that failed --------------------------------------------------------------

    fn lost(m: &mut Model, now: Instant) {
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        m.keep_selected(now);
    }

    fn open(m: &Model) -> &EditPage {
        m.edit.as_ref().unwrap()
    }

    /// `words` are saved, and the answer to that is lost.
    fn save_lost(words: &str) -> (Model, Instant) {
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        type_text(&mut m, words);
        m.save_edit(now).unwrap();
        lost(&mut m, now);
        (m, now)
    }

    /// A page made from the usage template, with these answers and its title.
    fn claude(source: &str, title: &str) -> PageView {
        let t = hub_templates::built_in_template("usage-limits/1").unwrap();
        let answers = json!({ "service": "claude-max", "source": source, "title": title });
        let made = t.make_pages(answers.as_object().unwrap()).unwrap().remove(0);
        let mut p = page("claude-max", made.source);
        p.title = made.title;
        p.kind = made.kind;
        p.feed = made.feed;
        p.template = Some("usage-limits/1".into());
        p.settings = made.settings;
        p
    }

    fn setting(m: &mut Model, key: &str) -> usize {
        let form = m.edit.as_mut().unwrap().form.as_mut().unwrap();
        form.template.settings.iter().position(|s| s.key == key).unwrap()
    }

    fn answer_title(m: &mut Model) -> &mut Field {
        let i = setting(m, "title");
        let form = m.edit.as_mut().unwrap().form.as_mut().unwrap();
        form.text_mut(i).unwrap()
    }

    fn answer_source(m: &mut Model, value: &str) {
        let i = setting(m, "source");
        m.edit.as_mut().unwrap().form.as_mut().unwrap().pick(i, value);
    }

    fn sent_whole(op: Option<Op>) -> (PageChange, Option<serde_json::Value>) {
        let Some(Op::SaveEdit { change, content, .. }) = op else {
            panic!("saves")
        };
        (change, content.and_then(|c| c.data))
    }

    #[test]
    fn the_old_text_is_sent_after_a_save_whose_answer_was_lost() {
        // Typed again before the answer is given up on.
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        type_text(&mut m, "Four");
        m.save_edit(now).unwrap();
        type_text(&mut m, "One");
        lost(&mut m, now);
        let (title, content) = sent(m.save_edit(now));
        assert_eq!((title, content), (None, Some(json!({ "text": "One" }))));
        hub_has(&mut m, vec![note("Bins", "One")], now);
        assert_eq!((words(&m).as_str(), open(&m).is_changed()), ("One", false));
    }

    #[test]
    fn the_old_text_typed_after_a_save_failed_is_kept_and_can_be_saved() {
        let (mut m, now) = save_lost("Four");
        type_text(&mut m, "One");
        assert!(open(&m).is_changed(), "the hub may have Four");
        assert!(open(&m).not_saved());
        hub_has(&mut m, vec![note("Bins", "Four")], now);
        assert_eq!(words(&m), "One");
        assert!(open(&m).is_changed() && !open(&m).changed_elsewhere());
        assert_eq!(sent(m.save_edit(now)).1, Some(json!({ "text": "One" })));
    }

    #[test]
    fn a_title_doesnt_go_without_the_old_text_typed_again_with_it() {
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        m.edit.as_mut().unwrap().title.set("Rubbish");
        type_text(&mut m, "Four");
        m.save_edit(now).unwrap();
        lost(&mut m, now);
        type_text(&mut m, "One");
        let (title, content) = sent(m.save_edit(now));
        assert_eq!(title.as_deref(), Some("Rubbish"));
        assert_eq!(content, Some(json!({ "text": "One" })));

        // Nor the other way about.
        lost(&mut m, now);
        m.edit.as_mut().unwrap().title.set("Bins");
        type_text(&mut m, "Five");
        let (title, content) = sent(m.save_edit(now));
        assert_eq!(title.as_deref(), Some("Bins"));
        assert_eq!(content, Some(json!({ "text": "Five" })));
    }

    #[test]
    fn a_source_put_back_after_a_lost_answer_is_sent_with_the_text_it_took_away() {
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        m.edit.as_mut().unwrap().source = Source::None;
        assert_eq!(sent_whole(m.save_edit(now)).0.source, Some(Source::None));
        lost(&mut m, now);
        m.edit.as_mut().unwrap().source = Source::Manual;
        assert!(open(&m).is_changed(), "the hub may have dropped the text");
        let (change, content) = sent_whole(m.save_edit(now));
        assert_eq!(change.source, Some(Source::Manual));
        assert_eq!(content, Some(json!({ "text": "One" })));

        // Settled by a refresh instead: the source chosen stays, and is what is sent.
        lost(&mut m, now);
        hub_has(&mut m, vec![page("bins", Source::None)], now);
        assert_eq!(open(&m).source, Source::Manual);
        assert!(open(&m).is_changed() && !open(&m).changed_elsewhere());
        let (change, content) = sent_whole(m.save_edit(now));
        assert_eq!(change.source, Some(Source::Manual));
        assert_eq!(content, Some(json!({ "text": "One" })));
    }

    #[test]
    fn answers_put_back_after_a_lost_answer_are_sent_with_the_title_they_give() {
        let (mut m, now) = connected(vec![claude("demo", "Claude")]);
        m.keep_selected(now);
        answer_title(&mut m).set("Work Claude");
        answer_source(&mut m, "none");
        m.save_edit(now).unwrap();
        lost(&mut m, now);
        answer_title(&mut m).set("Claude");
        answer_source(&mut m, "demo");
        assert!(open(&m).is_changed());
        let (change, _) = sent_whole(m.save_edit(now));
        assert_eq!(change.settings, claude("demo", "Claude").settings);
        assert_eq!(change.title.as_deref(), Some("Claude"));
        assert_eq!(change.source, Some(Source::Demo));

        // Settled by a refresh instead.
        lost(&mut m, now);
        hub_has(&mut m, vec![claude("none", "Work Claude")], now);
        assert_eq!(answer_title(&mut m).text, "Claude", "kept as typed");
        assert!(open(&m).is_changed() && !open(&m).changed_elsewhere());
        assert_eq!(sent_whole(m.save_edit(now)).0.title.as_deref(), Some("Claude"));
    }

    #[test]
    fn any_of_several_failed_saves_may_be_what_the_hub_has() {
        let (mut m, now) = save_lost("Four");
        type_text(&mut m, "Five");
        m.save_edit(now).unwrap();
        lost(&mut m, now);
        hub_has(&mut m, vec![note("Bins", "Four")], now);
        assert_eq!(words(&m), "Five");
        assert!(open(&m).is_changed() && !open(&m).changed_elsewhere());
    }

    #[test]
    fn a_page_emptied_again_after_a_lost_answer_is_emptied_on_the_hub() {
        let empty = || {
            let mut p = page("bins", Source::Manual);
            p.title = "Bins".into();
            p
        };
        let (mut m, now) = connected(vec![empty()]);
        m.keep_selected(now);
        type_text(&mut m, "Four");
        m.save_edit(now).unwrap();
        lost(&mut m, now);
        type_text(&mut m, "");
        let Some(Op::SaveEdit { content: Some(c), .. }) = m.save_edit(now) else {
            panic!("saves")
        };
        assert_eq!(c, PageContentInput::default());
    }

    #[test]
    fn a_change_elsewhere_after_a_failed_save_is_said() {
        // This save never got there, and another computer's did.
        let (mut m, now) = save_lost("Four");
        hub_has(&mut m, vec![note("Bins", "Two")], now);
        assert_eq!(words(&m), "Four");
        assert!(open(&m).is_changed() && open(&m).changed_elsewhere());

        // The hub having what was sent, or what it had before, is no change by anyone else.
        for has in ["Four", "One"] {
            let (mut m, now) = save_lost("Four");
            type_text(&mut m, "Five");
            hub_has(&mut m, vec![note("Bins", has)], now);
            assert!(open(&m).is_changed() && !open(&m).changed_elsewhere(), "{has}");
        }
    }

    #[test]
    fn a_save_that_only_got_its_title_through_still_has_its_text_to_save() {
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        m.edit.as_mut().unwrap().title.set("Rubbish");
        type_text(&mut m, "Four");
        m.save_edit(now).unwrap();
        lost(&mut m, now);
        hub_has(&mut m, vec![note("Rubbish", "One")], now);
        assert!(open(&m).not_saved() && !open(&m).changed_elsewhere());
        let (title, content) = sent(m.save_edit(now));
        assert_eq!((title, content), (None, Some(json!({ "text": "Four" }))));

        // The new source went, and took the old content with it.
        let mut from_helper = page("bins", Source::Helper);
        from_helper.feed = Some("bins".into());
        let mut emptied = from_helper.clone();
        emptied.source = Source::Manual;
        let (mut m, now) = connected(vec![from_helper]);
        m.keep_selected(now);
        m.edit.as_mut().unwrap().source = Source::Manual;
        type_text(&mut m, "Four");
        m.save_edit(now).unwrap();
        lost(&mut m, now);
        hub_has(&mut m, vec![emptied], now);
        assert!(open(&m).not_saved() && !open(&m).changed_elsewhere());
        let (change, content) = sent_whole(m.save_edit(now));
        assert_eq!((change.source, content), (None, Some(json!({ "text": "Four" }))));
    }

    #[test]
    fn a_saves_answer_and_the_refresh_after_it_can_come_apart() {
        for retyped in ["One", "Four and more"] {
            let (mut m, now) = connected(vec![note("Bins", "One")]);
            m.keep_selected(now);
            type_text(&mut m, "Four");
            m.save_edit(now).unwrap();
            type_text(&mut m, retyped);
            // Saved, but the pages couldn't be read again.
            m.finish(Ok(Outcome::Refreshed(None)), now);
            m.keep_selected(now);
            assert_eq!(words(&m), retyped);
            assert!(open(&m).is_changed(), "{retyped}: the hub has Four");
            hub_has(&mut m, vec![note("Bins", "Four")], now);
            assert_eq!(words(&m), retyped);
            assert!(open(&m).is_changed() && !open(&m).changed_elsewhere());
            assert_eq!(sent(m.save_edit(now)).1, Some(json!({ "text": retyped })));
        }
        // Another computer got in between the two.
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        type_text(&mut m, "Four");
        m.save_edit(now).unwrap();
        type_text(&mut m, "Four and more");
        m.finish(Ok(Outcome::Refreshed(None)), now);
        hub_has(&mut m, vec![note("Bins", "Two")], now);
        assert!(open(&m).changed_elsewhere());
    }

    // ---- what another computer did, and what it didn't -------------------------------------------

    #[test]
    fn a_source_switched_here_isnt_a_change_on_another_computer() {
        for from in [Source::None, Source::Demo, Source::Helper] {
            let hub = |s: Source| {
                let mut p = page("bins", s);
                p.feed = Some("bins".into());
                p
            };
            let (mut m, now) = connected(vec![hub(from)]);
            m.keep_selected(now);
            m.edit.as_mut().unwrap().source = Source::Manual;
            type_text(&mut m, "Two");
            hub_has(&mut m, vec![hub(from)], now);
            assert_eq!(words(&m), "Two");
            assert!(open(&m).is_changed() && !open(&m).changed_elsewhere(), "{from:?}");
            // It is once the hub's moved.
            let other = if from == Source::None {
                Source::Helper
            } else {
                Source::None
            };
            hub_has(&mut m, vec![hub(other)], now);
            assert!(open(&m).changed_elsewhere(), "{from:?}");
        }
    }

    #[test]
    fn a_source_alone_is_kept_in_step_three_ways() {
        let hub = |s: Source| {
            let mut p = page("bins", s);
            p.feed = Some("bins".into());
            p
        };
        // Untouched, it follows.
        let (mut m, now) = connected(vec![hub(Source::None)]);
        m.keep_selected(now);
        hub_has(&mut m, vec![hub(Source::Helper)], now);
        assert_eq!(open(&m).source, Source::Helper);
        assert!(!open(&m).is_changed());
        // Changed here and there, it stays and that is said.
        m.edit.as_mut().unwrap().source = Source::Manual;
        hub_has(&mut m, vec![hub(Source::None)], now);
        assert_eq!(open(&m).source, Source::Manual);
        assert!(open(&m).is_changed() && open(&m).changed_elsewhere());
        // The same on both sides is no change.
        hub_has(&mut m, vec![hub(Source::Manual)], now);
        assert!(!open(&m).is_changed() && !open(&m).changed_elsewhere());
    }

    #[test]
    fn a_templates_answers_are_kept_in_step_three_ways() {
        let (mut m, now) = connected(vec![claude("demo", "Claude")]);
        m.keep_selected(now);
        hub_has(&mut m, vec![claude("demo", "Home Claude")], now);
        assert_eq!(answer_title(&mut m).text, "Home Claude", "untouched, they follow");
        assert!(!open(&m).is_changed());
        answer_title(&mut m).set("Work Claude");
        hub_has(&mut m, vec![claude("demo", "My Claude")], now);
        assert_eq!(answer_title(&mut m).text, "Work Claude");
        assert!(open(&m).is_changed() && open(&m).changed_elsewhere());
        hub_has(&mut m, vec![claude("demo", "Work Claude")], now);
        assert!(!open(&m).is_changed() && !open(&m).changed_elsewhere());
        // What was typed first is a change again.
        answer_title(&mut m).set("Claude");
        assert!(open(&m).is_changed());
        let (change, _) = sent_whole(m.save_edit(now));
        assert_eq!(change.title.as_deref(), Some("Claude"));
    }

    #[test]
    fn new_text_elsewhere_that_a_source_switched_here_would_delete_is_said() {
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        m.edit.as_mut().unwrap().source = Source::None;
        hub_has(&mut m, vec![note("Bins", "One")], now);
        assert!(!open(&m).changed_elsewhere());
        hub_has(&mut m, vec![note("Bins", "Two")], now);
        assert!(open(&m).changed_elsewhere(), "saving deletes Two");
        // Not once it is switched back: there is nothing to save, and Two is shown.
        m.edit.as_mut().unwrap().source = Source::Manual;
        assert!(!open(&m).is_changed() && !open(&m).changed_elsewhere());
        assert_eq!(words(&m), "Two");
        type_text(&mut m, "Three");
        assert!(!open(&m).changed_elsewhere(), "typed over Two, which was in view");

        // The same where a template's answers say the source.
        let with = |percent: f64| {
            with_content(
                claude("manual", "Claude"),
                DataQuality::Manual,
                "2026-11-10T19:00:00Z",
                json!({ "items": [{ "id": "five-hour", "label": "5 hours", "percent": percent }] }),
            )
        };
        let (mut m, now) = connected(vec![with(10.0)]);
        m.keep_selected(now);
        answer_source(&mut m, "none");
        hub_has(&mut m, vec![with(20.0)], now);
        assert!(open(&m).changed_elsewhere());
    }

    #[test]
    fn text_typed_here_isnt_lost_while_its_boxes_are_hidden() {
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        type_text(&mut m, "Mine");
        m.edit.as_mut().unwrap().source = Source::None;
        hub_has(&mut m, vec![note("Bins", "Two")], now);
        assert_eq!(words(&m), "Mine");
        assert!(open(&m).changed_elsewhere());
        m.edit.as_mut().unwrap().source = Source::Manual;
        assert!(open(&m).is_changed() && open(&m).changed_elsewhere());
        assert_eq!(sent(m.save_edit(now)).1, Some(json!({ "text": "Mine" })));
    }

    #[test]
    fn typing_hidden_by_a_new_source_is_only_deleted_after_saying_so() {
        let (mut m, now) = connected(two());
        m.keep_selected(now);
        type_text(&mut m, "Mine");
        assert!(!open(&m).deletes_typing());
        m.edit.as_mut().unwrap().source = Source::None;
        assert!(open(&m).deletes_typing());
        // Another computer makes the same choice: nothing is left to save, but the words are still here.
        let mut emptied = page("bins", Source::None);
        emptied.title = "Bins".into();
        hub_has(&mut m, vec![emptied, page("other", Source::Manual)], now);
        assert!(!open(&m).is_changed() && !open(&m).deletes_typing());
        assert_eq!(words(&m), "Mine");
        m.select_page("other", now);
        assert!(m.confirm.is_some(), "leaving would lose them");
        m.confirm_no();
        // Nor does saving something else.
        m.edit.as_mut().unwrap().title.set("Rubbish");
        m.save_edit(now).unwrap();
        m.finish(Ok(Outcome::Refreshed(None)), now);
        assert_eq!(words(&m), "Mine");
        // Saving the source does, as it said.
        m.edit.as_mut().unwrap().source = Source::Manual;
        m.save_edit(now).unwrap();
        m.finish(Ok(Outcome::Refreshed(None)), now);
        assert_eq!((words(&m).as_str(), open(&m).is_changed()), ("Mine", false));
        m.edit.as_mut().unwrap().source = Source::None;
        m.save_edit(now).unwrap();
        m.finish(Ok(Outcome::Refreshed(None)), now);
        assert!(words(&m).is_empty() && !open(&m).holds_changes());

        // Typed in is chosen again while that is being saved: the text is wanted after all.
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        m.edit.as_mut().unwrap().source = Source::None;
        m.save_edit(now).unwrap();
        m.edit.as_mut().unwrap().source = Source::Manual;
        m.finish(Ok(Outcome::Refreshed(None)), now);
        let (change, content) = sent_whole(m.save_edit(now));
        assert_eq!(change.source, Some(Source::Manual));
        assert_eq!(content, Some(json!({ "text": "One" })));
    }

    // ---- another page, another hub ---------------------------------------------------------------

    #[test]
    fn an_id_that_becomes_a_different_page_closes_the_old_ones_editor() {
        let was = || {
            let mut p = note("Bins", "One");
            p.feed = Some("bins".into());
            p
        };
        let (mut kind, mut feed, mut template) = (was(), was(), was());
        kind.kind = "list".into();
        kind.content = None;
        feed.feed = Some("rubbish".into());
        template.template = Some("short-text/1".into());
        for new in [kind, feed, template] {
            let (mut m, now) = connected(vec![was()]);
            m.keep_selected(now);
            hub_has(&mut m, vec![new.clone()], now);
            let e = open(&m);
            assert_eq!(e.kind(), new.kind);
            assert_eq!(e.feed(), new.feed.as_deref());
            assert_eq!(e.template_id(), new.template.as_deref());
            assert!(!e.is_changed() && m.edit_notices.is_empty());

            let (mut m, now) = connected(vec![was()]);
            m.keep_selected(now);
            type_text(&mut m, "Two");
            hub_has(&mut m, vec![new.clone()], now);
            assert_eq!(open(&m).kind(), new.kind);
            assert!(!open(&m).is_changed());
            assert_eq!(m.edit_notices[0].words.title, "Bins is no longer on the hub");
        }
    }

    #[test]
    fn a_saved_box_keeps_its_caret() {
        let (mut m, now) = connected(vec![claude("demo", "Claude")]);
        m.keep_selected(now);
        let title = answer_title(&mut m);
        title.set("Work Claude");
        title.begin_drag(4, false);
        m.save_edit(now).unwrap();
        hub_has(&mut m, vec![claude("demo", "Work Claude")], now);
        assert!(!open(&m).is_changed());
        assert_eq!(answer_title(&mut m).selection(), (4, 4));
        // Another answer changed elsewhere leaves it too.
        hub_has(&mut m, vec![claude("none", "Work Claude")], now);
        assert_eq!(answer_title(&mut m).selection(), (4, 4));
        assert_eq!(open(&m).effective_source(), Source::None);

        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        let text = |m: &mut Model| -> (usize, usize) {
            let e = m.edit.as_mut().unwrap();
            e.content.as_mut().unwrap().text_mut().unwrap().selection()
        };
        type_text(&mut m, "Four words are here");
        let e = m.edit.as_mut().unwrap();
        e.content
            .as_mut()
            .unwrap()
            .text_mut()
            .unwrap()
            .begin_drag(4, false);
        m.save_edit(now).unwrap();
        hub_has(&mut m, vec![note("Bins", "Four words are here")], now);
        assert_eq!(text(&mut m), (4, 4));
    }

    #[test]
    fn what_outlives_pairing_again_depends_on_the_hubs_key() {
        let start = || {
            let (mut m, now) = connected(two());
            m.keep_selected(now);
            type_text(&mut m, "Two");
            m.save_edit(now).unwrap();
            m.select_page("other", now);
            m.edit.as_mut().unwrap().title.set("Another");
            lost(&mut m, now);
            m.edit_notices[0].words.next = Next::None;
            // Ticked while something else ran, so it is still to be sent.
            let last = m.last.as_mut().unwrap();
            last.displays = vec![display("d1", "Desk")];
            last.ticks.insert("d1".into(), Vec::new());
            m.refresh().unwrap();
            m.toggle_tick("d1", "bins");
            assert_eq!(m.tick_changes.len(), 1);
            m.busy = None;
            m.needs_pairing = true;
            (m, now)
        };
        for read in [true, false] {
            let refresh = || read.then(|| refresh(two()));
            // The same hub, perhaps at a new address.
            let (mut m, now) = start();
            let mut hub = m.hub.clone().unwrap();
            hub.host = "192.168.1.30".into();
            m.finish(
                Ok(Outcome::Paired {
                    hub,
                    refresh: refresh(),
                }),
                now,
            );
            m.keep_selected(now);
            assert_eq!(open(&m).title.text, "Another");
            assert!(m.has_unsaved("bins"));
            assert!(!m.pages().is_empty());
            // Asked of a pairing that has ended, like everything else that was under way.
            assert!(m.tick_changes.is_empty() && m.save_due_ticks().is_none());

            // Another one, whose pages happen to have the same ids.
            let (mut m, now) = start();
            let mut hub = m.hub.clone().unwrap();
            hub.spki_sha256 = "cd".repeat(32);
            m.finish(
                Ok(Outcome::Paired {
                    hub,
                    refresh: refresh(),
                }),
                now,
            );
            m.keep_selected(now);
            assert!(!m.has_unsaved("bins") && m.edit_notices.is_empty());
            assert!(m.tick_changes.is_empty() && m.save_due_ticks().is_none());
            assert_eq!(m.pages().is_empty(), !read);
            assert!(m.displays().is_empty());
            assert_eq!(m.edit.is_some(), read, "nor are the old hub's pages shown");
            assert!(m.edit.as_ref().is_none_or(|e| !e.is_changed()));
        }
    }

    #[test]
    fn editing_a_numbered_page_matches_its_template_page() {
        let made = |title: &str| NewPage {
            title: title.into(),
            kind: "text".into(),
            source: Source::Manual,
            feed: None,
            id: None,
            stale_after_seconds: None,
            template: None,
            settings: None,
        };
        let pick = |on: &str| {
            let mut p = page("p", Source::Manual);
            p.title = on.into();
            pick_page(vec![made("Temp"), made("Humidity")], &p).unwrap().title
        };
        assert_eq!(pick("Humidity"), "Humidity");
        assert_eq!(
            pick("Humidity 2"),
            "Humidity",
            "numbered when the title was taken"
        );
        assert_eq!(pick("Temp 12"), "Temp");
        assert_eq!(pick("Renamed"), "Temp", "else the first, as before");
    }
}
