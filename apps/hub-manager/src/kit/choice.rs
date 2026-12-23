//! Tick boxes and the two- or three-way switch.

use std::rc::Rc;

use gpui::accesskit::{Role, Toggled};
use gpui::{div, prelude::*, px, rgba, Context, Div, Hsla, SharedString, Stateful, Window};

use super::icon::Icon;
use super::text::sized;
use super::tokens::*;
use super::{Action, Control, View};

/// A tick box with its words, as a row that is all clickable. The row reaches 8 px past its place
/// on each side, so the box lines up with the text above it.
pub struct Tick<V: View> {
    id: SharedString,
    label: SharedString,
    spoken: Option<SharedString>,
    on: bool,
    /// Why it can't be changed, for a screen reader. Say it on the screen too.
    locked: Option<SharedString>,
    on_toggle: Option<Action<V>>,
}

impl<V: View> Tick<V> {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, on: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            spoken: None,
            on,
            locked: None,
            on_toggle: None,
        }
    }

    /// What a screen reader says instead of the label, where the same label is on several lists.
    pub fn spoken(mut self, words: impl Into<SharedString>) -> Self {
        self.spoken = Some(words.into());
        self
    }

    pub fn locked(mut self, why: Option<impl Into<SharedString>>) -> Self {
        self.locked = why.map(Into::into);
        self
    }

    pub fn on_toggle(mut self, on: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(on));
        self
    }

    pub fn draw(self, view: &mut V, window: &Window, cx: &mut Context<V>) -> Stateful<Div> {
        let enabled = self.locked.is_none();
        let ctl = Control::new(view, &self.id, enabled, window, cx);
        let lit = ctl.hot || ctl.down;
        // On a hovered row the usual outline would drop under 3:1, so it brightens too.
        let edge = match (self.on, enabled, lit) {
            (_, false, _) => LINE_RULE,
            (true, ..) => MAIN_FILL,
            (false, _, true) => TEXT_MUTED,
            (false, _, false) => LINE_EDGE,
        };
        let fill: Hsla = match (self.on, enabled) {
            (true, true) => c(MAIN_FILL),
            (true, false) => c(SURFACE_RAISED),
            (false, _) => rgba(0).into(),
        };
        let row: Hsla = if ctl.down {
            c(SURFACE_RAISED_HOVER)
        } else if ctl.hot {
            c(SURFACE_RAISED)
        } else {
            rgba(0).into()
        };
        sized(ctl.element(RADIUS_CONTROL, 0.0, self.on_toggle, cx), BODY)
            .role(Role::CheckBox)
            .aria_label(self.spoken.unwrap_or(self.label.clone()))
            .aria_toggled(if self.on { Toggled::True } else { Toggled::False })
            .when_some(self.locked, |d, why| d.aria_description(why))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .h(px(SIZE_CONTROL))
            .px(px(8.0))
            .mx(px(-8.0))
            .bg(row)
            .text_color(c(if enabled { TEXT_BODY } else { TEXT_FAINT }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(SIZE_TICK_BOX))
                    .rounded(px(RADIUS_TICK))
                    .border(px(1.5))
                    .border_color(c(edge))
                    .bg(fill)
                    .when(self.on, |d| {
                        d.child(Icon::Tick.sized(12.0, c(if enabled { MAIN_TEXT } else { TEXT_FAINT })))
                    }),
            )
            .child(div().flex_1().min_w_0().truncate().child(self.label))
    }
}

type Choose<V> = Rc<dyn Fn(&mut V, usize, &mut Window, &mut Context<V>)>;

/// A few options side by side, one of them chosen. They wrap where there isn't room for one row.
pub struct Segmented<V: View> {
    id: SharedString,
    label: SharedString,
    options: Vec<SharedString>,
    chosen: usize,
    on_choose: Option<Choose<V>>,
}

impl<V: View> Segmented<V> {
    /// `label` says what is being chosen, for a screen reader.
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        options: &[&str],
        chosen: usize,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            options: options.iter().map(|o| o.to_string().into()).collect(),
            chosen,
            on_choose: None,
        }
    }

    pub fn on_choose(mut self, on: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static) -> Self {
        self.on_choose = Some(Rc::new(on));
        self
    }

    pub fn draw(self, view: &mut V, window: &Window, cx: &mut Context<V>) -> Stateful<Div> {
        let mut row = div()
            .id(gpui::ElementId::Name(self.id.clone()))
            .role(Role::RadioGroup)
            .aria_label(self.label)
            .flex()
            .flex_none()
            .flex_wrap()
            // As wide as its options, also in a column that stretches its children.
            .self_start()
            .max_w_full()
            .p(px(2.0))
            .rounded(px(RADIUS_CARD))
            .bg(c(SURFACE_WELL))
            .border_1()
            .border_color(c(LINE_RULE));
        for (i, option) in self.options.into_iter().enumerate() {
            let on = i == self.chosen;
            let id: SharedString = format!("{}-{i}", self.id).into();
            let ctl = Control::new(view, &id, true, window, cx);
            let choose = self
                .on_choose
                .clone()
                .map(|f| -> Action<V> { Rc::new(move |view, window, cx| f(view, i, window, cx)) });
            row = row.child(
                sized(ctl.element(RADIUS_CONTROL, 0.0, choose, cx), SMALL)
                    .role(Role::RadioButton)
                    .aria_label(option.clone())
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(SIZE_CONTROL_SMALL))
                    .px(px(12.0))
                    .when(on, |d| d.bg(c(SURFACE_RAISED)))
                    .text_color(c(if on || ctl.hot || ctl.down {
                        TEXT_BODY
                    } else {
                        TEXT_MUTED
                    }))
                    .whitespace_nowrap()
                    .child(option),
            );
        }
        row
    }
}
