//! Editing a page: what the editor on Pages holds, how it keeps in step with the hub, and what saving
//! it sends.
//!
//! The hub's page can change while it is being edited: from another computer, or by a save of its own.
//! So the editor keeps a base for each unit it holds (the title, the source, the template's answers and
//! the typed-in content): what the hub had when that unit was last in step. A unit is changed when it
//! differs from its base, saving sends exactly the changed ones, and an unchanged one follows the hub.

use std::time::Instant;

use hub_core::api::{NewPage, PageChange, PageContentInput, PageView};
use hub_core::model::{clean_title, Settings, StoredContent};
use hub_core::Source;
use hub_protocol::limits::MAX_TITLE_LEN;
use hub_protocol::{DataQuality, Timestamp};
use hub_templates::Template;

use super::{Busy, Confirm, Model, Op, Refresh, Section};
use crate::field::{Field, FieldId};
use crate::forms::{ContentEdit, FormError, TemplateForm};
use crate::guidance::{Guidance, Next, Tone};

/// How the editor's boxes read, to tell what was changed. Spaces round the words don't count.
#[derive(Clone, Debug, PartialEq)]
pub struct EditState {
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
        Units {
            title: self.title && other.title,
            source: self.source && other.source,
            answers: self.answers && other.answers,
            content: self.content && other.content,
        }
    }

    fn or(self, other: Units) -> Units {
        Units {
            title: self.title || other.title,
            source: self.source || other.source,
            answers: self.answers || other.answers,
            content: self.content || other.content,
        }
    }

    fn not(self) -> Units {
        Units {
            title: !self.title,
            source: !self.source,
            answers: !self.answers,
            content: !self.content,
        }
    }
}

/// A save under way.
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

/// A page being edited.
#[derive(Clone, Debug)]
pub struct EditPage {
    /// The page as the hub had it when each unit was last in step with it.
    base: PageView,
    /// How the boxes read for `base`.
    shown: EditState,
    /// The units another computer changed under changes here: saving replaces what it did.
    elsewhere: Units,
    /// The units sent since the hub last told what it has. That it has something else then is this
    /// editor's own doing.
    sent: Units,
    /// The last save failed, and there are still changes to save.
    not_saved: bool,
    pub id: String,
    pub kind: String,
    pub feed: Option<String>,
    /// The template the page was made from, if it has one.
    pub template_id: Option<String>,
    /// Its settings form, when the app has the template.
    pub form: Option<TemplateForm>,
    pub title: Field,
    /// Where the content comes from, for a page with no settings form to say.
    pub source: Source,
    /// Whether there are sample figures to offer.
    pub can_demo: bool,
    /// An editor for typed-in content, for the four shapes.
    pub content: Option<ContentEdit>,
    /// What the last save found wrong with what was entered.
    pub error: Option<FormError>,
}

/// The content someone typed in, which is all of it that the editor holds: a helper's isn't edited.
fn typed_in(p: &PageView) -> Option<(Option<&serde_json::Value>, Option<&str>)> {
    p.content
        .as_ref()
        .filter(|c| c.quality == DataQuality::Manual)
        .map(|c| (c.data.as_ref(), c.note.as_deref()))
}

/// Puts `new` in a box, unless it says that already: then the caret stays where it is.
fn refill(old: &mut Field, new: Field) {
    if old.trimmed() != new.trimmed() {
        *old = new;
    }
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
            elsewhere: Units::default(),
            sent: Units::default(),
            not_saved: false,
            content: ContentEdit::for_page(p, hub_now),
            error: None,
            id: p.id.clone(),
            kind: p.kind.clone(),
            feed: p.feed.clone(),
            template_id: p.template.clone(),
            form,
            title,
            source: p.source,
            // Sample figures only exist for usage pages.
            can_demo: p.source == Source::Demo || usage::usage_service(p).is_some(),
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

    fn changed(&self) -> Units {
        let mine = self.state();
        Units {
            title: mine.title != self.shown.title,
            // The answers say it for a page with a form.
            source: self.form.is_none() && mine.source != self.shown.source,
            answers: mine.answers != self.shown.answers,
            // Its boxes don't show, and it isn't sent, while the content comes from elsewhere.
            content: mine.texts != self.shown.texts && self.effective_source() == Source::Manual,
        }
    }

    /// Whether anything here differs from what the hub has.
    pub fn is_changed(&self) -> bool {
        self.changed().any()
    }

    /// Whether saving would replace something another computer changed meanwhile.
    pub fn changed_elsewhere(&self) -> bool {
        self.elsewhere.both(self.changed()).any()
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
        if self.feed.is_some() {
            out.push(Source::Helper);
        }
        if self.can_demo {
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
        let template = self.form.as_ref().map(|f| f.template.clone());
        let fresh = Self::open(hub, template, hub_now);
        let mine = self.changed();
        // Following another computer to a source other than typed in would take away boxes that
        // someone is typing in. The changed source is one to settle by saving or discarding.
        let hold = mine.content && fresh.effective_source() != Source::Manual;
        let settings = |p: &PageView| p.settings.clone().unwrap_or_default();
        let moved = Units {
            title: self.base.title != hub.title,
            source: self.base.source != hub.source,
            answers: settings(&self.base) != settings(hub),
            content: typed_in(&self.base) != typed_in(hub),
        };
        // After a save that failed, `shown` was what it sent, which the hub may not have.
        let news = moved.or(self.sent);
        self.base = hub.clone();
        self.shown.title = fresh.shown.title;
        self.shown.source = fresh.shown.source;
        self.shown.answers = fresh.shown.answers;
        if !mine.title {
            refill(&mut self.title, fresh.title);
        }
        if !mine.source && !hold {
            self.source = fresh.source;
        }
        if !mine.answers && !hold && news.answers {
            self.form = fresh.form;
        }
        // Only when it is new: reset times read differently as time passes.
        if news.content {
            self.shown.texts = fresh.shown.texts;
            let texts = self.content.as_ref().map(ContentEdit::texts).unwrap_or_default();
            if !mine.content || texts == self.shown.texts {
                match (&mut self.content, fresh.content) {
                    (Some(old), Some(new)) => old.take(new),
                    (old, new) => *old = new,
                }
            }
        }
        let theirs = Units {
            content: moved.content || hold,
            ..moved
        };
        self.elsewhere = self
            .elsewhere
            .or(theirs.both(self.sent.not()))
            .both(self.changed());
        self.sent = Units::default();
        self.not_saved &= self.is_changed();
    }

    /// The hub has taken what was sent. Anything typed since then is a change to that.
    fn saved(&mut self, done: &Saving) {
        self.base = done.page.clone();
        self.shown = done.sent.clone();
        let typed_since = self.title.trimmed() != done.sent.title;
        self.shown.title.clone_from(&done.page.title);
        if !typed_since {
            let mut title = Field::new(MAX_TITLE_LEN * 4);
            title.set(&done.page.title);
            refill(&mut self.title, title);
        }
        self.elsewhere = Units::default();
        self.sent = done.units;
        self.not_saved = false;
    }

    /// The hub may or may not have what was sent: a lost answer looks like a lost request. Until it
    /// says, whatever was typed since is a change, also where it is what the hub had before.
    fn save_failed(&mut self, tried: &Saving) {
        let mine = self.state();
        let same = self.changed().not();
        if same.title && mine.title != tried.sent.title {
            self.shown.title.clone_from(&tried.sent.title);
        }
        if same.source && mine.source != tried.sent.source {
            self.shown.source = tried.sent.source;
        }
        if same.answers && mine.answers != tried.sent.answers {
            self.shown.answers.clone_from(&tried.sent.answers);
        }
        if same.content && mine.texts != tried.sent.texts {
            self.shown.texts.clone_from(&tried.sent.texts);
        }
        self.sent = tried.units;
        self.not_saved = true;
    }

    /// Back to what the hub has.
    fn discard(&mut self, hub_now: Option<Timestamp>) {
        let template = self.form.as_ref().map(|f| f.template.clone());
        *self = Self::open(&self.base, template, hub_now);
    }

    /// Works out what saving sends, or what is wrong with it: the changed units and nothing else, so
    /// that a page renamed on another computer keeps its new name when only its text is changed here.
    fn plan(&self, hub_now: Option<Timestamp>) -> Result<Plan, FormError> {
        let (page, changed) = (&self.base, self.changed());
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
                if change.title.is_none()
                    && before.as_deref() != Some(mine.title.as_str())
                    && mine.title != page.title
                {
                    change.title = Some(mine.title);
                }
                change.settings = mine.settings.filter(|s| *s != stored);
                source = mine.source;
            }
            None if changed.source || changed.content => source = self.effective_source(),
            None => {}
        }
        change.source = Some(source).filter(|s| *s != page.source);
        Ok(Plan {
            content: self.plan_content(source, changed.content, hub_now)?,
            change,
        })
    }

    fn plan_content(
        &self,
        source: Source,
        typed: bool,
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
        // from the editor. A page with nothing typed in yet and a blank editor stays as it is.
        if !(typed || page.source != Source::Manual) || !(stored || !editor.is_blank()) {
            return Ok(None);
        }
        let built = editor.build(hub_now)?;
        let unchanged = kept.is_some_and(|c| c.data == built.data && c.note == built.note);
        Ok((!unchanged).then_some(built))
    }
}

/// What saving an edit sends.
struct Plan {
    change: PageChange,
    content: Option<PageContentInput>,
}

impl Plan {
    fn is_empty(&self) -> bool {
        self.change == PageChange::default() && self.content.is_none()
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
        if e.is_changed() && !sent {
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
            units: e.changed(),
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
    pub(super) fn edit_saved(&mut self, done: &Saving) {
        if let Some(e) = self.editor(&done.id) {
            e.saved(done);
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

    /// A save failed. What it was to send stays in the editor. If another page was opened meanwhile,
    /// this one comes back, unless that one has changes of its own by now.
    pub(super) fn edit_failed(&mut self, tried: &Saving, why: &Guidance) {
        if let Some(e) = self.editor(&tried.id) {
            e.save_failed(tried);
        }
        if let Some(kept) = self.unsaved.iter().position(|e| e.id == tried.id) {
            if !self.edit.as_ref().is_some_and(EditPage::is_changed) {
                let e = self.unsaved.remove(kept);
                self.selected = Some((e.id.clone(), 0));
                self.edit = Some(e);
            }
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

    /// What a refresh means for the pages being edited: each follows the hub (see `EditPage::follow`).
    /// If one has gone, its changes went with it, and that is said.
    pub(super) fn follow_edited_pages(&mut self, new: &Refresh) {
        let hub_now = Some(new.status.now);
        let showing = self.edit.take();
        let was_showing = showing.is_some();
        let kept = std::mem::take(&mut self.unsaved);
        for (i, mut e) in showing.into_iter().chain(kept).enumerate() {
            let Some(page) = new.pages.iter().find(|p| p.id == e.id) else {
                self.drop_edit_notice(&e.id);
                if e.is_changed() {
                    self.add_edit_notice(
                        &e.id,
                        Guidance {
                            tone: Tone::Problem,
                            title: format!("{} is no longer on the hub", e.base.title),
                            detail:
                                "It may have been removed from another computer. Your changes to it weren't \
                                     saved."
                                    .into(),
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
            } else if e.is_changed() {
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
    use super::super::tests::{connected, page, refresh, with_content};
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
    fn a_failed_save_brings_back_a_page_that_was_left_and_names_it() {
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
        assert_eq!(m.edit.as_ref().unwrap().id, "bins");
        assert_eq!(words(&m), "Two");
        assert_eq!(m.edit_notices[0].words.title, "Bins wasn't saved");

        // Unless the page it was left for has changes too: then it waits to be selected.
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
