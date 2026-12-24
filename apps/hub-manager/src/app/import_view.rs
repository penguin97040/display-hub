//! Importing and exporting a template file: the dialogs, and the words for a file that can't be used.
//! Wording and layout only: what happens to a file is the model's (`model/import.rs`).
//!
//! Every word from a file is drawn as plain text, never as a link or as code to run, and nothing here says
//! that a file is harmless: only where it came from can tell.

use std::path::PathBuf;
use std::time::Instant;

use gpui::{div, prelude::*, px, AnyElement, Context, Div};
use hub_core::api::NewPage;
use hub_core::Source;
use hub_protocol::shapes::{classify_kind, KindClass};
use hub_protocol::{DataQuality, Page, Timestamp};
use hub_templates::{
    exported_from, number_text, quoted, ExportPage, FieldKind, Imported, Refusal, Settings, Template,
    DEFAULT_TEXT_SETTING_LEN, MAX_TEMPLATE_BYTES, MAX_TEMPLATE_PAGES,
};
use serde_json::Value;

use super::dialogs::column;
use super::pages::{example, new_page, steps_body};
use super::{Manager, Over};
use crate::field::FormSlot;
use crate::forms::{Input, TemplateForm};
use crate::guidance::size_text;
use crate::kit::preview::{preview, size_at, Screen, Showing};
use crate::kit::{copy_box, text, Button, Dialog, Notice, Width};
use crate::model::{ImportStep, Picked};
use crate::shown::kind_label;
use crate::templates_store::ReadRefusal;

/// The picture of the one page a file makes, and of each of several, against a display's real size.
const SCALE: f32 = 0.5;
const SCALE_EACH: f32 = 0.42;
/// The most pictures shown, one row of them. The words name every page.
const PICTURES: usize = 3;
/// The most of a file's name that is shown.
const FILE_NAME: usize = 40;

impl Manager {
    /// Opens the system's file picker for a template file, for the New page dialog that is open now.
    pub(super) fn choose_template(&mut self, cx: &mut Context<Self>) {
        self.model.note_copied(None);
        let opened = self.model.add.opened;
        self.prompt_open(cx, move |path| Picked::Template(path, opened));
    }

    /// The step of the New page dialog that importing a file is on.
    pub(super) fn import_dialog(&mut self, step: ImportStep) -> Dialog<Self> {
        match step {
            ImportStep::Refused { file, why } => refused_dialog(&file, &why),
            ImportStep::Replace(imported) => self.replace_dialog(&imported.template),
            ImportStep::Ready(imported) => self.ready_dialog(*imported),
            ImportStep::HubTooOld { file: _, hub } => old_hub_dialog(hub),
        }
    }

    /// "Add the page in weather.json?": what the file makes, and its form.
    fn ready_dialog(&mut self, imported: Imported) -> Dialog<Self> {
        let Imported { template, had_setup } = imported;
        let form = self
            .model
            .add
            .form
            .clone()
            .unwrap_or_else(|| TemplateForm::new(template.clone(), None));
        let now = self.model.hub_now(Instant::now());
        let pages = imported_preview(&template, &form, now);
        let made: Vec<NewPage> = pages.iter().map(|p| p.page.clone()).collect();
        let feeds = feed_lines(&made, |feed, kind| self.model.feed_in_use(feed, kind));
        let n = pages.len();
        let title = format!(
            "Add the {} in {}?",
            if n == 1 { "page" } else { "pages" },
            quoted(&self.model.add.import_file, FILE_NAME)
        );
        // Focus starts on Cancel, not in the form's first box, which may be below what there is to read.
        new_page("import-ready", title)
            .width(Width::Wide)
            .start_on("cancel")
            .body(move |this: &mut Self, window, cx| {
                let about = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.0))
                    .child(text::section(template.name.clone()))
                    .child(text::muted(template.description.clone()))
                    .child(text::small(makes_line(&template.id, &made)));
                let scale = if n == 1 { SCALE } else { SCALE_EACH };
                let pictures =
                    div()
                        .flex()
                        .flex_none()
                        .flex_wrap()
                        .gap(px(14.0))
                        // The rim is drawn outside a picture's own box.
                        .p(px(4.0))
                        .children(
                            pages.iter().take(PICTURES).enumerate().map(|(i, p)| {
                                preview(format!("import-screen-{i}"), &p.screen, scale, window)
                            }),
                        );
                let top = if n == 1 {
                    let (width, _) = size_at(scale);
                    div()
                        .flex()
                        .items_start()
                        .gap(px(14.0))
                        .child(pictures.w(px(width + 8.0)))
                        .child(about)
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(about.flex_none())
                        .child(pictures)
                };
                steps_body()
                    .child(top)
                    .children(figures_line(&pages).map(text::small))
                    .child(text::small(TRUST))
                    .children(this.form_fields(FormSlot::Add, window, cx))
                    .children(feeds.into_iter().map(text::muted))
                    .children(own_kind_lines(&made).into_iter().map(text::muted))
                    .children(had_setup.then(|| {
                        Notice::warning("This file also includes a setup command.", SETUP_LEFT_OUT)
                            .draw("import-setup")
                    }))
            })
            .buttons(move |this, window, cx| {
                let label = match (this.model.working(), n) {
                    (true, _) => "Adding".to_string(),
                    (false, 1) => "Add page".to_string(),
                    (false, n) => format!("Add {n} pages"),
                };
                vec![
                    this.close_button("Cancel", window, cx),
                    Button::main("new-page-add", label)
                        .enabled(this.model.busy.is_none())
                        .on_click(|this: &mut Self, _, cx| {
                            this.wrong = None;
                            let op = this.model.submit_add();
                            this.run(op, cx);
                        })
                        .draw(this, window, cx)
                        .into_any_element(),
                ]
            })
    }

    /// Which of two templates with one id stays on this computer.
    fn replace_dialog(&mut self, new: &Template) -> Dialog<Self> {
        // The one it would replace is what the question is about.
        let mine = self.model.add.templates.iter().find(|t| t.id == new.id);
        let name = mine.map_or(&new.name, |t| &t.name);
        let words = format!(
            "You already have a template called {}, and this file is different. Pages you've already made keep \
             their design.",
            new.id
        );
        Dialog::new(
            "import-replace",
            format!("Replace the {name} template on this computer?"),
        )
        .start_on("cancel")
        .on_close(|this: &mut Self, _, _| this.model.keep_mine())
        .body(move |_, _, _| column().child(text::muted(words)))
        .buttons(|this, window, cx| {
            vec![
                Button::secondary("cancel", "Keep mine")
                    .on_click(|this: &mut Self, _, _| this.model.keep_mine())
                    .draw(this, window, cx)
                    .into_any_element(),
                Button::main("import-replace-yes", "Replace template")
                    .on_click(|this: &mut Self, _, _| this.model.replace_template())
                    .draw(this, window, cx)
                    .into_any_element(),
            ]
        })
    }

    // ---- exporting ---------------------------------------------------------------------------------

    /// "Export Weather as a template file?", for the page with this id.
    pub(super) fn export_dialog(&mut self, id: &str) -> Option<Dialog<Self>> {
        let Some((page, template)) = self.model.export_of(id) else {
            self.over = None;
            return None;
        };
        let (title, id) = (page.title.to_string(), id.to_string());
        let words = export_words(&page, template);
        let [holds, check] = words.clone();
        Some(
            Dialog::new("export", format!("Export {title} as a template file?"))
                .start_on("cancel")
                .on_close(|this: &mut Self, _, _| this.close_over())
                .body(move |_, _, _| column().child(text::muted(holds)).child(text::muted(check)))
                .buttons(move |this, window, cx| {
                    let save = Button::main("export-save", "Save file…")
                        .on_click(move |this: &mut Self, _, cx| this.save_export(&id, &title, &words, cx))
                        .draw(this, window, cx)
                        .into_any_element();
                    vec![this.over_button("Cancel", window, cx), save]
                }),
        )
    }

    /// Asks where the page's template file goes, unless it can't be made.
    fn save_export(&mut self, id: &str, title: &str, said: &[String; 2], cx: &mut Context<Self>) {
        let now = self.model.export_of(id);
        if now.is_some_and(|(page, template)| export_words(&page, template) != *said) {
            // Changed since the dialog was drawn: it says what the file holds now, to be read first.
            return cx.notify();
        }
        // From here the model saves this file or none.
        if let Err(why) = self.model.describe_export(id) {
            // The window says it, which the dialog would be in front of.
            self.close_over();
            self.model.notice = Some(why);
            return;
        }
        let id = id.to_string();
        self.prompt_save_as(&export_file_name(title), cx, move |this, path: PathBuf| {
            // Another dialog may be open by now.
            if this.over == Some(Over::Export(id.clone())) {
                this.close_over();
            }
            Picked::Export(path, id)
        });
    }
}

// ---- a file that can't be used ----------------------------------------------------------------------

/// What to say about a file that can't be used.
#[derive(Debug, PartialEq, Eq)]
struct Refused {
    title: String,
    words: String,
    /// For whoever made the file, to copy.
    detail: Option<String>,
}

/// The words for each reason a file isn't taken.
fn refusal_words(file: &str, why: &ReadRefusal) -> Refused {
    let (words, detail) = match why {
        ReadRefusal::CantOpen => (
            "The app couldn't open this file. Check it still exists and that you can open it yourself.".into(),
            None,
        ),
        ReadRefusal::Refused(why) => match why {
            Refusal::TooBig { bytes } => (
                format!(
                    "This file is too big to be a template. It is {}; the most is {}.",
                    size_text(*bytes),
                    size_text(MAX_TEMPLATE_BYTES as u64)
                ),
                None,
            ),
            Refusal::NotATemplate => (
                "This isn't a template file. A template is a small .json file that describes pages.".into(),
                None,
            ),
            Refusal::NewerFormat => (
                "This template was made for a newer version of Display Hub. Update the app, then import it again."
                    .into(),
                None,
            ),
            Refusal::Hidden(at) => (
                "This template has hidden characters in its text, which can disguise what it says, so it can't be \
                 used. Give this to whoever made it:"
                    .into(),
                Some(at.clone()),
            ),
            Refusal::BuiltInId(id) => (
                format!(
                    "This template uses the name of one that comes with Display Hub ({id}). Ask its maker to give it \
                     a name of its own."
                ),
                None,
            ),
            Refusal::TooManyPages(n) => (
                format!("This template makes {n} pages. The most is {MAX_TEMPLATE_PAGES}."),
                None,
            ),
            Refusal::UnknownKind(kind) => (
                format!(
                    "This template has a kind of page this app doesn't know ({kind}). It may need a newer version of \
                     the app."
                ),
                None,
            ),
            Refusal::Mistake(what) => (
                "This template has a mistake in it, so it can't be used. Give this to whoever made it:".into(),
                Some(what.clone()),
            ),
        },
    };
    Refused {
        title: format!("Can't add {}", quoted(file, FILE_NAME)),
        words,
        detail,
    }
}

fn refused_dialog(file: &str, why: &ReadRefusal) -> Dialog<Manager> {
    let Refused { title, words, detail } = refusal_words(file, why);
    new_page("import-refused", title)
        .start_on("cancel")
        .body(move |this: &mut Manager, window, cx| {
            column().child(text::muted(words)).children(detail.map(|detail| {
                let shown = copy_box("import-details-text", "What is wrong with the file", &detail);
                this.with_copy(shown, "import-details", "Copy details", detail, window, cx)
            }))
        })
        .buttons(|this, window, cx| {
            vec![
                this.close_button("Close", window, cx),
                Button::main("import-another", "Choose another file…")
                    .enabled(!this.model.working())
                    .on_click(|this: &mut Manager, _, cx| this.choose_template(cx))
                    .draw(this, window, cx)
                    .into_any_element(),
            ]
        })
}

/// The file makes a page that the hub is too old for.
fn old_hub_dialog(hub: String) -> Dialog<Manager> {
    new_page("import-old-hub", "The hub needs an update first")
        .start_on("cancel")
        .body(move |_: &mut Manager, _, _| {
            column().child(text::muted(format!(
                "This page needs hub software 0.2.0 or newer. Yours is {hub}."
            )))
        })
        .buttons(|this, window, cx| vec![this.close_button("Close", window, cx)])
}

/// A saved template that can't be used any more, on the list of templates. `why` is a whole sentence.
pub(super) fn left_out_line(file: &str, why: &str) -> String {
    format!("{file} can't be used any more: {why}")
}

// ---- what a file makes --------------------------------------------------------------------------------

/// Where the figures in a page's picture come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Figures {
    FromFile,
    MadeUp,
    /// It has none: this app can't draw a maker's own kind.
    NoPicture,
}

/// A page that an imported template would make.
#[derive(Clone, Debug)]
pub(super) struct Pictured {
    page: NewPage,
    pub(super) screen: Screen,
    figures: Figures,
}

/// The pages a template makes from the answers in its form, each with its picture. While an answer is
/// missing or wrong, something stands in for it, so there is always a page to show.
pub(super) fn imported_preview(
    template: &Template,
    form: &TemplateForm,
    now: Option<Timestamp>,
) -> Vec<Pictured> {
    // A text setting can be part of a feed's name, which its label seldom fits.
    let made = [None, Some("example")]
        .into_iter()
        .map(|word| pages_of(template, &stand_ins(form, word)))
        .find(|made| !made.is_empty());
    let made = made.unwrap_or_else(|| {
        let first = template.pages.first();
        let page = first.map(|recipe| NewPage {
            title: template.name.clone(),
            kind: recipe.kind.clone(),
            source: Source::None,
            feed: None,
            id: None,
            stale_after_seconds: None,
            template: None,
            settings: None,
            design: None,
        });
        page.into_iter()
            .map(|p| (p, first.and_then(|r| r.sample.clone())))
            .collect()
    });
    made.into_iter()
        .map(|(page, sample)| {
            let (screen, figures) = picture(&page, sample, now);
            Pictured {
                page,
                screen,
                figures,
            }
        })
        .collect()
}

/// The pages these answers make, each with the sample of the part of the template it came from.
fn pages_of(template: &Template, answers: &Settings) -> Vec<(NewPage, Option<Value>)> {
    let one = |recipe: &hub_templates::PageRecipe| {
        let mut alone = template.clone();
        alone.pages = vec![recipe.clone()];
        let page = alone.make_pages(answers).ok()?.pop()?;
        Some((page, recipe.sample.clone()))
    };
    template.pages.iter().filter_map(one).collect()
}

/// The form's answers, with something in place of each that is missing or wrong. `word` is what stands in
/// for a text: its own label without one.
fn stand_ins(form: &TemplateForm, word: Option<&str>) -> Settings {
    let mut answers = form.answers();
    for (i, setting) in form.template.settings.iter().enumerate() {
        let usable = match &form.inputs[i] {
            Input::Text(_) | Input::Number(_) => {
                let mut alone = form.template.clone();
                alone.settings = vec![setting.clone()];
                let answer = answers.get(&setting.key).cloned();
                let answer = answer.map(|v| (setting.key.clone(), v)).into_iter().collect();
                alone.settings_from(&answer).is_ok()
            }
            // Only what is offered can be chosen.
            _ => !form.required(i) || setting.default.is_some() || answers.contains_key(&setting.key),
        };
        if usable {
            continue;
        }
        if setting.default.is_some() {
            // The template's own answer, in place of a wrong one.
            answers.remove(&setting.key);
            continue;
        }
        let offered = || form.options(i).into_iter().map(|o| Value::String(o.value));
        let least = setting.min.unwrap_or(0.0);
        let answer = match setting.kind {
            FieldKind::Text => {
                let most = setting.max_length.unwrap_or(DEFAULT_TEXT_SETTING_LEN);
                let word = word.unwrap_or(&setting.label);
                Some(Value::String(word.chars().take(most).collect()))
            }
            FieldKind::Number => Some(Value::String(number_text(least))),
            FieldKind::Choice => offered().next(),
            FieldKind::MultiChoice => Some(Value::Array(offered().take(least.max(1.0) as usize).collect())),
            FieldKind::YesNo => None,
        };
        if let Some(answer) = answer {
            answers.insert(setting.key.clone(), answer);
        }
    }
    answers
}

/// A page's picture. A display marks sample figures DEMO, and so does this.
fn picture(page: &NewPage, sample: Option<Value>, now: Option<Timestamp>) -> (Screen, Figures) {
    if classify_kind(&page.kind) != KindClass::Shape {
        return (Screen::OwnDesign(page.title.clone().into()), Figures::NoPicture);
    }
    let made_up = Page {
        title: page.title.clone(),
        updated_at: now,
        data_quality: DataQuality::Demo,
        ..example("", &page.kind)
    };
    let from_file = sample
        .map(|data| Page {
            data: Some(data),
            ..made_up.clone()
        })
        .filter(|p| p.check().is_ok());
    let figures = match from_file {
        Some(_) => Figures::FromFile,
        None => Figures::MadeUp,
    };
    let screen = Screen::Page(Showing {
        page: from_file.unwrap_or(made_up),
        now,
        place: None,
        status: None,
    });
    (screen, figures)
}

const TRUST: &str =
    "A template only describes pages. What it says may not be true, so add it only if you trust \
                     where it came from.";
const SETUP_LEFT_OUT: &str =
    "Display Hub leaves it out, because a command from a stranger's file could harm your computer.";

/// "Makes 1 page: Weather (Big number). Template weather/1."
fn makes_line(template: &str, pages: &[NewPage]) -> String {
    let each: Vec<String> = pages
        .iter()
        .map(|p| format!("{} ({})", p.title, kind_label(&p.kind)))
        .collect();
    let count = match pages.len() {
        1 => "1 page".to_string(),
        n => format!("{n} pages"),
    };
    format!("Makes {count}: {}. Template {template}.", listed(&each))
}

/// Whose figures the pictures show, for those that show any.
fn figures_line(pages: &[Pictured]) -> Option<String> {
    let several = pages.len() > 1;
    let pages = &pages[..pages.len().min(PICTURES)];
    let any = |f: Figures| pages.iter().any(|p| p.figures == f);
    let picture = if several {
        "The pictures use"
    } else {
        "The picture uses"
    };
    Some(match (any(Figures::FromFile), any(Figures::MadeUp)) {
        (true, false) => format!("{picture} sample figures from the file."),
        (false, true) => format!("{picture} made-up figures."),
        (true, true) => {
            format!("{picture} sample figures from the file, or made-up figures where it has none.")
        }
        (false, false) => return None,
    })
}

/// Who fills the pages: a line about the feeds nothing sends to yet, which says what a feed is, and one for
/// each feed that already has a helper.
fn feed_lines(pages: &[NewPage], in_use: impl Fn(&str, &str) -> bool) -> Vec<String> {
    let several = pages.len() > 1;
    let (mut waiting, mut waiting_feeds) = (Vec::new(), Vec::new());
    let mut fed: Vec<(String, Vec<String>)> = Vec::new();
    for p in pages.iter().filter(|p| p.source == Source::Helper) {
        let Some(feed) = &p.feed else { continue };
        if in_use(feed, &p.kind) {
            match fed.iter_mut().find(|(f, _)| f == feed) {
                Some((_, titles)) => titles.push(p.title.clone()),
                None => fed.push((feed.clone(), vec![p.title.clone()])),
            }
        } else {
            waiting.push(p.title.clone());
            if !waiting_feeds.contains(feed) {
                waiting_feeds.push(feed.clone());
            }
        }
    }
    let mut out = Vec::new();
    const A_FEED: &str = "A feed is the name a helper sends figures under.";
    match waiting_feeds.as_slice() {
        [] => {}
        [feed] if !several => out.push(format!(
            "Its figures come from a helper sending to the feed {feed}. {A_FEED} The next step shows how to connect \
             one. Until then the page waits for its first report."
        )),
        [feed] => out.push(format!(
            "The figures for {} come from a helper sending to the feed {feed}. {A_FEED} The next step shows how to \
             connect one. Until then no figures show there.",
            listed(&waiting)
        )),
        feeds => out.push(format!(
            "The figures for {} come from helpers sending to the feeds {}. {A_FEED} The next steps show how to connect \
             them. Until then each page waits for its first report.",
            listed(&waiting),
            listed(feeds)
        )),
    }
    out.extend(fed.into_iter().map(|(feed, titles)| {
        let shows = match titles.as_slice() {
            _ if !several => "this page will show its figures".to_string(),
            titles => format!("{} will show its figures", listed(titles)),
        };
        format!("A helper already sends to {feed}, so {shows}.")
    }));
    out
}

/// A line for each kind of a maker's own, which most displays can't draw.
fn own_kind_lines(pages: &[NewPage]) -> Vec<String> {
    let mut kinds: Vec<&str> = Vec::new();
    for p in pages {
        if classify_kind(&p.kind) != KindClass::Shape && !kinds.contains(&p.kind.as_str()) {
            kinds.push(&p.kind);
        }
    }
    kinds
        .into_iter()
        .map(|kind| {
            let titles: Vec<String> = pages
                .iter()
                .filter(|p| p.kind == kind)
                .map(|p| p.title.clone())
                .collect();
            let what = if pages.len() == 1 {
                "this page".to_string()
            } else {
                listed(&titles)
            };
            format!("Only a display whose own Display firmware draws {kind} can show {what}.")
        })
        .collect()
}

/// "a", "a and b", "a, b and c".
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

// ---- exporting ------------------------------------------------------------------------------------------

/// What an exported file holds and what it doesn't, then what to look at before sharing it. `template` is
/// the one with the id the page has, which isn't always what the file is made from.
fn export_words(page: &ExportPage<'_>, template: Option<&Template>) -> [String; 2] {
    let made_from = exported_from(page, template);
    let feed = match made_from {
        // A feed's name made from an answer isn't in the file, only how to make it.
        Some((_, recipe)) => recipe.feed.as_deref().filter(|f| !f.contains('{')),
        None => page.feed,
    };
    let feed_name = feed.map_or(String::new(), |f| format!(", its feed name ({f})"));
    let and_feed = if feed.is_some() { " and feed name" } else { "" };
    match made_from {
        // The page's own title and feed, which may be made from answers: nothing is said of those.
        None => [
            format!(
                "The file holds the page's title{feed_name}, its design and sample figures. It doesn't hold your live \
                 figures."
            ),
            format!("Check the title{and_feed} before you share it."),
        ],
        Some((t, _)) => {
            let (what, answers) = if t.settings.is_empty() {
                ("design", "")
            } else {
                (
                    "questions and design",
                    " or your answers to the template's questions",
                )
            };
            let comma = if feed.is_some() { "," } else { "" };
            [
                format!(
                    "The file holds the template's {what}{feed_name}{comma} and sample figures. It doesn't hold your \
                     live figures{answers}."
                ),
                format!("Check its words{and_feed} before you share it."),
            ]
        }
    }
}

/// The name suggested for a page's file. Only a suggestion, but one that every system takes.
fn export_file_name(title: &str) -> String {
    let safe: String = quoted(title, FILE_NAME)
        .chars()
        .map(|c| {
            let refused = c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
            if refused {
                '-'
            } else {
                c
            }
        })
        .collect();
    // A dot at the start hides a file, and one or a space at the end is dropped by Windows.
    let safe = safe.trim_matches(['.', ' ', '-', '…']);
    format!("{}.json", if safe.is_empty() { "page" } else { safe })
}

/// The line under an imported template's tile.
pub(super) fn imported_foot(remove: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .px(px(4.0))
        .child(text::small("Imported"))
        .child(remove)
}

/// Where importing starts, under the list of templates.
pub(super) fn import_line(button: AnyElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(text::muted(
            "Have a page someone designed, or one an AI agent made for you? Import its template file.",
        ))
        .child(div().flex().child(button))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn template(value: Value) -> Template {
        Template::parse(&value.to_string()).unwrap()
    }

    /// Two settings, one of them required and empty, and a page for each kind of picture.
    fn weather() -> Template {
        template(json!({
            "format": 1,
            "id": "weather/1",
            "name": "Weather",
            "description": "Today's weather.",
            "settings": [
                {"key": "town", "label": "Town", "type": "text", "required": true},
                {"key": "days", "label": "Days", "type": "number", "min": 2, "max": 5, "required": true}
            ],
            "pages": [
                {"title": "{town}", "kind": "big_number", "source": "helper", "feed": "weather",
                 "sample": {"value": 14, "unit": "°C"}},
                {"title": "Next {days} days", "kind": "list", "source": "helper", "feed": "forecast"},
                {"title": "Radar", "kind": "radar/1", "source": "helper", "feed": "radar"}
            ]
        }))
    }

    fn page(title: &str, kind: &str, feed: Option<&str>) -> NewPage {
        NewPage {
            title: title.into(),
            kind: kind.into(),
            source: feed.map_or(Source::Manual, |_| Source::Helper),
            feed: feed.map(str::to_string),
            id: None,
            stale_after_seconds: None,
            template: None,
            settings: None,
            design: None,
        }
    }

    #[test]
    fn each_refusal_says_exactly_what_is_wrong() {
        let refused = |why| refusal_words("weather.json", &ReadRefusal::Refused(why));
        let plain = |words: &str| Refused {
            title: "Can't add weather.json".into(),
            words: words.into(),
            detail: None,
        };
        assert_eq!(
            refusal_words("weather.json", &ReadRefusal::CantOpen),
            plain(
                "The app couldn't open this file. Check it still exists and that you can open it yourself."
            )
        );
        assert_eq!(
            refused(Refusal::TooBig { bytes: 48 * 1024 }),
            plain("This file is too big to be a template. It is 48 KB; the most is 16 KB.")
        );
        assert_eq!(
            refused(Refusal::TooBig { bytes: 16 * 1024 + 1 }),
            plain("This file is too big to be a template. It is 17 KB; the most is 16 KB.")
        );
        assert_eq!(
            refused(Refusal::NotATemplate),
            plain("This isn't a template file. A template is a small .json file that describes pages.")
        );
        assert_eq!(
            refused(Refusal::NewerFormat),
            plain(
                "This template was made for a newer version of Display Hub. Update the app, then import it again."
            )
        );
        assert_eq!(
            refused(Refusal::Hidden("pages[0].title: U+202E at character 4".into())),
            Refused {
                detail: Some("pages[0].title: U+202E at character 4".into()),
                ..plain(
                    "This template has hidden characters in its text, which can disguise what it says, so it can't be \
                     used. Give this to whoever made it:"
                )
            }
        );
        assert_eq!(
            refused(Refusal::BuiltInId("meter/1".into())),
            plain(
                "This template uses the name of one that comes with Display Hub (meter/1). Ask its maker to give it a \
                 name of its own."
            )
        );
        assert_eq!(
            refused(Refusal::TooManyPages(14)),
            plain("This template makes 14 pages. The most is 10.")
        );
        assert_eq!(
            refused(Refusal::UnknownKind("gauge".into())),
            plain(
                "This template has a kind of page this app doesn't know (gauge). It may need a newer version of the \
                 app."
            )
        );
        assert_eq!(
            refused(Refusal::Mistake("format: missing; add \"format\": 1".into())),
            Refused {
                detail: Some("format: missing; add \"format\": 1".into()),
                ..plain(
                    "This template has a mistake in it, so it can't be used. Give this to whoever made it:"
                )
            }
        );
    }

    #[test]
    fn a_refused_files_name_is_cleaned_and_cut() {
        let name = format!("{}\u{202e}{}.json", "a".repeat(10), "b".repeat(80));
        let said = refusal_words(&name, &ReadRefusal::CantOpen).title;
        assert_eq!(said, format!("Can't add {}", quoted(&name, 40)));
        assert!(!said.contains('\u{202e}'));
        assert_eq!(said.chars().count(), "Can't add ".len() + 40);
        // The model cuts it too: a second time changes nothing.
        let cut = quoted(&name, 40);
        assert_eq!(refusal_words(&cut, &ReadRefusal::CantOpen).title, said);
    }

    #[test]
    fn a_page_is_pictured_before_its_form_is_filled_in() {
        let t = weather();
        let mut form = TemplateForm::new(t.clone(), None);
        assert!(form.check().is_err());
        let titles = |form: &TemplateForm| -> Vec<String> {
            let made = imported_preview(&t, form, None);
            made.into_iter().map(|p| p.page.title).collect()
        };
        assert_eq!(titles(&form), ["Town", "Next 2 days", "Radar"]);
        form.text_mut(0).unwrap().set("Wānaka");
        form.text_mut(1).unwrap().set("99");
        assert_eq!(titles(&form), ["Wānaka", "Next 2 days", "Radar"]);
        form.text_mut(1).unwrap().set("3");
        assert_eq!(titles(&form), ["Wānaka", "Next 3 days", "Radar"]);
    }

    #[test]
    fn a_wrong_answer_is_pictured_as_the_files_own() {
        let t = template(json!({
            "format": 1, "id": "tides/1", "name": "Tides", "description": "High and low tides.",
            "settings": [
                {"key": "title", "label": "Title", "type": "text", "max_length": 9, "default": "Low tide"}
            ],
            "pages": [{"title": "{title}", "kind": "text", "source": "manual"}]
        }));
        let mut form = TemplateForm::new(t.clone(), None);
        form.text_mut(0).unwrap().set("Longer than it may be");
        assert_eq!(imported_preview(&t, &form, None)[0].page.title, "Low tide");
    }

    #[test]
    fn a_picture_uses_the_files_figures_and_is_marked_demo() {
        let t = weather();
        let made = imported_preview(&t, &TemplateForm::new(t.clone(), None), None);
        let figures: Vec<Figures> = made.iter().map(|p| p.figures).collect();
        assert_eq!(figures, [Figures::FromFile, Figures::MadeUp, Figures::NoPicture]);
        let Screen::Page(first) = &made[0].screen else {
            panic!("a big number has a picture");
        };
        assert_eq!(first.page.data, t.pages[0].sample);
        for p in &made[..2] {
            let Screen::Page(s) = &p.screen else { panic!() };
            assert_eq!(s.page.data_quality, DataQuality::Demo);
            assert_eq!((&s.page.title, &s.page.kind), (&p.page.title, &p.page.kind));
        }
        assert_eq!(made[2].screen, Screen::OwnDesign("Radar".into()));
        assert_eq!(
            figures_line(&made[..1]).unwrap(),
            "The picture uses sample figures from the file."
        );
        assert_eq!(
            figures_line(&made[1..2]).unwrap(),
            "The picture uses made-up figures."
        );
        assert!(figures_line(&made[2..]).is_none());
    }

    #[test]
    fn a_text_that_is_part_of_a_feed_still_gives_a_page() {
        let t = template(json!({
            "format": 1, "id": "tides/1", "name": "Tides", "description": "High and low tides.",
            "settings": [{"key": "port", "label": "Name of the port", "type": "text", "required": true}],
            "pages": [{"title": "Tides", "kind": "text", "source": "helper", "feed": "tides-{port}"}]
        }));
        let made = imported_preview(&t, &TemplateForm::new(t.clone(), None), None);
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].page.feed.as_deref(), Some("tides-example"));
    }

    #[test]
    fn what_a_file_makes_is_said_in_a_line() {
        assert_eq!(
            makes_line("weather/1", &[page("Weather", "big_number", None)]),
            "Makes 1 page: Weather (Big number). Template weather/1."
        );
        let three = [
            page("Now", "big_number", None),
            page("Week", "list", None),
            page("Radar", "radar/1", None),
        ];
        assert_eq!(
            makes_line("weather/1", &three),
            "Makes 3 pages: Now (Big number), Week (List) and Radar (Own design). Template weather/1."
        );
        assert_eq!(
            own_kind_lines(&[page("Flights", "flights/1", None)]),
            ["Only a display whose own Display firmware draws flights/1 can show this page."]
        );
        assert_eq!(
            own_kind_lines(&three),
            ["Only a display whose own Display firmware draws radar/1 can show Radar."]
        );
    }

    #[test]
    fn a_feed_is_explained_once_and_only_while_nothing_sends_to_it() {
        let one = [page("Weather", "big_number", Some("weather"))];
        assert_eq!(
            feed_lines(&one, |_, _| false),
            [
                "Its figures come from a helper sending to the feed weather. A feed is the name a helper sends \
                 figures under. The next step shows how to connect one. Until then the page waits for its first \
                 report."
            ]
        );
        assert_eq!(
            feed_lines(&one, |_, _| true),
            ["A helper already sends to weather, so this page will show its figures."]
        );
        assert!(feed_lines(&[page("Note", "text", None)], |_, _| false).is_empty());
        let three = [
            page("Now", "big_number", Some("weather")),
            page("Week", "list", Some("forecast")),
            page("Power", "meter", Some("power")),
        ];
        let lines = feed_lines(&three, |feed, _| feed == "power");
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("The figures for Now and Week come from helpers"));
        assert!(lines[0].contains("the feeds weather and forecast."));
        assert_eq!(lines.concat().matches("A feed is").count(), 1);
        assert_eq!(
            lines[1],
            "A helper already sends to power, so Power will show its figures."
        );
    }

    #[test]
    fn a_saved_template_that_cant_be_used_says_why() {
        assert_eq!(
            left_out_line("t-weather_1.json", "This isn't a template file."),
            "t-weather_1.json can't be used any more: This isn't a template file."
        );
    }

    #[test]
    fn an_export_says_what_is_in_the_file() {
        let page = |title, kind, feed| ExportPage {
            title,
            kind,
            source: Source::Helper,
            feed,
            design: None,
        };
        let own = [
            "The file holds the page's title, its feed name (weather), its design and sample figures. It doesn't hold \
             your live figures.",
            "Check the title and feed name before you share it.",
        ];
        let oamaru = page("Oamaru", "big_number", Some("weather"));
        assert_eq!(export_words(&oamaru, None), own);
        let [holds, check] = export_words(&page("Note", "text", None), None);
        assert!(!holds.contains("feed") && !check.contains("feed"));
        assert_eq!(
            export_words(&oamaru, Some(&weather())),
            [
                "The file holds the template's questions and design, its feed name (weather), and sample figures. It \
                 doesn't hold your live figures or your answers to the template's questions.",
                "Check its words and feed name before you share it."
            ]
        );
        // A template with the page's id that makes no page of its kind isn't what the file is made from, so
        // the title, which is an answer, is in it.
        let mut replaced = weather();
        replaced.pages.remove(0);
        assert_eq!(export_words(&oamaru, Some(&replaced)), own);
        // A feed's name made from an answer isn't in the file.
        let mut asks = weather();
        asks.pages[0].feed = Some("weather-{town}".into());
        let [holds, check] = export_words(&page("Oamaru", "big_number", Some("weather-home")), Some(&asks));
        assert!(holds.contains("design and sample figures") && !holds.contains("home"));
        assert_eq!(check, "Check its words before you share it.");
    }

    #[test]
    fn an_exported_files_name_comes_from_the_title() {
        assert_eq!(export_file_name("Weather"), "Weather.json");
        assert_eq!(export_file_name("Power/Gas: now?"), "Power-Gas- now.json");
        assert_eq!(export_file_name("../.."), "page.json");
        assert_eq!(export_file_name("  "), "page.json");
        assert!(!export_file_name("a\u{202e}b").contains('\u{202e}'));
    }
}
