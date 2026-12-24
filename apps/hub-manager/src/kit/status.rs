//! Parts that say how things are: dots, pills, message boxes and progress. Colour is never the only
//! sign, so a dot always sits beside words that say the same.

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, relative, AnyElement, Div, SharedString, Stateful};

use super::icon::Icon;
use super::text::{self, sized};
use super::tokens::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Warn,
    Bad,
    Quiet,
}

/// A status dot.
pub fn dot(tone: Tone) -> Div {
    div()
        .flex_none()
        .size(px(SIZE_DOT))
        .rounded(px(SIZE_DOT / 2.0))
        .bg(c(match tone {
            Tone::Good => GOOD_SOLID,
            Tone::Warn => WARN_SOLID,
            Tone::Bad => BAD_SOLID,
            Tone::Quiet => TEXT_FAINT,
        }))
}

/// A pill for whether something is working now, with a dot of its colour.
pub fn live_pill(tone: Tone, words: impl Into<SharedString>) -> Div {
    pill_of(tone, true, words)
}

/// A status pill, such as "Up to date".
pub fn pill(tone: Tone, words: impl Into<SharedString>) -> Div {
    pill_of(tone, false, words)
}

fn pill_of(tone: Tone, dotted: bool, words: impl Into<SharedString>) -> Div {
    let (fg, bg) = match tone {
        Tone::Good => (GOOD_TEXT, GOOD_TINT),
        Tone::Warn => (WARN_TEXT, WARN_TINT),
        Tone::Bad => (BAD_TEXT, BAD_PANEL),
        Tone::Quiet => (TEXT_MUTED, SURFACE_RAISED),
    };
    sized(div(), META)
        .flex()
        .flex_none()
        .items_center()
        .max_w_full()
        .h(px(SIZE_PILL))
        .px(px(8.0))
        .rounded(px(SIZE_PILL / 2.0))
        .bg(c(bg))
        .text_color(c(fg))
        .gap(px(6.0))
        .when(dotted, |d| d.child(dot(tone)))
        .child(div().min_w_0().truncate().child(words.into()))
}

/// A message box: an icon, a sentence in SemiBold and the rest, and perhaps a button.
pub struct Notice {
    tone: Tone,
    lead: SharedString,
    rest: SharedString,
    action: Option<AnyElement>,
}

impl Notice {
    pub fn new(tone: Tone, lead: impl Into<SharedString>, rest: impl Into<SharedString>) -> Self {
        Self {
            tone,
            lead: lead.into(),
            rest: rest.into(),
            action: None,
        }
    }

    /// The amber box, for what must not go wrong.
    pub fn warning(lead: impl Into<SharedString>, rest: impl Into<SharedString>) -> Self {
        Self::new(Tone::Warn, lead, rest)
    }

    pub fn action(mut self, button: impl IntoElement) -> Self {
        self.action = Some(button.into_any_element());
        self
    }

    pub fn draw(self, id: impl Into<SharedString>) -> Stateful<Div> {
        let (icon, tint, words, bg, edge) = match self.tone {
            Tone::Good => (Icon::Tick, GOOD_SOLID, TEXT_BODY, GOOD_PANEL, GOOD_OUTLINE),
            Tone::Warn => (Icon::Warning, WARN_SOLID, WARN_BODY, WARN_PANEL, WARN_OUTLINE),
            Tone::Bad => (Icon::Warning, BAD_TEXT, TEXT_BODY, BAD_PANEL, BAD_OUTLINE),
            Tone::Quiet => (Icon::Warning, TEXT_MUTED, TEXT_BODY, SURFACE_WELL, LINE_RULE),
        };
        let spoken = format!("{} {}", self.lead, self.rest);
        sized(div(), BODY)
            .id(gpui::ElementId::Name(id.into()))
            .role(if self.tone == Tone::Good {
                Role::Status
            } else {
                Role::Alert
            })
            .aria_label(SharedString::from(spoken.trim_end().to_string()))
            .flex()
            .map(|d| {
                if self.action.is_some() {
                    d.items_center()
                } else {
                    d.items_start()
                }
            })
            .gap(px(10.0))
            .px(px(12.0))
            .py(px(9.0))
            .rounded(px(RADIUS_CARD))
            .bg(c(bg))
            .border_1()
            .border_color(c(edge))
            .text_color(c(words))
            .child(icon.draw(c(tint)).when(self.action.is_none(), |i| i.mt(px(2.0))))
            .child(div().flex_1().min_w_0().child(text::lead(&self.lead, &self.rest)))
            .children(self.action.map(|a| div().flex_none().child(a)))
    }
}

/// A progress bar, from 0 to 1. `label` says what of.
pub fn progress(id: impl Into<SharedString>, label: impl Into<SharedString>, done: f32) -> Stateful<Div> {
    let done = done.clamp(0.0, 1.0);
    let r = px(SIZE_PROGRESS / 2.0);
    div()
        .id(gpui::ElementId::Name(id.into()))
        .role(Role::ProgressIndicator)
        .aria_label(label.into())
        .aria_numeric_value(f64::from((done * 100.0).round()))
        .aria_min_numeric_value(0.0)
        .aria_max_numeric_value(100.0)
        .w_full()
        .h(px(SIZE_PROGRESS))
        .rounded(r)
        .bg(c(SURFACE_WELL))
        .when(done > 0.0, |d| {
            d.child(
                div()
                    .h_full()
                    .w(relative(done))
                    .min_w(px(SIZE_PROGRESS))
                    .rounded(r)
                    .bg(c(MAIN_FILL)),
            )
        })
}

/// Numbered steps under each other, one of them current, counted from 0. The ones before it are done.
pub fn step_rail(id: impl Into<SharedString>, steps: &[&str], now: usize) -> Stateful<Div> {
    let id: SharedString = id.into();
    let rows = steps.iter().enumerate().map(|(i, name)| {
        step(&id, i, name, now, 20.0)
            .text_size(px(BODY.size))
            .line_height(px(BODY.line))
            .gap(px(10.0))
            .h(px(36.0))
    });
    div()
        .id(gpui::ElementId::Name(id.clone()))
        .role(Role::List)
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(rows)
}

/// The same steps in a row, for a window with no room for them beside.
pub fn step_row(id: impl Into<SharedString>, steps: &[&str], now: usize) -> Stateful<Div> {
    let id: SharedString = id.into();
    let mut row = div()
        .id(gpui::ElementId::Name(id.clone()))
        .role(Role::List)
        .flex()
        .items_center()
        .gap(px(8.0));
    for (i, name) in steps.iter().enumerate() {
        if i > 0 {
            row = row.child(div().flex_1().max_w(px(14.0)).h(px(1.0)).bg(c(LINE_EDGE)));
        }
        row = row.child(
            sized(step(&id, i, name, now, 18.0), META)
                .flex_none()
                .gap(px(6.0)),
        );
    }
    row
}

/// One of a list of numbered steps: a circle with its number, or a tick once it is done, and its name.
fn step(id: &SharedString, i: usize, name: &str, now: usize, circle: f32) -> Stateful<Div> {
    let (words, edge, state) = if i < now {
        (TEXT_MUTED, GOOD_SOLID, "done")
    } else if i == now {
        (TEXT_BODY, TEXT_BODY, "current step")
    } else {
        (TEXT_FAINT, LINE_EDGE, "to do")
    };
    let circle = sized(div(), META)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(circle))
        .rounded(px(circle / 2.0))
        .border(px(1.5))
        .border_color(c(edge))
        .map(|d| {
            if i < now {
                d.bg(c(GOOD_SOLID))
                    .child(Icon::Tick.sized(12.0, c(GOOD_ON_SOLID)))
            } else {
                d.child((i + 1).to_string())
            }
        });
    div()
        .id(gpui::ElementId::Name(format!("{id}-{i}").into()))
        .role(Role::ListItem)
        .aria_label(format!("Step {}, {name}, {state}", i + 1))
        .flex()
        .items_center()
        .text_color(c(words))
        .child(circle)
        .child(name.to_string())
}

/// The strip of `steps` parts above or below an update's current step, counted from 0. The words
/// beside it say which step it is.
pub fn step_strip(steps: usize, now: usize) -> Div {
    let part = |colour| {
        div()
            .h(px(SIZE_STEP_STRIP))
            .rounded(px(SIZE_STEP_STRIP / 2.0))
            .bg(c(colour))
    };
    div().flex().gap(px(4.0)).children((0..steps).map(move |i| {
        part(if i < now { GOOD_SOLID } else { SURFACE_RAISED })
            .flex_1()
            // Half filled, so that the last step doesn't read as finished while it is going on.
            .when(i == now, |d| d.child(part(MAIN_FILL).w(relative(0.5))))
    }))
}
