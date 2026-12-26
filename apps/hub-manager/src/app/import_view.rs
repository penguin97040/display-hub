//! Importing and exporting a template file, and replacing a page's design from one: the dialogs, and the words for a file that can't be used.
//! Wording and layout only: what happens to a file is the model's (`model/import.rs`).
//!
//! Every word from a file is drawn as plain text, never as a link or as code to run, and nothing here says
//! that a file is harmless: only where it came from can tell.

use std::path::PathBuf;
use std::time::Instant;

use gpui::{div, prelude::*, px, AnyElement, Context, Div, Window};
use hub_core::api::NewPage;
use hub_core::layout::{check_design, fill};
use hub_core::Source;
use hub_protocol::shapes::{classify_kind, KindClass, KIND_LAYOUT};
use hub_protocol::{DataQuality, Page, Timestamp};
use hub_templates::{
    exported_from, number_text, quoted, ExportPage, FieldKind, Imported, PageRecipe, Refusal, Settings,
    Template, DEFAULT_TEXT_SETTING_LEN, MAX_TEMPLATE_BYTES, MAX_TEMPLATE_PAGES,
};
use serde_json::Value;

use super::dialogs::column;
use super::pages::{example, new_page, steps_body};
use super::{Manager, Over};
use crate::field::FormSlot;
use crate::forms::{Input, TemplateForm};
use crate::guidance::size_text;
use crate::kit::preview::{preview, scrolls, size_at, Screen, Showing};
use crate::kit::{copy_box, narrow, text, Button, Dialog, Notice, Tile, Width};
use crate::model::{
    layout_needs_hub_words, sample_figures, Busy, ImportStep, LayoutDisplays, Picked, ReplaceStep, Replacing,
};
use crate::shown::kind_label;
use crate::templates_store::ReadRefusal;

/// The picture of the one page a file makes, and of each of several, against a display's real size.
const SCALE: f32 = 0.5;
const SCALE_EACH: f32 = 0.42;
/// In a tile, of which three go side by side.
const SCALE_CHOICE: f32 = 0.38;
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
            ImportStep::HubTooOld { file, hub } => old_hub_dialog(&file, &hub),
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
        // A new page is ticked on every display.
        let on = if made.iter().any(|p| p.kind == KIND_LAYOUT) {
            self.model.layout_displays_if_added(Instant::now())
        } else {
            LayoutDisplays::default()
        };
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
                let said = this.said_here();
                let tall = scrolls_line(&pages, window);
                let notices = this.layout_notices("import", on, window, cx);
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
                    .children(said)
                    .child(top)
                    .children(figures_line(&pages).map(text::small))
                    .children(tall.map(text::small))
                    .children(notices)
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

    // ---- replacing a page's design -----------------------------------------------------------------

    /// Opens the system's file picker for the file with the new design of the page with this id.
    pub(super) fn choose_design_file(&mut self, page: String, cx: &mut Context<Self>) {
        self.model.note_copied(None);
        self.prompt_open(cx, move |path| Picked::Design(path, page));
    }

    /// "Replace the design of Weather?", on the step it has got to. Each step is a dialog of its own to the
    /// kit, so focus starts where that step begins.
    pub(super) fn replace_design_dialog(&mut self) -> Option<Dialog<Self>> {
        let r = self.model.replace.clone()?;
        Some(match (&r.step, &r.template) {
            (ReplaceStep::Refused(why), _) => {
                let words = refusal_words("Can't use", &r.file, why);
                unusable_design("replace-refused", words, r.page)
            }
            (ReplaceStep::NoLayout, _) | (_, None) => {
                let words = Refused {
                    title: format!("Can't use {}", quoted(&r.file, FILE_NAME)),
                    words: NO_LAYOUT.into(),
                    detail: None,
                };
                unusable_design("replace-none", words, r.page)
            }
            (ReplaceStep::Choose(places), Some(template)) => {
                let now = self.model.hub_now(Instant::now());
                let choices = design_choices(template, places, now);
                choose_design_dialog(&r.title, choices)
            }
            (ReplaceStep::Ready { new_keys }, Some(_)) => {
                let new_keys = new_keys.clone();
                self.replace_ready_dialog(r, &new_keys)
            }
        })
    }

    /// The new design's picture, what stays, and which of its figures nothing sends yet.
    fn replace_ready_dialog(&mut self, r: Replacing, new_keys: &[String]) -> Dialog<Self> {
        let now = self.model.hub_now(Instant::now());
        let sample = r
            .template
            .as_ref()
            .zip(r.chosen)
            .and_then(|(t, at)| t.pages.get(at))
            .and_then(|recipe| recipe.sample.as_ref());
        // What the helper doesn't send yet is a dash here, as `new_keys_line` says.
        let pictured = r
            .design()
            .and_then(|design| layout_picture(&r.title, design, sample, new_keys, now));
        let figures = pictured
            .as_ref()
            .and_then(|(_, from)| whose_figures(&[*from], false));
        let screen = pictured.map(|(page, _)| showing(page, now));
        let fed = self
            .model
            .pages()
            .iter()
            .any(|p| p.id == r.page && p.feed.is_some());
        let lines: Vec<String> = [Some(STAYS[usize::from(fed)].to_string()), new_keys_line(new_keys)]
            .into_iter()
            .flatten()
            .collect();
        replacing("replace-ready", format!("Replace the design of {}?", r.title))
            .width(Width::Wide)
            .body(move |_: &mut Self, window, _| {
                let tall = screen.as_ref().is_some_and(|s| scrolls(s, window));
                let picture = screen.as_ref().map(|s| {
                    let (width, _) = size_at(SCALE);
                    // The rim is drawn outside a picture's own box.
                    div().flex_none().p(px(4.0)).w(px(width + 8.0)).child(preview(
                        "replace-screen",
                        s,
                        SCALE,
                        window,
                    ))
                });
                let about = column()
                    .flex_1()
                    .min_w_0()
                    .children(lines.into_iter().map(text::muted))
                    .children(figures.clone().map(text::small))
                    .children(tall.then(|| text::small(SCROLLS)))
                    .child(text::small(TRUST_DESIGN));
                div()
                    .flex()
                    .items_start()
                    .gap(px(14.0))
                    .children(picture)
                    .child(about)
            })
            .buttons(|this, window, cx| {
                let label = if this.model.busy == Some(Busy::ReplacingDesign) {
                    "Replacing"
                } else {
                    "Replace design"
                };
                vec![
                    this.close_button("Cancel", window, cx),
                    Button::main("replace-yes", label)
                        .enabled(this.model.busy.is_none())
                        .on_click(|this: &mut Self, _, cx| {
                            let op = this.model.submit_replace();
                            this.run(op, cx);
                        })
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

/// The words for each reason a file isn't taken. `cant` starts the title: "Can't add", or "Can't use".
fn refusal_words(cant: &str, file: &str, why: &ReadRefusal) -> Refused {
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
        title: format!("{cant} {}", quoted(file, FILE_NAME)),
        words,
        detail,
    }
}

fn refused_dialog(file: &str, why: &ReadRefusal) -> Dialog<Manager> {
    let Refused { title, words, detail } = refusal_words("Can't add", file, why);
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
fn old_hub_dialog(file: &str, hub: &str) -> Dialog<Manager> {
    let words = layout_needs_hub_words(hub);
    new_page("import-old-hub", format!("Can't add {}", quoted(file, FILE_NAME)))
        .start_on("cancel")
        .body(move |_: &mut Manager, _, _| column().child(text::muted(words)))
        .buttons(|this, window, cx| {
            vec![
                this.close_button("Close", window, cx),
                Button::main("import-update-hub", "How to update the hub")
                    .enabled(this.model.can_leave())
                    .on_click(|this: &mut Manager, _, _| {
                        this.model.close_new_page();
                        this.over = Some(Over::UpdateHub);
                    })
                    .draw(this, window, cx)
                    .into_any_element(),
            ]
        })
}

// ---- a new design for a page ------------------------------------------------------------------------

const NO_LAYOUT: &str = "This file has no Custom layout page, so it can't replace this design.";
/// What replacing a design leaves alone, for a page without a feed and for one with.
const STAYS: [&str; 2] = [
    "Its title and displays stay the same.",
    "Its title, feed and displays stay the same.",
];
const SCROLLS: &str = "This page is taller than the screen, so it scrolls.";
const TRUST_DESIGN: &str =
    "What a design says may not be true, so use it only if you trust where it came from.";

/// A step of Replace the design. Escape and Cancel close it, unless the hub is being asked.
fn replacing(id: &'static str, title: String) -> Dialog<Manager> {
    Dialog::new(id, title)
        .start_on("cancel")
        .on_close(|this: &mut Manager, _, _| this.model.escape())
}

/// A file with no design to use, and the way to choose another.
fn unusable_design(id: &'static str, why: Refused, page: String) -> Dialog<Manager> {
    let Refused { title, words, detail } = why;
    replacing(id, title)
        .body(move |this: &mut Manager, window, cx| {
            column().child(text::muted(words)).children(detail.map(|detail| {
                let shown = copy_box("replace-details-text", "What is wrong with the file", &detail);
                this.with_copy(shown, "replace-details", "Copy details", detail, window, cx)
            }))
        })
        .buttons(move |this, window, cx| {
            vec![
                this.close_button("Close", window, cx),
                Button::main("replace-another", "Choose another file…")
                    .enabled(!this.model.working())
                    .on_click(move |this: &mut Manager, _, cx| this.choose_design_file(page.clone(), cx))
                    .draw(this, window, cx)
                    .into_any_element(),
            ]
        })
}

/// One of the designs in a file: its place in the template's pages, its title and its picture.
struct DesignChoice {
    at: usize,
    title: String,
    screen: Screen,
}

fn design_choices(template: &Template, places: &[usize], now: Option<Timestamp>) -> Vec<DesignChoice> {
    let answers = stand_ins(&TemplateForm::new(template.clone(), None), None);
    places
        .iter()
        .filter_map(|at| {
            let recipe = template.pages.get(*at)?;
            let design = recipe.design.as_ref()?;
            // As a page made from it would be called.
            let title = page_of(template, recipe, &answers).map_or_else(|| recipe.title.clone(), |p| p.title);
            let pictured = layout_picture(&title, design, recipe.sample.as_ref(), &[], now);
            Some(DesignChoice {
                at: *at,
                screen: pictured.map_or_else(
                    || Screen::OwnDesign(title.clone().into()),
                    |(page, _)| showing(page, now),
                ),
                title,
            })
        })
        .collect()
}

/// "This file has 3 Custom layout pages. Which one do you want?"
fn choose_design_dialog(page: &str, choices: Vec<DesignChoice>) -> Dialog<Manager> {
    let words = format!(
        "This file has {} Custom layout pages. Which one do you want?",
        choices.len()
    );
    replacing("replace-choose", format!("Replace the design of {page}?"))
        .width(Width::Wide)
        .body(move |this: &mut Manager, window, cx| {
            let tiles: Vec<_> = choices
                .iter()
                .map(|choice| {
                    let at = choice.at;
                    Tile::new(format!("replace-choice-{at}"), choice.title.clone())
                        .on_click(move |this: &mut Manager, _, _| this.model.choose_design(at))
                        .draw(this, window, cx)
                        .flex_col()
                        .items_center()
                        .gap(px(10.0))
                        .p(px(12.0))
                        .child(preview(
                            format!("replace-choice-screen-{at}"),
                            &choice.screen,
                            SCALE_CHOICE,
                            window,
                        ))
                        .child(text::body(choice.title.clone()).text_center())
                })
                .collect();
            column().child(text::muted(words)).child(
                div()
                    .grid()
                    .grid_cols(if narrow(window) { 2 } else { 3 })
                    .gap(px(10.0))
                    .children(tiles),
            )
        })
        .buttons(|this, window, cx| vec![this.close_button("Cancel", window, cx)])
}

/// "The new design also needs: wind. Your helper doesn't send it yet, so it will show a dash, or an empty
/// bar."
fn new_keys_line(keys: &[String]) -> Option<String> {
    let yet = match keys {
        [] => return None,
        [_] => "Your helper doesn't send it yet, so it will show a dash, or an empty bar.",
        _ => "Your helper doesn't send them yet, so they will show dashes, or empty bars.",
    };
    Some(format!("The new design also needs: {}. {yet}", listed(keys)))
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
    /// None: each is a dash, or an empty bar.
    Dashes,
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
            design: recipe.design.clone(),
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
    let one = |recipe: &PageRecipe| Some((page_of(template, recipe, answers)?, recipe.sample.clone()));
    template.pages.iter().filter_map(one).collect()
}

/// The page these answers make from one part of the template.
fn page_of(template: &Template, recipe: &PageRecipe, answers: &Settings) -> Option<NewPage> {
    let mut alone = template.clone();
    alone.pages = vec![recipe.clone()];
    alone.make_pages(answers).ok()?.pop()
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
    if let Some(design) = page.design.as_ref().filter(|_| page.kind == KIND_LAYOUT) {
        return match layout_picture(&page.title, design, sample.as_ref(), &[], now) {
            Some((page, figures)) => (showing(page, now), figures),
            None => (Screen::OwnDesign(page.title.clone().into()), Figures::NoPicture),
        };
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
    (showing(from_file.unwrap_or(made_up), now), figures)
}

fn showing(page: Page, now: Option<Timestamp>) -> Screen {
    Screen::Page(Showing {
        page,
        now,
        place: None,
        status: None,
    })
}

/// A Custom layout design's picture: with the file's sample, else made-up figures, else none, so that there
/// is still a picture. The figures named in `dashed` are left out whichever it is.
fn layout_picture(
    title: &str,
    design: &Value,
    sample: Option<&Value>,
    dashed: &[String],
    now: Option<Timestamp>,
) -> Option<(Page, Figures)> {
    let with = |mut figures: Value, mut from: Figures| {
        if let Some(map) = figures.as_object_mut() {
            let had = !map.is_empty();
            map.retain(|key, _| !dashed.contains(key));
            if had && map.is_empty() {
                from = Figures::Dashes;
            }
        }
        Some((layout_page(title, design, Some(&figures), now)?, from))
    };
    sample
        .and_then(|s| with(s.clone(), Figures::FromFile))
        .or_else(|| with(sample_figures(design), Figures::MadeUp))
        .or_else(|| Some((layout_page(title, design, None, now)?, Figures::Dashes)))
}

/// A Custom layout page with these figures in its design, filled in as the hub does it. `None` if they
/// don't fit.
fn layout_page(title: &str, design: &Value, figures: Option<&Value>, now: Option<Timestamp>) -> Option<Page> {
    let none = Value::Object(serde_json::Map::new());
    let filled = fill(&check_design(design).ok()?, figures.unwrap_or(&none)).ok()?;
    let page = Page {
        title: title.into(),
        kind: KIND_LAYOUT.into(),
        updated_at: now,
        data_quality: DataQuality::Demo,
        data: Some(filled.data),
        ..example("", KIND_LAYOUT)
    };
    page.check().is_ok().then_some(page)
}

const TRUST: &str = "What a template says may not be true, so add it only if you trust where it came from.";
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
    let shown: Vec<Figures> = pages.iter().take(PICTURES).map(|p| p.figures).collect();
    whose_figures(&shown, pages.len() > 1)
}

fn whose_figures(shown: &[Figures], several: bool) -> Option<String> {
    let any = |f: Figures| shown.contains(&f);
    let picture = if several {
        "The pictures use"
    } else {
        "The picture uses"
    };
    let used = match (any(Figures::FromFile), any(Figures::MadeUp)) {
        (true, false) => Some(format!("{picture} sample figures from the file.")),
        (false, true) => Some(format!("{picture} made-up figures.")),
        (true, true) => Some(format!(
            "{picture} sample figures from the file, or made-up figures where it has none."
        )),
        (false, false) => None,
    };
    if !any(Figures::Dashes) {
        return used;
    }
    Some(match used {
        Some(used) => {
            format!("{used} A picture with no figures to use shows a dash, or an empty bar, for each one.")
        }
        None if several => "The pictures show a dash, or an empty bar, for each figure.".into(),
        None => "The picture shows a dash, or an empty bar, for each figure.".into(),
    })
}

/// Said when a page is taller than a display's screen with the figures in its picture.
fn scrolls_line(pages: &[Pictured], window: &Window) -> Option<String> {
    let shown = &pages[..pages.len().min(PICTURES)];
    let tall: Vec<String> = shown
        .iter()
        .filter(|p| p.page.kind == KIND_LAYOUT && scrolls(&p.screen, window))
        .map(|p| p.page.title.clone())
        .collect();
    match tall.as_slice() {
        [] => None,
        _ if pages.len() == 1 => Some(SCROLLS.into()),
        [one] => Some(format!("{one} is taller than the screen, so it scrolls.")),
        several => Some(format!(
            "{} are taller than the screen, so they scroll.",
            listed(several)
        )),
    }
}

/// Said in the page's panel, for a layout page as it is now.
pub(super) fn taller_than_screen(
    page: &Page,
    now: Option<Timestamp>,
    window: &Window,
) -> Option<&'static str> {
    let tall = page.kind == KIND_LAYOUT && scrolls(&showing(page.clone(), now), window);
    tall.then_some(SCROLLS)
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
    // The hub holds a Custom layout page's design, which goes in the file even when the template's differs.
    let on_hub = page.design.is_some();
    match made_from {
        // The page's own title and feed, which may be made from answers: nothing is said of those.
        None => [
            format!(
                "The file holds the page's title{feed_name}, its design{} and sample figures. It doesn't hold your \
                 live figures.",
                if on_hub { " as the hub has it" } else { "" }
            ),
            format!("Check the title{and_feed} before you share it."),
        ],
        Some((t, _)) => {
            let asks = !t.settings.is_empty();
            let what = match (asks, on_hub) {
                (false, false) => "the template's design",
                (true, false) => "the template's questions and design",
                (false, true) => "this page's design as the hub has it",
                (true, true) => "the template's questions, this page's design as the hub has it",
            };
            let answers = if asks {
                " or your answers to the template's questions"
            } else {
                ""
            };
            let comma = if feed.is_some() || (asks && on_hub) { "," } else { "" };
            [
                format!(
                    "The file holds {what}{feed_name}{comma} and sample figures. It doesn't hold your live \
                     figures{answers}."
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
        let refused = |why| refusal_words("Can't add", "weather.json", &ReadRefusal::Refused(why));
        let plain = |words: &str| Refused {
            title: "Can't add weather.json".into(),
            words: words.into(),
            detail: None,
        };
        assert_eq!(
            refusal_words("Can't add", "weather.json", &ReadRefusal::CantOpen),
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
        let said = refusal_words("Can't add", &name, &ReadRefusal::CantOpen).title;
        assert_eq!(said, format!("Can't add {}", quoted(&name, 40)));
        assert!(!said.contains('\u{202e}'));
        assert_eq!(said.chars().count(), "Can't add ".len() + 40);
        // The model cuts it too: a second time changes nothing.
        let cut = quoted(&name, 40);
        assert_eq!(
            refusal_words("Can't add", &cut, &ReadRefusal::CantOpen).title,
            said
        );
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
    fn a_layouts_export_holds_the_design_the_hub_has() {
        let design = json!({ "parts": [{ "type": "text", "text": "Hi" }] });
        let page = ExportPage {
            title: "Weather",
            kind: "layout",
            source: Source::Helper,
            feed: Some("weather"),
            design: Some(&design),
        };
        assert_eq!(
            export_words(&page, None)[0],
            "The file holds the page's title, its feed name (weather), its design as the hub has it and sample \
             figures. It doesn't hold your live figures."
        );
        let mut t = weather();
        t.pages[0].kind = "layout".into();
        assert!(exported_from(&page, Some(&t)).is_some());
        assert_eq!(
            export_words(&page, Some(&t))[0],
            "The file holds the template's questions, this page's design as the hub has it, its feed name \
             (weather), and sample figures. It doesn't hold your live figures or your answers to the template's \
             questions."
        );
        t.settings.clear();
        let [holds, _] = export_words(&page, Some(&t));
        assert!(
            holds.starts_with("The file holds this page's design as the hub has it, its feed name (weather)")
        );
    }

    #[test]
    fn an_exported_files_name_comes_from_the_title() {
        assert_eq!(export_file_name("Weather"), "Weather.json");
        assert_eq!(export_file_name("Power/Gas: now?"), "Power-Gas- now.json");
        assert_eq!(export_file_name("../.."), "page.json");
        assert_eq!(export_file_name("  "), "page.json");
        assert!(!export_file_name("a\u{202e}b").contains('\u{202e}'));
    }

    #[test]
    fn a_refused_design_file_is_said_as_one_to_use() {
        let said = refusal_words(
            "Can't use",
            "weather.json",
            &ReadRefusal::Refused(Refusal::NotATemplate),
        );
        assert_eq!(said.title, "Can't use weather.json");
    }

    #[test]
    fn the_figures_a_new_design_needs_are_named() {
        let line = |keys: &[&str]| {
            let keys: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
            new_keys_line(&keys)
        };
        assert_eq!(line(&[]), None);
        assert_eq!(
            line(&["wind"]).unwrap(),
            "The new design also needs: wind. Your helper doesn't send it yet, so it will show a dash, or an \
             empty bar."
        );
        assert_eq!(
            line(&["gusts", "wind"]).unwrap(),
            "The new design also needs: gusts and wind. Your helper doesn't send them yet, so they will show \
             dashes, or empty bars."
        );
    }

    /// Two designs, one with sample figures, and a page that has none.
    fn layouts() -> Template {
        template(json!({
            "format": 1, "id": "weather/1", "name": "Weather", "description": "Today's weather.",
            "settings": [{"key": "town", "label": "Town", "type": "text", "required": true}],
            "pages": [
                {"title": "{town}", "kind": "layout", "source": "helper", "feed": "weather",
                 "design": {"parts": [
                     {"type": "text", "text": "{sky}"},
                     {"type": "number", "value": "{now}", "unit": "°"}
                 ]},
                 "sample": {"sky": "Showers", "now": 14}},
                {"title": "Note", "kind": "text", "source": "manual"},
                {"title": "Rain", "kind": "layout", "source": "helper", "feed": "weather",
                 "design": {"parts": [{"type": "bar", "percent": "{rain}"}]}}
            ]
        }))
    }

    #[test]
    fn a_layout_is_pictured_with_its_figures_filled_in() {
        let t = layouts();
        let made = imported_preview(&t, &TemplateForm::new(t.clone(), None), None);
        let figures: Vec<Figures> = made.iter().map(|p| p.figures).collect();
        assert_eq!(figures, [Figures::FromFile, Figures::MadeUp, Figures::MadeUp]);
        let Screen::Page(s) = &made[0].screen else {
            panic!("a layout has a picture");
        };
        assert_eq!(
            (s.page.kind.as_str(), s.page.data_quality),
            (KIND_LAYOUT, DataQuality::Demo)
        );
        let parts = &s.page.data.as_ref().unwrap()["parts"];
        assert_eq!(
            (&parts[0]["text"], &parts[1]["value"]),
            (&json!("Showers"), &json!(14))
        );
        let Screen::Page(s) = &made[2].screen else {
            panic!()
        };
        assert!(s.page.data.as_ref().unwrap()["parts"][0]["percent"].is_number());
    }

    #[test]
    fn a_figure_the_helper_doesnt_send_is_a_dash_in_the_picture() {
        let design = json!({ "parts": [{ "type": "text", "text": "{sky}, wind {wind}" }] });
        let sample = json!({ "sky": "Showers", "wind": 25 });
        let text = |dashed: &[&str]| {
            let dashed: Vec<String> = dashed.iter().map(|k| k.to_string()).collect();
            let (page, from) = layout_picture("Weather", &design, Some(&sample), &dashed, None).unwrap();
            (page.data.unwrap()["parts"][0]["text"].clone(), from)
        };
        assert_eq!(text(&[]), (json!("Showers, wind 25"), Figures::FromFile));
        assert_eq!(text(&["wind"]), (json!("Showers, wind –"), Figures::FromFile));
        assert_eq!(text(&["sky", "wind"]), (json!("–, wind –"), Figures::Dashes));
    }

    #[test]
    fn a_design_with_no_usable_figures_is_pictured_with_dashes() {
        // Its made-up words would make the text longer than a part may show.
        let design = json!({ "parts": [{ "type": "text", "text": "{a}".repeat(60) }] });
        let (page, from) = layout_picture("Long", &design, None, &[], None).unwrap();
        assert_eq!(from, Figures::Dashes);
        assert_eq!(page.data.unwrap()["parts"][0]["text"], json!("–".repeat(60)));
        assert_eq!(
            whose_figures(&[from], false).unwrap(),
            "The picture shows a dash, or an empty bar, for each figure."
        );
    }

    #[test]
    fn each_design_in_a_file_is_offered_by_its_title() {
        let choices = design_choices(&layouts(), &[0, 2], None);
        let offered: Vec<(usize, &str)> = choices.iter().map(|c| (c.at, c.title.as_str())).collect();
        assert_eq!(offered, [(0, "Town"), (2, "Rain")]);
        assert!(choices.iter().all(|c| matches!(c.screen, Screen::Page(_))));
    }
}
