//! Text in the kit's six sizes.

use std::ops::Range;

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
    around(whole_names(&text.into()), t, colour)
}

/// The text with "Wi-Fi" kept on one line, by an invisible word joiner after its hyphen.
fn whole_names(text: &str) -> String {
    text.replace("Wi-Fi", "Wi-\u{2060}Fi")
}

fn around(text: impl IntoElement, t: Type, colour: u32) -> Div {
    sized(div(), t).text_color(c(colour)).child(text)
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

/// As [`small`], with any name of a program, feed or file in it, `like this`, in Geist Mono.
pub fn small_code(text: &str) -> Div {
    around(with_code(text), SMALL, TEXT_MUTED)
}

/// As [`muted`], with any program's name in it, `like this`, in Geist Mono.
pub fn muted_code(text: &str) -> Div {
    around(with_code(text), BODY, TEXT_MUTED)
}

fn with_code(text: &str) -> StyledText {
    let (plain, code) = code_in(&whole_names(text));
    // The font applies to whole runs, so each name has to be a run of its own.
    let runs = code.clone().into_iter().map(|at| (at, HighlightStyle::default()));
    StyledText::new(plain)
        .with_highlights(runs)
        .with_font_family_overrides(code.into_iter().map(|at| (at, FONT_MONO.into())))
}

/// The text without its backticks, and where what was between each pair of them is. A line never breaks
/// inside a name: an invisible word joiner follows each hyphen and slash in one.
fn code_in(text: &str) -> (String, Vec<Range<usize>>) {
    let mut out = String::with_capacity(text.len());
    let mut code = Vec::new();
    for (i, part) in text.split('`').enumerate() {
        let start = out.len();
        if i % 2 == 0 {
            out.push_str(part);
        } else {
            out.push_str(&part.replace('-', "-\u{2060}").replace('/', "/\u{2060}"));
            code.push(start..out.len());
        }
    }
    (out, code)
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
pub fn section(text: impl Into<SharedString>) -> Div {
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
    let (strong, rest) = (whole_names(strong), whole_names(rest));
    StyledText::new(format!("{strong}{gap}{rest}")).with_highlights([(
        0..strong.len(),
        HighlightStyle {
            color: Some(c(TEXT_BODY)),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        },
    )])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wi_fi_stays_on_one_line() {
        assert_eq!(whole_names("Join Wi-Fi."), "Join Wi-\u{2060}Fi.");
        assert_eq!(whole_names("re-send"), "re-send");
    }

    #[test]
    fn program_names_are_found_between_backticks() {
        let (words, code) = code_in("Run `hub-send` or `usage-helper` there.");
        assert_eq!(
            words.replace('\u{2060}', ""),
            "Run hub-send or usage-helper there."
        );
        let names: Vec<&str> = code.into_iter().map(|at| &words[at]).collect();
        assert_eq!(names, ["hub-\u{2060}send", "usage-\u{2060}helper"]);
        // Nor does a path break after a slash.
        let (words, _) = code_in("As in `docs/install.md`.");
        assert_eq!(words, "As in docs/\u{2060}install.md.");
        assert_eq!(code_in("None here."), ("None here.".into(), vec![]));
    }
}
