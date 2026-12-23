//! Cards. There are two layers only, the window and cards on it: never put a card in a card.
//!
//! A card is [`card`] holding a [`card_head`], a [`card_body`] and any number of [`band`]s. Rounded
//! corners don't clip children in GPUI, so nothing inside may paint a fill into the card's corners
//! unless it carries [`RADIUS_CARD`](super::tokens::RADIUS_CARD) there itself.

use gpui::{div, prelude::*, px, AnyElement, Div, SharedString};

use super::text;
use super::tokens::*;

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
