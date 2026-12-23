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

/// The title row, with an optional state after the title and a "…" menu at the right.
pub fn card_head(title: impl Into<SharedString>, state: Option<AnyElement>, menu: Option<AnyElement>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .min_h(px(44.0))
        .pt(px(10.0))
        .pl(px(SPACE_CARD))
        .pr(px(if menu.is_some() { 10.0 } else { SPACE_CARD }))
        .pb(px(2.0))
        .child(text::title(title).min_w_0().truncate())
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
/// it is one button. Stretch it to match a card beside it with `self_stretch`.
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
            .aria_description(self.hint.clone())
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
            .child(text::section(self.title).text_color(c(ink)))
            // Padding on the tile itself would make it wider than the card it shares a row with.
            .child(text::small(self.hint).px(px(SPACE_CARD)).text_center())
    }
}
