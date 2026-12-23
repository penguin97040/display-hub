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
mod command;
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
    KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle,
    SharedString, Stateful, Window,
};

pub use button::Button;
pub use card::{
    band, card, card_body, card_head, fact, fact_long, fact_mono, fact_under, fact_wide, fact_wide_mono,
    foot, heading, list_row, section_head, AddTile, Tile,
};
pub use choice::{Segmented, Tick};
pub use command::{command_box, copy_box};
pub use dialog::{Dialog, Width};
pub use field::{field_key, TextField};
#[cfg(feature = "dev-gallery")]
pub use menu::open as open_menu;
pub use menu::Menu;
pub use nav::{screen_head, Tab, TopBar};
use scroll::ruled_scroll_area;
pub use scroll::scroll_area;
pub use status::{dot, live_pill, pill, step_strip, Notice, Tone};
#[cfg(feature = "dev-gallery")]
pub use status::{progress, step_rail};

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

    /// The user changed a field's text. `pasted` is what came from the clipboard, if that is where it
    /// came from, so a view can clear a secret from there.
    fn edited(&mut self, _id: Self::Field, _pasted: Option<&str>, _cx: &mut Context<Self>) {}

    /// Text was copied or cut from a field.
    fn copied_from_field(&mut self) {}

    /// Whether the clipboard is this window's to read and change. The gallery's windows leave the person's
    /// alone, which is what a view does until it says otherwise.
    fn may_use_clipboard(&self) -> bool {
        false
    }

    /// Enter in a field.
    fn submit(&mut self, _id: Self::Field, _window: &mut Window, _cx: &mut Context<Self>) {}

    /// Go to a section, counted from 0 in the top bar's order: a click on its tab, or Ctrl and its
    /// number (Command on a Mac). The number can be past the last tab.
    fn section(&mut self, _index: usize, _window: &mut Window, _cx: &mut Context<Self>) {}

    /// Any other key. Not called while a dialog or a menu is open, nor for the Enter or Space that
    /// uses the control with focus.
    fn key_down(&mut self, _e: &KeyDownEvent, _window: &mut Window, _cx: &mut Context<Self>) {}
}

/// The one way to the clipboard, for the fields and the view alike: nothing happens unless
/// [`View::may_use_clipboard`] allows it.
pub mod clipboard {
    use gpui::{App, ClipboardItem};

    pub fn read(allowed: bool, cx: &App) -> Option<String> {
        allowed.then(|| cx.read_from_clipboard()?.text()).flatten()
    }

    pub fn write(allowed: bool, text: String, cx: &App) {
        if allowed {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }
}

/// Where the control that Tab moved to is, in the window.
type Reached = Rc<Cell<Option<Bounds<Pixels>>>>;

/// Whether a control can have focus this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Presence {
    /// Not drawn, or not yet.
    Gone,
    /// Drawn, but turned off: it isn't focusable, so keys sent to it would reach nothing.
    Off,
    On,
}

/// Focus handles by control. A control keeps its handle while it is turned off.
type Handles<H> = HashMap<SharedString, (H, Presence)>;

/// The handle that `is` picks out, if its control can have focus.
fn usable<H: Clone>(handles: &Handles<H>, is: impl Fn(&SharedString, &H) -> bool) -> Option<H> {
    handles
        .iter()
        .find(|(id, (h, at))| *at == Presence::On && is(id, h))
        .map(|(_, (h, _))| h.clone())
}

/// The handle with focus, if its control was drawn turned off.
fn turned_off<H: Clone>(handles: &Handles<H>, focused: impl Fn(&H) -> bool) -> Option<H> {
    handles
        .values()
        .find(|(h, at)| *at == Presence::Off && focused(h))
        .map(|(h, _)| h.clone())
}

/// Ends a frame: drops the handles it didn't draw, and tells whether the one with focus belongs to a
/// control that can't have it any more.
fn end_frame<H>(handles: &mut Handles<H>, focused: impl Fn(&H) -> bool) -> bool {
    let mut lost = false;
    handles.retain(|_, (h, at)| {
        let was = std::mem::replace(at, Presence::Gone);
        lost |= was != Presence::On && focused(h);
        was != Presence::Gone
    });
    lost
}

/// What the parts remember between frames. One per window, held by its view.
pub struct Kit<V: View> {
    focus: Handles<FocusHandle>,
    /// Takes focus when the focused control goes away, so keys still reach the window.
    root: FocusHandle,
    hovered: Option<SharedString>,
    pressed: Option<SharedString>,
    /// Where each field was last drawn, for placing the caret on a click.
    field_bounds: field::Drawn<V::Field>,
    /// The field a pressed mouse button is selecting in, until the button is released.
    dragging: Option<V::Field>,
    /// The scroll bar being dragged.
    thumb: Option<scroll::Drag>,
    /// The control that lost focus only because it was turned off, to have it again if it is turned
    /// on before focus goes anywhere else.
    waiting: Option<FocusHandle>,
    /// A control to give focus to once it is drawn. See [`Kit::focus_on`].
    wanted: Option<SharedString>,
    /// Something to scroll into view when it is next drawn. See [`Kit::show`].
    showing: Option<SharedString>,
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
            waiting: None,
            wanted: None,
            showing: None,
            thumb: None,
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

    /// Scrolls every area back to its top, for a change of section.
    pub fn reset_scroll(&mut self) {
        self.scrolls.clear();
    }

    /// Gives focus to a control, by its id, once the next frame has drawn it: for a field that the same
    /// click makes appear.
    pub fn focus_on(&mut self, id: impl Into<SharedString>) {
        self.wanted = Some(id.into());
    }

    /// Scrolls a field into view once the next frame has drawn it, with what is under it: for a problem
    /// with it that has just been found. Its name is [`field_key`]'s.
    pub fn show(&mut self, field: impl Into<SharedString>) {
        self.showing = Some(field.into());
    }

    /// The control's focus handle. Behind an open dialog it isn't a tab stop.
    fn handle(&mut self, id: &SharedString, enabled: bool, cx: &mut Context<V>) -> FocusHandle {
        let stop = self.dialog.is_none() || self.in_dialog;
        let e = self
            .focus
            .entry(id.clone())
            .or_insert_with(|| (cx.focus_handle(), Presence::Gone));
        e.0 = e.0.clone().tab_stop(stop);
        e.1 = if enabled { Presence::On } else { Presence::Off };
        e.0.clone()
    }

    /// Where a control with this handle says where it is, if Tab has just moved to it. See
    /// [`mark_reached`].
    fn tabbed_to(&self, handle: &FocusHandle, window: &Window) -> Option<Reached> {
        (self.tabbed && handle.is_focused(window)).then(|| self.reached.clone())
    }

    /// Ends the frame for the focus handles. If the control with focus went away or was turned off,
    /// the dialog or the window takes it, and gives it back if it is only off for a while.
    fn prune_focus(&mut self, window: &mut Window, cx: &mut Context<V>) {
        let holder = match &self.dialog {
            Some(d) => d.panel.clone(),
            None => self.root.clone(),
        };
        let off = turned_off(&self.focus, |h| h.is_focused(window));
        let again = self
            .waiting
            .as_ref()
            .and_then(|w| usable(&self.focus, |_, h| h == w));
        let wanted = self
            .wanted
            .take()
            .and_then(|id| usable(&self.focus, |i, _| *i == id));
        let lost = end_frame(&mut self.focus, |h| h.is_focused(window));
        if off.is_some() {
            self.waiting = off;
        } else if !holder.is_focused(window) {
            self.waiting = None;
        } else if let Some(again) = again {
            self.waiting = None;
            // As in `dialog::settle`: a redraw can't be asked for while drawing.
            cx.defer_in(window, move |_, window, cx| {
                window.focus(&again, cx);
                cx.notify();
            });
        }
        if let Some(wanted) = wanted {
            self.waiting = None;
            cx.defer_in(window, move |_, window, cx| {
                window.focus(&wanted, cx);
                cx.notify();
            });
            return;
        }
        if lost || window.focused(cx).is_none() {
            window.focus(&holder, cx);
        }
    }
}

/// A clickable part's state this frame, and the wiring every one shares.
struct Control {
    id: SharedString,
    handle: FocusHandle,
    /// What a mouse press on it gives focus to: itself, unless it is part of something else.
    press_focus: FocusHandle,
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
        let handle = kit.handle(id, enabled, cx);
        #[allow(unused_mut)]
        let mut this = Self {
            id: id.clone(),
            enabled,
            hot: enabled && kit.hovered.as_ref() == Some(id),
            down: enabled && kit.pressed.as_ref() == Some(id),
            ring: enabled && handle.is_focused(window) && window.last_input_was_keyboard(),
            reached: enabled.then(|| kit.tabbed_to(&handle, window)).flatten(),
            press_focus: handle.clone(),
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
        let (enabled, press_focus) = (self.enabled, self.press_focus.clone());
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
            // Any button: GPUI gives focus to what is under the pointer whichever is pressed.
            .on_any_mouse_down(cx.listener(move |view, e: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                if enabled {
                    // Also what a menu or a dialog it opens gives focus back to.
                    window.focus(&press_focus, cx);
                    if e.button == MouseButton::Left {
                        view.kit().pressed = Some(press_id.clone());
                    }
                    cx.notify();
                }
            }))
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

/// `el`, which is what [`Kit::show`] scrolls to when asked for `id`. A text field does this itself.
pub fn shown_as<V: View>(view: &mut V, id: &SharedString, el: Div) -> Div {
    let kit = view.kit();
    if kit.showing.as_ref() != Some(id) {
        return el;
    }
    kit.showing = None;
    el.relative().child(mark_reached(kit.reached.clone()))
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
    let over = dialog.map(|d| {
        view.kit().in_dialog = true;
        let drawn = d.draw(view, window, cx);
        view.kit().in_dialog = false;
        track_pointer(drawn, cx)
    });
    menu::sweep(view, window, cx);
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
        .children(over)
        .child(scroll::follow_drag(cx));
    dialog::settle(view, moved, window, cx);
    view.kit().prune_focus(window, cx);
    view.kit().tabbed = false;
    view.kit().showing = None;
    root
}

/// Follows a drag that began in a field (see [`scroll::follow_drag`] for a scroll bar's), and lets go of
/// a pressed control, wherever the pointer is. The window and the dialog's scrim both need it: the scrim
/// hides the pointer from the window.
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
    if kit.thumb.take().is_some() || kit.pressed.take().is_some() {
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
    /// A dialog is open and has no use for it, or it is used by the control it was pressed on.
    Nowhere,
    View,
}

/// `on_control` is whether a control has focus, rather than the window or a dialog.
fn route(key: &str, m: &Modifiers, menu: bool, dialog: bool, on_control: bool) -> Route {
    let command = if MAC { m.platform } else { m.control };
    match key {
        _ if menu => Route::Menu,
        "tab" if m.shift => Route::PreviousStop,
        "tab" => Route::NextStop,
        "escape" if dialog => Route::CloseDialog,
        _ if dialog => Route::Nowhere,
        "enter" | "space" if on_control && !m.modified() => Route::Nowhere,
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
    let on_control = kit.focus.values().any(|(h, _)| h.is_focused(window));
    let key = e.keystroke.key.as_str();
    match route(key, &e.keystroke.modifiers, menu, dialog, on_control) {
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
        assert_eq!(route("2", &command(), false, false, false), Route::Section(1));
        assert_eq!(route("2", &command(), false, true, false), Route::Nowhere);
        assert_eq!(route("2", &command(), true, false, false), Route::Menu);
        assert_eq!(route("0", &command(), false, false, false), Route::View);
        assert_eq!(route("2", &Modifiers::none(), false, false, false), Route::View);
    }

    #[test]
    fn escape_closes_the_menu_before_the_dialog() {
        let none = Modifiers::none();
        assert_eq!(route("escape", &none, true, true, false), Route::Menu);
        assert_eq!(route("escape", &none, false, true, false), Route::CloseDialog);
        assert_eq!(route("escape", &none, false, false, false), Route::View);
    }

    #[test]
    fn tab_still_moves_inside_a_dialog() {
        assert_eq!(
            route("tab", &Modifiers::none(), false, true, false),
            Route::NextStop
        );
        assert_eq!(
            route("tab", &Modifiers::shift(), false, true, false),
            Route::PreviousStop
        );
    }

    #[test]
    fn enter_and_space_on_a_control_are_only_the_controls() {
        let none = Modifiers::none();
        for key in ["enter", "space"] {
            assert_eq!(route(key, &none, false, false, true), Route::Nowhere, "{key}");
            assert_eq!(route(key, &none, false, false, false), Route::View, "{key}");
            assert_eq!(route(key, &none, true, false, true), Route::Menu, "{key}");
            assert_eq!(route(key, &command(), false, false, true), Route::View, "{key}");
        }
        assert_eq!(route("f5", &none, false, false, true), Route::View);
    }

    fn handles() -> Handles<u8> {
        HashMap::from([
            ("on".into(), (1, Presence::On)),
            ("off".into(), (2, Presence::Off)),
            ("gone".into(), (3, Presence::Gone)),
        ])
    }

    #[test]
    fn focus_is_lost_when_its_control_goes_away_or_is_turned_off() {
        assert!(!end_frame(&mut handles(), |h| *h == 1), "still usable");
        assert!(end_frame(&mut handles(), |h| *h == 2), "turned off");
        assert!(end_frame(&mut handles(), |h| *h == 3), "gone");
        assert!(!end_frame(&mut handles(), |_| false), "focus is elsewhere");
    }

    #[test]
    fn only_a_control_that_is_turned_off_is_waited_for() {
        assert_eq!(turned_off(&handles(), |h| *h == 2), Some(2));
        assert_eq!(turned_off(&handles(), |h| *h == 1), None, "still usable");
        assert_eq!(turned_off(&handles(), |h| *h == 3), None, "gone for good");
    }

    #[test]
    fn a_control_that_is_turned_off_keeps_its_handle_and_one_that_is_gone_does_not() {
        let mut all = handles();
        end_frame(&mut all, |_| false);
        assert_eq!(
            all.get("on"),
            Some(&(1, Presence::Gone)),
            "ready for the next frame"
        );
        assert_eq!(all.get("off"), Some(&(2, Presence::Gone)));
        assert_eq!(all.get("gone"), None);
    }

    #[test]
    fn only_a_usable_control_is_given_focus() {
        for (id, handle) in [("on", Some(1)), ("off", None), ("gone", None), ("never", None)] {
            assert_eq!(usable(&handles(), |i, _| i == id), handle, "{id}");
        }
        assert_eq!(usable(&handles(), |_, h| *h == 1), Some(1));
        assert_eq!(usable(&handles(), |_, h| *h == 2), None);
    }
}
