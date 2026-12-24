//! The forms on the Pages screen, without any GPUI: a template's settings form, the form for a page
//! a maker's own helper fills, and the editors for content someone types in. Each checks what was
//! entered and says what is wrong in plain words.

use hub_core::api::{NewPage, PageContentInput, PageView};
use hub_core::model::{clean_title, feed_rule, valid_feed, MAX_FEED_LEN};
use hub_core::Source;
use hub_protocol::limits::{
    MAX_BIG_NUMBER_ABS, MAX_CAPTION_LEN, MAX_KIND_LEN, MAX_LABEL_LEN, MAX_LIST_ITEMS, MAX_LIST_TEXT_LEN,
    MAX_METER_ITEMS, MAX_NOTE_LEN, MAX_TEXT_LEN, MAX_TITLE_LEN, MAX_UNIT_LEN,
};
use hub_protocol::shapes::{classify_kind, KindClass, KIND_BIG_NUMBER, KIND_LIST, KIND_METER, KIND_TEXT};
use hub_protocol::text::sanitise_text;
use hub_protocol::{BigNumber, DataQuality, List, ListItem, Meter, MeterItem, TextBlock, Timestamp};
use hub_templates::{number_text, Field as Setting, FieldKind, Settings, Template, DEFAULT_TEXT_SETTING_LEN};
use serde_json::Value;
use usage::{ManualFigures, ManualMetric, Service, Window};

use crate::field::{Field, FieldId};
use crate::model::{format_percent, parse_duration, parse_percent};

/// What is wrong with something entered, in words for the owner, and the field to say it at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormError {
    pub at: Option<FieldId>,
    pub words: String,
}

impl FormError {
    pub fn new(at: Option<FieldId>, words: impl Into<String>) -> Self {
        Self {
            at,
            words: words.into(),
        }
    }
}

// ---- a template's settings form -------------------------------------------------------------------

/// What has been entered for one setting.
#[derive(Clone, Debug)]
pub enum Input {
    Text(Field),
    /// Typed as text and read when checked, so "3.5" and a typing slip both get a plain message.
    Number(Field),
    Choice(Option<String>),
    Multi(Vec<String>),
    YesNo(bool),
}

/// One option a choice offers right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionView {
    pub value: String,
    pub label: String,
    pub chosen: bool,
}

/// A template's form, with what has been entered so far.
#[derive(Clone, Debug)]
pub struct TemplateForm {
    pub template: Template,
    pub inputs: Vec<Input>,
    /// What the last check found wrong.
    pub error: Option<FormError>,
}

impl TemplateForm {
    /// A form with the template's defaults, or with a page's stored settings when editing it.
    pub fn new(template: Template, stored: Option<&Settings>) -> Self {
        let inputs = template
            .settings
            .iter()
            .map(|s| Input::for_setting(s, stored))
            .collect();
        let mut form = Self {
            template,
            inputs,
            error: None,
        };
        form.settle();
        form
    }

    /// Becomes `new`, a form of the same template. A box that already says the same keeps its caret, so
    /// typing in it isn't disturbed.
    pub fn take(&mut self, mut new: TemplateForm) {
        for (old, new) in self.inputs.iter_mut().zip(&mut new.inputs) {
            if let (Input::Text(old) | Input::Number(old), Input::Text(new) | Input::Number(new)) = (old, new)
            {
                if old.trimmed() == new.trimmed() {
                    std::mem::swap(old, new);
                }
            }
        }
        *self = new;
    }

    /// The answers so far, as the template's checker takes them. Blank text and numbers and unchosen
    /// options are left out, so defaults apply.
    pub fn answers(&self) -> Settings {
        let mut out = Settings::new();
        for (s, input) in self.template.settings.iter().zip(&self.inputs) {
            let value = match input {
                Input::Text(f) | Input::Number(f) if !f.trimmed().is_empty() => {
                    Value::String(f.trimmed().to_string())
                }
                Input::Choice(Some(v)) => Value::String(v.clone()),
                Input::Multi(v) if !v.is_empty() => {
                    Value::Array(v.iter().cloned().map(Value::String).collect())
                }
                Input::YesNo(b) => Value::Bool(*b),
                _ => continue,
            };
            out.insert(s.key.clone(), value);
        }
        out
    }

    /// The pages these answers make, or what is wrong with them.
    pub fn check(&self) -> Result<Vec<NewPage>, String> {
        self.template.make_pages(&self.answers())
    }

    /// What [`TemplateForm::check`] found wrong, with the setting it is about. The template's checker
    /// gives only a sentence, so each answer is checked by itself to find the one it comes from. Some
    /// are about no one setting, such as answers that make no pages.
    pub fn wrong(&self, field: fn(usize) -> FieldId, words: String) -> FormError {
        let answers = self.answers();
        let at = self.template.settings.iter().position(|s| {
            let mut alone = self.template.clone();
            alone.settings = vec![s.clone()];
            let mut answer = Settings::new();
            if let Some(v) = answers.get(&s.key) {
                answer.insert(s.key.clone(), v.clone());
            }
            alone.settings_from(&answer).is_err_and(|e| e == words)
        });
        FormError::new(at.map(field), words)
    }

    /// The one setting answered differently from what a page has stored, if just one is.
    pub fn only_change(&self, stored: &Settings) -> Option<usize> {
        let (before, now) = (
            Self::new(self.template.clone(), Some(stored)).answers(),
            self.answers(),
        );
        let differs = |i: &usize| {
            let key = &self.template.settings[*i].key;
            before.get(key) != now.get(key)
        };
        let mut changed = (0..self.template.settings.len()).filter(differs);
        let first = changed.next();
        first.filter(|_| changed.next().is_none())
    }

    /// The options a choice offers now: only those the other answers allow.
    pub fn options(&self, i: usize) -> Vec<OptionView> {
        let Some(setting) = self.template.settings.get(i) else {
            return Vec::new();
        };
        let answers = self.answers();
        setting
            .available_options(&answers)
            .map(|c| OptionView {
                value: c.value.clone(),
                label: c.label.clone(),
                chosen: match self.inputs.get(i) {
                    Some(Input::Choice(Some(v))) => *v == c.value,
                    Some(Input::Multi(v)) => v.contains(&c.value),
                    _ => false,
                },
            })
            .collect()
    }

    /// Chooses an option of a single-choice setting. Choosing the one already chosen clears it, for
    /// a setting that may be left unanswered.
    pub fn pick(&mut self, i: usize, value: &str) {
        let required = self.template.settings.get(i).is_some_and(|s| s.required);
        if let Some(Input::Choice(current)) = self.inputs.get_mut(i) {
            *current = if current.as_deref() == Some(value) && !required {
                None
            } else {
                Some(value.to_string())
            };
        }
        self.changed();
    }

    /// Ticks or unticks an option of a multi-choice setting.
    pub fn toggle(&mut self, i: usize, value: &str) {
        if let Some(Input::Multi(chosen)) = self.inputs.get_mut(i) {
            match chosen.iter().position(|v| v == value) {
                Some(at) => {
                    chosen.remove(at);
                }
                None => chosen.push(value.to_string()),
            }
        }
        self.changed();
    }

    pub fn set_yes_no(&mut self, i: usize, yes: bool) {
        if let Some(Input::YesNo(b)) = self.inputs.get_mut(i) {
            *b = yes;
        }
        self.changed();
    }

    /// The text box of a text or number setting.
    pub fn text_mut(&mut self, i: usize) -> Option<&mut Field> {
        match self.inputs.get_mut(i)? {
            Input::Text(f) | Input::Number(f) => Some(f),
            _ => None,
        }
    }

    /// An answer changed: a message about the old answers no longer applies, and an option another
    /// answer ruled out is dropped.
    fn changed(&mut self) {
        self.error = None;
        self.settle();
    }

    /// Drops chosen options the current answers don't offer, going back to the default where it is
    /// still offered. A choice can depend on another, so this repeats until nothing changes.
    fn settle(&mut self) {
        for _ in 0..=self.inputs.len() {
            let mut moved = false;
            for i in 0..self.inputs.len() {
                if !matches!(self.inputs[i], Input::Choice(_) | Input::Multi(_)) {
                    continue;
                }
                let offered: Vec<String> = self.options(i).into_iter().map(|o| o.value).collect();
                let default = self.template.settings[i].default.clone();
                let replacement = match &self.inputs[i] {
                    Input::Choice(Some(v)) if !offered.contains(v) => Some(Input::Choice(
                        default
                            .as_ref()
                            .and_then(Value::as_str)
                            .filter(|d| offered.iter().any(|o| o == d))
                            .map(str::to_string),
                    )),
                    Input::Multi(v) if v.iter().any(|x| !offered.contains(x)) => Some(Input::Multi(
                        v.iter().filter(|x| offered.contains(x)).cloned().collect(),
                    )),
                    _ => None,
                };
                if let Some(r) = replacement {
                    self.inputs[i] = r;
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
    }

    /// The line under a setting: its own help, and what a number or text may be.
    pub fn hint(&self, i: usize) -> String {
        let Some(s) = self.template.settings.get(i) else {
            return String::new();
        };
        let mut parts: Vec<String> = s.help.iter().cloned().collect();
        match s.kind {
            FieldKind::Number => match (s.min, s.max) {
                (Some(lo), Some(hi)) => {
                    parts.push(format!("From {} to {}.", number_text(lo), number_text(hi)))
                }
                (Some(lo), None) => parts.push(format!("At least {}.", number_text(lo))),
                (None, Some(hi)) => parts.push(format!("At most {}.", number_text(hi))),
                (None, None) => {}
            },
            FieldKind::Text => parts.push(format!(
                "Up to {} characters.",
                s.max_length.unwrap_or(DEFAULT_TEXT_SETTING_LEN)
            )),
            FieldKind::MultiChoice => match (s.min, s.max) {
                (Some(lo), Some(hi)) => {
                    parts.push(format!("Choose {} to {}.", number_text(lo), number_text(hi)))
                }
                (Some(lo), None) => parts.push(format!("Choose at least {}.", number_text(lo))),
                (None, Some(hi)) => parts.push(format!("Choose at most {}.", number_text(hi))),
                (None, None) => {}
            },
            _ => {}
        }
        parts.join(" ")
    }

    /// Whether the setting must be answered, for marking it on the form.
    pub fn required(&self, i: usize) -> bool {
        self.template
            .settings
            .get(i)
            .is_some_and(|s| s.required && s.kind != FieldKind::YesNo)
    }
}

impl Input {
    /// An empty input for the setting, filled from the page's stored settings when editing, or from
    /// the setting's default when making a new page.
    fn for_setting(s: &Setting, stored: Option<&Settings>) -> Input {
        let value: Option<&Value> = match stored {
            Some(st) => st.get(&s.key),
            None => s.default.as_ref(),
        };
        let text_of = |v: Option<&Value>| match v {
            Some(Value::String(t)) => t.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        match s.kind {
            FieldKind::Text => {
                let max = s.max_length.unwrap_or(DEFAULT_TEXT_SETTING_LEN);
                // Room for any characters, so a too-long answer is refused with a message instead
                // of the box silently stopping.
                let mut f = Field::new(max * 4 + 16);
                f.set(&text_of(value));
                Input::Text(f)
            }
            FieldKind::Number => {
                let mut f = Field::new(24);
                f.set(&text_of(value));
                Input::Number(f)
            }
            FieldKind::Choice => Input::Choice(value.and_then(Value::as_str).map(str::to_string)),
            FieldKind::MultiChoice => Input::Multi(
                value
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default(),
            ),
            FieldKind::YesNo => Input::YesNo(value.and_then(Value::as_bool).unwrap_or(false)),
        }
    }
}

// ---- a page for the maker's own helper -------------------------------------------------------------

/// The kinds the form offers: the four ready-made shapes, then `None` for a kind of the maker's own.
pub const HELPER_PAGE_KINDS: [Option<&str>; 5] = [
    Some(KIND_METER),
    Some(KIND_BIG_NUMBER),
    Some(KIND_TEXT),
    Some(KIND_LIST),
    None,
];

/// A page filled by a helper the maker wrote: its title, its kind and the feed it takes.
#[derive(Clone, Debug)]
pub struct HelperPageForm {
    pub title: Field,
    /// One of the four shapes, or `None` for a kind of the maker's own, typed into `custom_kind`.
    pub shape: Option<&'static str>,
    pub custom_kind: Field,
    pub feed: Field,
    /// What the last check found wrong.
    pub error: Option<FormError>,
}

impl Default for HelperPageForm {
    fn default() -> Self {
        // Room for any characters, so a too-long answer is refused with a message instead of the
        // box silently stopping.
        Self {
            title: Field::new(MAX_TITLE_LEN * 4 + 16),
            shape: Some(KIND_TEXT),
            custom_kind: Field::new(MAX_KIND_LEN + 16),
            feed: Field::new(MAX_FEED_LEN + 16),
            error: None,
        }
    }
}

impl HelperPageForm {
    /// The kind chosen, or typed in for a kind of the maker's own.
    pub fn kind(&self) -> String {
        match self.shape {
            Some(k) => k.to_string(),
            None => self.custom_kind.trimmed().to_string(),
        }
    }

    pub fn choose_kind(&mut self, shape: Option<&'static str>) {
        self.shape = shape;
        self.error = None;
    }

    /// The page to add, checked by the hub's own rules, or what is wrong with it.
    pub fn check(&self) -> Result<NewPage, FormError> {
        let title_wrong = |words: String| FormError::new(Some(FieldId::HelperPageTitle), words);
        let kind_wrong = |words: String| FormError::new(Some(FieldId::HelperPageKind), words);
        let feed_wrong = |words: String| FormError::new(Some(FieldId::HelperPageFeed), words);
        let typed = self.title.trimmed();
        if typed.is_empty() {
            return Err(title_wrong("Give the page a title, such as Bus times.".into()));
        }
        if typed.chars().count() > MAX_TITLE_LEN {
            return Err(title_wrong(format!(
                "The title can be at most {MAX_TITLE_LEN} characters."
            )));
        }
        let title =
            clean_title(typed).ok_or_else(|| title_wrong("The title needs some printable text.".into()))?;
        let kind = self.kind();
        if self.shape.is_none() {
            if kind.is_empty() {
                return Err(kind_wrong(
                    "Type the kind of page your helper sends, such as nearby-flights/1.".into(),
                ));
            }
            if classify_kind(&kind) == KindClass::Invalid {
                return Err(kind_wrong(format!(
                    "A kind of your own is a name, a slash and a version number, such as nearby-flights/1. The \
                     name is lower-case letters, digits and hyphens (with dots between parts if you like), and \
                     the whole kind is at most {MAX_KIND_LEN} characters."
                )));
            }
        }
        let feed = self.feed.trimmed();
        if feed.is_empty() {
            return Err(feed_wrong(
                "Name the feed your helper sends to, such as bus-times.".into(),
            ));
        }
        if !valid_feed(feed) {
            return Err(feed_wrong(feed_rule()));
        }
        Ok(NewPage {
            title,
            kind,
            source: Source::Helper,
            feed: Some(feed.to_string()),
            id: None,
            stale_after_seconds: None,
            template: None,
            settings: None,
            design: None,
        })
    }
}

// ---- editing typed-in content ---------------------------------------------------------------------------

/// Something wrong with what was typed: what, and then what to do about it.
fn problem(at: impl Into<Option<FieldId>>, what: impl AsRef<str>, detail: &str) -> FormError {
    FormError::new(at.into(), format!("{}. {detail}", what.as_ref()))
}

/// One bar being edited. A usage page's bars are its service's windows, with fixed names.
#[derive(Clone, Debug)]
pub struct MeterRow {
    /// The bar's id on the page; empty for a new one.
    pub id: String,
    pub window: Option<Window>,
    pub label: Field,
    pub percent: Field,
    pub resets_in: Field,
    /// The reset time stored on the hub and how it was written in the box, so an untouched box keeps
    /// the stored time exactly (rounded text can't be turned back, and a time that couldn't be shown
    /// must not be lost).
    kept_reset: Option<KeptReset>,
}

#[derive(Clone, Debug)]
struct KeptReset {
    text: String,
    at: Timestamp,
    /// The box's count of changes when it was filled. Words typed since then are from now, even the
    /// same ones.
    edits: u32,
}

impl MeterRow {
    fn blank() -> Self {
        Self {
            id: String::new(),
            window: None,
            label: Field::new(MAX_LABEL_LEN * 4),
            percent: Field::new(6),
            resets_in: Field::new(24),
            kept_reset: None,
        }
    }

    fn is_blank(&self) -> bool {
        self.label.trimmed().is_empty()
            && self.percent.trimmed().is_empty()
            && self.resets_in.trimmed().is_empty()
    }

    fn fill(&mut self, percent: Option<f64>, resets_at: Option<Timestamp>, now: Option<Timestamp>) {
        if let Some(p) = percent {
            self.percent.set(&format_percent(p));
        }
        if let Some(at) = resets_at {
            self.show_reset(at, now);
        }
    }

    /// Writes how long is left until `at`. Nothing is, once it has passed, and it is dropped then. With
    /// no hub clock there is no telling, so it is kept.
    fn show_reset(&mut self, at: Timestamp, now: Option<Timestamp>) {
        let left = now.map(|n| n.seconds_until(at));
        let shown = match left {
            // Under a minute reads as "1 min": the box takes d, h and min, not seconds.
            Some(left) if left > 0 => hub_core::freshness::short_duration(left.max(60)),
            _ => String::new(),
        };
        if self.resets_in.trimmed() != shown {
            self.resets_in.set(&shown);
        }
        self.kept_reset = left.is_none_or(|left| left > 0).then_some(KeptReset {
            text: shown,
            at,
            edits: self.resets_in.edits,
        });
    }

    /// The stored moment, while its box is as it was filled.
    fn untouched_reset(&self) -> Option<Timestamp> {
        let kept = self.kept_reset.as_ref()?;
        (kept.edits == self.resets_in.edits).then_some(kept.at)
    }

    /// How the box reads, for telling whether it was changed: the same words typed again are a change.
    fn reset_text(&self) -> String {
        let text = self.resets_in.trimmed();
        match &self.kept_reset {
            Some(kept) if kept.text == text && kept.edits != self.resets_in.edits => {
                format!("{text}, from now")
            }
            _ => text.to_string(),
        }
    }

    /// The name shown for the bar's reading, for messages.
    fn name(&self) -> String {
        match self.window {
            Some(w) => w.label().to_string(),
            None => self.label.trimmed().to_string(),
        }
    }

    /// The share and reset time typed in as bar `i`, or what is wrong with them.
    fn read(&self, i: usize, now: Option<Timestamp>) -> Result<(Option<f64>, Option<Timestamp>), FormError> {
        let percent = parse_percent(self.percent.trimmed()).map_err(|()| {
            problem(
                FieldId::MeterPercent(i),
                format!("{} isn't a share from 0 to 100", self.name()),
                "Enter a number such as 42 or 42.5, or leave it empty if you don't know. An empty box shows as \
                 unknown, never as zero.",
            )
        })?;
        let resets_at = match parse_duration(self.resets_in.trimmed()) {
            Ok(_) if self.untouched_reset().is_some() => self
                .untouched_reset()
                .filter(|at| now.is_none_or(|n| n.seconds_until(*at) > 0)),
            Ok(None) => None,
            Ok(Some(secs)) => now.map(|n| n.plus_seconds(secs)),
            Err(()) => return Err(problem(
                FieldId::MeterResets(i),
                "Reset times look like 3 h 20 min",
                "Enter how long until the allowance resets, using d, h and min, such as 2 d 4 h or 45 min. \
                     Leave it empty if you don't know.",
            )),
        };
        Ok((percent, resets_at))
    }
}

/// A reset time as it went to the hub: the bar's id, how its box read, and the moment that was then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentReset {
    id: String,
    text: String,
    at: Timestamp,
    /// The box's count of changes then.
    edits: u32,
}

/// One list line being edited.
#[derive(Clone, Debug)]
pub struct ListRow {
    pub text: Field,
    pub detail: Field,
}

impl ListRow {
    fn blank() -> Self {
        Self {
            text: Field::new(MAX_LIST_TEXT_LEN * 4),
            detail: Field::new(MAX_LIST_TEXT_LEN * 4),
        }
    }

    fn is_blank(&self) -> bool {
        self.text.trimmed().is_empty() && self.detail.trimmed().is_empty()
    }
}

/// Puts the blank rows of `old` into `new`: each where it was if the rest are still the same number, and
/// otherwise at the end.
fn keep_blank_rows<T: Clone>(old: &[T], new: &mut Vec<T>, most: usize, blank: fn(&T) -> bool) {
    if !old.iter().any(blank) {
        return;
    }
    new.retain(|r| !blank(r));
    let in_place = old.iter().filter(|r| !blank(r)).count() == new.len();
    for (i, row) in old.iter().enumerate().filter(|(_, r)| blank(r)) {
        if new.len() < most {
            let at = if in_place { i.min(new.len()) } else { new.len() };
            new.insert(at, row.clone());
        }
    }
}

/// The part of the editor that depends on the page's shape.
#[derive(Clone, Debug)]
pub enum Shape {
    /// A usage page's meter: one bar for each of its service's windows.
    UsageMeter {
        service: Service,
        rows: Vec<MeterRow>,
    },
    Meter {
        rows: Vec<MeterRow>,
    },
    BigNumber {
        value: Field,
        unit: Field,
        caption: Field,
    },
    Text {
        text: Field,
    },
    List {
        rows: Vec<ListRow>,
    },
}

/// An editor for the content of a typed-in page of one of the four shapes.
#[derive(Clone, Debug)]
pub struct ContentEdit {
    pub shape: Shape,
    pub note: Field,
    /// A big number's stored value and places, with the text it loaded as: kept unless that box is
    /// typed over, so editing the unit or caption never changes them.
    kept_number: Option<(String, f64, Option<u8>)>,
}

impl ContentEdit {
    /// An editor for the page, filled with what was typed in before. `None` for a custom kind, which
    /// only its own helper can fill. `now` is the hub's clock, for turning reset times into "in 2 h".
    pub fn for_page(page: &PageView, now: Option<Timestamp>) -> Option<ContentEdit> {
        let stored = page.content.as_ref().filter(|c| c.quality == DataQuality::Manual);
        let data = stored.and_then(|c| c.data.as_ref());
        let mut note = Field::new(MAX_NOTE_LEN * 4);
        if let Some(n) = stored.and_then(|c| c.note.as_deref()) {
            note.set(n);
        }
        if classify_kind(&page.kind) != KindClass::Shape {
            return None;
        }
        let mut big: Option<BigNumber> = None;
        let shape = match page.kind.as_str() {
            KIND_METER => {
                let items = data
                    .and_then(|d| serde_json::from_value::<Meter>(d.clone()).ok())
                    .map(|m| m.items)
                    .unwrap_or_default();
                match usage::usage_service(page) {
                    Some(service) => {
                        let rows = service
                            .windows()
                            .iter()
                            .map(|&w| {
                                let mut row = MeterRow::blank();
                                row.window = Some(w);
                                row.id = w.id().into();
                                if let Some(it) = items.iter().find(|it| it.id == w.id()) {
                                    row.fill(it.percent, it.resets_at, now);
                                }
                                row
                            })
                            .collect();
                        Shape::UsageMeter { service, rows }
                    }
                    None => {
                        let mut rows: Vec<MeterRow> = items
                            .iter()
                            .map(|it| {
                                let mut row = MeterRow::blank();
                                row.id.clone_from(&it.id);
                                row.label.set(&it.label);
                                row.fill(it.percent, it.resets_at, now);
                                row
                            })
                            .collect();
                        if rows.is_empty() {
                            rows.push(MeterRow::blank());
                        }
                        Shape::Meter { rows }
                    }
                }
            }
            KIND_BIG_NUMBER => {
                let b = data.and_then(|d| serde_json::from_value::<BigNumber>(d.clone()).ok());
                // Long enough for any value as written (the smallest numbers run to over 300 digits).
                let (mut value, mut unit, mut caption) = (
                    Field::new(400),
                    Field::new(MAX_UNIT_LEN * 4),
                    Field::new(MAX_CAPTION_LEN * 4),
                );
                big = b.clone();
                if let Some(b) = b {
                    if let Some(v) = b.value {
                        value.set(&number_as_written(v, b.decimals));
                    }
                    unit.set(b.unit.as_deref().unwrap_or(""));
                    caption.set(b.caption.as_deref().unwrap_or(""));
                }
                Shape::BigNumber { value, unit, caption }
            }
            KIND_TEXT => {
                let mut text = Field::new(MAX_TEXT_LEN * 4);
                if let Some(t) = data.and_then(|d| serde_json::from_value::<TextBlock>(d.clone()).ok()) {
                    text.set(&t.text);
                }
                Shape::Text { text }
            }
            KIND_LIST => {
                let rows = data
                    .and_then(|d| serde_json::from_value::<List>(d.clone()).ok())
                    .map(|l| l.items)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|it| {
                        let mut row = ListRow::blank();
                        row.text.set(&it.text);
                        row.detail.set(it.detail.as_deref().unwrap_or(""));
                        row
                    })
                    .collect();
                Shape::List { rows }
            }
            _ => return None,
        };
        let mut edit = ContentEdit {
            shape,
            note,
            kept_number: None,
        };
        if let (Shape::BigNumber { value, .. }, Some(b)) = (&edit.shape, &big) {
            edit.kept_number = b.value.map(|v| (value.trimmed().to_string(), v, b.decimals));
        }
        Some(edit)
    }

    /// The boxes, in a fixed order, by row for the shapes that have rows.
    fn boxes(&self) -> Vec<Vec<&Field>> {
        let mut out = vec![vec![&self.note]];
        match &self.shape {
            Shape::UsageMeter { rows, .. } | Shape::Meter { rows } => {
                out.extend(rows.iter().map(|r| vec![&r.label, &r.percent, &r.resets_in]));
            }
            Shape::BigNumber { value, unit, caption } => out.push(vec![value, unit, caption]),
            Shape::Text { text } => out.push(vec![text]),
            Shape::List { rows } => out.extend(rows.iter().map(|r| vec![&r.text, &r.detail])),
        }
        out
    }

    fn boxes_mut(&mut self) -> Vec<&mut Field> {
        let mut out = vec![&mut self.note];
        match &mut self.shape {
            Shape::UsageMeter { rows, .. } | Shape::Meter { rows } => {
                for r in rows {
                    out.extend([&mut r.label, &mut r.percent, &mut r.resets_in]);
                }
            }
            Shape::BigNumber { value, unit, caption } => out.extend([value, unit, caption]),
            Shape::Text { text } => out.push(text),
            Shape::List { rows } => {
                for r in rows {
                    out.extend([&mut r.text, &mut r.detail]);
                }
            }
        }
        out
    }

    /// What every box says, for telling whether anything was changed. The spaces round it don't count,
    /// nor do added rows with nothing in them, as neither is sent.
    pub fn texts(&self) -> Vec<String> {
        let rows = matches!(self.shape, Shape::Meter { .. } | Shape::List { .. });
        let mut boxes: Vec<Vec<String>> = self
            .boxes()
            .into_iter()
            .map(|row| row.into_iter().map(|f| f.trimmed().to_string()).collect())
            .collect();
        if let Shape::UsageMeter { rows, .. } | Shape::Meter { rows } = &self.shape {
            for (texts, row) in boxes.iter_mut().skip(1).zip(rows) {
                texts[2] = row.reset_text();
            }
        }
        boxes
            .into_iter()
            .enumerate()
            .filter(|(i, row)| *i == 0 || !rows || row.iter().any(|t| !t.is_empty()))
            .flat_map(|(_, row)| row)
            .collect()
    }

    /// Notes the reset times in content that is about to be sent, as "2 h" is a new moment each time it
    /// is read. A new bar gets the id it is sent with, so it is the same bar from then on.
    pub fn sent_resets(&mut self, sent: &PageContentInput) -> Vec<SentReset> {
        let items = sent
            .data
            .as_ref()
            .and_then(|d| serde_json::from_value::<Meter>(d.clone()).ok())
            .map(|m| m.items)
            .unwrap_or_default();
        if let Shape::Meter { rows } = &mut self.shape {
            for (row, item) in rows.iter_mut().filter(|r| !r.is_blank()).zip(&items) {
                row.id.clone_from(&item.id);
            }
        }
        let rows = self.meter_rows_mut().map_or(&[][..], |r| r);
        rows.iter()
            .filter_map(|row| {
                let item = items.iter().find(|it| it.id == row.id)?;
                Some(SentReset {
                    id: row.id.clone(),
                    text: row.resets_in.trimmed().to_string(),
                    at: item.resets_at?,
                    edits: row.resets_in.edits,
                })
            })
            .collect()
    }

    /// The hub has these: a box that still reads as it did then means the same moment.
    pub fn keep_resets(&mut self, sent: &[SentReset]) {
        for row in self.meter_rows_mut().into_iter().flatten() {
            let same = |s: &&SentReset| s.id == row.id && s.edits == row.resets_in.edits;
            if let Some(s) = sent.iter().rev().find(same) {
                row.kept_reset = Some(KeptReset {
                    text: s.text.clone(),
                    at: s.at,
                    edits: s.edits,
                });
            }
        }
    }

    /// Time has passed: the reset boxes that weren't typed in say what is left now.
    pub fn renew_resets(&mut self, now: Option<Timestamp>) {
        for row in self.meter_rows_mut().into_iter().flatten() {
            if let Some(at) = row.untouched_reset().filter(|_| now.is_some()) {
                row.show_reset(at, now);
            }
        }
    }

    /// Becomes `new`. A box that already says the same keeps its caret, so typing in it isn't disturbed,
    /// and rows added here with nothing in them yet stay.
    pub fn take(&mut self, mut new: ContentEdit) {
        match (&self.shape, &mut new.shape) {
            // The one empty bar an empty meter starts with wasn't added by anyone.
            (Shape::Meter { rows: old }, Shape::Meter { rows }) if old.len() > 1 => {
                keep_blank_rows(old, rows, MAX_METER_ITEMS, MeterRow::is_blank);
            }
            (Shape::List { rows: old }, Shape::List { rows }) => {
                keep_blank_rows(old, rows, MAX_LIST_ITEMS, ListRow::is_blank);
            }
            _ => {}
        }
        let old = self.boxes_mut();
        let mut boxes = new.boxes_mut();
        if old.len() == boxes.len() {
            for (old, new) in old.into_iter().zip(&mut boxes) {
                if old.trimmed() == new.trimmed() {
                    std::mem::swap(old, *new);
                }
            }
        }
        for row in new.meter_rows_mut().into_iter().flatten() {
            if let Some(kept) = &mut row.kept_reset {
                kept.edits = row.resets_in.edits;
            }
        }
        *self = new;
    }

    /// Whether nothing at all has been entered. A page with no content yet and a blank editor keeps
    /// having none, so a title change doesn't need figures.
    pub fn is_blank(&self) -> bool {
        if !self.note.trimmed().is_empty() {
            return false;
        }
        match &self.shape {
            Shape::UsageMeter { rows, .. } | Shape::Meter { rows } => rows.iter().all(MeterRow::is_blank),
            Shape::BigNumber { value, unit, caption } => {
                [value, unit, caption].iter().all(|f| f.trimmed().is_empty())
            }
            Shape::Text { text } => text.trimmed().is_empty(),
            Shape::List { rows } => rows.iter().all(ListRow::is_blank),
        }
    }

    pub fn meter_rows_mut(&mut self) -> Option<&mut Vec<MeterRow>> {
        match &mut self.shape {
            Shape::UsageMeter { rows, .. } | Shape::Meter { rows } => Some(rows),
            _ => None,
        }
    }

    pub fn list_rows_mut(&mut self) -> Option<&mut Vec<ListRow>> {
        match &mut self.shape {
            Shape::List { rows } => Some(rows),
            _ => None,
        }
    }

    /// The value, unit and caption boxes of a big number.
    pub fn big_number_mut(&mut self) -> Option<(&mut Field, &mut Field, &mut Field)> {
        match &mut self.shape {
            Shape::BigNumber { value, unit, caption } => Some((value, unit, caption)),
            _ => None,
        }
    }

    pub fn text_mut(&mut self) -> Option<&mut Field> {
        match &mut self.shape {
            Shape::Text { text } => Some(text),
            _ => None,
        }
    }

    /// Whether a bar or line can be added.
    pub fn can_add_row(&self) -> bool {
        match &self.shape {
            Shape::Meter { rows } => rows.len() < MAX_METER_ITEMS,
            Shape::List { rows } => rows.len() < MAX_LIST_ITEMS,
            _ => false,
        }
    }

    pub fn add_row(&mut self) {
        if !self.can_add_row() {
            return;
        }
        match &mut self.shape {
            Shape::Meter { rows } => rows.push(MeterRow::blank()),
            Shape::List { rows } => rows.push(ListRow::blank()),
            _ => {}
        }
    }

    pub fn remove_row(&mut self, i: usize) {
        match &mut self.shape {
            Shape::Meter { rows } if i < rows.len() && rows.len() > 1 => {
                rows.remove(i);
            }
            Shape::List { rows } if i < rows.len() => {
                rows.remove(i);
            }
            _ => {}
        }
    }

    /// The content to send, checked, or what is wrong with it. `now` is the hub's clock.
    pub fn build(&self, now: Option<Timestamp>) -> Result<PageContentInput, FormError> {
        let note = checked_text(FieldId::EditNote, self.note.trimmed(), MAX_NOTE_LEN, "The note")?;
        let data = match &self.shape {
            Shape::UsageMeter { service, rows } => {
                let mut metrics = Vec::new();
                for (i, row) in rows.iter().enumerate() {
                    let (used_percent, resets_at) = row.read(i, now)?;
                    metrics.push(ManualMetric {
                        window: row.window.expect("a usage bar is a window"),
                        used_percent,
                        resets_at,
                    });
                }
                return ManualFigures { metrics, note }
                    .to_content(*service)
                    .map_err(|e| problem(None, "Those figures can't be saved", &e));
            }
            Shape::Meter { rows } => meter_data(rows, now)?,
            Shape::BigNumber { value, unit, caption } => {
                big_number_data(value, unit, caption, self.kept_number.as_ref())?
            }
            Shape::Text { text } => {
                let t = checked_text(FieldId::TextBody, text.trimmed(), MAX_TEXT_LEN, "The text")?
                    .ok_or_else(|| {
                        problem(
                            FieldId::TextBody,
                            "Type some text",
                            "A text page needs something to say.",
                        )
                    })?;
                serde_json::to_value(TextBlock { text: t }).expect("serialises")
            }
            Shape::List { rows } => list_data(rows)?,
        };
        Ok(PageContentInput {
            data: Some(data),
            note,
            expect_source: None,
        })
    }
}

/// Plain text that must fit: tidied, but never cut. `None` when nothing is left.
fn checked_text(at: FieldId, s: &str, max: usize, what: &str) -> Result<Option<String>, FormError> {
    // Tidied with room for the whole text (NFC can at most triple it), so a text that is too long is
    // refused, never silently shortened.
    let room = s.chars().count().saturating_mul(3).saturating_add(1);
    match sanitise_text(s, room) {
        None => Ok(None),
        Some(t) if t.chars().count() > max => Err(problem(
            at,
            format!("{what} is too long"),
            &format!("It can be at most {max} characters."),
        )),
        Some(t) => Ok(Some(t)),
    }
}

fn meter_data(rows: &[MeterRow], now: Option<Timestamp>) -> Result<Value, FormError> {
    let mut items: Vec<MeterItem> = Vec::new();
    for (i, row) in rows.iter().enumerate().filter(|(_, r)| !r.is_blank()) {
        let name = FieldId::MeterLabel(i);
        let label =
            checked_text(name, row.label.trimmed(), MAX_LABEL_LEN, "A bar's name")?.ok_or_else(|| {
                problem(
                    name,
                    "Give each bar a name",
                    "A bar with a share or a reset time needs a name.",
                )
            })?;
        let (percent, resets_at) = row.read(i, now)?;
        let id = if row.id.is_empty() {
            let taken = items.iter().map(|it| it.id.as_str());
            fresh_id(
                &label,
                &taken
                    .chain(rows.iter().map(|r| r.id.as_str()))
                    .collect::<Vec<_>>(),
            )
        } else {
            row.id.clone()
        };
        items.push(MeterItem::new(id, label, percent, resets_at));
    }
    if items.is_empty() {
        return Err(problem(
            FieldId::MeterLabel(0),
            "Add at least one bar",
            "A meter needs a bar with a name.",
        ));
    }
    Ok(serde_json::to_value(Meter { items }).expect("serialises"))
}

/// An id for a new bar from its name, not used by another bar.
fn fresh_id(label: &str, taken: &[&str]) -> String {
    let mut slug = String::new();
    for c in label.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    let base: String = if slug.is_empty() {
        "bar".into()
    } else {
        slug.chars().take(24).collect()
    };
    let base = base.trim_end_matches('-').to_string();
    let mut id = base.clone();
    let mut n = 2;
    while taken.contains(&id.as_str()) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

fn big_number_data(
    value: &Field,
    unit: &Field,
    caption: &Field,
    kept: Option<&(String, f64, Option<u8>)>,
) -> Result<Value, FormError> {
    let typed = value.trimmed();
    let (number, decimals) = if typed.is_empty() {
        (None, None)
    } else if let Some((_, v, places)) = kept.filter(|(text, ..)| text == typed) {
        (Some(*v), *places)
    } else {
        let n = typed
            .parse::<f64>()
            .ok()
            // "1.5e3" reads as a number too, but not to everyone.
            .filter(|n| n.is_finite() && n.abs() <= MAX_BIG_NUMBER_ABS && !typed.contains(['e', 'E']))
            .ok_or_else(|| {
                // The line under the boxes says what to do without one.
                FormError::new(
                    Some(FieldId::BigValue),
                    "Enter the number in digits, such as 11 or 3.5.",
                )
            })?;
        // Plain notation only (an exponent is refused above), so what follows the point is the places.
        let places = typed.split_once('.').map_or(0, |(_, frac)| frac.len());
        (Some(n), Some(places.min(3) as u8))
    };
    let unit = checked_text(FieldId::BigUnit, unit.trimmed(), MAX_UNIT_LEN, "The unit")?;
    let caption = checked_text(
        FieldId::BigCaption,
        caption.trimmed(),
        MAX_CAPTION_LEN,
        "The caption",
    )?;
    Ok(serde_json::to_value(BigNumber {
        value: number,
        decimals,
        unit,
        caption,
    })
    .expect("serialises"))
}

/// A stored value as it was written: all its digits, padded with zeros up to the stored places.
fn number_as_written(v: f64, decimals: Option<u8>) -> String {
    let mut s = format!("{v}");
    let have = s.split_once('.').map_or(0, |(_, f)| f.len());
    let want = usize::from(decimals.unwrap_or(0).min(3));
    if want > have {
        if have == 0 {
            s.push('.');
        }
        s.push_str(&"0".repeat(want - have));
    }
    s
}

fn list_data(rows: &[ListRow]) -> Result<Value, FormError> {
    let mut items = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let text = checked_text(
            FieldId::ListText(i),
            row.text.trimmed(),
            MAX_LIST_TEXT_LEN,
            "A list item",
        )?;
        let detail = checked_text(
            FieldId::ListDetail(i),
            row.detail.trimmed(),
            MAX_LIST_TEXT_LEN,
            "A list item's detail",
        )?;
        match (text, detail) {
            (None, None) => {}
            (None, Some(_)) => {
                return Err(problem(
                    FieldId::ListText(i),
                    "Give each detail an item",
                    "A detail goes with an item's text.",
                ))
            }
            (Some(text), detail) => items.push(ListItem { text, detail }),
        }
    }
    Ok(serde_json::to_value(List { items }).expect("serialises"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::api::PageView;
    use hub_core::{Source, StoredContent};
    use serde_json::json;

    fn ts(s: &str) -> Timestamp {
        Timestamp::parse(s).unwrap()
    }

    fn page(kind: &str, feed: Option<&str>, data: Option<Value>) -> PageView {
        PageView {
            id: "p".into(),
            title: "P".into(),
            kind: kind.into(),
            source: Source::Manual,
            feed: feed.map(str::to_string),
            stale_after_seconds: 86_400,
            content: data.map(|d| StoredContent {
                quality: DataQuality::Manual,
                updated_at: Some(ts("2026-11-10T19:00:00Z")),
                data: Some(d),
                note: Some("From the website".into()),
            }),
            template: None,
            settings: None,
            design: None,
        }
    }

    fn form(id: &str) -> TemplateForm {
        TemplateForm::new(hub_templates::built_in_template(id).unwrap(), None)
    }

    fn setting_index(f: &TemplateForm, key: &str) -> usize {
        f.template.settings.iter().position(|s| s.key == key).unwrap()
    }

    #[test]
    fn the_form_starts_with_the_defaults_and_makes_the_pages() {
        let f = form("usage-limits/1");
        let pages = f.check().unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].title, "Claude Max");
        assert_eq!(pages[0].template.as_deref(), Some("usage-limits/1"));
        assert_eq!(pages[0].settings.as_ref().unwrap()["service"], "claude-max");
    }

    #[test]
    fn choices_offer_only_what_the_other_answers_allow() {
        let mut f = form("usage-limits/1");
        let (svc, src) = (setting_index(&f, "service"), setting_index(&f, "source"));
        let labels = |f: &TemplateForm| f.options(src).into_iter().map(|o| o.label).collect::<Vec<_>>();
        f.pick(src, "helper");
        assert!(labels(&f).contains(&"A helper".to_string()));
        // OpenCode has no helper: the option goes away, and the answer that used it is dropped.
        f.pick(svc, "opencode-go-plus");
        assert!(!labels(&f).contains(&"A helper".to_string()));
        let Input::Choice(chosen) = &f.inputs[src] else {
            panic!()
        };
        assert_eq!(chosen.as_deref(), Some("manual"), "falls back to the default");
        assert!(f.check().is_ok());
    }

    #[test]
    fn mistakes_come_back_in_plain_words_and_clear_on_the_next_change() {
        let mut f = form("short-text/1");
        let title = setting_index(&f, "title");
        f.text_mut(title).unwrap().set(&"x".repeat(60));
        let wrong = f.wrong(FieldId::add_setting, f.check().unwrap_err());
        assert!(wrong.words.contains("at most 48 characters"), "{}", wrong.words);
        assert_eq!(wrong.at, Some(FieldId::add_setting(title)), "said at its own box");
        f.error = Some(wrong);
        f.set_yes_no(title, true); // not a yes/no setting: nothing to do, but it counts as a change
        assert!(f.error.is_none());
    }

    #[test]
    fn a_mistake_is_said_at_the_setting_it_is_about() {
        // Every text and number setting of every template, one at a time, with too much in it.
        for t in hub_templates::built_in() {
            for i in 0..t.settings.len() {
                let mut f = TemplateForm::new(t.clone(), None);
                let Some(field) = f.text_mut(i) else { continue };
                field.set(&"9".repeat(400));
                let Err(words) = f.check() else { continue };
                assert_eq!(
                    f.wrong(FieldId::add_setting, words).at,
                    Some(FieldId::add_setting(i))
                );
            }
        }
        let f = form("short-text/1");
        assert_eq!(
            f.wrong(FieldId::add_setting, "These settings make no pages.".into())
                .at,
            None
        );
    }

    #[test]
    fn spaces_and_empty_rows_arent_changes_and_a_box_that_says_the_same_keeps_its_caret() {
        let stored = json!({"items":[{"text":"Bins","detail":"Tue"}]});
        let mut l = ContentEdit::for_page(&page("list", None, Some(stored.clone())), None).unwrap();
        let before = l.texts();
        l.add_row();
        l.list_rows_mut().unwrap()[0].text.set("Bins ");
        assert_eq!(l.texts(), before);
        l.remove_row(1);
        // The empty bar an empty meter starts with makes way for the hub's.
        let mut m = ContentEdit::for_page(&page("meter", None, None), None).unwrap();
        let bars = json!({"items":[{"id":"a","label":"A"},{"id":"b","label":"B"}]});
        m.take(ContentEdit::for_page(&page("meter", None, Some(bars)), None).unwrap());
        assert_eq!(m.meter_rows_mut().unwrap().len(), 2);
        l.list_rows_mut().unwrap()[0].text.caret = 2;
        l.take(ContentEdit::for_page(&page("list", None, Some(stored)), None).unwrap());
        let first = &l.list_rows_mut().unwrap()[0];
        assert_eq!((first.text.text.as_str(), first.text.caret), ("Bins ", 2));
    }

    #[test]
    fn editing_fills_the_form_from_the_stored_settings() {
        let t = hub_templates::built_in_template("usage-limits/1").unwrap();
        let stored = t
            .settings_from(
                &json!({"service": "chatgpt-plus", "source": "demo", "title": "Work"})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        let f = TemplateForm::new(t, Some(&stored));
        let pages = f.check().unwrap();
        assert_eq!(
            (pages[0].title.as_str(), pages[0].feed.as_deref(), pages[0].source),
            ("Work", Some("chatgpt-plus"), Source::Demo)
        );
    }

    #[test]
    fn a_usage_meter_keeps_its_windows_checks_and_reset_times() {
        let data = json!({"items":[{"id":"five-hour","label":"5 hours","percent":42.0,"resets_at":"2026-11-10T22:00:00Z"}]});
        let p = page("meter", Some("claude-max"), Some(data));
        let now = Some(ts("2026-11-10T20:00:00Z"));
        let mut e = ContentEdit::for_page(&p, now).unwrap();
        let Shape::UsageMeter { rows, .. } = &mut e.shape else {
            panic!("usage")
        };
        assert_eq!(rows[0].percent.text, "42");
        assert_eq!(rows[0].resets_in.text, "2 h");
        assert_eq!(rows[1].percent.text, "", "weekly was never entered");
        rows[1].percent.set("abc");
        let err = e.build(now).unwrap_err();
        assert!(err.words.contains("0 to 100"), "{}", err.words);
        let Shape::UsageMeter { rows, .. } = &mut e.shape else {
            panic!()
        };
        rows[1].percent.set("");
        rows[1].resets_in.set("2 d 4 h");
        let built = e.build(now).unwrap();
        let items = built.data.unwrap()["items"].clone();
        assert_eq!(items[0]["percent"], 42.0);
        assert!(items[1]["percent"].is_null(), "empty is unknown, not zero");
        assert_eq!(items[1]["resets_at"], "2026-11-13T00:00:00Z");
        assert_eq!(built.note.as_deref(), Some("From the website"));
    }

    #[test]
    fn a_plain_meter_takes_named_bars_with_their_own_ids() {
        let p = page("meter", None, None);
        let mut e = ContentEdit::for_page(&p, None).unwrap();
        assert!(e.is_blank());
        assert_eq!(e.build(None).unwrap_err().at, Some(FieldId::MeterLabel(0)));
        e.add_row();
        let Shape::Meter { rows } = &mut e.shape else {
            panic!()
        };
        rows[0].label.set("Water tank");
        rows[0].percent.set("80");
        rows[1].label.set("Water tank");
        rows[1].percent.set("101");
        let err = e.build(None).unwrap_err();
        assert!(err.words.contains("0 to 100") && err.at == Some(FieldId::MeterPercent(1)));
        let Shape::Meter { rows } = &mut e.shape else {
            panic!()
        };
        rows[1].percent.set("");
        rows[1].resets_in.set("");
        let items = e.build(None).unwrap().data.unwrap()["items"].clone();
        assert_eq!(
            (items[0]["id"].as_str(), items[1]["id"].as_str()),
            (Some("water-tank"), Some("water-tank-2"))
        );
        assert!(items[1]["percent"].is_null());
        for _ in 0..10 {
            e.add_row();
        }
        let Shape::Meter { rows } = &e.shape else { panic!() };
        assert_eq!(rows.len(), MAX_METER_ITEMS);
    }

    #[test]
    fn a_big_number_keeps_its_decimals_and_unknown_stays_a_dash() {
        let p = page(
            "big_number",
            None,
            Some(json!({"value": 21.5, "decimals": 1, "unit": "°C"})),
        );
        let mut e = ContentEdit::for_page(&p, None).unwrap();
        let Shape::BigNumber { value, unit, .. } = &mut e.shape else {
            panic!()
        };
        assert_eq!((value.text.as_str(), unit.text.as_str()), ("21.5", "°C"));
        value.set("30.25");
        let d = e.build(None).unwrap().data.unwrap();
        assert_eq!(
            (d["value"].as_f64(), d["decimals"].as_u64()),
            (Some(30.25), Some(2))
        );
        let Shape::BigNumber { value, unit, .. } = &mut e.shape else {
            panic!()
        };
        value.set("");
        unit.set("far too long a unit");
        assert!(e.build(None).unwrap_err().words.contains("unit"));
        let Shape::BigNumber { value, unit, .. } = &mut e.shape else {
            panic!()
        };
        unit.set("");
        value.set("1e99");
        assert!(e.build(None).is_err());
        let Shape::BigNumber { value, .. } = &mut e.shape else {
            panic!()
        };
        value.set("");
        assert!(e.build(None).unwrap().data.unwrap()["value"].is_null());
    }

    #[test]
    fn a_stored_value_loads_as_written_and_places_round_trip() {
        let load = |d: Value| {
            let e = ContentEdit::for_page(&page("big_number", None, Some(d)), None).unwrap();
            let Shape::BigNumber { value, .. } = &e.shape else {
                panic!()
            };
            (value.text.clone(), e)
        };
        let (text, _) = load(json!({"value": 1234.56789, "decimals": 2}));
        assert_eq!(text, "1234.56789");
        let (text, e) = load(json!({"value": 30.0, "decimals": 1}));
        assert_eq!(text, "30.0");
        assert_eq!(e.build(None).unwrap().data.unwrap()["decimals"], 1);
        let (text, e) = load(json!({"value": 5.0, "decimals": 0}));
        assert_eq!(text, "5");
        assert_eq!(
            e.build(None).unwrap().data.unwrap()["decimals"],
            0,
            "Some(0) stays Some(0)"
        );
    }

    #[test]
    fn editing_the_unit_keeps_the_stored_value_and_places() {
        let p = page(
            "big_number",
            None,
            Some(json!({"value": 1234.56789, "decimals": 2, "unit": "m"})),
        );
        let mut e = ContentEdit::for_page(&p, None).unwrap();
        e.big_number_mut().unwrap().1.set("km");
        let d = e.build(None).unwrap().data.unwrap();
        assert_eq!(
            (d["value"].as_f64(), d["decimals"].as_u64()),
            (Some(1234.56789), Some(2))
        );
        assert_eq!(d["unit"], "km");
        e.big_number_mut().unwrap().0.set("5.5");
        assert_eq!(
            e.build(None).unwrap().data.unwrap()["decimals"],
            1,
            "typed over: read afresh"
        );
    }

    #[test]
    fn a_very_small_value_loads_whole_and_a_past_reset_can_be_cleared() {
        let tiny = 1.2345678901234567e-10_f64;
        let p = page("big_number", None, Some(json!({"value": tiny, "decimals": 3})));
        let e = ContentEdit::for_page(&p, None).unwrap();
        let Shape::BigNumber { value, .. } = &e.shape else {
            panic!()
        };
        assert_eq!(
            value.text.parse::<f64>().unwrap(),
            tiny,
            "nothing cut off: {}",
            value.text
        );

        let data = json!({"items":[{"id":"five-hour","label":"5 hours","percent":42.0,"resets_at":"2026-11-10T19:00:00Z"}]});
        let p = page("meter", Some("claude-max"), Some(data));
        let now = Some(ts("2026-11-10T20:00:00Z"));
        let mut e = ContentEdit::for_page(&p, now).unwrap();
        e.note.set("x");
        let items = e.build(now).unwrap().data.unwrap()["items"].clone();
        assert!(
            items[0]["resets_at"].is_null(),
            "a reset already past means nothing"
        );
    }

    #[test]
    fn an_exponent_is_refused_and_places_count_only_plain_digits() {
        let mut e = ContentEdit::for_page(&page("big_number", None, None), None).unwrap();
        e.big_number_mut().unwrap().0.set("1.5e3");
        let err = e.build(None).unwrap_err();
        assert!(err.words.contains("in digits, such as"), "{}", err.words);
        e.big_number_mut().unwrap().0.set("1500");
        assert_eq!(e.build(None).unwrap().data.unwrap()["decimals"], 0);
    }

    #[test]
    fn text_that_grows_when_tidied_is_refused_not_cut() {
        // U+0958 becomes two characters in NFC, so this is over the limit once tidied.
        let long: String = "\u{0958}".repeat(MAX_UNIT_LEN);
        let err = checked_text(FieldId::BigUnit, &long, MAX_UNIT_LEN, "The unit").unwrap_err();
        assert!(err.words.contains("too long"), "{}", err.words);
        assert_eq!(
            checked_text(FieldId::BigUnit, "kW", MAX_UNIT_LEN, "The unit")
                .unwrap()
                .as_deref(),
            Some("kW")
        );
    }

    #[test]
    fn a_reset_that_cant_be_shown_is_kept_unless_typed_over() {
        let data = json!({"items":[{"id":"five-hour","label":"5 hours","percent":42.0,"resets_at":"2026-11-10T22:00:00Z"}]});
        let p = page("meter", Some("claude-max"), Some(data));
        // No hub clock: the box is empty but the stored time survives a change to something else.
        let mut e = ContentEdit::for_page(&p, None).unwrap();
        let Shape::UsageMeter { rows, .. } = &mut e.shape else {
            panic!()
        };
        assert_eq!(rows[0].resets_in.text, "");
        rows[0].percent.set("50");
        let items = e.build(None).unwrap().data.unwrap()["items"].clone();
        assert_eq!(items[0]["resets_at"], "2026-11-10T22:00:00Z");
        let Shape::UsageMeter { rows, .. } = &mut e.shape else {
            panic!()
        };
        rows[0].resets_in.set("1 h");
        let now = Some(ts("2026-11-10T20:00:00Z"));
        let items = e.build(now).unwrap().data.unwrap()["items"].clone();
        assert_eq!(items[0]["resets_at"], "2026-11-10T21:00:00Z");
    }

    #[test]
    fn text_and_list_are_tidied_but_never_cut() {
        let mut e = ContentEdit::for_page(&page("text", None, None), None).unwrap();
        assert_eq!(e.build(None).unwrap_err().at, Some(FieldId::TextBody));
        let Shape::Text { text } = &mut e.shape else {
            panic!()
        };
        text.set(&"a".repeat(MAX_TEXT_LEN + 1));
        assert!(e.build(None).unwrap_err().words.contains("too long"));
        let Shape::Text { text } = &mut e.shape else {
            panic!()
        };
        text.set("  Back at\n 3  ");
        assert_eq!(e.build(None).unwrap().data.unwrap(), json!({"text": "Back at 3"}));

        let mut l = ContentEdit::for_page(
            &page(
                "list",
                None,
                Some(json!({"items":[{"text":"Bins","detail":"Tue"}]})),
            ),
            None,
        )
        .unwrap();
        l.add_row();
        let Shape::List { rows } = &mut l.shape else {
            panic!()
        };
        assert_eq!(rows[0].detail.text, "Tue");
        rows[1].text.set("Post");
        assert_eq!(
            l.build(None).unwrap().data.unwrap(),
            json!({"items":[{"text":"Bins","detail":"Tue"},{"text":"Post"}]})
        );
        l.remove_row(0);
        l.remove_row(0);
        assert_eq!(l.build(None).unwrap().data.unwrap(), json!({"items": []}));
    }

    #[test]
    fn a_custom_kind_has_no_editor() {
        assert!(ContentEdit::for_page(&page("nearby-flights/1", None, None), None).is_none());
    }

    #[test]
    fn what_the_editors_build_passes_the_hubs_own_checks() {
        // Built the way the hub checks it: strictly, as a stored page.
        let now = Some(ts("2026-11-10T20:00:00Z"));
        let mut metre = ContentEdit::for_page(&page("meter", None, None), now).unwrap();
        let Shape::Meter { rows } = &mut metre.shape else {
            panic!()
        };
        rows[0].label.set("Tank");
        rows[0].percent.set("12.5");
        rows[0].resets_in.set("3 h");
        let mut big = ContentEdit::for_page(&page("big_number", None, None), now).unwrap();
        let Shape::BigNumber { value, unit, caption } = &mut big.shape else {
            panic!()
        };
        value.set("7.25");
        unit.set("kW");
        caption.set("Right now");
        let mut text = ContentEdit::for_page(&page("text", None, None), now).unwrap();
        let Shape::Text { text: t } = &mut text.shape else {
            panic!()
        };
        t.set("Hello");
        let mut list = ContentEdit::for_page(&page("list", None, None), now).unwrap();
        list.add_row();
        let Shape::List { rows } = &mut list.shape else {
            panic!()
        };
        rows[0].text.set("One");
        for (kind, e) in [
            ("meter", metre),
            ("big_number", big),
            ("text", text),
            ("list", list),
        ] {
            let content = e.build(now).unwrap();
            let page = hub_protocol::Page {
                id: "p".into(),
                title: "P".into(),
                kind: kind.into(),
                data_quality: DataQuality::Manual,
                updated_at: now,
                stale_after_seconds: 3600,
                note: None,
                data: content.data,
            };
            assert!(page.check().is_ok(), "{kind}: {:?}", page.check());
        }
    }

    #[test]
    fn a_new_bar_never_takes_the_id_of_one_below_it() {
        let data = json!({"items":[{"id":"bar","label":"庭","percent":1.0}]});
        let mut e = ContentEdit::for_page(&page("meter", None, Some(data)), None).unwrap();
        let rows = e.meter_rows_mut().unwrap();
        let mut above = MeterRow::blank();
        above.label.set("水");
        rows.insert(0, above);
        let items = e.build(None).unwrap().data.unwrap()["items"].clone();
        assert_eq!(items[1]["id"], "bar", "a saved bar keeps its own");
        assert_ne!(items[0]["id"], "bar");
    }

    #[test]
    fn a_note_is_as_long_as_the_hub_takes_and_never_cut() {
        for (kind, data) in [("text", json!({"text":"Bins"})), ("list", json!({"items":[]}))] {
            let mut e = ContentEdit::for_page(&page(kind, None, Some(data)), None).unwrap();
            let most = "ā".repeat(MAX_NOTE_LEN);
            e.note.set(&most);
            assert_eq!(e.build(None).unwrap().note.as_deref(), Some(most.as_str()));
            e.note.set(&"ā".repeat(MAX_NOTE_LEN + 1));
            let wrong = e.build(None).unwrap_err();
            assert_eq!(wrong.at, Some(FieldId::EditNote));
            assert!(wrong.words.contains("too long"), "{}", wrong.words);
        }
    }
}
