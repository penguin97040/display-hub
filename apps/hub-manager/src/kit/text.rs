//! Text in the kit's six sizes.

use gpui::{
    div, font, prelude::*, px, Div, FontWeight, HighlightStyle, SharedString, StyledText, TextRun, Window,
};

use super::tokens::*;

/// Sets an element's text size and line height.
pub fn sized<E: Styled>(el: E, t: Type) -> E {
    el.text_size(px(t.size)).line_height(px(t.line))
}

/// How wide one line of this is in Geist.
pub(super) fn width(text: &SharedString, t: Type, window: &Window) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: font(FONT_BODY),
        color: c(TEXT_BODY),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.clone(), px(t.size), &[run], None);
    f32::from(line.width())
}

fn plain(text: impl Into<SharedString>, t: Type, colour: u32) -> Div {
    sized(div(), t).text_color(c(colour)).child(text.into())
}

fn strong(text: impl Into<SharedString>, t: Type) -> Div {
    plain(text, t, TEXT_BODY).font_weight(FontWeight::SEMIBOLD)
}

/// Hints and times.
pub fn meta(text: impl Into<SharedString>) -> Div {
    plain(text, META, TEXT_FAINT)
}

/// Secondary text.
pub fn small(text: impl Into<SharedString>) -> Div {
    plain(text, SMALL, TEXT_MUTED)
}

pub fn body(text: impl Into<SharedString>) -> Div {
    plain(text, BODY, TEXT_BODY)
}

pub fn muted(text: impl Into<SharedString>) -> Div {
    plain(text, BODY, TEXT_MUTED)
}

/// Something typed or copied, such as an address.
pub fn mono(text: impl Into<SharedString>) -> Div {
    plain(text, SMALL, TEXT_BODY)
        .line_height(px(BODY.line))
        .font_family(FONT_MONO)
}

/// A key's fingerprint, on a line of its own: broken over two it is hard to compare.
pub fn fingerprint(text: impl Into<SharedString>) -> Div {
    plain(text, META, TEXT_MUTED)
        .font_family(FONT_MONO)
        .whitespace_nowrap()
}

/// A card's or a screen's title.
pub fn title(text: impl Into<SharedString>) -> Div {
    strong(text, TITLE)
}

pub fn dialog_title(text: impl Into<SharedString>) -> Div {
    strong(text, DIALOG_TITLE)
}

/// First-time setup's titles.
pub fn setup_title(text: impl Into<SharedString>) -> Div {
    strong(text, SETUP_TITLE)
}

/// A section heading inside a card.
pub(super) fn section(text: impl Into<SharedString>) -> Div {
    strong(text, BODY)
}

/// Secondary text that starts with a sentence in SemiBold.
pub fn small_lead(strong: &str, rest: &str) -> Div {
    sized(div(), SMALL)
        .text_color(c(TEXT_MUTED))
        .child(lead(strong, rest))
}

/// A sentence in SemiBold, then the rest in the element's own weight and colour.
pub fn lead(strong: &str, rest: &str) -> StyledText {
    let gap = if rest.is_empty() { "" } else { " " };
    StyledText::new(format!("{strong}{gap}{rest}")).with_highlights([(
        0..strong.len(),
        HighlightStyle {
            color: Some(c(TEXT_BODY)),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        },
    )])
}
