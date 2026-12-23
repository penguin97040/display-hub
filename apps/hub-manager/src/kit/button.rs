//! Buttons.

use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::{prelude::*, px, rgba, Context, Div, FontWeight, Hsla, SharedString, Stateful, Window};

use super::icon::Icon;
use super::text::sized;
use super::tokens::*;
use super::{Action, Control, View};

/// Beside a quiet button's words, inside its border.
const QUIET_PAD: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Main,
    Secondary,
    Quiet,
    /// Underlined words that go somewhere, in or after a line of text.
    Link,
    /// Outlined, leading to a dialog that removes something.
    Danger,
    /// Filled, for the last step of removing something.
    DangerFinal,
    Icon,
    Pager,
}

/// A button. Pick a kind, say what it does with [`Button::on_click`], then [`Button::draw`] it.
pub struct Button<V: View> {
    id: SharedString,
    label: SharedString,
    spoken: Option<SharedString>,
    kind: Kind,
    icon: Option<Icon>,
    small: bool,
    flush: bool,
    flush_end: bool,
    enabled: bool,
    on_click: Option<Action<V>>,
}

impl<V: View> Button<V> {
    fn new(kind: Kind, id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            spoken: None,
            kind,
            icon: None,
            small: false,
            flush: false,
            flush_end: false,
            enabled: true,
            on_click: None,
        }
    }

    /// The one main action of a screen, a card or a dialog.
    pub fn main(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self::new(Kind::Main, id, label)
    }

    pub fn secondary(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self::new(Kind::Secondary, id, label)
    }

    /// Text only, such as "Back".
    pub fn quiet(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self::new(Kind::Quiet, id, label)
    }

    /// Underlined words that go somewhere, to sit in a line of small text.
    pub fn link(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self::new(Kind::Link, id, label)
    }

    /// Outlined in red: opens a dialog that asks before removing something.
    pub fn danger(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self::new(Kind::Danger, id, label)
    }

    /// Filled red: the button in that dialog that does it.
    pub fn danger_final(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self::new(Kind::DangerFinal, id, label)
    }

    /// An icon with no words. `label` is what a screen reader says.
    pub fn icon_only(id: impl Into<SharedString>, icon: Icon, label: impl Into<SharedString>) -> Self {
        Self::new(Kind::Icon, id, label).icon(icon)
    }

    /// The small outlined previous and next buttons under a preview.
    pub fn pager(id: impl Into<SharedString>, icon: Icon, label: impl Into<SharedString>) -> Self {
        Self::new(Kind::Pager, id, label).icon(icon)
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// 28 px high instead of 32.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// Moves a quiet button left, so its words start where the text above it does.
    pub fn flush(mut self) -> Self {
        self.flush = true;
        self
    }

    /// The same at the right-hand edge.
    pub fn flush_end(mut self) -> Self {
        self.flush_end = true;
        self
    }

    /// What a screen reader says instead of the label, where a list has the same button on each row.
    pub fn spoken(mut self, words: impl Into<SharedString>) -> Self {
        self.spoken = Some(words.into());
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn on_click(mut self, on: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static) -> Self {
        self.on_click = Some(Rc::new(on));
        self
    }

    pub fn draw(self, view: &mut V, window: &Window, cx: &mut Context<V>) -> Stateful<Div> {
        let ctl = Control::new(view, &self.id, self.enabled, window, cx);
        let (fg, bg, border) = colours(self.kind, &ctl);
        let words = !matches!(self.kind, Kind::Icon | Kind::Pager);
        let height = match (self.kind, self.small) {
            (Kind::Pager, _) => SIZE_PAGER_BUTTON,
            (Kind::Link, _) => SIZE_PILL,
            (_, true) => SIZE_CONTROL_SMALL,
            (_, false) => SIZE_CONTROL,
        };
        let pad = match (self.kind, self.small) {
            (Kind::Quiet, _) => QUIET_PAD,
            (Kind::Link, _) => 0.0,
            (_, true) => 10.0,
            (_, false) => 12.0,
        };
        let strong = matches!(self.kind, Kind::Main | Kind::DangerFinal);
        sized(ctl.element(RADIUS_CONTROL, 1.0, self.on_click, cx), SMALL)
            .role(Role::Button)
            .aria_label(self.spoken.unwrap_or(self.label.clone()))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .h(px(height))
            .map(|d| if words { d.px(px(pad)) } else { d.w(px(height)) })
            .when(self.flush, |d| d.ml(px(-QUIET_PAD - 1.0)))
            .when(self.flush_end, |d| d.mr(px(-QUIET_PAD - 1.0)))
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_color(fg)
            .whitespace_nowrap()
            .when(strong, |d| d.font_weight(FontWeight::SEMIBOLD))
            .children(self.icon.map(|i| i.draw(fg)))
            .when(self.kind == Kind::Link, Styled::underline)
            .when(words, |d| d.child(self.label))
    }
}

/// Text, fill and edge.
fn colours(kind: Kind, ctl: &Control) -> (Hsla, Hsla, Hsla) {
    let none: Hsla = rgba(0).into();
    if !ctl.enabled {
        return match kind {
            Kind::Main | Kind::DangerFinal => (c(TEXT_FAINT), c(SURFACE_RAISED), c(SURFACE_RAISED)),
            Kind::Secondary | Kind::Danger | Kind::Pager => (c(TEXT_FAINT), none, c(LINE_RULE)),
            Kind::Quiet | Kind::Icon | Kind::Link => (c(LINE_EDGE), none, none),
        };
    }
    let pick = |rest: Hsla, hot: u32, down: u32| {
        if ctl.down {
            c(down)
        } else if ctl.hot {
            c(hot)
        } else {
            rest
        }
    };
    let raise = || pick(none, SURFACE_RAISED, SURFACE_RAISED_HOVER);
    match kind {
        Kind::Link => (pick(c(TEXT_BODY), MAIN_HOVER, TEXT_MUTED), none, none),
        Kind::Main => {
            let fill = pick(c(MAIN_FILL), MAIN_HOVER, MAIN_PRESS);
            (c(MAIN_TEXT), fill, fill)
        }
        Kind::DangerFinal => {
            let fill = pick(c(BAD_SOLID), BAD_HOVER, BAD_PRESS);
            (c(BAD_ON_SOLID), fill, fill)
        }
        Kind::Secondary => (c(TEXT_BODY), raise(), c(LINE_EDGE)),
        Kind::Danger => (c(BAD_TEXT), raise(), c(BAD_BUTTON_OUTLINE)),
        Kind::Pager => (pick(c(TEXT_MUTED), TEXT_BODY, TEXT_BODY), raise(), c(LINE_EDGE)),
        Kind::Quiet | Kind::Icon => (pick(c(TEXT_MUTED), TEXT_BODY, TEXT_BODY), raise(), none),
    }
}
