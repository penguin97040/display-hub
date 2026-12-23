//! The top bar and the row under it.

use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, rgba, Context, Div, Hsla, SharedString, Stateful, Window};

use super::icon::Icon;
use super::status::{dot, Tone};
use super::text::{self, sized};
use super::tokens::*;
use super::{window_padding, Control, View, MAC};

/// One section in the top bar.
pub struct Tab {
    label: SharedString,
    icon: Option<Icon>,
    /// A status dot, and what it means, for a screen reader.
    state: Option<(Tone, SharedString)>,
}

impl Tab {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            state: None,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn state(mut self, tone: Tone, meaning: impl Into<SharedString>) -> Self {
        self.state = Some((tone, meaning.into()));
        self
    }
}

/// The app's mark, then the sections. The last one (Settings) sits at the right. A click calls
/// [`View::section`] with the section's place in the list.
pub struct TopBar {
    pub tabs: Vec<Tab>,
    pub current: usize,
    /// What is being done now, beside the last tab.
    pub working: Option<SharedString>,
}

impl TopBar {
    pub fn draw<V: View>(self, view: &mut V, window: &Window, cx: &mut Context<V>) -> Stateful<Div> {
        let last = self.tabs.len().saturating_sub(1);
        let mut row = div()
            .id("top-bar")
            .role(Role::TabList)
            .aria_label("Sections")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .h(px(SIZE_TOP_BAR))
            .px(px(SPACE_WINDOW_NARROW))
            .border_b_1()
            .border_color(c(LINE_RULE))
            .child(mark());
        let none = self.tabs.is_empty();
        // A status, not one more section: small and faint, with a dot before it and a line after it.
        let working = self.working.map(|words| {
            div()
                .id("working")
                .role(Role::Status)
                .aria_label(words.clone())
                .flex()
                .items_center()
                .gap(px(8.0))
                .min_w_0()
                .child(dot(Tone::Quiet))
                .child(text::meta(format!("{words}…")).min_w_0().truncate())
                .when(!none, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .mx(px(8.0))
                            .w(px(1.0))
                            .h(px(16.0))
                            .bg(c(LINE_EDGE)),
                    )
                })
        });
        let mut end = Some(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .justify_end()
                .children(working),
        );
        for (i, tab) in self.tabs.into_iter().enumerate() {
            if i == last && i > 0 {
                row = row.children(end.take());
            }
            row = row.child(draw_tab(tab, i, i == self.current, view, window, cx));
        }
        row.when(none, |row| row.children(end))
    }
}

fn draw_tab<V: View>(
    tab: Tab,
    index: usize,
    on: bool,
    view: &mut V,
    window: &Window,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let id: SharedString = format!("tab-{index}").into();
    let ctl = Control::new(view, &id, true, window, cx);
    let fg = c(if on || ctl.hot || ctl.down {
        TEXT_BODY
    } else {
        TEXT_MUTED
    });
    let bg: Hsla = if on { c(SURFACE_RAISED) } else { rgba(0).into() };
    let go = Rc::new(move |view: &mut V, window: &mut Window, cx: &mut Context<V>| {
        view.section(index, window, cx);
    });
    sized(ctl.element(RADIUS_CONTROL, 0.0, Some(go), cx), BODY)
        .role(Role::Tab)
        .aria_label(tab.label.clone())
        .aria_selected(on)
        .aria_keyshortcuts(shortcut(index))
        .when_some(tab.state.as_ref().map(|s| s.1.clone()), |d, meaning| {
            d.aria_description(meaning)
        })
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .h(px(SIZE_CONTROL))
        .px(px(12.0))
        .bg(bg)
        .text_color(fg)
        .children(tab.icon.map(|i| i.draw(fg)))
        .child(tab.label)
        .children(tab.state.map(|(tone, _)| dot(tone)))
}

/// The keys that go to a section, counted from 0, as assistive technology names them.
fn shortcut(index: usize) -> SharedString {
    format!("{}+{}", if MAC { "Meta" } else { "Control" }, index + 1).into()
}

/// A small display with one bar on its screen.
fn mark() -> Div {
    div()
        .relative()
        .flex_none()
        .ml(px(4.5))
        .mr(px(12.5))
        .w(px(19.0))
        .h(px(23.0))
        .rounded(px(6.5))
        .border(px(1.5))
        .border_color(c(TEXT_BODY))
        .bg(c(DISPLAY_SCREEN))
        .child(
            div()
                .absolute()
                .left(px(4.0))
                .right(px(4.0))
                .bottom(px(4.0))
                .h(px(2.0))
                .rounded(px(1.0))
                .bg(c(GOOD_SOLID)),
        )
}

/// The row under the top bar: the screen's title and a few words. Add its main button as a child:
/// it lands at the right.
pub fn screen_head(title: impl Into<SharedString>, note: impl Into<SharedString>, window: &Window) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.0))
        .min_h(px(60.0))
        .pt(px(16.0))
        .pb(px(12.0))
        .px(px(window_padding(window)))
        .child(text::title(title).flex_none())
        .child(text::muted(note).flex_1().min_w_0().truncate())
}
