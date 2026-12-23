//! The "…" menu: a button and the list it opens.
//!
//! The list is drawn over everything else, on a clear sheet as large as the window. A press on the
//! sheet closes the menu and does nothing more, so it can't also use what lies under it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::{
    anchored, canvas, deferred, div, point, prelude::*, px, rgba, Anchor, Bounds, Context, Div, ElementId,
    FocusHandle, Hsla, Pixels, SharedString, Stateful, Window,
};

use super::icon::Icon;
use super::text::sized;
use super::tokens::*;
use super::{shadow, Action, Button, View};

enum Entry<V: View> {
    Item {
        label: SharedString,
        danger: bool,
        action: Action<V>,
    },
    Rule,
}

/// The open menu.
pub(super) struct Open<V: View> {
    id: SharedString,
    /// The chosen item, by keyboard or pointer.
    at: Option<usize>,
    actions: Vec<Action<V>>,
    panel: FocusHandle,
    /// What had focus before.
    pub(super) back: Option<FocusHandle>,
    /// Whether this frame drew it.
    drawn: bool,
}

/// Where each "…" button was last drawn.
pub(super) type Buttons = Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>;

/// Between the button and its list.
const GAP: f32 = 2.0;
/// Between the list and the window's edge.
const MARGIN: f32 = 8.0;
const LIST_PAD: f32 = 4.0;
const RULE_SPACE: f32 = 4.0;

/// Whether the list goes above its button: only when it doesn't fit below and does fit above.
/// Pushed up from below instead, it would land under the pointer.
fn goes_above(top: f32, bottom: f32, list: f32, window: f32) -> bool {
    let room = list + GAP + MARGIN;
    window - bottom < room && top >= room
}

/// A "…" button with its menu.
pub struct Menu<V: View> {
    id: SharedString,
    label: SharedString,
    entries: Vec<Entry<V>>,
}

impl<V: View> Menu<V> {
    /// `label` is what a screen reader calls the button, such as "More for Kitchen".
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            entries: Vec::new(),
        }
    }

    fn entry(
        mut self,
        label: impl Into<SharedString>,
        danger: bool,
        on: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        self.entries.push(Entry::Item {
            label: label.into(),
            danger,
            action: Rc::new(on),
        });
        self
    }

    /// End the label with "…" when it opens a dialog.
    pub fn item(
        self,
        label: impl Into<SharedString>,
        on: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        self.entry(label, false, on)
    }

    /// An item that removes something, in red.
    pub fn danger(
        self,
        label: impl Into<SharedString>,
        on: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        self.entry(label, true, on)
    }

    /// A line between items.
    pub fn rule(mut self) -> Self {
        self.entries.push(Entry::Rule);
        self
    }

    pub fn draw(self, view: &mut V, window: &Window, cx: &mut Context<V>) -> Div {
        let id = self.id.clone();
        let is_open = view.kit().menu.as_ref().is_some_and(|m| m.id == id);
        let button = Button::icon_only(self.id.clone(), Icon::More, self.label.clone())
            .on_click(move |view, window, cx| open(view, id.clone(), window, cx))
            .draw(view, window, cx)
            .aria_expanded(is_open);
        let (buttons, key) = (view.kit().menu_buttons.clone(), self.id.clone());
        let last = buttons.borrow().get(&key).copied().unwrap_or_default();
        let place = canvas(
            move |bounds, window, cx| {
                let before = buttons.borrow_mut().insert(key, bounds);
                // The list was placed by where the button was last time, so place it again if
                // the button has moved, as when the window changes size.
                if is_open && before != Some(bounds) {
                    window.defer(cx, |window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        );
        let wrap = div()
            .relative()
            .flex_none()
            .child(button)
            .child(place.absolute().top_0().left_0().size_full());
        if !is_open {
            return wrap;
        }
        let sheet = div()
            .id("menu-sheet")
            .w(window.viewport_size().width)
            .h(window.viewport_size().height)
            .occlude()
            .on_any_mouse_down(cx.listener(|view, _, window, cx| {
                cx.stop_propagation();
                close(view, window, cx);
            }));
        let above = goes_above(
            f32::from(last.top()),
            f32::from(last.bottom()),
            self.height(),
            f32::from(window.viewport_size().height),
        );
        let list = self.list(view, cx);
        wrap.child(deferred(anchored().position(point(px(0.0), px(0.0))).child(sheet)).with_priority(1))
            .child(
                // A point at the button's bottom right corner, for the list to hang from, or at its
                // top right one, for the list to stand on.
                div()
                    .absolute()
                    .right_0()
                    .map(|d| {
                        if above {
                            d.top(px(-GAP))
                        } else {
                            d.bottom(px(-GAP))
                        }
                    })
                    .child(
                        deferred(
                            anchored()
                                .anchor(if above {
                                    Anchor::BottomRight
                                } else {
                                    Anchor::TopRight
                                })
                                .snap_to_window_with_margin(px(MARGIN))
                                .child(list),
                        )
                        .with_priority(2),
                    ),
            )
    }

    fn height(&self) -> f32 {
        let entries: f32 = self
            .entries
            .iter()
            .map(|e| match e {
                Entry::Item { .. } => SIZE_CONTROL,
                Entry::Rule => 1.0 + 2.0 * RULE_SPACE,
            })
            .sum();
        entries + 2.0 * (LIST_PAD + 1.0)
    }

    fn list(self, view: &mut V, cx: &mut Context<V>) -> Stateful<Div> {
        let Some(open) = view.kit().menu.as_mut() else {
            return div().id("menu");
        };
        open.drawn = true;
        open.actions = self
            .entries
            .iter()
            .filter_map(|e| match e {
                Entry::Item { action, .. } => Some(action.clone()),
                Entry::Rule => None,
            })
            .collect();
        let at = open.at;
        let mut list = div()
            .id("menu")
            .role(Role::Menu)
            .aria_label(self.label)
            .track_focus(&open.panel)
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(SIZE_MENU))
            .p(px(LIST_PAD))
            .rounded(px(RADIUS_CARD))
            .bg(c(SURFACE_RAISED))
            .border_1()
            .border_color(c(LINE_RAISED))
            .shadow(shadow(12.0, 40.0));
        let mut index = 0;
        for entry in self.entries {
            match entry {
                Entry::Rule => {
                    list = list.child(div().h(px(1.0)).my(px(RULE_SPACE)).bg(c(LINE_RAISED)));
                }
                Entry::Item { label, danger, .. } => {
                    list = list.child(item(index, label, danger, at == Some(index), cx));
                    index += 1;
                }
            }
        }
        list
    }
}

fn item<V: View>(
    index: usize,
    label: SharedString,
    danger: bool,
    chosen: bool,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let none: Hsla = rgba(0).into();
    sized(div(), BODY)
        .id(ElementId::Name(format!("menu-item-{index}").into()))
        .role(Role::MenuItem)
        .aria_label(label.clone())
        .aria_selected(chosen)
        .flex()
        .items_center()
        .h(px(SIZE_CONTROL))
        .px(px(10.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(if chosen { c(SURFACE_RAISED_HOVER) } else { none })
        .text_color(c(if danger { BAD_TEXT } else { TEXT_BODY }))
        .whitespace_nowrap()
        .cursor_pointer()
        .on_hover(cx.listener(move |view, over: &bool, _, cx| {
            if let Some(open) = &mut view.kit().menu {
                if *over {
                    open.at = Some(index);
                } else if open.at == Some(index) {
                    open.at = None;
                }
                cx.notify();
            }
        }))
        .on_click(cx.listener(move |view, _, window, cx| choose(view, index, window, cx)))
        .child(label)
}

/// Opens the menu with this id. The keyboard starts on its first item.
pub fn open<V: View>(view: &mut V, id: SharedString, window: &mut Window, cx: &mut Context<V>) {
    let panel = cx.focus_handle();
    let back = window.focused(cx);
    window.focus(&panel, cx);
    view.kit().menu = Some(Open {
        id,
        at: window.last_input_was_keyboard().then_some(0),
        actions: Vec::new(),
        panel,
        back,
        drawn: false,
    });
    cx.notify();
}

fn close<V: View>(view: &mut V, window: &mut Window, cx: &mut Context<V>) {
    if let Some(back) = view.kit().menu.take().and_then(|open| open.back) {
        window.focus(&back, cx);
    }
    cx.notify();
}

fn choose<V: View>(view: &mut V, index: usize, window: &mut Window, cx: &mut Context<V>) {
    let action = view
        .kit()
        .menu
        .as_ref()
        .and_then(|open| open.actions.get(index).cloned());
    // Closed first, so a dialog the action opens gives focus back to the "…" button.
    close(view, window, cx);
    if let Some(action) = action {
        action(view, window, cx);
    }
}

/// Forgets a menu whose button this frame didn't draw, so it can't hold on to the keyboard. Call it
/// once everything is drawn, the dialog too: the button can be in there.
pub(super) fn sweep<V: View>(view: &mut V, window: &mut Window, cx: &mut Context<V>) {
    match &mut view.kit().menu {
        Some(open) if open.drawn => open.drawn = false,
        Some(_) => close(view, window, cx),
        None => {}
    }
}

/// The item an arrow key moves to, going round at the ends.
fn step(at: Option<usize>, items: usize, down: bool) -> Option<usize> {
    if items == 0 {
        return None;
    }
    Some(match (at, down) {
        (None, true) => 0,
        (None, false) => items - 1,
        (Some(i), true) => (i + 1) % items,
        (Some(i), false) => (i + items - 1) % items,
    })
}

pub(super) fn key_down<V: View>(view: &mut V, key: &str, window: &mut Window, cx: &mut Context<V>) {
    let Some(open) = &mut view.kit().menu else {
        return;
    };
    let items = open.actions.len();
    match key {
        "down" => open.at = step(open.at, items, true),
        "up" => open.at = step(open.at, items, false),
        "home" => open.at = step(None, items, true),
        "end" => open.at = step(None, items, false),
        "enter" | "space" => {
            if let Some(i) = open.at {
                choose(view, i, window, cx);
            }
        }
        "escape" | "tab" => close(view, window, cx),
        _ => {}
    }
    cx.notify();
}

#[cfg(test)]
mod tests {
    use super::{goes_above, step};

    #[test]
    fn a_menu_goes_above_its_button_only_when_it_must() {
        assert!(!goes_above(100.0, 132.0, 150.0, 740.0), "room below");
        assert!(goes_above(480.0, 512.0, 150.0, 520.0), "none below, room above");
        assert!(!goes_above(100.0, 132.0, 150.0, 200.0), "none either way");
    }

    #[test]
    fn arrows_go_round_the_menu() {
        assert_eq!(step(None, 3, true), Some(0));
        assert_eq!(step(None, 3, false), Some(2));
        assert_eq!(step(Some(2), 3, true), Some(0));
        assert_eq!(step(Some(0), 3, false), Some(2));
        assert_eq!(step(None, 0, true), None);
    }
}
