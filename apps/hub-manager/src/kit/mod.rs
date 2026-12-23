//! The app's component kit: the parts every screen is built from, drawn with the design tokens.
//!
//! A window's view implements [`View`] and holds a [`Kit`], which remembers what the parts need
//! between frames (hover, focus, scrolling, an open menu or dialog). Its `render` returns
//! [`screen`], which draws the window's content and, over it, the open dialog if there is one:
//!
//! ```ignore
//! fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
//!     let dialog = self.removing.then(|| Dialog::new("remove", "Remove Kitchen?") /* ... */);
//!     kit::screen(self, dialog, window, cx, |this, window, cx| this.displays(window, cx))
//! }
//! ```
//!
//! Handing [`screen`] a dialog is all a view does to have one: nothing behind it can be clicked or
//! reached with Tab, Escape closes it, the section shortcuts stop, and focus goes in and comes back.
//!
//! Three GPUI limits shape the code. Rounded corners don't clip children, so every fill inside a
//! rounded box carries its own radius. Hover styles don't reach the colour of text already laid
//! out, so colours are chosen at render from [`Kit`]'s state. And an animation redraws the whole
//! view, so nothing here moves by itself.

mod button;
mod card;
mod choice;
mod dialog;
mod field;
pub mod icon;
mod menu;
mod nav;
pub mod preview;
mod scroll;
mod status;
pub mod text;
pub mod tokens;

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt::Debug;
use std::hash::Hash;
use std::rc::Rc;

use gpui::{
    canvas, div, point, prelude::*, px, AnyElement, Bounds, BoxShadow, Context, Div, ElementId, FocusHandle,
    KeyDownEvent, Modifiers, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, SharedString,
    Stateful, Window,
};

pub use button::Button;
pub use card::{band, card, card_body, card_head, heading, AddTile};
pub use choice::{Segmented, Tick};
pub use dialog::{Dialog, Width};
pub use field::{field_key, TextField};
pub use menu::{open as open_menu, Menu};
pub use nav::{screen_head, Tab, TopBar};
pub use scroll::scroll_area;
pub use status::{dot, pill, progress, step_rail, step_strip, Notice, Tone};

use crate::field::Field;
use tokens::*;

/// What a control does when it's used.
pub type Action<V> = Rc<dyn Fn(&mut V, &mut Window, &mut Context<V>)>;

/// A window's view that draws itself with the kit.
pub trait View: Render + Sized {
    /// Names the view's text fields.
    type Field: Copy + Eq + Hash + Debug + 'static;

    fn kit(&mut self) -> &mut Kit<Self>;

    /// The text a field edits, or `None` once its form is gone.
    fn field_mut(&mut self, id: Self::Field) -> Option<&mut Field>;

    /// The user changed a field's text. `pasted` is true when it came from the clipboard, so a view
    /// can clear a secret from there.
    fn edited(&mut self, _id: Self::Field, _pasted: bool, _cx: &mut Context<Self>) {}

    /// Enter in a field.
    fn submit(&mut self, _id: Self::Field, _window: &mut Window, _cx: &mut Context<Self>) {}

    /// Go to a section, counted from 0 in the top bar's order: a click on its tab, or Ctrl and its
    /// number (Command on a Mac). The number can be past the last tab.
    fn section(&mut self, _index: usize, _window: &mut Window, _cx: &mut Context<Self>) {}

    /// Any other key. Not called while a dialog or a menu is open.
    fn key_down(&mut self, _e: &KeyDownEvent, _window: &mut Window, _cx: &mut Context<Self>) {}
}

/// Where the control that Tab moved to is, in the window.
type Reached = Rc<Cell<Option<Bounds<Pixels>>>>;

/// What the parts remember between frames. One per window, held by its view.
pub struct Kit<V: View> {
    /// Focus handles by control, and whether this frame drew them.
    focus: HashMap<SharedString, (FocusHandle, bool)>,
    /// Takes focus when the focused control goes away, so keys still reach the window.
    root: FocusHandle,
    hovered: Option<SharedString>,
    pressed: Option<SharedString>,
    /// Where each field was last drawn, for placing the caret on a click.
    field_bounds: field::Drawn<V::Field>,
    /// The field a pressed mouse button is selecting in, until the button is released.
    dragging: Option<V::Field>,
    scrolls: HashMap<SharedString, ScrollHandle>,
    /// Focus has just moved by keyboard, so whatever has it may need scrolling into view.
    tabbed: bool,
    /// Where that control turned out to be, for the scroll area round it.
    reached: Reached,
    dialog: Option<dialog::Open<V>>,
    /// True while the open dialog's own content is being drawn.
    in_dialog: bool,
    menu: Option<menu::Open<V>>,
    /// Where each "…" button was last drawn, to tell whether its menu fits under it.
    menu_buttons: menu::Buttons,
    #[cfg(feature = "dev-gallery")]
    pinned: HashMap<SharedString, Pin>,
}

/// A state to draw a control in whatever the pointer and keyboard are doing, for pictures.
#[cfg(feature = "dev-gallery")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pin {
    Hovered,
    Pressed,
    Focused,
}

impl<V: View> Kit<V> {
    pub fn new(cx: &mut Context<V>) -> Self {
        Self {
            focus: HashMap::new(),
            root: cx.focus_handle(),
            hovered: None,
            pressed: None,
            field_bounds: Rc::default(),
            dragging: None,
            scrolls: HashMap::new(),
            tabbed: false,
            reached: Rc::default(),
            dialog: None,
            in_dialog: false,
            menu: None,
            menu_buttons: Rc::default(),
            #[cfg(feature = "dev-gallery")]
            pinned: HashMap::new(),
        }
    }

    #[cfg(feature = "dev-gallery")]
    pub fn pin(&mut self, id: impl Into<SharedString>, state: Pin) {
        self.pinned.insert(id.into(), state);
    }

    #[cfg(feature = "dev-gallery")]
    fn is_pinned(&self, id: &SharedString, state: Pin) -> bool {
        self.pinned.get(id) == Some(&state)
    }

    pub fn dialog_open(&self) -> bool {
        self.dialog.is_some()
    }

    /// Scrolls every area back to its top, for a change of section.
    pub fn reset_scroll(&mut self) {
        self.scrolls.clear();
    }

    /// The control's focus handle. Behind an open dialog it isn't a tab stop.
    fn handle(&mut self, id: &SharedString, cx: &mut Context<V>) -> FocusHandle {
        let stop = self.dialog.is_none() || self.in_dialog;
        let e = self
            .focus
            .entry(id.clone())
            .or_insert_with(|| (cx.focus_handle(), false));
        e.0 = e.0.clone().tab_stop(stop);
        e.1 = true;
        e.0.clone()
    }

    /// Where a control with this handle says where it is, if Tab has just moved to it. See
    /// [`mark_reached`].
    fn tabbed_to(&self, handle: &FocusHandle, window: &Window) -> Option<Reached> {
        (self.tabbed && handle.is_focused(window)).then(|| self.reached.clone())
    }

    /// Drops handles this frame didn't draw. If one had focus, the dialog or the window takes it.
    fn prune_focus(&mut self, window: &mut Window, cx: &mut Context<V>) {
        let mut lost = false;
        self.focus.retain(|_, (h, drawn)| {
            let keep = std::mem::replace(drawn, false);
            lost |= !keep && h.is_focused(window);
            keep
        });
        if lost || window.focused(cx).is_none() {
            let to = match &self.dialog {
                Some(d) => d.panel.clone(),
                None => self.root.clone(),
            };
            window.focus(&to, cx);
        }
    }
}

/// A clickable part's state this frame, and the wiring every one shares.
struct Control {
    id: SharedString,
    handle: FocusHandle,
    enabled: bool,
    hot: bool,
    down: bool,
    ring: bool,
    /// See [`mark_reached`].
    reached: Option<Reached>,
}

impl Control {
    fn new<V: View>(
        view: &mut V,
        id: &SharedString,
        enabled: bool,
        window: &Window,
        cx: &mut Context<V>,
    ) -> Self {
        let kit = view.kit();
        let handle = kit.handle(id, cx);
        #[allow(unused_mut)]
        let mut this = Self {
            id: id.clone(),
            enabled,
            hot: enabled && kit.hovered.as_ref() == Some(id),
            down: enabled && kit.pressed.as_ref() == Some(id),
            ring: enabled && handle.is_focused(window) && window.last_input_was_keyboard(),
            reached: kit.tabbed_to(&handle, window),
            handle,
        };
        #[cfg(feature = "dev-gallery")]
        if enabled {
            this.hot |= kit.is_pinned(id, Pin::Hovered);
            this.down |= kit.is_pinned(id, Pin::Pressed);
            this.ring |= kit.is_pinned(id, Pin::Focused);
        }
        this
    }

    /// The element: hover, press, focus and its ring, and `on` when clicked or when Enter or Space is
    /// pressed on it. `radius` and `border` are the element's own, which the ring goes round.
    fn element<V: View>(
        &self,
        radius: f32,
        border: f32,
        on: Option<Action<V>>,
        cx: &mut Context<V>,
    ) -> Stateful<Div> {
        let (hover_id, press_id) = (self.id.clone(), self.id.clone());
        let (enabled, handle) = (self.enabled, self.handle.clone());
        div()
            .id(ElementId::Name(self.id.clone()))
            .relative()
            .rounded(px(radius))
            .on_hover(cx.listener(move |view, over: &bool, _, cx| {
                let kit = view.kit();
                if *over {
                    kit.hovered = Some(hover_id.clone());
                } else if kit.hovered.as_ref() == Some(&hover_id) {
                    kit.hovered = None;
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, window, cx| {
                    cx.stop_propagation();
                    if enabled {
                        // Also what a menu or a dialog it opens gives focus back to.
                        window.focus(&handle, cx);
                        view.kit().pressed = Some(press_id.clone());
                        cx.notify();
                    }
                }),
            )
            .when(!enabled, |d| {
                d.a11y_synthetic_children(|b| b.parent_node().set_disabled())
            })
            // Disabled controls aren't tab stops.
            .when(enabled, |d| d.track_focus(&self.handle).cursor_pointer())
            .when_some(on.filter(|_| enabled), |d, on| {
                d.on_click(cx.listener(move |view, _, window, cx| {
                    on(view, window, cx);
                    cx.notify();
                }))
            })
            .when(self.ring, |d| d.child(ring(radius, border)))
            .children(self.reached.clone().map(mark_reached))
    }
}

/// Notes where the control it is in is drawn, for the scroll area round that. The control must be
/// `relative`.
fn mark_reached(reached: Reached) -> impl IntoElement {
    canvas(move |at, _, _| reached.set(Some(at)), |_, _, _, _| {})
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

/// The focus ring, just outside an element with this radius and border width.
fn ring(radius: f32, border: f32) -> Div {
    let out = SIZE_FOCUS_RING + SIZE_FOCUS_GAP;
    let inset = px(-(out + border));
    div()
        .absolute()
        .top(inset)
        .right(inset)
        .bottom(inset)
        .left(inset)
        .rounded(px(radius + out))
        .border(px(SIZE_FOCUS_RING))
        .border_color(c(FOCUS))
}

/// The shadow under menus and dialogs.
fn shadow(drop: f32, blur: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: c(SURFACE_SHADOW),
        offset: point(px(0.0), px(drop)),
        blur_radius: px(blur),
        spread_radius: px(0.0),
        inset: false,
    }]
}

/// The window is narrow enough that cards stack.
pub fn narrow(window: &Window) -> bool {
    f32::from(window.viewport_size().width) < SIZE_NARROW
}

/// The space between the window's edge and its content.
pub fn window_padding(window: &Window) -> f32 {
    if narrow(window) {
        SPACE_WINDOW_NARROW
    } else {
        SPACE_WINDOW
    }
}

/// The whole window: `body`, with the open dialog over it.
pub fn screen<V: View>(
    view: &mut V,
    dialog: Option<Dialog<V>>,
    window: &mut Window,
    cx: &mut Context<V>,
    body: impl FnOnce(&mut V, &mut Window, &mut Context<V>) -> AnyElement,
) -> Stateful<Div> {
    // Before the body is drawn, so its controls know whether a dialog is over them.
    let moved = dialog::sync(view, dialog.as_ref(), window, cx);
    let body = body(view, window, cx);
    menu::sweep(view, window, cx);
    let over = dialog.map(|d| {
        view.kit().in_dialog = true;
        let drawn = d.draw(view, window, cx);
        view.kit().in_dialog = false;
        track_pointer(drawn, cx)
    });
    let root = div()
        .id("kit-root")
        .track_focus(&view.kit().root)
        .relative()
        .size_full()
        .bg(c(SURFACE_WINDOW))
        .font_family(FONT_BODY)
        .text_size(px(BODY.size))
        .line_height(px(BODY.line))
        .text_color(c(TEXT_BODY))
        .on_key_down(cx.listener(|view, e: &KeyDownEvent, window, cx| key_down(view, e, window, cx)));
    let root = track_pointer(root, cx)
        .child(div().size_full().flex().flex_col().child(body))
        .children(over);
    dialog::settle(view, moved, window, cx);
    view.kit().prune_focus(window, cx);
    view.kit().tabbed = false;
    root
}

/// Follows a drag that began in a field, and lets go of a pressed control, wherever the pointer is.
/// The window and the dialog's scrim both need it: the scrim hides the pointer from the window.
fn track_pointer<V: View>(el: Stateful<Div>, cx: &mut Context<V>) -> Stateful<Div> {
    el.on_mouse_move(cx.listener(|view, e: &MouseMoveEvent, window, cx| {
        let Some(id) = view.kit().dragging else { return };
        if !e.dragging() {
            view.kit().dragging = None;
            return;
        }
        if let Some(at) = field::offset_at(view, id, e.position.x, window) {
            if let Some(f) = view.field_mut(id) {
                f.drag_to(at);
            }
            cx.notify();
        }
    }))
    .on_mouse_up(
        MouseButton::Left,
        cx.listener(|view, _: &MouseUpEvent, _, cx| release(view, cx)),
    )
    .on_mouse_up_out(
        MouseButton::Left,
        cx.listener(|view, _: &MouseUpEvent, _, cx| release(view, cx)),
    )
}

fn release<V: View>(view: &mut V, cx: &mut Context<V>) {
    let kit = view.kit();
    kit.dragging = None;
    if kit.pressed.take().is_some() {
        cx.notify();
    }
}

const MAC: bool = cfg!(target_os = "macos");

/// Where a key goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Menu,
    NextStop,
    PreviousStop,
    CloseDialog,
    Section(usize),
    /// A dialog is open and has no use for it.
    Nowhere,
    View,
}

fn route(key: &str, m: &Modifiers, menu: bool, dialog: bool) -> Route {
    let command = if MAC { m.platform } else { m.control };
    match key {
        _ if menu => Route::Menu,
        "tab" if m.shift => Route::PreviousStop,
        "tab" => Route::NextStop,
        "escape" if dialog => Route::CloseDialog,
        _ if dialog => Route::Nowhere,
        _ if command && !m.shift && !m.alt => match key.parse::<usize>() {
            Ok(n @ 1..=9) => Route::Section(n - 1),
            _ => Route::View,
        },
        _ => Route::View,
    }
}

fn key_down<V: View>(view: &mut V, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<V>) {
    let kit = view.kit();
    kit.tabbed = e.keystroke.key == "tab" && kit.menu.is_none();
    let (menu, dialog) = (kit.menu.is_some(), kit.dialog.is_some());
    let key = e.keystroke.key.as_str();
    match route(key, &e.keystroke.modifiers, menu, dialog) {
        Route::Menu => menu::key_down(view, key, window, cx),
        Route::NextStop => window.focus_next(cx),
        Route::PreviousStop => window.focus_prev(cx),
        Route::CloseDialog => {
            let close = view.kit().dialog.as_ref().and_then(|d| d.on_close.clone());
            if let Some(close) = close {
                close(view, window, cx);
                cx.notify();
            }
        }
        Route::Section(i) => {
            view.section(i, window, cx);
            cx.notify();
        }
        Route::Nowhere => {}
        Route::View => view.key_down(e, window, cx),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command() -> Modifiers {
        if MAC {
            Modifiers::command()
        } else {
            Modifiers::control()
        }
    }

    #[test]
    fn section_shortcuts_stop_while_a_dialog_or_menu_is_open() {
        assert_eq!(route("2", &command(), false, false), Route::Section(1));
        assert_eq!(route("2", &command(), false, true), Route::Nowhere);
        assert_eq!(route("2", &command(), true, false), Route::Menu);
        assert_eq!(route("0", &command(), false, false), Route::View);
        assert_eq!(route("2", &Modifiers::none(), false, false), Route::View);
    }

    #[test]
    fn escape_closes_the_menu_before_the_dialog() {
        let none = Modifiers::none();
        assert_eq!(route("escape", &none, true, true), Route::Menu);
        assert_eq!(route("escape", &none, false, true), Route::CloseDialog);
        assert_eq!(route("escape", &none, false, false), Route::View);
    }

    #[test]
    fn tab_still_moves_inside_a_dialog() {
        assert_eq!(route("tab", &Modifiers::none(), false, true), Route::NextStop);
        assert_eq!(
            route("tab", &Modifiers::shift(), false, true),
            Route::PreviousStop
        );
    }
}
