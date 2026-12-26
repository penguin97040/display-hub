//! Pages: every page on the hub as a small screen, in the order displays show them, an editor for the
//! selected one, and the New page dialog. Wording and layout only: the rules are the model's.

use std::time::Instant;

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, KeyDownEvent, SharedString, Window};
use hub_core::Source;
use hub_protocol::shapes::{
    classify_kind, KindClass, KIND_BIG_NUMBER, KIND_LAYOUT, KIND_LIST, KIND_METER, KIND_TEXT,
};
use hub_protocol::{
    limits::MAX_TITLE_LEN, BigNumber, DataQuality, List, ListItem, Meter, MeterItem, Page, PageContent,
    TextBlock,
};

use super::import_view::{import_line, imported_foot, imported_preview, left_out_line, taller_than_screen};
use super::{Manager, Over, RING};
use crate::field::{FieldId, FormSlot};
use crate::forms::{Input, Shape, TemplateForm, HELPER_PAGE_KINDS};
use crate::kit::icon::Icon;
use crate::kit::preview::{preview, size_at, Screen, Showing};
use crate::kit::tokens::*;
use crate::kit::{
    self, card, card_head, dot, field_key, heading, narrow, pill, scroll_area, text, window_padding, AddTile,
    Button, Dialog, Menu, Segmented, TextField, Tick, Tile, Tone, Width,
};
use crate::model::{self, FeedSteps, PageRow, Section, SetupNote, Unsaved, HUB_PAGE_LIMIT};
use crate::shown::kind_label;

/// The screens in the gallery, against a display's real size.
const SCALE: f32 = 0.4;
/// In a narrow window: the smallest that still draws words, so the page's number fits beside it.
const SCALE_NARROW: f32 = 0.38;
/// A tile's height beyond its screen: the padding, the border, the title and the line under it.
const TILE_WORDS: f32 = 78.0;
/// The screens beside the templates.
const THUMB: f32 = 0.16;
const GAP: f32 = 12.0;
/// The narrowest a page's tile gets, in a wide window and a narrow one.
const TILE: f32 = 208.0;
const TILE_NARROW: f32 = 172.0;
/// The editor's width, in a wide window and a narrow one.
const EDITOR: f32 = 352.0;
const EDITOR_NARROW: f32 = 300.0;

/// How many tiles go side by side in this width.
fn across(width: f32, tile: f32) -> u16 {
    (((width + GAP) / (tile + GAP)).floor() as u16).max(1)
}

impl Manager {
    pub(super) fn pages(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let pad = window_padding(window);
        if self.model.last.is_none() {
            let words = if self.model.online == Some(false) {
                "The hub hasn't answered yet. Your pages appear here when it does."
            } else {
                "Checking the hub."
            };
            return div()
                .flex_1()
                .px(px(pad))
                .pt(px(SPACE_WINDOW))
                .child(text::muted(words));
        }
        let now = Instant::now();
        self.model.keep_selected(now);
        let rows = self.model.page_rows(now);
        let head = self.pages_head(rows.len(), window, cx);
        let editor = self.page_editor(&rows, window, cx);
        // The scroll bar is drawn in the space between the gallery and the editor.
        let beside = if editor.is_some() { SPACE_GAP } else { pad };
        let taken = match (&editor, narrow(window)) {
            // The first page's place is as wide as that page will be, beside its editor.
            (None, _) if !rows.is_empty() => 0.0,
            (_, true) => EDITOR_NARROW + pad,
            (_, false) => EDITOR + pad,
        };
        let beside_editor = if rows.is_empty() { SPACE_GAP } else { beside };
        let room = f32::from(window.viewport_size().width) - pad - beside_editor - taken;
        let first = rows.is_empty();
        let gallery = self
            .page_gallery(rows, room, window, cx)
            .when(first, |d| d.w(px(pad + room + beside)))
            .pl(px(pad))
            .pr(px(beside))
            .pt(px(RING))
            .pb(px(SPACE_WINDOW));
        div().flex().flex_1().flex_col().min_h_0().child(head).child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(
                    scroll_area(self, "pages", gallery, cx)
                        .flex_1()
                        .min_w_0()
                        .mt(px(-RING)),
                )
                .children(editor.map(|e| e.mr(px(pad)).mb(px(pad)))),
        )
    }

    fn pages_head(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let count = match n {
            0 => "No pages yet".to_string(),
            1 => "1 page".into(),
            n => format!("{n} pages"),
        };
        let room = self.model.can_add_page();
        let note = if !room {
            format!("The hub holds at most {HUB_PAGE_LIMIT}. Remove one to add another.")
        } else if n == 0 {
            String::new()
        } else {
            "Displays show their pages in this order".into()
        };
        let new = Button::main("new-page", "New page")
            .icon(Icon::Plus)
            .enabled(room)
            .on_click(|this: &mut Self, _, _| this.model.open_new_page())
            .draw(self, window, cx);
        kit::screen_head(count, note, window).child(new)
    }

    // ---- the gallery ------------------------------------------------------------------------------

    fn page_gallery(
        &mut self,
        rows: Vec<PageRow>,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (tile, scale) = if narrow(window) {
            (TILE_NARROW, SCALE_NARROW)
        } else {
            (TILE, SCALE)
        };
        let n = rows.len();
        let mut sent = self.model.sent_pages(Instant::now());
        if n == 0 {
            // The size and shape a page will have.
            return div().grid().grid_cols(across(room, tile)).gap(px(GAP)).child(
                AddTile::new(
                    "add-page-tile",
                    "Add your first page",
                    "A note, a number or a meter",
                )
                .on_click(|this: &mut Self, _, _| this.model.open_new_page())
                .draw(self, window, cx)
                .min_h(px(size_at(scale).1 + TILE_WORDS)),
            );
        }
        let mut grid = div().grid().grid_cols(across(room, tile)).gap(px(GAP));
        for (i, row) in rows.into_iter().enumerate() {
            let page = sent.remove(&row.id);
            grid = grid.child(self.page_tile(&row, i, n, page, window, cx));
        }
        if self.model.can_add_page() {
            grid = grid.child(
                AddTile::new("add-page-tile", "New page", "")
                    .on_click(|this: &mut Self, _, _| this.model.open_new_page())
                    .draw(self, window, cx)
                    // As tall as the pages, even in a row of its own.
                    .min_h(px(size_at(scale).1 + TILE_WORDS)),
            );
        }
        grid
    }

    fn page_tile(
        &mut self,
        row: &PageRow,
        i: usize,
        n: usize,
        page: Option<Page>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.model.edit.as_ref().is_some_and(|e| e.id == row.id);
        let about: Vec<String> = [
            format!("Page {} of {n}", i + 1),
            row.kind.clone(),
            row.tag.clone(),
            if row.freshness == row.tag {
                String::new()
            } else {
                row.freshness.clone()
            },
            row.unsaved.map_or("", unsaved_words).into(),
            row.shown.words(),
            row.note.clone().unwrap_or_default(),
            row.on_displays.clone().unwrap_or_default(),
            "Alt and the up or down arrow move this page".into(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
        let (pick, moved) = (row.id.clone(), row.id.clone());
        let (scale, inset) = if narrow(window) {
            (SCALE_NARROW, 5.0)
        } else {
            (SCALE, 10.0)
        };
        let (width, height) = size_at(scale);
        let screen = match page {
            // Which displays can draw it, and how, only their firmware knows.
            Some(page) if classify_kind(&page.kind) == KindClass::Custom => preview(
                format!("page-screen-{}", row.id),
                &Screen::OwnDesign(page.title.into()),
                scale,
                window,
            )
            .into_any_element(),
            Some(page) => preview(
                format!("page-screen-{}", row.id),
                &Screen::Page(Showing {
                    page,
                    now: self.model.hub_now(Instant::now()),
                    place: None,
                    status: None,
                }),
                scale,
                window,
            )
            .into_any_element(),
            // Only a damaged page can't be sent to a display.
            None => div()
                .w(px(width))
                .h(px(height))
                .flex()
                .items_center()
                .child(text::small("Displays can't be sent this page.").text_center())
                .into_any_element(),
        };
        Tile::new(format!("page-{}", row.id), row.title.clone())
            .about(about.join(". "))
            .selected(selected)
            .on_click(move |this: &mut Self, _, _| {
                this.model.select_page(&pick, Instant::now());
            })
            .draw(self, window, cx)
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                let by = match e.keystroke.key.as_str() {
                    "up" if e.keystroke.modifiers.alt => -1,
                    "down" if e.keystroke.modifiers.alt => 1,
                    _ => return,
                };
                cx.stop_propagation();
                let op = this.model.move_page(&moved, by);
                this.run(op, cx);
            }))
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .pt(px(16.0))
            .px(px(12.0))
            .pb(px(12.0))
            .child(
                text::meta((i + 1).to_string())
                    .absolute()
                    .left(px(inset))
                    .top(px(8.0)),
            )
            .child(screen)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .child(
                        text::body(row.title.clone())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .truncate(),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .children(status_dot(row).map(dot))
                            .child(
                                text::small(row.unsaved.map_or(row.tag.clone(), |u| unsaved_words(u).into()))
                                    .min_w_0()
                                    .truncate(),
                            ),
                    ),
            )
    }

    // ---- the editor -------------------------------------------------------------------------------

    /// The selected page's editor, as tall as the section.
    fn page_editor(&mut self, rows: &[PageRow], window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let e = self.model.edit.as_ref()?;
        let at = rows.iter().position(|r| r.id == e.id)?;
        let row = &rows[at];
        let (id, changed, holds) = (e.id.clone(), e.is_changed(), e.holds_changes());
        // After Discard changes, until the hub says.
        let in_doubt = e.in_doubt() && !e.not_saved();
        // A custom kind's own name, which is for whoever makes what draws it.
        let code = (classify_kind(e.kind()) != KindClass::Shape).then(|| e.kind().to_string());
        // Beside Save, so it is in view however far down the fields are scrolled.
        let warning = match (e.changed_elsewhere(), e.deletes_typing()) {
            (true, false) => Some("Changed on another computer since you started. Saving replaces it."),
            (false, true) => Some("Saving deletes what is typed in for this page."),
            (true, true) => Some(
                "Changed on another computer since you started. Saving replaces it and deletes what is typed in.",
            ),
            (false, false) => None,
        };
        let saving = self.model.saving_edit();
        let menu = self.page_menu(row, at, rows.len(), window, cx);
        let about = div()
            .flex()
            .flex_wrap()
            .justify_between()
            .gap_x(px(12.0))
            .child(
                div()
                    .child(text::meta(format!(
                        "{}, page {} of {}",
                        row.kind,
                        at + 1,
                        rows.len()
                    )))
                    .children(code.map(|code| text::meta(code).font_family(FONT_MONO))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .children(status_dot(row).filter(|_| row.unsaved.is_none()).map(dot))
                    .child(text::meta(row.freshness.clone())),
            );
        let form = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(SPACE_CARD))
            .child(about)
            .children(self.edit_fields(window, cx))
            .child(self.shown_on(&id, window, cx))
            .children(self.layout_lines(&id, window, cx));
        // The form in a dialog over it has its own.
        let error = (!self.model.form_in_dialog())
            .then(|| self.unplaced_error())
            .flatten();
        let discard = Button::secondary("edit-discard", "Discard changes")
            // What was sent can't be taken back.
            .enabled(holds && !saving)
            .on_click(|this: &mut Self, _, _| this.model.discard_edit(Instant::now()))
            .draw(self, window, cx);
        let save = Button::main("edit-save", "Save")
            .enabled(changed && self.model.busy.is_none())
            .on_click(|this: &mut Self, _, cx| {
                this.wrong = None;
                let op = this.model.save_edit(Instant::now());
                this.run(op, cx);
            })
            .draw(self, window, cx);
        let width = if narrow(window) { EDITOR_NARROW } else { EDITOR };
        Some(
            card()
                .flex_none()
                .w(px(width))
                .min_h_0()
                .child(
                    card_head(row.title.clone(), None, Some(menu))
                        .flex_none()
                        .pb(px(10.0))
                        .border_b_1()
                        .border_color(c(LINE_RULE)),
                )
                .child(scroll_area(self, format!("editor-{id}"), form, cx).flex_1())
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_col()
                        .gap(px(10.0))
                        .px(px(SPACE_CARD))
                        .py(px(12.0))
                        .border_t_1()
                        .border_color(c(LINE_RULE))
                        .children(error)
                        .children(warning.map(|words| remark("edit-warning", words)))
                        .children((in_doubt && !saving).then(|| remark("edit-in-doubt", IN_DOUBT)))
                        .child(
                            // The buttons keep to the right, and go below the words where both don't fit.
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.0))
                                .children(
                                    row.unsaved
                                        .filter(|_| !saving)
                                        .map(|u| remark("edit-not-saved", unsaved_words(u))),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .ml_auto()
                                        .gap(px(8.0))
                                        .child(discard)
                                        .child(save),
                                ),
                        ),
                ),
        )
    }

    fn page_menu(
        &mut self,
        row: &PageRow,
        at: usize,
        n: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // One thing at a time is sent to the hub.
        let idle = self.model.busy.is_none();
        let mut menu = Menu::new("more-page", format!("More for {}", row.title));
        for (label, by, possible) in [("Move earlier", -1, at > 0), ("Move later", 1, at + 1 < n)] {
            if possible {
                let id = row.id.clone();
                menu = menu
                    .item(label, move |this: &mut Self, _, cx| {
                        let op = this.model.move_page(&id, by);
                        this.run(op, cx);
                    })
                    .enabled(idle);
            }
        }
        if self.model.can_replace_design(&row.id) {
            let id = row.id.clone();
            menu = menu
                .item("Replace the design…", move |this: &mut Self, _, cx| {
                    this.choose_design_file(id.clone(), cx);
                })
                .enabled(idle);
        }
        let id = row.id.clone();
        menu = menu
            .item("Export as a file…", move |this: &mut Self, _, _| {
                this.over = Some(Over::Export(id.clone()));
            })
            .rule();
        let id = row.id.clone();
        menu.danger("Remove page…", move |this: &mut Self, _, _| {
            this.model.ask_remove_page(&id)
        })
        .draw(self, window, cx)
        .into_any_element()
    }

    /// Everything about the page that can be changed.
    fn edit_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(e) = self.model.edit.as_ref() else {
            return Vec::new();
        };
        let (title_box, source, choices) = (e.has_title_box(), e.source, e.source_choices());
        let (kind, feed, has_editor) = (
            e.kind().to_string(),
            e.feed().map(str::to_string),
            e.content.is_some(),
        );
        let effective = e.effective_source();
        let has_form = e.form.is_some();
        // A template can ask where the data comes from in its own words.
        let form_asks = e
            .form
            .as_ref()
            .is_some_and(|f| f.template.field("source").is_some());
        let other_version = e.other_version;
        let unknown_template = e.template_id().map(str::to_string).filter(|_| !has_form);
        let mut out = Vec::new();
        if title_box {
            out.push(
                self.box_for(FieldId::EditTitle, "Title")
                    .draw(self, window, cx)
                    .into_any_element(),
            );
        }
        if has_form {
            out.extend(self.form_fields(FormSlot::Edit, window, cx));
        }
        if let Some(t) = unknown_template {
            let why = if other_version {
                "The template on this computer doesn't match this page, so its settings can't be changed here."
                    .to_string()
            } else {
                format!(
                    "This app doesn't have the template (starting design) this page was made from ({t}), so \
                     the template's own settings aren't shown."
                )
            };
            out.push(text::small(format!("{why} Everything else can still be changed.")).into_any_element());
        }
        const WHERE: &str = "Where the data comes from";
        if !has_form {
            let labels: Vec<&str> = choices.iter().map(|s| model::source_label(*s)).collect();
            let chosen = choices.iter().position(|s| *s == source).unwrap_or(usize::MAX);
            let pick = Segmented::new("edit-source", WHERE, &labels, chosen)
                .within(editor_room(window))
                .on_choose(move |this: &mut Self, i, _, _| {
                    if let (Some(e), Some(s)) = (this.model.edit.as_mut(), choices.get(i)) {
                        e.source = *s;
                        e.error = None;
                    }
                })
                .draw(self, window, cx);
            out.push(labelled(WHERE, pick, "").into_any_element());
        } else if !form_asks {
            // Fixed by the template the page was made from.
            let words = text::body(model::source_label(effective));
            out.push(labelled(WHERE, words, "").into_any_element());
        }
        if effective == Source::Manual && has_editor {
            out.extend(self.content_fields(window, cx));
        } else {
            let half = self.model.edit.as_ref().is_some_and(|e| e.lacks_sample());
            let words = if half {
                NO_SAMPLE.to_string()
            } else {
                nothing_to_type(effective, &kind, feed.as_deref())
            };
            out.push(text::small_code(&words).into_any_element());
        }
        out
    }

    /// The boxes for typing in a page's content, by its shape.
    fn content_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(content) = self.model.edit.as_ref().and_then(|e| e.content.clone()) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let hint = |words: &'static str, out: &mut Vec<AnyElement>| {
            out.push(text::meta(words).into_any_element());
        };
        match &content.shape {
            Shape::UsageMeter { rows, .. } => {
                for (i, row) in rows.iter().enumerate() {
                    let name = row.window.map_or("", |w| w.label());
                    out.push(self.bar_fields(i, name, None, window, cx));
                }
                hint(
                    "Leave a share empty if you don't know it: displays show it as unknown, never as zero. Reset \
                     times look like 3 h 20 min.",
                    &mut out,
                );
            }
            Shape::Meter { rows } => {
                for i in 0..rows.len() {
                    let remove = self.remove_row("meter", "Remove bar", i, rows.len() > 1, window, cx);
                    out.push(self.bar_fields(i, &format!("Bar {}", i + 1), Some(remove), window, cx));
                }
                out.push(self.add_row("meter-add", "Add a bar", content.can_add_row(), window, cx));
                hint(
                    "Up to six bars. Leave a share empty if you don't know it: displays show it as unknown, never as \
                     zero. Reset times look like 3 h 20 min.",
                    &mut out,
                );
            }
            Shape::BigNumber { .. } => {
                let value = self.box_for(FieldId::BigValue, "Number").draw(self, window, cx);
                let unit = self
                    .box_for(FieldId::BigUnit, "Unit (optional)")
                    .placeholder("°C, kW, days")
                    .draw(self, window, cx);
                out.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(pair(value, unit))
                        .child(text::meta(
                            "Leave the number empty if you don't know it: displays show a dash. A unit is up to 8 \
                             characters.",
                        ))
                        .into_any_element(),
                );
                out.push(
                    self.box_for(FieldId::BigCaption, "Caption (optional)")
                        .draw(self, window, cx)
                        .into_any_element(),
                );
            }
            Shape::Text { .. } => out.push(
                self.box_for(FieldId::TextBody, "Text")
                    .hint("Up to 280 characters.")
                    .draw(self, window, cx)
                    .into_any_element(),
            ),
            Shape::List { rows } => {
                for i in 0..rows.len() {
                    let remove = self.remove_row("list", "Remove item", i, true, window, cx);
                    let words = self.box_for(FieldId::ListText(i), "Text").draw(self, window, cx);
                    let detail = self
                        .box_for(FieldId::ListDetail(i), "Detail (optional)")
                        .draw(self, window, cx);
                    out.push(
                        div()
                            .child(heading(format!("Item {}", i + 1), Some(remove)).mb(px(4.0)))
                            .child(pair(words, detail))
                            .into_any_element(),
                    );
                }
                out.push(self.add_row("list-add", "Add an item", content.can_add_row(), window, cx));
                hint(
                    "Up to eight items, each up to 48 characters. A display shows them in this order.",
                    &mut out,
                );
            }
        }
        out.push(
            self.box_for(FieldId::EditNote, "Note on the display (optional)")
                .draw(self, window, cx)
                .into_any_element(),
        );
        out
    }

    /// One bar of a meter. A usage page's bars have fixed names, so no box for one.
    fn bar_fields(
        &mut self,
        i: usize,
        name: &str,
        remove: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let own = remove.is_some();
        let label = own.then(|| {
            self.box_for(FieldId::MeterLabel(i), "Name")
                .draw(self, window, cx)
        });
        let used = self
            .box_for(FieldId::MeterPercent(i), "Used, %")
            .draw(self, window, cx);
        let resets = self
            .box_for(FieldId::MeterResets(i), "Resets in (optional)")
            .draw(self, window, cx);
        div()
            .flex()
            .flex_col()
            .child(heading(name.to_string(), remove).mb(px(4.0)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .children(label)
                    .child(pair(used, resets)),
            )
            .into_any_element()
    }

    fn remove_row(
        &mut self,
        id: &str,
        label: &'static str,
        i: usize,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Its words end where the boxes under it do.
        Button::link(format!("{id}-remove-{i}"), label)
            .enabled(enabled)
            .on_click(move |this: &mut Self, _, _| {
                if let Some(c) = this.model.edit.as_mut().and_then(|e| e.content.as_mut()) {
                    c.remove_row(i);
                }
                this.model.typing();
            })
            .draw(self, window, cx)
            .ml_auto()
            .into_any_element()
    }

    fn add_row(
        &mut self,
        id: &'static str,
        label: &'static str,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let add = Button::secondary(id, label)
            .small()
            .icon(Icon::Plus)
            .enabled(enabled)
            .on_click(|this: &mut Self, _, _| {
                if let Some(c) = this.model.edit.as_mut().and_then(|e| e.content.as_mut()) {
                    c.add_row();
                }
                this.model.typing();
            })
            .draw(self, window, cx);
        div().flex().child(add).into_any_element()
    }

    /// The displays that show the page, and the way to where that is chosen.
    fn shown_on(&mut self, page: &str, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let names: Option<Vec<SharedString>> = self
            .model
            .shown_on(page)
            .map(|on| on.into_iter().map(|n| n.to_string().into()).collect());
        let change = Button::link("edit-displays", "Change")
            .on_click(|this: &mut Self, _, cx| this.go(Section::Displays, cx))
            .draw(self, window, cx);
        let row = div().flex().flex_wrap().items_center().gap(px(8.0));
        let row = match names {
            Some(names) if !names.is_empty() => row.children(names.into_iter().map(|n| pill(Tone::Quiet, n))),
            None if !self.model.displays().is_empty() => {
                // An older hub, which can't have it changed from here either.
                return labelled(
                    "Shown on",
                    text::small("This hub doesn't say. Update the Hub software."),
                    "",
                );
            }
            _ => row.child(text::small("No display yet").text_color(c(TEXT_FAINT))),
        };
        labelled("Shown on", row.child(change), "")
    }

    /// Under those, for a Custom layout page: the displays that can't show it, and whether it scrolls.
    fn layout_lines(&mut self, page: &str, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let layout = self
            .model
            .pages()
            .iter()
            .any(|p| p.id == page && p.kind == KIND_LAYOUT);
        if !layout {
            return Vec::new();
        }
        let now = Instant::now();
        let on = self.model.layout_displays(page, now);
        let mut out = self.layout_notices("page", on, window, cx);
        let sent = self.model.sent_pages(now).remove(page);
        let tall = sent.and_then(|p| taller_than_screen(&p, self.model.hub_now(now), window));
        out.extend(tall.map(|words| text::small(words).into_any_element()));
        out
    }

    // ---- a template's form ------------------------------------------------------------------------

    /// A box on one of Pages' forms, with what is wrong with it if it is this one.
    fn box_for(&self, id: FieldId, label: impl Into<SharedString>) -> TextField<Self> {
        TextField::new(id, label).error(self.wrong_with(id))
    }

    /// Runs `f` on the template form in one of the two places a form can be.
    fn with_form(&mut self, slot: FormSlot, f: impl FnOnce(&mut TemplateForm)) {
        if let (FormSlot::Edit, Some(e)) = (slot, self.model.edit.as_mut()) {
            // It was about the old answer.
            e.error = None;
        }
        let form = match slot {
            FormSlot::Add => self.model.add.form.as_mut(),
            FormSlot::Edit => self.model.edit.as_mut().and_then(|e| e.form.as_mut()),
        };
        if let Some(form) = form {
            f(form);
        }
    }

    /// The fields of a template's form: a box for text and numbers, and options for choices.
    pub(super) fn form_fields(
        &mut self,
        slot: FormSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let form = match slot {
            FormSlot::Add => self.model.add.form.clone(),
            FormSlot::Edit => self.model.edit.as_ref().and_then(|e| e.form.clone()),
        };
        let Some(form) = form else { return Vec::new() };
        let room = match slot {
            FormSlot::Add => Width::Wide.room(window),
            FormSlot::Edit => editor_room(window),
        };
        let mut out = Vec::new();
        for (i, setting) in form.template.settings.iter().enumerate() {
            let hint = form.hint(i);
            let label = setting.label.clone();
            let id = format!("{slot:?}-setting-{i}");
            let at = FieldId::Form(slot, i);
            let wrong = self.wrong_with(at);
            out.push(match &form.inputs[i] {
                Input::Text(_) | Input::Number(_) => {
                    let optional = !form.required(i) && setting.default.is_none();
                    let label = if optional {
                        format!("{label} (optional)")
                    } else {
                        label
                    };
                    self.box_for(FieldId::Form(slot, i), label)
                        .hint(hint)
                        .draw(self, window, cx)
                        .into_any_element()
                }
                Input::Choice(_) => {
                    let options = form.options(i);
                    let labels: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
                    let chosen = options.iter().position(|o| o.chosen).unwrap_or(usize::MAX);
                    let pick = Segmented::new(id, label.clone(), &labels, chosen)
                        .within(room)
                        .wrong(wrong.is_some())
                        .on_choose(move |this: &mut Self, n, _, _| {
                            this.with_form(slot, |f| {
                                if let Some(o) = f.options(i).get(n) {
                                    f.pick(i, &o.value);
                                }
                            })
                        })
                        .draw(self, window, cx);
                    self.answer(at, label, pick, hint, wrong)
                }
                Input::Multi(_) => {
                    let ticks: Vec<_> = form
                        .options(i)
                        .into_iter()
                        .enumerate()
                        .map(|(n, o)| {
                            Tick::new(format!("{id}-{n}"), o.label.clone(), o.chosen)
                                .on_toggle(move |this: &mut Self, _, _| {
                                    this.with_form(slot, |f| f.toggle(i, &o.value))
                                })
                                .draw(self, window, cx)
                        })
                        .collect();
                    let ticks = div().flex().flex_col().px(px(8.0)).children(ticks);
                    self.answer(at, label, ticks, hint, wrong)
                }
                Input::YesNo(yes) => {
                    let pick = Segmented::new(id, label.clone(), &["Yes", "No"], usize::from(!*yes))
                        .on_choose(move |this: &mut Self, n, _, _| {
                            this.with_form(slot, |f| f.set_yes_no(i, n == 0))
                        })
                        .draw(self, window, cx);
                    self.answer(at, label, pick, hint, wrong)
                }
            });
        }
        out
    }

    /// The answer to a setting that isn't a text box, laid out as one is, with what is wrong with it.
    fn answer(
        &mut self,
        at: FieldId,
        label: String,
        what: impl IntoElement,
        hint: String,
        wrong: Option<String>,
    ) -> AnyElement {
        let drawn = match wrong {
            Some(words) => labelled(label, what, "").child(text::meta(words).text_color(c(BAD_TEXT))),
            None => labelled(label, what, hint),
        };
        kit::shown_as(self, &field_key::<Self>(at), drawn).into_any_element()
    }

    // ---- New page ---------------------------------------------------------------------------------

    /// The New page dialog, on the step the model is on. Each step is a dialog of its own to the kit, so
    /// focus starts where that step begins.
    pub(super) fn new_page_dialog(&mut self) -> Dialog<Self> {
        let add = &self.model.add;
        if let Some(setup) = add.setup.clone() {
            return self.setup_step(setup);
        }
        if let Some(steps) = add.feed.first().cloned() {
            return self.feed_step(steps);
        }
        if let Some(step) = add.import.clone() {
            return self.import_dialog(step);
        }
        if let Some(form) = &add.form {
            let first = matches!(form.inputs.first(), Some(Input::Text(_) | Input::Number(_)));
            let (name, about) = (form.template.name.clone(), form.template.description.clone());
            let dialog = new_page("new-page-form", format!("New page: {}", in_a_title(&name)));
            let dialog = if first {
                dialog.start_on(field_key::<Self>(FieldId::Form(FormSlot::Add, 0)))
            } else {
                dialog
            };
            return dialog
                .width(Width::Wide)
                .body(move |this: &mut Self, window, cx| {
                    steps_body().child(text::muted(about)).children(this.form_fields(
                        FormSlot::Add,
                        window,
                        cx,
                    ))
                })
                .buttons(|this, window, cx| {
                    this.form_buttons(window, cx, |this, cx| {
                        let op = this.model.submit_add();
                        this.run(op, cx);
                    })
                });
        }
        if add.helper_page.is_some() {
            return new_page("new-page-helper", "New page: for your own helper")
                .width(Width::Wide)
                .start_on(field_key::<Self>(FieldId::HelperPageTitle))
                .body(|this: &mut Self, window, cx| this.helper_page_form(window, cx))
                .buttons(|this, window, cx| {
                    this.form_buttons(window, cx, |this, cx| {
                        let op = this.model.submit_helper_page();
                        this.run(op, cx);
                    })
                });
        }
        self.picker_step()
    }

    fn picker_step(&mut self) -> Dialog<Self> {
        new_page("new-page", "New page")
            .width(Width::ExtraWide)
            .body(|this: &mut Self, window, cx| {
                let now = this.model.hub_now(Instant::now());
                let starts: Vec<Start> = this
                    .model
                    .add
                    .templates
                    .iter()
                    .map(|t| {
                        let form = TemplateForm::new(t.clone(), None);
                        if this.model.is_imported(&t.id) {
                            let page = imported_preview(t, &form, now).into_iter().next();
                            return Start {
                                name: t.name.clone(),
                                about: t.description.clone(),
                                screen: page.map_or(Screen::NoPages(None), |p| p.screen),
                                imported: Some(t.id.clone()),
                            };
                        }
                        // Its first page, as the form's defaults make it.
                        let page = form.check().ok().and_then(|p| p.into_iter().next());
                        let kind = page.map_or_else(String::new, |p| p.kind);
                        let about = in_short(&t.id).map_or_else(|| t.description.clone(), str::to_string);
                        let screen = Screen::Page(Showing {
                            page: example(&t.id, &kind),
                            now,
                            place: None,
                            status: None,
                        });
                        Start {
                            name: t.name.clone(),
                            about,
                            screen,
                            imported: None,
                        }
                    })
                    .collect();
                let mut grid = div()
                    .grid()
                    .grid_cols(if narrow(window) { 2 } else { 3 })
                    .gap(px(10.0));
                let idle = !this.model.working();
                for (i, start) in starts.into_iter().enumerate() {
                    let Start {
                        name,
                        about,
                        screen,
                        imported,
                    } = start;
                    let tile = Tile::new(format!("template-{i}"), name.clone())
                        .about(about.clone())
                        .on_click(move |this: &mut Self, _, _| this.model.pick_template(i))
                        .draw(this, window, cx)
                        .gap(px(12.0))
                        .p(px(12.0))
                        .child(preview(format!("template-screen-{i}"), &screen, THUMB, window))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    text::body(name.clone())
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .mb(px(2.0)),
                                )
                                // All of an imported one shows once it is chosen.
                                .child(
                                    text::small(about)
                                        .when(imported.is_some(), |d| d.line_clamp(4).text_ellipsis()),
                                ),
                        );
                    let Some(id) = imported else {
                        grid = grid.child(tile);
                        continue;
                    };
                    // Under the tile, which is a button itself.
                    let remove = Button::link(format!("template-remove-{i}"), "Remove")
                        .spoken(format!("Remove the {name} template"))
                        .enabled(idle)
                        .on_click(move |this: &mut Self, _, _| this.model.ask_remove_template(&id))
                        .draw(this, window, cx);
                    grid = grid.child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .gap(px(4.0))
                            .child(tile.flex_1())
                            .child(imported_foot(remove)),
                    );
                }
                let left_out: Vec<String> = this
                    .model
                    .add
                    .left_out
                    .iter()
                    .map(|l| left_out_line(&l.file, &l.why))
                    .collect();
                let import = Button::secondary("import-template", "Import a template file…")
                    .enabled(idle)
                    .on_click(|this: &mut Self, _, cx| this.choose_template(cx))
                    .draw(this, window, cx)
                    .into_any_element();
                let own = Button::link("helper-page", "Make a page for it")
                    .on_click(|this: &mut Self, _, _| this.model.open_helper_page())
                    .draw(this, window, cx);
                steps_body()
                    .child(text::muted(
                        "Pick a starting point. You can change everything later.",
                    ))
                    .child(grid)
                    .children(left_out.into_iter().map(text::small))
                    .child(import_line(import))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x(px(6.0))
                            .child(
                                text::small("Writing your own helper, a small program that sends the data?")
                                    .text_color(c(TEXT_FAINT)),
                            )
                            .child(own),
                    )
            })
            .buttons(|this, window, cx| vec![this.close_button("Cancel", window, cx)])
    }

    /// Back at the left, then Cancel and Add page.
    fn form_buttons(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        add: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Vec<AnyElement> {
        let working = self.model.working();
        vec![
            Button::link("new-page-back", "Back")
                .enabled(!working)
                .on_click(|this: &mut Self, _, _| this.model.leave_form())
                .draw(self, window, cx)
                .into_any_element(),
            div().flex_1().into_any_element(),
            self.close_button("Cancel", window, cx),
            Button::main("new-page-add", if working { "Adding" } else { "Add page" })
                .enabled(self.model.busy.is_none())
                .on_click(move |this: &mut Self, _, cx| {
                    this.wrong = None;
                    add(this, cx);
                })
                .draw(self, window, cx)
                .into_any_element(),
        ]
    }

    /// The form for a page the maker's own helper fills.
    fn helper_page_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(form) = self.model.add.helper_page.clone() else {
            return div();
        };
        let title = self
            .box_for(FieldId::HelperPageTitle, "Title")
            .hint(format!("Up to {MAX_TITLE_LEN} characters."))
            .draw(self, window, cx);
        let names: Vec<String> = HELPER_PAGE_KINDS
            .iter()
            .map(|k| k.map_or_else(|| "Your own kind".to_string(), kind_label))
            .collect();
        let labels: Vec<&str> = names.iter().map(String::as_str).collect();
        let chosen = HELPER_PAGE_KINDS
            .iter()
            .position(|k| *k == form.shape)
            .unwrap_or(usize::MAX);
        let kind = Segmented::new("helper-page-kind", "Kind of page", &labels, chosen)
            .within(Width::Wide.room(window))
            .on_choose(|this: &mut Self, i, _, _| {
                if let (Some(f), Some(k)) = (this.model.add.helper_page.as_mut(), HELPER_PAGE_KINDS.get(i)) {
                    f.choose_kind(*k);
                }
            })
            .draw(self, window, cx);
        let custom = form.shape.is_none().then(|| {
            self.box_for(FieldId::HelperPageKind, "Your kind")
                .hint(
                    "A name, a slash and a version, such as nearby-flights/1. Only a display whose Display \
                     firmware knows this kind can draw it.",
                )
                .draw(self, window, cx)
        });
        let feed = self.box_for(FieldId::HelperPageFeed, "Feed")
            .hint(
                "The name your helper sends to, such as bus-times: lower-case letters, digits and single hyphens.",
            )
            .draw(self, window, cx);
        steps_body()
            .child(text::muted(
                "A page your own helper fills. Choose the kind of page it sends, and its feed. A feed is the name a \
                 helper sends data to. Every display draws a meter, a big number, short text and a list.",
            ))
            .child(title)
            .child(labelled("Kind of page", kind, ""))
            .children(custom)
            .child(feed)
    }

    /// What was just done, at the top of the steps after a page is added.
    pub(super) fn said_here(&self) -> Option<AnyElement> {
        let n = self
            .model
            .notice
            .as_ref()
            .filter(|n| n.tone == crate::guidance::Tone::Done)?;
        Some(self.said(n).draw("dialog-notice").into_any_element())
    }

    /// What to do once by hand after adding: the command, with a Copy button.
    fn setup_step(&mut self, setup: SetupNote) -> Dialog<Self> {
        new_page("new-page-setup", "One more step")
            .width(Width::Wide)
            .body(move |this: &mut Self, window, cx| {
                let copy = this.copy_command("setup-copy", &setup.command, window, cx);
                steps_body()
                    .children(this.said_here())
                    .child(text::body(setup.help))
                    .child(copy)
                    .child(text::small(
                        "Open a terminal on the Pi, there or over SSH (typing commands on the Pi from this computer). \
                         Paste the command and press Enter. The page stays empty until the helper has run.",
                    ))
            })
            .buttons(|this, window, cx| vec![this.done_button(window, cx)])
    }

    /// How to feed a page just made for the maker's own helper: on the Pi, or on another computer.
    fn feed_step(&mut self, steps: FeedSteps) -> Dialog<Self> {
        let kind = kind_label(&steps.kind).to_lowercase();
        let own_kind = classify_kind(&steps.kind) != KindClass::Shape;
        // Perhaps from a file someone else made, so it is only ever words, never in a box to copy.
        let example = match &steps.example {
            Some(e) if steps.kind == KIND_LAYOUT => format!("The figures for this page look like this: {e}"),
            None if steps.kind == KIND_LAYOUT => LAYOUT_FIGURES.into(),
            Some(e) if own_kind => format!("Data for this page looks like this: {e}"),
            Some(e) => format!("Data for a {kind} page looks like this: {e}"),
            None => {
                "The data is in the shape your kind needs, which the Display firmware on your display draws."
                    .into()
            }
        };
        let shape = if own_kind { steps.kind.clone() } else { kind };
        let left = self.model.add.feed.len();
        let mut pi_help = format!("Copy your helper program to the Pi, named {}.", steps.pi_name);
        if steps.pi_name != steps.feed {
            pi_help.push_str(
                " A helper's name on the Pi is 20 characters at most, so this one has a shorter name and the command \
                 names its feed with --feed.",
            );
        }
        pi_help.push_str(" Then, in the folder that holds it, run:");
        new_page("new-page-feed", "Feed this page")
            // Each feed's steps open at their top.
            .at(left)
            .width(Width::Wide)
            .body(move |this: &mut Self, window, cx| {
                let pi = this.copy_command("feed-pi-copy", &steps.pi_command, window, cx);
                let feed = steps.feed.clone();
                let invite = Button::secondary("feed-invite", "Connect a helper")
                    .small()
                    .on_click(move |this: &mut Self, _, _| this.model.invite_for_feed(&feed))
                    .draw(this, window, cx);
                let send = this.copy_command("feed-send-copy", &steps.send_command, window, cx);
                steps_body()
                    .children(this.said_here())
                    .child(text::muted_code(&format!(
                        "A feed is the name a helper sends data to. This page shows what a helper sends to the feed \
                         `{}`, as {shape} pages. Set the helper up in one of these two places.",
                        steps.feed
                    )))
                    .child(heading("On the hub's Raspberry Pi", None).mb_0().mt(px(4.0)))
                    .child(text::muted(pi_help))
                    .child(pi)
                    .child(text::small(
                        "That connects the helper, runs it once and then every 5 minutes, kept apart from the rest of \
                         the Pi. It needs no helper code.",
                    ))
                    .child(heading("On another computer", None).mb_0().mt(px(4.0)))
                    .child(text::muted_code(&format!(
                        "1. Connect a helper for `{}`, under Hub, to get its helper code.",
                        steps.feed
                    )))
                    .child(div().flex().child(invite))
                    .child(text::muted("2. On that computer, run this and paste the code:"))
                    .child(this.command("feed-login", super::hub::OWN_LOGIN, window, cx))
                    .child(text::muted(
                        "3. Your helper sends each page with this command, passing the page's data into it as JSON (a \
                         text format for data):",
                    ))
                    .child(send)
                    .child(text::small(example))
            })
            .buttons(move |this, window, cx| {
                if left <= 1 {
                    return vec![this.done_button(window, cx)];
                }
                let next = Button::main("new-page-next-feed", "Next feed")
                    .on_click(|this: &mut Self, _, _| {
                        this.model.note_copied(None);
                        this.model.next_feed();
                    })
                    .draw(this, window, cx);
                vec![next.into_any_element()]
            })
    }

    fn done_button(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        Button::main("new-page-done", "Done")
            .on_click(|this: &mut Self, _, _| this.model.close_new_page())
            .draw(self, window, cx)
            .into_any_element()
    }
}

/// One of the starting points in the picker.
struct Start {
    name: String,
    about: String,
    screen: Screen,
    /// Its id, if it was imported.
    imported: Option<String>,
}

/// A step of the New page dialog. Escape and Cancel close it, unless the page is being added.
pub(super) fn new_page(id: &'static str, title: impl Into<SharedString>) -> Dialog<Manager> {
    Dialog::new(id, title).on_close(|this: &mut Manager, _, _| this.model.escape())
}

pub(super) fn steps_body() -> Div {
    div().flex().flex_col().gap(px(14.0))
}

/// A template's name inside a sentence: "Big number" as "big number", but "Pi status" as it is.
fn in_a_title(name: &str) -> String {
    let mut words = name.chars();
    match words.next() {
        Some(first) if !name.starts_with("Pi ") => first.to_lowercase().chain(words).collect(),
        _ => name.to_string(),
    }
}

/// The built-in templates in few words, for the picker. Another's own description is shown instead.
fn in_short(template: &str) -> Option<&'static str> {
    Some(match template {
        "usage-limits/1" => "How much of your Claude or ChatGPT plan you've used.",
        "pi-status/1" => "The hub's CPU temperature, every 5 minutes.",
        "big-number/1" => "One number with a caption, like days until a trip.",
        "meter/1" => "Up to six bars from 0 to 100%.",
        "short-text/1" => "A note of up to 280 characters.",
        "list/1" => "Up to eight short lines, like today's jobs.",
        _ => return None,
    })
}

/// A page of this kind with something on it, for the small picture beside a template.
pub(super) fn example(template: &str, kind: &str) -> Page {
    let content: PageContent = match kind {
        KIND_BIG_NUMBER if template == "pi-status/1" => BigNumber {
            value: Some(40.8),
            decimals: Some(1),
            unit: Some("°C".into()),
            caption: Some("CPU temperature".into()),
        }
        .into(),
        KIND_METER => Meter {
            items: vec![
                MeterItem::new("a", "House", Some(64.0), None),
                MeterItem::new("b", "Garden", Some(28.0), None),
            ],
        }
        .into(),
        KIND_BIG_NUMBER => BigNumber {
            value: Some(12.0),
            decimals: Some(0),
            unit: None,
            caption: Some("days to go".into()),
        }
        .into(),
        KIND_LIST => List {
            items: ["Dentist 2:30 pm", "Pick up parcel", "Call the plumber"]
                .map(|t| ListItem {
                    text: t.into(),
                    detail: None,
                })
                .into(),
        }
        .into(),
        _ => TextBlock {
            text: "Bins go out on Thursday night.".into(),
        }
        .into(),
    };
    Page::with_content("example", "Example", DataQuality::Demo, None, 3600, None, content)
}

/// Why there are no boxes for the page's content.
fn nothing_to_type(source: Source, kind: &str, feed: Option<&str>) -> String {
    let own = classify_kind(kind) != KindClass::Shape;
    let what = match kind {
        KIND_METER => "this page's bars",
        KIND_BIG_NUMBER => "this page's number",
        KIND_TEXT => "this page's text",
        KIND_LIST => "this page's list",
        KIND_LAYOUT => "this page's figures",
        _ => "this page",
    };
    match source {
        Source::Helper => {
            let its_feed = feed.map_or(String::new(), |f| {
                format!(" Its feed, the name it sends data to, is `{f}`.")
            });
            let drawn = if own {
                ", and the display's own design draws it"
            } else {
                ""
            };
            format!("A helper fills in {what}{drawn}, so there's nothing to type here.{its_feed}")
        }
        Source::Demo => "This page shows sample data, so there's nothing to type here.".into(),
        Source::Manual => {
            "This page's own display design draws it, and only its helper can fill it, so there's \
                           nothing to type here."
                .into()
        }
        Source::None => "This page stays empty until something fills it.".into(),
    }
}

/// A label over something that isn't a text field, laid out as the kit's text fields are.
fn labelled(label: impl Into<SharedString>, what: impl IntoElement, hint: impl Into<SharedString>) -> Div {
    let hint = hint.into();
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(6.0))
        .child(text::small(label))
        .child(what)
        .when(!hint.is_empty(), |d| d.child(text::meta(hint)))
}

fn pair(a: Div, b: Div) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(12.0))
        .child(div().flex_1().min_w_0().child(a))
        .child(div().flex_1().min_w_0().child(b))
}

/// The width there is for the editor's boxes.
fn editor_room(window: &Window) -> f32 {
    let width = if narrow(window) { EDITOR_NARROW } else { EDITOR };
    width - 2.0 * (SPACE_CARD + 1.0)
}

/// Where a page's changes stand, on its tile and beside Save.
fn unsaved_words(why: Unsaved) -> &'static str {
    match why {
        Unsaved::NotSent => "Not saved",
        Unsaved::Unsure => "May not be saved",
        Unsaved::NoSample => "Sample data not saved",
    }
}

const LAYOUT_FIGURES: &str =
    "The data is one flat JSON object, with a value for each figure that the page's design names.";
const NO_SAMPLE: &str =
    "This page is set to sample data, but the sample figures didn't reach the hub. Save again to \
                         send them.";
const IN_DOUBT: &str = "The hub may already have the last save. The next refresh will show it if so.";

/// The dot beside a page's state, for one that needs a look and one that is live.
fn status_dot(row: &PageRow) -> Option<Tone> {
    if row.unsaved.is_some() || row.stale {
        Some(Tone::Warn)
    } else {
        row.live.then_some(Tone::Good)
    }
}

/// Something to know about the changes in the editor, above its buttons.
fn remark(id: &'static str, words: &'static str) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(words)
        .flex()
        .items_start()
        .gap(px(8.0))
        .child(dot(Tone::Warn).mt(px(5.0)))
        .child(text::small(words).flex_1().min_w_0())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_many_tiles_as_fit_and_never_none() {
        assert_eq!(across(704.0, TILE), 3);
        assert_eq!(across(1024.0, TILE), 4);
        assert_eq!(across(372.0, TILE_NARROW), 2);
        assert_eq!(across(100.0, TILE), 1);
        // Three of 208 and their two gaps, exactly.
        assert_eq!(across(648.0, TILE), 3);
        assert_eq!(across(647.0, TILE), 2);
    }

    #[test]
    fn every_built_in_template_has_a_short_description_and_an_example_of_its_kind() {
        for t in hub_templates::built_in() {
            assert!(in_short(&t.id).is_some(), "{}", t.id);
            let made = TemplateForm::new(t.clone(), None).check().unwrap();
            assert_eq!(example(&t.id, &made[0].kind).kind, made[0].kind);
        }
    }

    #[test]
    fn a_page_with_nothing_to_type_says_why() {
        assert_eq!(
            nothing_to_type(Source::Helper, "meter", Some("claude-max")),
            "A helper fills in this page's bars, so there's nothing to type here. Its feed, the name it sends data \
             to, is `claude-max`."
        );
        assert!(nothing_to_type(Source::Helper, "weather/1", Some("weather")).contains("own design"));
        assert!(nothing_to_type(Source::Helper, "layout", Some("weather"))
            .starts_with("A helper fills in this page's figures, so"));
        assert!(nothing_to_type(Source::Demo, "meter", None).contains("sample data"));
    }
}
