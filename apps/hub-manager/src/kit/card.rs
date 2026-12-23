//! Cards. There are two layers only, the window and cards on it: never put a card in a card.
//!
//! A card is [`card`] holding a [`card_head`], a [`card_body`] and any number of [`band`]s. Rounded
//! corners don't clip children in GPUI, so nothing inside may paint a fill into the card's corners
//! unless it carries [`RADIUS_CARD`](super::tokens::RADIUS_CARD) there itself.

use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, SharedString, Stateful, Window};

use super::icon::Icon;
use super::text;
use super::tokens::*;
use super::{Action, Control, View};

pub fn card() -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .min_w_0()
        .bg(c(SURFACE_CARD))
        .border_1()
        .border_color(c(LINE_RULE))
        .rounded(px(RADIUS_CARD))
}

/// The title row of a card about one thing, such as a display by its name, with an optional state after
/// the title and a "…" menu at the right.
pub fn card_head(title: impl Into<SharedString>, state: Option<AnyElement>, menu: Option<AnyElement>) -> Div {
    head(text::title(title), state, menu)
}

/// The heading of a card that is one section of a screen, such as "Helpers" on Hub.
pub fn section_head(title: impl Into<SharedString>, state: Option<AnyElement>) -> Div {
    head(text::section(title), state, None)
}

fn head(title: Div, state: Option<AnyElement>, menu: Option<AnyElement>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .min_h(px(44.0))
        .pt(px(10.0))
        .pl(px(SPACE_CARD))
        .pr(px(if menu.is_some() { 10.0 } else { SPACE_CARD }))
        .pb(px(2.0))
        .child(title.min_w_0().truncate())
        .children(state)
        .child(div().flex_1())
        .children(menu)
}

/// The padded area for a card's content.
pub fn card_body() -> Div {
    div().flex().flex_col().p(px(SPACE_CARD))
}

/// A headed part of a card, below a divider. `aside` follows the heading, such as a status pill.
pub fn band(title: impl Into<SharedString>, aside: Option<AnyElement>) -> Div {
    card_body()
        .pt(px(14.0))
        .border_t_1()
        .border_color(c(LINE_RULE))
        .child(heading(title, aside))
}

/// The last part of a card, below a divider: a few words, and a button at the right.
pub fn foot(words: impl Into<SharedString>, button: impl IntoElement) -> Div {
    card_body()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .border_t_1()
        .border_color(c(LINE_RULE))
        .child(text::small(words).flex_1().min_w_0())
        .child(button)
}

/// How wide a fact's name is, so that facts under each other line up.
const FACT_NAME: f32 = 144.0;
/// The same in a list with longer names, and in one whose names are sentences.
const FACT_NAME_WIDE: f32 = 192.0;
const FACT_NAME_LONG: f32 = 248.0;

/// One fact in a list of them: what it is, and its value.
pub fn fact(name: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    fact_of(name, text::body(value))
}

/// The same for something typed or copied, such as an address.
pub fn fact_mono(name: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    fact_of(name, text::mono(value))
}

/// [`fact`] and [`fact_mono`] in a list where some names are longer: all of its facts use these.
pub fn fact_wide(name: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    fact_at(FACT_NAME_WIDE, name, text::body(value))
}

pub fn fact_wide_mono(name: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    fact_at(FACT_NAME_WIDE, name, text::mono(value))
}

/// The same in a list of facts whose names are sentences, for something typed or copied.
pub fn fact_long(name: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    fact_at(FACT_NAME_LONG, name, text::mono(value))
}

/// A second line under a fact's value.
pub fn fact_under(line: Div) -> Div {
    line.pl(px(FACT_NAME + 8.0))
}

fn fact_of(name: impl Into<SharedString>, value: Div) -> Div {
    fact_at(FACT_NAME, name, value)
}

fn fact_at(width: f32, name: impl Into<SharedString>, value: Div) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(8.0))
        .py(px(4.0))
        .child(text::muted(name).flex_none().w(px(width)))
        .child(value.flex_1().min_w_0())
}

/// A row in a card's or a dialog's list: what it is and the lines under that, then its buttons. Every
/// row but the first has a divider above it.
pub fn list_row(
    first: bool,
    title: impl IntoElement,
    lines: Vec<AnyElement>,
    buttons: Vec<AnyElement>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .py(px(10.0))
        .when(!first, |d| d.border_t_1().border_color(c(LINE_RULE)))
        .child(
            div()
                .flex()
                .flex_1()
                .flex_col()
                .gap(px(2.0))
                .min_w_0()
                .child(title)
                .children(lines),
        )
        .when(!buttons.is_empty(), |d| {
            d.child(div().flex().flex_none().gap(px(8.0)).children(buttons))
        })
}

/// A section heading inside a card, with something after it. To push that to the right edge, wrap
/// it in an element with `ml_auto`.
pub fn heading(title: impl Into<SharedString>, aside: Option<AnyElement>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .mb(px(8.0))
        .child(text::section(title).flex_none())
        .children(aside)
}

/// A card-sized space with a dashed edge that adds the thing the cards beside it are. The whole of
/// it is one button. Stretch it to match a card beside it with `self_stretch`. The hint can be empty.
pub struct AddTile<V: View> {
    id: SharedString,
    title: SharedString,
    hint: SharedString,
    on_click: Option<Action<V>>,
}

impl<V: View> AddTile<V> {
    pub fn new(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        hint: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            hint: hint.into(),
            on_click: None,
        }
    }

    pub fn on_click(mut self, f: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    pub fn draw(self, view: &mut V, window: &Window, cx: &mut Context<V>) -> Stateful<Div> {
        let ctl = Control::new(view, &self.id, true, window, cx);
        let lit = ctl.hot || ctl.down;
        let ink = if lit { TEXT_BODY } else { TEXT_MUTED };
        ctl.element(RADIUS_CARD, 1.0, self.on_click, cx)
            .role(Role::Button)
            .aria_label(self.title.clone())
            .when(!self.hint.is_empty(), |d| d.aria_description(self.hint.clone()))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .min_w_0()
            .min_h(px(200.0))
            .border_1()
            .border_dashed()
            .border_color(c(if ctl.down { TEXT_MUTED } else { LINE_EDGE }))
            .when(lit, |d| d.bg(c(SURFACE_CARD)))
            .child(Icon::Plus.draw(c(ink)))
            .map(|d| {
                if self.hint.is_empty() {
                    return d.child(text::body(self.title).text_color(c(ink)));
                }
                d.child(text::section(self.title).text_color(c(ink)))
                    // Padding on the tile itself would make it wider than the card it shares a row with.
                    .child(text::small(self.hint).px(px(SPACE_CARD)).text_center())
            })
    }
}

/// A whole card that is one button: one of several to select from, or a starting point to choose. Lay
/// out what [`Tile::draw`] returns, and put the content in it.
pub struct Tile<V: View> {
    id: SharedString,
    label: SharedString,
    about: SharedString,
    /// Whether it is the selected one, where one is.
    selected: Option<bool>,
    on_click: Option<Action<V>>,
}

impl<V: View> Tile<V> {
    /// `label` is what a screen reader calls it.
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            about: SharedString::default(),
            selected: None,
            on_click: None,
        }
    }

    /// What it shows, for a screen reader.
    pub fn about(mut self, words: impl Into<SharedString>) -> Self {
        self.about = words.into();
        self
    }

    /// One of several cards on the window, of which one is selected. Without this it is a choice in a
    /// dialog: outlined only, as a card never sits on a card.
    pub fn selected(mut self, on: bool) -> Self {
        self.selected = Some(on);
        self
    }

    pub fn on_click(mut self, f: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    pub fn draw(self, view: &mut V, window: &Window, cx: &mut Context<V>) -> Stateful<Div> {
        let ctl = Control::new(view, &self.id, true, window, cx);
        let lit = ctl.hot || ctl.down;
        let edge = match (self.selected, lit) {
            (Some(true), _) => TEXT_BODY,
            (_, true) => LINE_EDGE,
            (_, false) => LINE_RULE,
        };
        ctl.element(RADIUS_CARD, 1.0, self.on_click, cx)
            .role(Role::Button)
            .aria_label(self.label)
            .when(!self.about.is_empty(), |d| d.aria_description(self.about))
            .when_some(self.selected, |d, on| d.aria_selected(on))
            .flex()
            .min_w_0()
            .border_1()
            .border_color(c(edge))
            .when(self.selected.is_some(), |d| d.bg(c(SURFACE_CARD)))
            .when(self.selected.is_none() && lit, |d| d.bg(c(SURFACE_RAISED)))
    }
}
