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
use hub_protocol::shapes::KIND_LAYOUT;
use hub_protocol::{DataQuality, Timestamp};
use hub_templates::Template;

use super::{Busy, Confirm, LastSave, Model, Op, Refresh, Section, Unsaved};
use crate::field::{refill, Field, FieldId};
use crate::forms::{ContentEdit, FormError, SentReset, TemplateForm};
use crate::guidance::{Guidance, Next, Tone};

/// The hub software that takes a change to a page and its content in one request.
const IN_ONE_HUB: &str = "0.2.0";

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

    /// The units that sending these sets on the hub. A new source also decides the content, as the hub
    /// drops what came from the old one.
    fn sets(self) -> Units {
        Units {
            content: self.content || self.source,
            ..self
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
    /// The reset times that went, so that "2 h" goes on meaning the moment it was saved as.
    resets: Vec<SentReset>,
    /// It failed without the hub refusing it, or after a first request that the hub may have taken.
    unsure: bool,
    /// The hub has turned out to have the source, but not the sample figures for it.
    half: bool,
    /// All of it went in one request, so the hub has either all of it or none.
    in_one: bool,
}

impl Saving {
    /// Whether it takes two requests: the page, and then its content or the sample figures.
    fn in_two(&self) -> bool {
        if self.in_one {
            return false;
        }
        if self.units.source && self.page.source == Source::Demo {
            return true;
        }
        self.units.content && (self.units.title || self.units.source || self.units.answers)
    }

    /// Whether the hub has only the first half of this. A change to sample data is two requests, the
    /// source and then the figures, and a page left without its figures gets them by saving again.
    fn half_done(&self, hub: &PageView) -> bool {
        self.units.source
            && self.page.source == Source::Demo
            && hub.source == Source::Demo
            && hub.content.is_none()
            && usage::usage_service(hub).is_some()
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
/// What Save would do now is worked out in one place, [`EditPage::would_save`]: what it sends, the
/// units that sets on the hub, and whether that deletes typed-in content. The buttons, the remarks by
/// them, the question on leaving the page and the save itself all go by that answer.
///
/// Three things are kept about the hub, each the only record of what it says. `base` is the page as
/// the hub last had it. `shown` is how the boxes read when they were filled from that, as what is
/// typed can't always be compared with what is stored (a reset time reads as "2 h" and then "1 h
/// 59 min"). `failed` is every save since then whose outcome isn't known: a lost answer looks just
/// like a lost request, so the hub may have what any of them sent, or none of it.
///
/// A unit is touched when its boxes differ from `shown`, or when a failed save sent it: it is then
/// **unsettled**, as there is nothing sure to compare it with. Saving sends every touched unit that
/// says something other than `base` does, and an unsettled one whatever it says: sending the hub what
/// it already has does no harm, and leaving it out could leave the failed save's words there. What
/// differs only in how it is written ("+42" over "42") isn't sent, and isn't a change.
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
/// - **Title, source and content** go by the table. A hub older than 0.2.0 is sent the page's title, source
///   and settings together and then its content, so the first can get there without the second: the title is
///   then in step while the content is still changed, which falls out of settling each unit alone.
/// - **A source** takes the content with it: the hub drops what came from the old source. So once a
///   source is unsettled the content may be gone, and it is sent too if it is to be typed in; and the
///   hub having no content after a source sent from here is no other computer's doing.
/// - **Sample data** is, for such a hub, the source and then its figures, so on a page that takes those the
///   source has only got there once the hub has some. Until then it stays unsettled, and saving sends both
///   again.
/// - **Typed-in content** whose boxes a source chosen since has hidden is kept, and counts as held,
///   until a save sends that source: that deletes it, here and on the hub, and is said beforehand.
/// - **A template's answers** decide the source and often the title, so one change to them can send
///   three units. All three are unsettled if it fails, and saving the old answers again sends the old
///   title and source with them. Neither has a box of its own then, so once settled they follow the hub.
///
/// A good save is the first row of the table without the wait: `base` becomes the page it made, and
/// only what was typed since is a change. Content saved without its source is the exception: another
/// computer may just have switched the page to sample data, and a hub older than 0.2.0 then takes the words
/// as that. (A newer one is told which source they are for, and refuses them.) So if the first refresh after
/// it has another source, the words are kept, as a change.
///
/// A **Custom layout** page has no typed-in content, and is the one kind whose template can change: its
/// design is replaced, here or on another computer, with the template that came from. Its form then goes, and
/// the new template's comes when nothing here is changed.
///
/// A unit that isn't touched follows the hub, and one that saving sets and that moved on the hub, to
/// something no save from here sent, was changed elsewhere.
#[derive(Clone, Debug)]
pub struct EditPage {
    base: PageView,
    shown: EditState,
    failed: Vec<Saving>,
    /// The units another computer changed under changes here: saving replaces what it did.
    elsewhere: Units,
    /// The last save failed, and there are still changes to save.
    not_saved: bool,
    /// Content went to the hub without a source, and no refresh has shown the page since.
    unseen: bool,
    /// What was typed since the save under way was sent is to go once that is done.
    let_go: bool,
    /// The hub's clock when this last heard from it.
    clock: Option<Timestamp>,
    pub id: String,
    /// The settings form of the template the page was made from, when the app has that.
    pub form: Option<TemplateForm>,
    /// The app has a template of that name, but another version of it, whose form isn't this page's.
    pub other_version: bool,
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
            unseen: false,
            let_go: false,
            clock: hub_now,
            // A design says what a Custom layout page shows, and its figures come from a helper.
            content: ContentEdit::for_page(p, hub_now).filter(|_| p.kind != KIND_LAYOUT),
            error: None,
            id: p.id.clone(),
            form,
            other_version: false,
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

    /// Lets go of the form if it is this template's, which this computer couldn't keep. The rest of the page can
    /// still be changed.
    pub(super) fn drop_form_of(&mut self, template: &Template) {
        if self.form.as_ref().is_some_and(|f| f.template == *template) {
            self.drop_form();
        }
    }

    /// Lets go of the form. True if answers changed in it went too.
    fn drop_form(&mut self) -> bool {
        let changed = self.state().differs(&self.shown).answers;
        self.form = None;
        self.shown.answers = None;
        self.error = None;
        changed
    }

    /// Whether the hub's page is the one this was opened on. An id can be used again once its page is
    /// removed, and a page never changes any of these. Only a Custom layout page gets another template, with
    /// a new design.
    fn is_for(&self, hub: &PageView) -> bool {
        let template = |p: &PageView| p.template.clone().filter(|_| p.kind != KIND_LAYOUT);
        let made_as = |p: &PageView| (p.kind.clone(), p.feed.clone(), template(p));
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

    /// The units that saving is for, before it is known whether they say anything new.
    fn to_send(&self) -> Units {
        let touched = self.touched();
        Units {
            // Its boxes don't show, and it isn't sent, while the content comes from elsewhere.
            content: touched.content && self.effective_source() == Source::Manual,
            ..touched
        }
    }

    /// What Save would do now. This is the only place that says.
    fn would_save(&self, hub_now: Option<Timestamp>) -> WouldSave {
        let plan = self.plan(hub_now);
        // The source that goes, if one does.
        let (units, source) = match &plan {
            Ok(p) => (p.units(), p.change.source),
            // As far as can be told until what is wrong is put right.
            Err(_) => {
                let mut units = self.to_send();
                let source = (units.source || units.answers)
                    .then_some(self.effective_source())
                    .filter(|s| units.source || *s != self.base.source);
                units.source |= source.is_some();
                (units, source)
            }
        };
        let sets = units.sets();
        let typed_here = self.content.as_ref().is_some_and(|c| !c.is_blank());
        let typed_there = || {
            let mut pages = self.failed.iter().map(|s| &s.page).chain([&self.base]);
            pages.any(|p| typed_in(p).is_some())
        };
        WouldSave {
            deletes: source.is_some_and(|s| s != Source::Manual) && (typed_here || typed_there()),
            leaves: self.touched().content
                && typed_here
                && !sets.content
                && self.effective_source() != Source::Manual,
            sets,
            plan,
        }
    }

    /// Whether anything here differs from what the hub has, or may.
    pub fn is_changed(&self) -> bool {
        self.would_save(self.clock).sets.any()
    }

    /// Whether closing the editor would lose something: a change, or words typed into boxes that a
    /// choice since has hidden.
    pub fn holds_changes(&self) -> bool {
        let would = self.would_save(self.clock);
        would.sets.any() || would.leaves
    }

    /// Whether saving would replace something another computer changed meanwhile.
    pub fn changed_elsewhere(&self) -> bool {
        self.elsewhere.both(self.would_save(self.clock).sets).any()
    }

    /// Whether saving deletes content that was typed in, here or on the hub, by its new source.
    pub fn deletes_typing(&self) -> bool {
        self.would_save(self.clock).deletes
    }

    /// Whether a save failed, and what it was to send is still here.
    pub fn not_saved(&self) -> bool {
        self.not_saved && self.is_changed()
    }

    /// Whether the hub may have something from a failed save that `base` hasn't.
    pub fn in_doubt(&self) -> bool {
        self.failed
            .iter()
            .any(|s| s.unsure && page_differs(&s.page, &self.base).any())
    }

    /// What is known of the changes that a save failed to send, if there are any.
    fn why_not_saved(&self) -> Option<Unsaved> {
        self.not_saved().then(|| {
            if self.failed.iter().any(|s| s.unsure) {
                Unsaved::Unsure
            } else if self.failed.iter().any(|s| s.half) {
                Unsaved::NoSample
            } else {
                Unsaved::NotSent
            }
        })
    }

    /// Whether the hub has this page as sample data without the sample figures, which saving again sends.
    pub fn lacks_sample(&self) -> bool {
        self.why_not_saved() == Some(Unsaved::NoSample)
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
        let mut out = Vec::new();
        if self.kind() != KIND_LAYOUT {
            out.push(Source::Manual);
        }
        if self.feed().is_some() {
            out.push(Source::Helper);
        }
        // Sample figures only exist for usage pages.
        if self.base.source == Source::Demo || usage::usage_service(&self.base).is_some() {
            out.push(Source::Demo);
        }
        // The hub takes a Custom layout page from a helper or as sample data only.
        if self.kind() != KIND_LAYOUT {
            out.push(Source::None);
        }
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
    /// to be compared with it from now on. True if text that was just saved isn't what the page shows,
    /// as another computer had switched its source: it is still here, to save again.
    fn follow(&mut self, hub: &PageView, hub_now: Option<Timestamp>) -> bool {
        let mine = self.state();
        let would = self.would_save(hub_now);
        let displaced = std::mem::take(&mut self.unseen)
            && hub.source != Source::Manual
            // Nor is it from here, by a save whose answer was lost.
            && !self.failed.iter().any(|s| s.page.source == hub.source)
            && self.effective_source() == Source::Manual
            && self.content.as_ref().is_some_and(|c| !c.is_blank());
        let mut landed = Units::default();
        let mut resets = Vec::new();
        let mut half = None;
        let moved = page_differs(&self.base, hub);
        // What the hub has that no save from here sent.
        let mut theirs = moved;
        for s in &self.failed {
            let same = ALL.but_not(page_differs(&s.page, hub));
            let mut got = same.both(s.units.sets());
            if s.half_done(hub) {
                got.source = false;
                half = Some(Saving {
                    units: Units {
                        source: true,
                        ..Units::default()
                    },
                    page: hub.clone(),
                    unsure: false,
                    half: true,
                    ..s.clone()
                });
            }
            if got.content {
                resets.extend(s.resets.iter().cloned());
            }
            landed = landed.or(got.but_not(s.typed_since(&mine)));
            theirs = theirs.but_not(same);
            // Whatever another computer had done to these, that save replaced.
            self.elsewhere = self.elsewhere.but_not(got);
        }
        // What says the same as the hub did, written another way, is no reason to miss its news.
        let mut held = would.sets;
        held.content |= would.leaves;
        let mut kept = self.touched().both(held.or(ALL.but_not(moved))).but_not(landed);
        kept.content |= displaced;
        self.rebase(hub, kept, hub_now);
        self.failed.extend(half);
        if let Some(content) = self.content.as_mut().filter(|_| kept.content) {
            content.keep_resets(&resets);
        }
        let (touched, would) = (self.touched(), self.would_save(hub_now));
        if theirs.content && would.sets.source {
            // What the new source here would delete isn't what it was when that was chosen.
            theirs.source |= self.form.is_none();
            theirs.answers |= self.form.is_some();
            theirs.content = touched.content;
        }
        // The answers may come to decide the title and the source, whatever they say just now.
        let answers = touched.answers && self.form.is_some();
        let mut at_stake = touched.or(would.sets);
        at_stake.title |= answers;
        at_stake.source |= answers;
        self.elsewhere = self.elsewhere.or(theirs).both(at_stake);
        self.not_saved &= would.sets.any();
        displaced
    }

    /// The hub has taken what was sent. Anything typed since then is a change to that.
    fn saved(&mut self, done: &Saving, hub_now: Option<Timestamp>) {
        let sets = done.units.sets();
        let since = done.typed_since(&self.state());
        let hidden = self.touched().content && !sets.content && self.effective_source() != Source::Manual;
        let kept = if std::mem::take(&mut self.let_go) {
            Units::default()
        } else {
            Units {
                // Words in boxes that don't show weren't sent, and are still here.
                content: since.content || hidden,
                ..since
            }
        };
        self.rebase(&done.page, kept, hub_now);
        if let Some(content) = self.content.as_mut().filter(|_| kept.content) {
            content.keep_resets(&done.resets);
        }
        self.unseen = !done.units.source && (done.units.content || self.unseen);
        self.elsewhere = self.elsewhere.but_not(sets);
        self.not_saved = false;
    }

    /// Whether leaving the page would lose something. What is being saved isn't lost: that is kept
    /// until the hub has it.
    fn would_lose(&self, going: Option<&Saving>, hub_now: Option<Timestamp>) -> bool {
        match going {
            Some(saving) => {
                let mut after = self.clone();
                after.saved(saving, hub_now);
                after.holds_changes()
            }
            None => self.holds_changes(),
        }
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
        // An untouched reset time reads differently as time passes, here as in what the hub has.
        if let Some(content) = &mut self.content {
            content.renew_resets(hub_now);
        }
        self.base = fresh.base;
        self.clock = fresh.clock;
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
        self.shown.texts = fresh.shown.texts;
        if !kept.content || self.state().texts == self.shown.texts {
            match (&mut self.content, fresh.content) {
                (Some(old), Some(new)) => old.take(new),
                (old, new) => *old = new,
            }
        }
    }

    /// The hub may or may not have what was sent, until it says.
    fn save_failed(&mut self, tried: &Saving, unsure: bool) {
        self.failed.push(Saving {
            unsure,
            ..tried.clone()
        });
        self.not_saved = true;
        self.let_go = false;
    }

    /// Back to what the hub last had. If a failed save got there after all, the next refresh brings
    /// that, and it is still known for this editor's own doing.
    fn discard(&mut self, hub_now: Option<Timestamp>) {
        let template = self.form.as_ref().map(|f| f.template.clone());
        let (mut failed, unseen) = (std::mem::take(&mut self.failed), self.unseen);
        for s in &mut failed {
            s.units = Units::default();
        }
        *self = Self::open(&self.base, template, hub_now);
        (self.failed, self.unseen) = (failed, unseen);
    }

    /// Works out what saving sends, or what is wrong with it, for [`EditPage::would_save`]: the changed
    /// units and nothing else, so that a page renamed on another computer keeps its new name when only
    /// its text is changed here. An unsettled unit goes even where it is the same as `base`.
    fn plan(&self, hub_now: Option<Timestamp>) -> Result<Plan, FormError> {
        let (page, changed, unsettled) = (&self.base, self.to_send(), self.unsettled());
        let mut change = PageChange::default();
        if changed.title {
            let typed = self.title.trimmed();
            let title = clean_title(typed).filter(|_| typed.chars().count() <= MAX_TITLE_LEN);
            let title = title.ok_or_else(bad_title)?;
            change.title = Some(title).filter(|t| unsettled.title || *t != page.title);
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
                expect_source: None,
            }));
        }
        let built = editor.build(hub_now)?;
        let unchanged = kept.is_some_and(|c| c.data == built.data && c.note == built.note);
        Ok((unsettled || !unchanged).then_some(built))
    }
}

/// What Save would do now: see [`EditPage::would_save`].
struct WouldSave {
    /// What it sends, or what is wrong with what was entered.
    plan: Result<Plan, FormError>,
    /// The units it sets on the hub.
    sets: Units,
    /// It deletes content that was typed in, here or on the hub, by its new source.
    deletes: bool,
    /// Words are left here that it neither sends nor deletes, as their boxes are hidden.
    leaves: bool,
}

/// What saving an edit sends.
struct Plan {
    change: PageChange,
    content: Option<PageContentInput>,
}

impl Plan {
    /// What goes to the hub: the change, then any content for a second request. A hub that can (`in_one`)
    /// takes it all together, and is told which source the content is for.
    fn requests(mut self, in_one: bool, page: &PageView) -> (PageChange, Option<PageContentInput>) {
        if !in_one {
            return (self.change, self.content);
        }
        let source = self.change.source.unwrap_or(page.source);
        if let Some(content) = &mut self.content {
            content.expect_source = Some(source);
        }
        if self.change != PageChange::default() {
            let sample = || {
                usage::usage_service(page)
                    .filter(|_| self.change.source == Some(Source::Demo))
                    .map(usage::provider::demo_content)
            };
            self.change.content = self.content.take().or_else(sample);
        }
        (self.change, self.content)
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

/// Whether a template's form is one for this page: it takes the answers the page has, and makes a page of its
/// kind, feed and source from them. With another source the form would say the wrong one, and saving any
/// answer would switch the page to it. A page records its template's id and answers but not which version of the template
/// it came from, and an imported one can be another version. Any that passes this shows and saves the answers
/// as they are.
fn form_fits(t: &Template, page: &PageView) -> bool {
    let stored = page.settings.clone().unwrap_or_default();
    let made = t.make_pages(&stored);
    made.is_ok_and(|m| pick_page(m, page).is_some_and(|p| p.source == page.source))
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

/// Where changes that aren't on the hub are.
fn kept_words(aside: bool) -> &'static str {
    if aside {
        "Your changes are kept: select the page to see them."
    } else {
        "Your changes are still in the editor."
    }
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

    /// The changes a page holds that a save failed to send, or that aren't in view and aren't being saved.
    pub(super) fn why_unsaved(&self, id: &str) -> Option<Unsaved> {
        let aside = || {
            let e = self.unsaved.iter().find(|e| e.id == id)?;
            let kept = e.holds_changes() && self.being_saved(id).is_none();
            e.why_not_saved().or(kept.then_some(Unsaved::NotSent))
        };
        let open = self.edit.iter().find(|e| e.id == id);
        open.and_then(EditPage::why_not_saved).or_else(aside)
    }

    /// The pages with changes that aren't on the hub yet, by title, in the editor or kept aside.
    pub(super) fn changed_pages(&self) -> Vec<String> {
        let editors = self.edit.iter().chain(&self.unsaved);
        editors
            .filter(|e| e.holds_changes() || self.being_saved(&e.id).is_some())
            .map(|e| e.base.title.clone())
            .collect()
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
        if e.would_lose(self.being_saved(&e.id), self.hub_now(now)) {
            self.confirm = Some(Confirm::DiscardEdit {
                title: e.base.title.clone(),
                then: id.to_string(),
                last_save: self.last_save(e),
            });
            return;
        }
        self.begin_edit(id, now);
    }

    fn last_save(&self, e: &EditPage) -> LastSave {
        if self.being_saved(&e.id).is_some() {
            LastSave::Going
        } else if e.in_doubt() {
            LastSave::Unsure
        } else {
            LastSave::Known
        }
    }

    /// Keeps the question on leaving a page true when a save ends, or the hub answers, while it is open.
    fn reword_leaving(&mut self) {
        let Some(now) = self.edit.as_ref().map(|e| self.last_save(e)) else {
            return;
        };
        if let Some(Confirm::DiscardEdit { last_save, .. }) = &mut self.confirm {
            *last_save = now;
        }
    }

    /// The answer to that question: `then` is opened when Pages is next drawn.
    pub(super) fn discard_and_select(&mut self, then: String) {
        if let Some(e) = self.edit.as_mut() {
            e.let_go = true;
        }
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
            let mut e = self.unsaved.remove(kept);
            e.let_go = false;
            self.edit = Some(e);
            return;
        }
        self.edit = Some(self.fresh_editor(&self.pages()[at], self.hub_now(now)));
    }

    /// An editor for a page, with its template's form if the one here is for it.
    fn fresh_editor(&self, p: &PageView, hub_now: Option<Timestamp>) -> EditPage {
        let named = p.template.as_deref();
        let here = named.and_then(|id| self.add.templates.iter().find(|t| t.id == id));
        // Those that come with the app never change without a new id.
        let fits = here.filter(|t| !self.is_imported(&t.id) || form_fits(t, p));
        EditPage {
            other_version: here.is_some() && fits.is_none(),
            ..EditPage::open(p, fits.cloned(), hub_now)
        }
    }

    /// Checks the edit and saves what was changed.
    pub fn save_edit(&mut self, now: Instant) -> Option<Op> {
        if self.busy.is_some() {
            return None;
        }
        let hub_now = self.hub_now(now);
        let in_one = self.hub_at_least(IN_ONE_HUB);
        let e = self.edit.as_mut()?;
        let would = e.would_save(hub_now);
        let plan = match would.plan {
            Ok(p) => p,
            Err(wrong) => {
                e.error = Some(wrong);
                return None;
            }
        };
        if !would.sets.any() {
            // Enter was pressed. What is here stays as it is.
            e.error = None;
            return None;
        }
        let resets = match (&mut e.content, &plan.content) {
            (Some(editor), Some(sent)) => editor.sent_resets(sent),
            _ => Vec::new(),
        };
        let page = plan.applied(&e.base, hub_now);
        let saving = Saving {
            id: e.id.clone(),
            title: e.base.title.clone(),
            sent: e.state(),
            units: plan.units(),
            page,
            resets,
            unsure: false,
            half: false,
            in_one,
        };
        let (change, content) = plan.requests(in_one, &e.base);
        let id = saving.id.clone();
        let done = format!("Saved {}. {}", saving.page.title, self.next_poll_text());
        self.notice = None;
        self.drop_edit_notice(&id);
        self.start(
            Busy::SavingPage {
                done,
                saving: Box::new(saving),
            },
            Op::SaveEdit { id, change, content },
        )
    }

    /// The hub has a page's changes. Its own list says so from now on too, for a refresh that doesn't
    /// come.
    pub(super) fn edit_saved(&mut self, done: &Saving, now: Instant) {
        let hub_now = self.hub_now(now);
        if let Some(e) = self.editor(&done.id) {
            e.saved(done, hub_now);
        }
        // One kept aside has done its work, unless it holds more than was sent, or what it sent may yet
        // turn out not to be shown.
        self.unsaved
            .retain(|e| e.id != done.id || e.unseen || e.holds_changes());
        self.drop_edit_notice(&done.id);
        self.reword_leaving();
        if let Some(r) = self.last.as_mut() {
            if let Some(p) = r.pages.iter_mut().find(|p| p.id == done.id) {
                *p = done.page.clone();
            }
        }
    }

    /// A save failed. What it was to send stays in the editor. If another page was opened meanwhile, it
    /// is kept aside for when its own is selected again: someone may be typing in the open one.
    /// `answered` is whether the hub refused it, rather than didn't say.
    pub(super) fn edit_failed(&mut self, tried: &Saving, why: &Guidance, answered: bool) {
        let unsure = !answered || tried.in_two();
        if let Some(e) = self.editor(&tried.id) {
            e.save_failed(tried, unsure);
        }
        self.reword_leaving();
        let aside = self.unsaved.iter().any(|e| e.id == tried.id);
        let reason = if why.next == Next::PairAgain {
            "The hub didn't accept this computer.".to_string()
        } else {
            format!("{}. {}", why.title, why.detail)
        };
        let kept = kept_words(aside);
        self.add_edit_notice(
            &tried.id,
            Guidance {
                tone: why.tone,
                title: if unsure {
                    format!("{} may not have been saved", tried.title)
                } else {
                    format!("{} wasn't saved", tried.title)
                },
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
            let redesigned = e.base.template != page.template;
            // A save that seemed to fail may have got them there first.
            let made = e.form.as_ref().and_then(|f| pick_page(f.check().ok()?, &e.base));
            let landed = made.is_some_and(|p| p.settings == page.settings);
            let lost = redesigned && e.drop_form() && !landed;
            let displaced = e.follow(page, hub_now);
            // Another computer may have changed what the page takes its figures from. An imported template's
            // answers would still say the old source, and put it back.
            let stale = |f: &TemplateForm| self.is_imported(&f.template.id) && !form_fits(&f.template, page);
            if e.form.as_ref().is_some_and(stale) && !e.touched().answers {
                e.drop_form();
                e.other_version = true;
            }
            if redesigned && !e.holds_changes() {
                e = self.fresh_editor(page, hub_now);
            }
            if failed && !e.not_saved {
                // The hub has it after all.
                self.drop_edit_notice(&e.id);
            }
            // After that, as the failed save may have been of nothing but these.
            if lost {
                self.add_edit_notice(
                    &e.id,
                    Guidance {
                        tone: Tone::Problem,
                        title: format!("{} has a new design", e.base.title),
                        detail: "The settings you had changed for the old one weren't saved.".into(),
                        next: Next::None,
                    },
                );
            }
            let in_view = i == 0 && was_showing;
            if displaced {
                self.add_edit_notice(
                    &e.id,
                    Guidance {
                        tone: Tone::Problem,
                        title: format!("{} was changed on another computer", e.base.title),
                        detail: format!(
                            "Its content comes from somewhere else now, so what you typed may not be shown. {}",
                            kept_words(!in_view)
                        ),
                        next: Next::None,
                    },
                );
            }
            if in_view {
                self.edit = Some(e);
            } else if e.holds_changes() {
                self.unsaved.push(e);
            }
        }
        self.reword_leaving();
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
    use crate::model::{EnrolStage, PendingKeys};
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
        assert!(
            !open(&m).is_changed() && !open(&m).holds_changes(),
            "so Save is off"
        );
        assert!(m.save_edit(now).is_none() && m.busy.is_none());
        assert_eq!(content(&mut m).big_number_mut().unwrap().0.text, "+42");
        // Nor is it held against a new number from another computer.
        let mut p = m.pages()[0].clone();
        p.content.as_mut().unwrap().data = Some(json!({ "value": 43.0, "decimals": 0 }));
        hub_has(&mut m, vec![p], now);
        assert_eq!(content(&mut m).big_number_mut().unwrap().0.text, "43");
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
        assert!(m.page_rows(now)[0].unsaved.is_some());
        assert_eq!(m.edit_notices[0].words.title, "Bins may not have been saved");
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
        assert!(m.page_rows(now)[0].unsaved.is_some());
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
        assert!(m.page_rows(now)[0].unsaved.is_none() && m.edit_notices.is_empty());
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
        assert_eq!(m.edit_notices[0].words.title, "Bins may not have been saved");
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
            m.enrol.ssid.set("Home");
            m.enrol.password.set("correct horse");
        };
        use crate::model::{FeedSteps, ImportStep};
        let import = |m: &mut Model, step: ImportStep| {
            m.open_new_page();
            m.add.import_file = "weather.json".into();
            m.add.import = Some(step);
        };
        let weather = super::super::import::tests::weather;
        let open: [&dyn Fn(&mut Model); 19] = [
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
            // A template file that can't be used, one that would replace another, and one ready to add.
            &|m| {
                let why = crate::templates_store::ReadRefusal::CantOpen;
                import(
                    m,
                    ImportStep::Refused {
                        file: "weather.json".into(),
                        why,
                    },
                );
            },
            &|m| import(m, ImportStep::Replace(weather())),
            &|m| {
                import(m, ImportStep::Replace(weather()));
                m.replace_template();
                assert!(m.add.form.is_some());
            },
            // How to feed the pages it made.
            &|m| {
                m.open_new_page();
                m.add.feed = vec![FeedSteps::new("bins", "text"), FeedSteps::new("bus", "text")];
            },
            // Renaming a display.
            &|m| {
                m.rename = Some(crate::model::Rename {
                    id: "d".into(),
                    name: Field::default(),
                });
            },
            // Replacing a page's design.
            &|m| {
                m.replace = Some(crate::model::Replacing {
                    page: "bins".into(),
                    title: "Bins".into(),
                    file: "bins.json".into(),
                    template: None,
                    chosen: None,
                    step: crate::model::ReplaceStep::NoLayout,
                });
            },
            // Asking whether to remove one.
            &|m| {
                m.add.templates.push(weather().template);
                m.add.imported.push("weather/1".into());
                m.ask_remove_template("weather/1");
                assert!(m.confirm.is_some());
            },
        ];
        let nothing_open = |m: &Model| {
            assert!(!m.add.open && m.add.form.is_none() && m.add.helper_page.is_none());
            assert!(m.add.import.is_none() && m.add.import_file.is_empty() && m.add.feed.is_empty());
            assert!(!m.helper.open && !m.enrol.open && !m.fw.publisher_open && m.replace.is_none());
            assert!(m.rename.is_none());
            assert!(m.fw.label_edit.is_none() && m.key_details.is_none());
            assert!(m.confirm.is_none());
            // Nor is anything left that was made with the old pairing.
            assert!(m.enrol.bundle.is_none() && m.pending_firmware.is_none());
            assert!(m.enrol.stage == EnrolStage::Find && m.enrol.ssid.text.is_empty());
            assert!(m.enrol.loaded.is_none() && m.enrol.password.text.is_empty());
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
                n.detail.contains("Desk's Display firmware is installed, but"),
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

        // The second got there, or an older text is typed again before that is known.
        for (typed, left) in [("Five", false), ("Four", true), ("One", true)] {
            let (mut m, now) = save_lost("Four");
            type_text(&mut m, "Five");
            m.save_edit(now).unwrap();
            lost(&mut m, now);
            type_text(&mut m, typed);
            assert!(open(&m).is_changed(), "{typed}");
            hub_has(&mut m, vec![note("Bins", "Five")], now);
            assert_eq!((words(&m).as_str(), open(&m).is_changed()), (typed, left));
            assert!(!open(&m).changed_elsewhere());
            if left {
                assert_eq!(sent(m.save_edit(now)).1, Some(json!({ "text": typed })));
            }
        }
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
        // The hub keeps that as content with nothing in it.
        let mut emptied = empty();
        emptied.content = Some(StoredContent {
            quality: DataQuality::Manual,
            updated_at: None,
            data: None,
            note: None,
        });
        hub_has(&mut m, vec![emptied], now);
        assert!(words(&m).is_empty() && !open(&m).holds_changes());
        assert!(!open(&m).not_saved() && !open(&m).changed_elsewhere() && !open(&m).deletes_typing());
        assert!(m.save_edit(now).is_none());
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

        // Hidden by the source the page has: Enter, leaving, and saving something else all keep it.
        let (mut m, now) = connected(vec![bins(Source::None), page("other", Source::Manual)]);
        m.keep_selected(now);
        choose(&mut m, Source::Manual);
        type_text(&mut m, "Mine");
        choose(&mut m, Source::None);
        assert!(m.save_edit(now).is_none());
        assert_eq!(words(&m), "Mine", "Enter");
        m.select_page("other", now);
        assert!(m.confirm.is_some(), "leaving asks");
        m.confirm_no();
        m.edit.as_mut().unwrap().title.set("Rubbish");
        assert!(!open(&m).deletes_typing());
        m.save_edit(now).unwrap();
        m.finish(Ok(Outcome::Refreshed(None)), now);
        assert_eq!(words(&m), "Mine", "saving the title");
        // Saving another source takes it, and says so first.
        choose(&mut m, Source::Helper);
        assert!(open(&m).deletes_typing());
        m.save_edit(now).unwrap();
        m.finish(Ok(Outcome::Refreshed(None)), now);
        assert!(words(&m).is_empty() && !open(&m).holds_changes());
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
        assert!(open(&m).deletes_typing());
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

    // ---- what Save would do ----------------------------------------------------------------------

    fn bins(source: Source) -> PageView {
        let mut p = page("bins", source);
        p.title = "Bins".into();
        p.feed = Some("bins".into());
        p
    }

    fn choose(m: &mut Model, source: Source) {
        m.edit.as_mut().unwrap().source = source;
    }

    #[test]
    fn a_half_finished_switch_to_sample_data_is_finished_by_saving_again() {
        let samples = |p: PageView| {
            let figures = json!({ "items": [{ "id": "five-hour", "label": "5 hours", "percent": 17.0 }] });
            with_content(p, DataQuality::Demo, "2026-11-10T19:00:00Z", figures)
        };
        for form in [true, false] {
            let hub = |source: &str| {
                let mut p = claude(source, "Claude");
                if !form {
                    (p.template, p.settings) = (None, None);
                }
                p
            };
            let (mut m, now) = connected(vec![hub("none")]);
            m.keep_selected(now);
            if form {
                answer_source(&mut m, "demo");
            } else {
                choose(&mut m, Source::Demo);
            }
            m.save_edit(now).unwrap();
            lost(&mut m, now);
            // The source got there, and the sample figures that go after it didn't.
            for _ in 0..2 {
                hub_has(&mut m, vec![hub("demo")], now);
                assert!(open(&m).is_changed() && open(&m).not_saved(), "form: {form}");
                assert!(open(&m).lacks_sample());
                assert!(!open(&m).changed_elsewhere() && !open(&m).deletes_typing());
                let (change, _) = sent_whole(m.save_edit(now));
                assert_eq!(change.source, Some(Source::Demo), "which sends them again");
                lost(&mut m, now);
            }
            hub_has(&mut m, vec![samples(hub("demo"))], now);
            assert!(!open(&m).is_changed() && !open(&m).not_saved());
        }
        // A page that has no sample figures to wait for.
        let (mut m, now) = connected(vec![bins(Source::None)]);
        m.keep_selected(now);
        choose(&mut m, Source::Demo);
        m.save_edit(now).unwrap();
        lost(&mut m, now);
        hub_has(&mut m, vec![bins(Source::Demo)], now);
        assert!(!open(&m).is_changed());
    }

    #[test]
    fn saving_says_it_deletes_typing_whatever_the_hub_last_had() {
        // Typed here only, and then another source is chosen.
        for (other, warns) in [(Source::Helper, true), (Source::None, false)] {
            let (mut m, now) = connected(vec![bins(Source::None)]);
            m.keep_selected(now);
            choose(&mut m, Source::Manual);
            type_text(&mut m, "Mine");
            choose(&mut m, other);
            assert_eq!(open(&m).deletes_typing(), warns, "{other:?}");
            assert_eq!(open(&m).is_changed(), warns, "nothing yet is what it was");
            assert_eq!(words(&m), "Mine");
        }
        // Something else being wrong doesn't hide it.
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.section = Section::Pages;
        m.keep_selected(now);
        m.edit.as_mut().unwrap().title.set("");
        assert!(open(&m).is_changed() && !open(&m).deletes_typing());
        choose(&mut m, Source::None);
        assert!(open(&m).is_changed() && open(&m).deletes_typing());
        assert!(m.save_edit(now).is_none() && open(&m).error.is_some());
        // A save whose answer was lost may have put it on the hub.
        let (mut m, now) = connected(vec![bins(Source::None)]);
        m.keep_selected(now);
        choose(&mut m, Source::Manual);
        type_text(&mut m, "Four");
        m.save_edit(now).unwrap();
        lost(&mut m, now);
        type_text(&mut m, "");
        choose(&mut m, Source::None);
        assert!(open(&m).is_changed() && open(&m).deletes_typing());
        assert_eq!(sent_whole(m.save_edit(now)).0.source, Some(Source::None));
    }

    #[test]
    fn enter_with_nothing_to_save_does_nothing() {
        let (mut m, now) = connected(vec![bins(Source::None)]);
        m.keep_selected(now);
        choose(&mut m, Source::Manual);
        type_text(&mut m, "Mine");
        choose(&mut m, Source::None);
        assert!(!open(&m).is_changed());
        assert!(m.save_edit(now).is_none() && m.busy.is_none());
        assert_eq!(words(&m), "Mine", "still there for when typed in is chosen");
        assert!(open(&m).holds_changes());
    }

    #[test]
    fn leaving_a_page_being_saved_asks_about_what_wasnt_sent() {
        let hub = |title: &str| {
            let mut p = bins(Source::None);
            p.title = title.into();
            vec![p, page("other", Source::Manual)]
        };
        let begin = || {
            let (mut m, now) = connected(hub("Bins"));
            m.keep_selected(now);
            choose(&mut m, Source::Manual);
            type_text(&mut m, "Mine");
            choose(&mut m, Source::None);
            m.edit.as_mut().unwrap().title.set("Rubbish");
            assert_eq!(sent(m.save_edit(now)), (Some("Rubbish".into()), None));
            (m, now)
        };
        let (mut m, now) = begin();
        m.select_page("other", now);
        assert!(m.confirm.is_some(), "Mine wasn't sent");
        // Yes: Mine goes, and what was sent still does.
        assert!(m.confirm_yes().is_none());
        m.keep_selected(now);
        hub_has(&mut m, hub("Rubbish"), now);
        m.select_page("bins", now);
        assert_eq!(
            (words(&m).as_str(), open(&m).title.text.as_str()),
            ("", "Rubbish")
        );

        // Kept aside without asking, it is still kept once the save is done.
        let (mut m, now) = begin();
        m.begin_edit("other", now);
        hub_has(&mut m, hub("Rubbish"), now);
        assert_eq!(open(&m).id, "other");
        m.select_page("bins", now);
        assert_eq!(
            (words(&m).as_str(), open(&m).title.text.as_str()),
            ("Mine", "Rubbish")
        );
        assert!(!open(&m).is_changed() && open(&m).holds_changes());
    }

    #[test]
    fn text_saved_on_a_page_switched_to_sample_data_elsewhere_isnt_called_saved() {
        let demo = || {
            let p = bins(Source::Demo);
            // The hub took it as the page's sample figures.
            with_content(
                p,
                DataQuality::Demo,
                "2026-11-10T19:00:00Z",
                json!({ "text": "Four" }),
            )
        };
        // The refresh comes with the answer, or later on its own.
        for at_once in [true, false] {
            let mut start = note("Bins", "One");
            start.feed = Some("bins".into());
            let (mut m, now) = connected(vec![start]);
            m.keep_selected(now);
            type_text(&mut m, "Four");
            assert_eq!(sent_whole(m.save_edit(now)).0, PageChange::default());
            if !at_once {
                m.finish(Ok(Outcome::Refreshed(None)), now);
                m.keep_selected(now);
            }
            hub_has(&mut m, vec![demo()], now);
            if at_once {
                assert!(m.notice.is_none(), "{:?}", m.notice);
            }
            assert_eq!(m.edit_notices.len(), 1);
            let said = &m.edit_notices[0].words;
            assert!(
                said.title.contains("Bins was changed on another computer"),
                "{said:?}"
            );
            assert!(said.detail.contains("may not be shown"), "{said:?}");
            assert_eq!(words(&m), "Four");
            assert!(open(&m).is_changed() && open(&m).changed_elsewhere());
            let (change, content) = sent_whole(m.save_edit(now));
            assert_eq!(change.source, Some(Source::Manual), "which puts it right");
            assert_eq!(content, Some(json!({ "text": "Four" })));
        }
        // Nor on a page that was left meanwhile.
        for at_once in [true, false] {
            let mut start = note("Bins", "One");
            start.feed = Some("bins".into());
            let (mut m, now) = connected(vec![start, page("other", Source::Manual)]);
            m.keep_selected(now);
            type_text(&mut m, "Four");
            m.save_edit(now).unwrap();
            m.select_page("other", now);
            assert!(m.confirm.is_none());
            if !at_once {
                m.finish(Ok(Outcome::Refreshed(None)), now);
                assert!(m.page_rows(now)[0].unsaved.is_none());
            }
            hub_has(&mut m, vec![demo(), page("other", Source::Manual)], now);
            assert!(m.edit_notices[0].words.detail.contains("select the page"));
            assert!(m.page_rows(now)[0].unsaved.is_some());
            m.select_page("bins", now);
            assert_eq!(words(&m), "Four");
        }
        // The source was changed here, by a save whose answer was lost.
        let mut start = note("Bins", "One");
        start.feed = Some("bins".into());
        let (mut m, now) = connected(vec![start]);
        m.keep_selected(now);
        type_text(&mut m, "Four");
        m.save_edit(now).unwrap();
        m.finish(Ok(Outcome::Refreshed(None)), now);
        choose(&mut m, Source::None);
        m.save_edit(now).unwrap();
        lost(&mut m, now);
        choose(&mut m, Source::Manual);
        hub_has(&mut m, vec![bins(Source::None)], now);
        assert_eq!(m.edit_notices.len(), 1);
        assert_eq!(m.edit_notices[0].words.title, "Bins may not have been saved");
        assert!(open(&m).is_changed() && !open(&m).changed_elsewhere());
        assert_eq!(words(&m), "Four");
    }

    #[test]
    fn a_title_or_source_the_answers_would_replace_is_said() {
        // Renamed on another computer by hand, so its settings are as they were.
        let (mut m, now) = connected(vec![claude("demo", "Claude")]);
        m.keep_selected(now);
        answer_title(&mut m).set("Work Claude");
        let mut renamed = claude("demo", "Claude");
        renamed.title = "Home".into();
        hub_has(&mut m, vec![renamed], now);
        assert!(open(&m).changed_elsewhere());
        assert_eq!(sent(m.save_edit(now)).0.as_deref(), Some("Work Claude"));

        let (mut m, now) = connected(vec![claude("demo", "Claude")]);
        m.keep_selected(now);
        answer_source(&mut m, "none");
        let mut switched = claude("demo", "Claude");
        switched.source = Source::Helper;
        hub_has(&mut m, vec![switched.clone()], now);
        assert!(open(&m).changed_elsewhere());
        assert_eq!(sent_whole(m.save_edit(now)).0.source, Some(Source::None));

        // Not where the answers leave the title alone.
        let (mut m, now) = connected(vec![claude("demo", "Claude")]);
        m.keep_selected(now);
        answer_source(&mut m, "none");
        let mut renamed = claude("demo", "Claude");
        renamed.title = "Home".into();
        hub_has(&mut m, vec![renamed], now);
        assert!(open(&m).is_changed() && !open(&m).changed_elsewhere());
        assert_eq!(sent(m.save_edit(now)).0, None);
    }

    fn meter(resets_at: Option<&str>, note: Option<&str>) -> PageView {
        let mut p = bins(Source::Manual);
        p.kind = "meter".into();
        let mut item = json!({ "id": "tank", "label": "Tank", "percent": 42.0 });
        if let Some(at) = resets_at {
            item["resets_at"] = json!(at);
        }
        let mut p = with_content(
            p,
            DataQuality::Manual,
            "2026-11-10T19:00:00Z",
            json!({ "items": [item] }),
        );
        p.content.as_mut().unwrap().note = note.map(Into::into);
        p
    }

    #[test]
    fn a_reset_time_that_was_saved_keeps_its_moment() {
        for answer_lost in [false, true] {
            let (mut m, now) = connected(vec![meter(None, None)]);
            m.keep_selected(now);
            fn content(m: &mut Model) -> &mut ContentEdit {
                m.edit.as_mut().unwrap().content.as_mut().unwrap()
            }
            content(&mut m).meter_rows_mut().unwrap()[0].resets_in.set("2 h");
            let at = |op| sent(op).1.unwrap()["items"][0]["resets_at"].clone();
            let saved = at(m.save_edit(now));
            assert!(saved.is_string());
            // Another box is typed in before the answer.
            content(&mut m).note.set("Topped up");
            if answer_lost {
                lost(&mut m, now);
            }
            hub_has(&mut m, vec![meter(saved.as_str(), None)], now);
            let later = now + std::time::Duration::from_secs(20 * 60);
            assert_eq!(at(m.save_edit(later)), saved, "lost: {answer_lost}");
            // Typed again, it is from now.
            lost(&mut m, later);
            content(&mut m).meter_rows_mut().unwrap()[0].resets_in.set("3 h");
            assert_ne!(at(m.save_edit(later)), saved);
        }
    }

    #[test]
    fn an_empty_row_added_during_a_save_stays() {
        let hub = |items: serde_json::Value| {
            let mut p = bins(Source::Manual);
            p.kind = "list".into();
            with_content(
                p,
                DataQuality::Manual,
                "2026-11-10T19:00:00Z",
                json!({ "items": items }),
            )
        };
        let (mut m, now) = connected(vec![hub(json!([{ "text": "Bins" }]))]);
        m.keep_selected(now);
        let list = |m: &mut Model| -> Vec<String> {
            let c = m.edit.as_mut().unwrap().content.as_mut().unwrap();
            c.list_rows_mut()
                .unwrap()
                .iter()
                .map(|r| r.text.text.clone())
                .collect()
        };
        let content = |m: &mut Model| m.edit.as_mut().unwrap().content.clone().unwrap();
        let mut c = content(&mut m);
        c.list_rows_mut().unwrap()[0].text.set("Rubbish");
        m.edit.as_mut().unwrap().content = Some(c);
        m.save_edit(now).unwrap();
        let mut c = content(&mut m);
        c.add_row();
        m.edit.as_mut().unwrap().content = Some(c);
        hub_has(&mut m, vec![hub(json!([{ "text": "Rubbish" }]))], now);
        assert_eq!(list(&mut m), ["Rubbish", ""]);
        assert!(!open(&m).is_changed());
        // Nor does another computer's new line take it.
        hub_has(
            &mut m,
            vec![hub(json!([{ "text": "Rubbish" }, { "text": "Paper" }]))],
            now,
        );
        assert_eq!(list(&mut m), ["Rubbish", "Paper", ""]);
    }

    #[test]
    fn discarding_after_a_lost_answer_is_honest_about_the_hub() {
        let (mut m, now) = save_lost("Four");
        m.discard_edit(now);
        assert_eq!(words(&m), "One");
        assert!(!open(&m).is_changed() && !open(&m).not_saved());
        assert!(open(&m).in_doubt(), "which is said until the hub answers");
        hub_has(&mut m, vec![note("Bins", "Four")], now);
        assert_eq!(words(&m), "Four", "it had landed");
        assert!(!open(&m).in_doubt());
        assert!(!open(&m).is_changed() && !open(&m).changed_elsewhere());

        // The question says so too.
        let asked = |m: &Model| m.confirm.as_ref().unwrap().question().1;
        let stays = "stays as it is on the hub";
        let (mut m, now) = connected(two());
        m.keep_selected(now);
        type_text(&mut m, "Four");
        m.select_page("other", now);
        assert!(asked(&m).contains(stays));
        m.confirm_no();
        m.save_edit(now).unwrap();
        type_text(&mut m, "Five");
        m.select_page("other", now);
        assert!(!asked(&m).contains(stays), "Four is on its way");
        m.confirm_no();
        lost(&mut m, now);
        m.select_page("other", now);
        assert!(!asked(&m).contains(stays), "Four may be there");
        // It keeps up while it is open.
        hub_has(&mut m, two(), now);
        assert!(asked(&m).contains(stays), "Four isn't");
    }

    #[test]
    fn an_edit_kept_aside_follows_the_hub_too() {
        let begin = || {
            let (mut m, now) = connected(two());
            m.keep_selected(now);
            type_text(&mut m, "Four");
            m.save_edit(now).unwrap();
            m.select_page("other", now);
            lost(&mut m, now);
            (m, now)
        };
        let (mut m, now) = begin();
        hub_has(
            &mut m,
            vec![note("Bins", "Two"), page("other", Source::Manual)],
            now,
        );
        assert!(m.page_rows(now)[0].unsaved.is_some());
        m.select_page("bins", now);
        assert_eq!(words(&m), "Four");
        assert!(open(&m).not_saved() && open(&m).changed_elsewhere());

        let (mut m, now) = begin();
        hub_has(&mut m, vec![page("other", Source::Manual)], now);
        assert_eq!(m.edit_notices.len(), 1);
        assert_eq!(m.edit_notices[0].words.title, "Bins is no longer on the hub");
        // Nor do its words come back with a page that is made later.
        hub_has(&mut m, two(), now);
        m.select_page("bins", now);
        assert_eq!(words(&m), "One");
    }

    #[test]
    fn a_refresh_that_fails_settles_nothing() {
        let (mut m, now) = save_lost("Four");
        type_text(&mut m, "One");
        m.refresh().unwrap();
        lost(&mut m, now);
        assert!(open(&m).is_changed() && open(&m).not_saved());
        assert_eq!(sent(m.save_edit(now)).1, Some(json!({ "text": "One" })));
    }

    #[test]
    fn a_title_that_failed_and_was_then_changed_elsewhere_is_kept_and_said() {
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        m.edit.as_mut().unwrap().title.set("Rubbish");
        m.save_edit(now).unwrap();
        lost(&mut m, now);
        hub_has(&mut m, vec![note("Garbage", "One")], now);
        assert_eq!(open(&m).title.text, "Rubbish");
        assert!(open(&m).not_saved() && open(&m).changed_elsewhere());
        assert_eq!(sent(m.save_edit(now)), (Some("Rubbish".into()), None));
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
            assert!(m.why_unsaved("bins").is_some());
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
            assert!(m.why_unsaved("bins").is_none() && m.edit_notices.is_empty());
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
            design: None,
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

    #[test]
    fn leaving_the_hub_or_closing_the_window_names_the_changes_it_would_lose() {
        let (mut m, now) = connected(vec![note("Bins", "One"), page("trip", Source::Manual)]);
        let forget = |m: &mut Model| {
            m.forget();
            m.confirm.take().unwrap().question().1
        };
        m.begin_edit("bins", now);
        assert!(!forget(&mut m).contains("Bins"));
        m.edit.as_mut().unwrap().title.set("Rubbish");
        assert!(forget(&mut m).contains("Your changes to Bins"));
        // Kept aside while another page is open, it is still named.
        m.save_edit(now).unwrap();
        m.begin_edit("trip", now);
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        assert!(forget(&mut m).contains("Your changes to Bins"));
        assert!(!m.may_close());
        let (_, detail, _) = m.confirm.as_ref().unwrap().question();
        assert!(detail.contains("Bins"), "{detail}");
        assert!(m.confirm_yes().is_none() && m.closing);
    }

    #[test]
    fn a_reset_box_says_the_time_left_as_that_goes_by() {
        let hour = |n: u64| std::time::Duration::from_secs(n * 3600);
        let reset = |m: &mut Model| {
            let c = m.edit.as_mut().unwrap().content.as_mut().unwrap();
            c.meter_rows_mut().unwrap()[0].resets_in.clone()
        };
        // The hub says how long it has been, as well as what it has.
        let after = |m: &mut Model, start: Instant, hours: u64| {
            let now = start + hour(hours);
            let mut r = m.last.clone().unwrap();
            r.status.now = m.hub_now(now).unwrap();
            m.refresh().unwrap();
            m.finish(Ok(Outcome::Refreshed(Some(r))), now);
            now
        };
        let at = |op| sent(op).1.unwrap()["items"][0]["resets_at"].clone();
        for other in [false, true] {
            let (mut m, start) = connected(vec![meter(None, None)]);
            let five = m.hub_now(start).unwrap().plus_seconds(5 * 3600);
            let five = json!(five);
            hub_has(&mut m, vec![meter(five.as_str(), None)], start);
            m.keep_selected(start);
            assert_eq!(reset(&mut m).text, "5 h");
            let note = |m: &mut Model, words: &str| {
                m.edit.as_mut().unwrap().content.as_mut().unwrap().note.set(words);
            };
            if other {
                note(&mut m, "Topped up");
            }
            // Its box follows the clock, and keeps its caret while it says the same.
            m.edit
                .as_mut()
                .unwrap()
                .content
                .as_mut()
                .unwrap()
                .meter_rows_mut()
                .unwrap()[0]
                .resets_in
                .caret = 0;
            after(&mut m, start, 0);
            assert_eq!((reset(&mut m).text.as_str(), reset(&mut m).caret), ("5 h", 0));
            let now = after(&mut m, start, 2);
            assert_eq!(reset(&mut m).text, "3 h", "another box typed in: {other}");
            assert_eq!(open(&m).is_changed(), other);
            if !other {
                note(&mut m, "Topped up");
            }
            assert_eq!(at(m.save_edit(now)), five, "still the same moment");
            lost(&mut m, now);
            // Once that has passed there is nothing left to say, and nothing old is sent.
            let now = after(&mut m, start, 6);
            assert_eq!(reset(&mut m).text, "");
            assert!(open(&m).is_changed());
            assert!(at(m.save_edit(now)).is_null());
        }
        // It passes between one refresh and the next.
        let (mut m, start) = connected(vec![meter(None, None)]);
        let five = json!(m.hub_now(start).unwrap().plus_seconds(5 * 3600));
        hub_has(&mut m, vec![meter(five.as_str(), None)], start);
        m.keep_selected(start);
        m.edit
            .as_mut()
            .unwrap()
            .content
            .as_mut()
            .unwrap()
            .note
            .set("Topped up");
        assert!(at(m.save_edit(start + hour(6))).is_null());
    }

    #[test]
    fn a_reset_time_typed_again_is_from_now() {
        let (mut m, now) = connected(vec![meter(None, None)]);
        let clock = m.hub_now(now).unwrap();
        let old = json!(clock.plus_seconds(5 * 3600 + 20));
        hub_has(&mut m, vec![meter(old.as_str(), None)], now);
        m.keep_selected(now);
        assert!(!open(&m).is_changed());
        let content = m.edit.as_mut().unwrap().content.as_mut().unwrap();
        content.meter_rows_mut().unwrap()[0].resets_in.set("5 h");
        assert!(open(&m).is_changed(), "Save is on");
        // A refresh doesn't take it for the old one.
        hub_has(&mut m, vec![meter(old.as_str(), None)], now);
        assert!(open(&m).is_changed());
        let new = sent(m.save_edit(now)).1.unwrap()["items"][0]["resets_at"].clone();
        assert_eq!(new, json!(clock.plus_seconds(5 * 3600)));
        m.finish(Ok(Outcome::Refreshed(None)), now);
        assert!(!open(&m).is_changed(), "it is the hub's now");
    }

    #[test]
    fn a_failed_save_says_no_more_than_the_app_knows() {
        let refused = || {
            Failure::Client(ClientError::Status {
                status: 400,
                body: None,
            })
        };
        let title = |m: &Model| m.edit_notices[0].words.title.clone();
        let why = |m: &Model, now| m.page_rows(now)[0].unsaved;
        let changed = |both: bool| {
            let (mut m, now) = connected(vec![note("Bins", "One")]);
            m.keep_selected(now);
            type_text(&mut m, "Two");
            if both {
                m.edit.as_mut().unwrap().title.set("Rubbish");
            }
            m.save_edit(now).unwrap();
            (m, now)
        };
        // The hub said no.
        let (mut m, now) = changed(false);
        m.finish(Err(refused()), now);
        assert_eq!(title(&m), "Bins wasn't saved");
        assert_eq!(why(&m, now), Some(Unsaved::NotSent));
        assert!(!open(&m).in_doubt());
        // No answer: it may have it. The next refresh tells.
        let (mut m, now) = changed(false);
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        assert_eq!(title(&m), "Bins may not have been saved");
        assert_eq!(why(&m, now), Some(Unsaved::Unsure));
        assert!(open(&m).in_doubt());
        hub_has(&mut m, vec![note("Bins", "One")], now);
        assert_eq!(why(&m, now), Some(Unsaved::NotSent));
        // The first of two requests may have been taken before the second was refused.
        let (mut m, now) = changed(true);
        m.finish(Err(refused()), now);
        assert_eq!(title(&m), "Bins may not have been saved");
    }

    fn hub_020(pages: Vec<PageView>) -> (Model, Instant) {
        let (mut m, now) = connected(vec![]);
        m.finish(Ok(Outcome::Refreshed(Some(at_020(pages)))), now);
        m.section = Section::Pages;
        m.keep_selected(now);
        (m, now)
    }

    fn at_020(pages: Vec<PageView>) -> Refresh {
        let mut r = refresh(pages);
        r.status.version = "0.2.0".into();
        r
    }

    #[test]
    fn a_page_and_its_content_go_to_a_new_hub_in_one_request() {
        // Text alone, for the source it was typed for.
        let (mut m, now) = hub_020(vec![note("Bins", "One")]);
        type_text(&mut m, "Two");
        let Some(Op::SaveEdit { change, content, .. }) = m.save_edit(now) else {
            panic!("saves")
        };
        assert_eq!(change, PageChange::default());
        assert_eq!(content.unwrap().expect_source, Some(Source::Manual));

        // With a new title.
        let (mut m, now) = hub_020(vec![note("Bins", "One")]);
        type_text(&mut m, "Two");
        m.edit.as_mut().unwrap().title.set("Rubbish");
        let Some(Op::SaveEdit { change, content, .. }) = m.save_edit(now) else {
            panic!("saves")
        };
        assert!(content.is_none() && change.title.as_deref() == Some("Rubbish"));
        let with = change.content.unwrap();
        assert_eq!(with.data, Some(json!({ "text": "Two" })));
        assert_eq!(with.expect_source, Some(Source::Manual));

        // A switch to sample data takes the figures with it.
        let (mut m, now) = hub_020(vec![claude("none", "Claude")]);
        answer_source(&mut m, "demo");
        let Some(Op::SaveEdit { change, content, .. }) = m.save_edit(now) else {
            panic!("saves")
        };
        assert!(content.is_none() && change.source == Some(Source::Demo));
        assert!(change.content.unwrap().data.is_some());
        // The hub said no, so it has none of it.
        let refused = ClientError::Status {
            status: 409,
            body: None,
        };
        m.finish(Err(Failure::Client(refused)), now);
        assert!(open(&m).is_changed() && open(&m).not_saved());

        // An older hub is sent only what it knows.
        let (mut m, now) = connected(vec![note("Bins", "One")]);
        m.keep_selected(now);
        type_text(&mut m, "Two");
        m.edit.as_mut().unwrap().title.set("Rubbish");
        let Some(Op::SaveEdit { change, content, .. }) = m.save_edit(now) else {
            panic!("saves")
        };
        assert!(change.content.is_none() && content.unwrap().expect_source.is_none());
    }

    fn garden(template: &str, title: &str) -> PageView {
        let mut p = page("garden", Source::Helper);
        (p.title, p.kind, p.feed) = (title.into(), "layout".into(), Some("garden".into()));
        p.template = Some(template.into());
        p.design = Some(json!({ "parts": [{ "type": "text", "text": "{temp}" }] }));
        p
    }

    #[test]
    fn a_layout_page_has_a_title_and_a_source_and_nothing_to_type() {
        let (m, _) = hub_020(vec![garden("garden/1", "Garden")]);
        assert!(open(&m).content.is_none());
        assert_eq!(open(&m).source_choices(), [Source::Helper]);
        let mut p = garden("garden/1", "Garden");
        p.source = Source::Demo;
        let (m, _) = hub_020(vec![p]);
        assert_eq!(open(&m).source_choices(), [Source::Helper, Source::Demo]);
    }

    #[test]
    fn a_design_replaced_elsewhere_doesnt_lose_what_was_typed() {
        let (mut m, now) = hub_020(vec![garden("garden/1", "Garden")]);
        m.edit.as_mut().unwrap().title.set("Greenhouse");
        let redesigned = at_020(vec![garden("garden/2", "Garden")]);
        m.finish(Ok(Outcome::Refreshed(Some(redesigned))), now);
        assert_eq!(open(&m).title.text, "Greenhouse");
        assert!(
            open(&m).is_changed() && m.edit_notices.is_empty(),
            "{:?}",
            m.edit_notices
        );
        let (change, _) = sent_whole(m.save_edit(now));
        assert_eq!(change.title.as_deref(), Some("Greenhouse"));
        assert!(change.template.is_none() && change.design.is_none());
    }

    /// A template for the garden's page, with a town to answer and this source.
    fn garden_template(id: &str, source: &str) -> Template {
        super::super::import::tests::imported(json!({
            "id": id, "name": "Garden", "description": "The garden.",
            "settings": [
                { "key": "town", "label": "Town", "type": "text" },
                { "key": "from", "label": "Figures", "type": "choice", "default": source,
                  "options": [{ "value": "helper", "label": "Helper" }, { "value": "demo", "label": "Sample" }] },
            ],
            "pages": [{ "title": "Garden", "kind": "layout", "source": "{from}", "feed": "garden",
                "design": { "parts": [{ "type": "text", "text": "{temp}" }] } }]
        }))
        .template
    }

    fn keep(m: &mut Model, t: Template) {
        m.add.imported.push(t.id.clone());
        m.add.templates.push(t);
    }

    fn choose_town(m: &mut Model, town: &str) {
        let at = setting(m, "town");
        let form = m.edit.as_mut().unwrap().form.as_mut().unwrap();
        form.text_mut(at).unwrap().set(town);
    }

    #[test]
    fn a_new_designs_form_never_switches_a_live_page_to_sample_data() {
        // The new design's template makes a sample page, and the page here is a helper's.
        let (mut m, now) = hub_020(vec![garden("garden/1", "Garden")]);
        keep(&mut m, garden_template("garden/2", "demo"));
        let redesigned = at_020(vec![garden("garden/2", "Garden")]);
        m.finish(Ok(Outcome::Refreshed(Some(redesigned))), now);
        assert!(open(&m).form.is_none() && open(&m).other_version);
        assert_eq!(open(&m).effective_source(), Source::Helper);
        m.edit.as_mut().unwrap().title.set("Greenhouse");
        assert_eq!(sent_whole(m.save_edit(now)).0.source, None);

        // One whose source is the page's is offered, as is one where the person chose that source.
        for (default, settings) in [("helper", None), ("demo", Some(json!({ "from": "helper" })))] {
            let (mut m, now) = hub_020(vec![]);
            keep(&mut m, garden_template("garden/2", default));
            let mut p = garden("garden/2", "Garden");
            p.settings = settings.map(|s| s.as_object().unwrap().clone().into_iter().collect());
            m.finish(Ok(Outcome::Refreshed(Some(at_020(vec![p.clone()])))), now);
            m.keep_selected(now);
            choose_town(&mut m, "Oamaru");
            assert_eq!(sent_whole(m.save_edit(now)).0.source, None);

            // Switched on another computer while it is open here, which leaves its settings as they were.
            let (mut m, now) = hub_020(vec![]);
            keep(&mut m, garden_template("garden/2", default));
            m.finish(Ok(Outcome::Refreshed(Some(at_020(vec![p.clone()])))), now);
            m.keep_selected(now);
            assert!(open(&m).form.is_some());
            p.source = Source::Demo;
            m.finish(Ok(Outcome::Refreshed(Some(at_020(vec![p])))), now);
            assert!(open(&m).form.is_none() && !open(&m).is_changed());
            assert_eq!(open(&m).effective_source(), Source::Demo);
        }
    }

    #[test]
    fn settings_lost_to_a_new_design_after_a_failed_save_are_said() {
        for landed in [false, true] {
            let (mut m, now) = hub_020(vec![]);
            keep(&mut m, garden_template("garden/1", "helper"));
            let first = at_020(vec![garden("garden/1", "Garden")]);
            m.finish(Ok(Outcome::Refreshed(Some(first))), now);
            m.keep_selected(now);
            choose_town(&mut m, "Oamaru");
            let (change, _) = sent_whole(m.save_edit(now));
            lost(&mut m, now);
            assert!(open(&m).not_saved());
            let mut p = garden("garden/2", "Garden");
            p.settings = change.settings.filter(|_| landed);
            m.finish(Ok(Outcome::Refreshed(Some(at_020(vec![p])))), now);
            assert!(open(&m).form.is_none() && !open(&m).not_saved());
            let said: Vec<&str> = m.edit_notices.iter().map(|n| n.words.title.as_str()).collect();
            let expected: &[&str] = if landed { &[] } else { &["Garden has a new design"] };
            assert_eq!(said, expected, "landed: {landed}");
        }
    }
}
