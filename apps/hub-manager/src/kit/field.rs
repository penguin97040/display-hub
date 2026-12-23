//! The text field: a label, the box, and a hint or an error under it. The editing itself is
//! [`crate::field::Field`]'s.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::{
    canvas, div, fill, font, point, prelude::*, px, size, App, Bounds, Context, CursorStyle, Div, ElementId,
    FocusHandle, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, ShapedLine, SharedString, Stateful,
    TextRun, Window,
};

use super::text::{self, sized};
use super::tokens::*;
use super::{clipboard, Control, View, MAC};
use crate::field::Field;

/// A labelled one-line text field for one of the view's [`Field`]s. A secret one gets a Show and
/// Hide button by itself.
pub struct TextField<V: View> {
    id: V::Field,
    label: SharedString,
    hint: SharedString,
    placeholder: SharedString,
    error: Option<SharedString>,
    mono: bool,
    enabled: bool,
}

/// The control id of a field, such as for [`Dialog::start_on`](super::Dialog::start_on).
pub fn field_key<V: View>(id: V::Field) -> SharedString {
    format!("field-{id:?}").into()
}

impl<V: View> TextField<V> {
    pub fn new(id: V::Field, label: impl Into<SharedString>) -> Self {
        Self {
            id,
            label: label.into(),
            hint: SharedString::default(),
            placeholder: SharedString::default(),
            error: None,
            mono: false,
            enabled: true,
        }
    }

    /// Turned off, it can be read but not typed in, such as while what it says is being sent.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = text.into();
        self
    }

    /// What is wrong with the text, shown in place of the hint.
    pub fn error(mut self, error: Option<impl Into<SharedString>>) -> Self {
        self.error = error.map(Into::into);
        self
    }

    /// Geist Mono, for a code or a command.
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    pub fn draw(self, view: &mut V, window: &Window, cx: &mut Context<V>) -> Div {
        let Some(f) = view.field_mut(self.id).cloned() else {
            return div();
        };
        let key = field_key::<V>(self.id);
        let under = match &self.error {
            Some(e) => Some(
                sized(div(), META)
                    .text_color(c(BAD_TEXT))
                    .child(e.clone())
                    .into_any_element(),
            ),
            None if self.hint.is_empty() => None,
            None => Some(text::meta(self.hint.clone()).into_any_element()),
        };
        let field = div()
            .flex()
            .flex_col()
            .min_w_0()
            .w_full()
            .gap(px(6.0))
            .child(text::small(self.label.clone()))
            .child(self.input(f, view, window, cx))
            .children(under);
        super::shown_as(view, &key, field)
    }

    fn input(self, f: Field, view: &mut V, window: &Window, cx: &mut Context<V>) -> Stateful<Div> {
        let id = self.id;
        let key = field_key::<V>(id);
        let enabled = self.enabled;
        let handle = view.kit().handle(&key, enabled, cx);
        #[allow(unused_mut)]
        let mut focused = handle.is_focused(window);
        #[cfg(feature = "dev-gallery")]
        {
            focused |= view.kit().is_pinned(&key, super::Pin::Focused);
        }
        let bounds = view.kit().field_bounds.clone();
        let reached = view.kit().tabbed_to(&handle, window);
        let reveal = (f.secret && enabled).then(|| self.reveal(f.revealed, &handle, view, window, cx));
        let about = self.error.clone().unwrap_or(self.hint.clone());
        let (click, own) = (handle.clone(), handle.clone());
        let face = Face {
            mono: self.mono,
            shown: f.shown().into(),
            placeholder: self.placeholder.clone(),
            faint: !enabled,
        };
        div()
            .id(ElementId::Name(key))
            .role(Role::TextInput)
            .aria_label(self.label.clone())
            .when(!f.masked(), |d| d.aria_value(SharedString::from(f.text.clone())))
            .when(!about.is_empty(), |d| d.aria_description(about))
            .when(enabled, |d| d.track_focus(&handle))
            .relative()
            .flex()
            .items_center()
            .w_full()
            .h(px(SIZE_CONTROL))
            .pl(px(10.0))
            .pr(px(if reveal.is_some() { 4.0 } else { 10.0 }))
            .gap(px(8.0))
            .rounded(px(RADIUS_CONTROL))
            .border_1()
            .border_color(c(match (&self.error, enabled) {
                (Some(_), _) => BAD_TEXT,
                (None, true) => LINE_EDGE,
                (None, false) => LINE_RULE,
            }))
            .bg(c(SURFACE_WELL))
            .when(enabled, |d| {
                d.cursor(CursorStyle::IBeam).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, e: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        window.focus(&click, cx);
                        press(view, id, e, window);
                        cx.notify();
                    }),
                )
            })
            .on_key_down(cx.listener(move |view, e: &KeyDownEvent, window, cx| {
                // Keys pressed on the Show button come through here too, and aren't typing.
                if enabled && own.is_focused(window) {
                    type_key(view, id, e, window, cx);
                }
            }))
            // A text field shows its ring however it was reached: it's where typing goes.
            .when(focused, |d| d.child(super::ring(RADIUS_CONTROL, 1.0)))
            .child(line(f, face, focused, id, bounds))
            .children(reached.map(super::mark_reached))
            .children(reveal)
    }

    /// The Show and Hide button, inside the box of the field that `field` is the focus handle of.
    fn reveal(
        &self,
        shown: bool,
        field: &FocusHandle,
        view: &mut V,
        window: &Window,
        cx: &mut Context<V>,
    ) -> Stateful<Div> {
        let id = self.id;
        let word = if shown { "Hide" } else { "Show" };
        let key: SharedString = format!("reveal-{id:?}").into();
        let mut ctl = Control::new(view, &key, true, window, cx);
        // Someone who clicks it to check what they typed goes on typing.
        ctl.press_focus = field.clone();
        let toggle = Rc::new(move |view: &mut V, _: &mut Window, _: &mut Context<V>| {
            if let Some(f) = view.field_mut(id) {
                f.revealed = !f.revealed;
            }
        });
        sized(ctl.element(RADIUS_TICK, 0.0, Some(toggle), cx), META)
            .role(Role::Button)
            .aria_label(format!("{word} {}", self.label))
            .flex()
            .flex_none()
            .items_center()
            .h(px(22.0))
            .px(px(6.0))
            .text_color(c(if ctl.hot || ctl.down {
                TEXT_BODY
            } else {
                TEXT_MUTED
            }))
            .child(word)
    }
}

/// A mouse press in a field: places the caret, or selects a word or everything.
fn press<V: View>(view: &mut V, id: V::Field, e: &MouseDownEvent, window: &Window) {
    let at = offset_at(view, id, e.position.x, window).unwrap_or(0);
    if let Some(f) = view.field_mut(id) {
        match e.click_count {
            0 | 1 => f.begin_drag(at, e.modifiers.shift),
            2 => f.select_word(at),
            _ => f.select_all(),
        }
    }
    // Only a single click starts a drag: a double or triple click keeps its word or whole
    // selection however the pointer moves before the button is let go.
    view.kit().dragging = (e.click_count == 1).then_some(id);
}

fn type_key<V: View>(view: &mut V, id: V::Field, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<V>) {
    let key = e.keystroke.key.as_str();
    // The window's keys, not the field's (`kit::route` and the view's own).
    if matches!(key, "tab" | "escape" | "f5") {
        return;
    }
    if key == "enter" {
        cx.stop_propagation();
        view.submit(id, window, cx);
        cx.notify();
        return;
    }
    let m = e.keystroke.modifiers;
    let command = if MAC { m.platform } else { m.control };
    let word = if MAC { m.alt } else { m.control };
    let mut pasted = None;
    let mut copied_out = false;
    let allowed = view.may_use_clipboard();
    let edit = {
        let Some(f) = view.field_mut(id) else { return };
        let mut clipboard = |copied: Option<String>| match copied {
            Some(t) => {
                clipboard::write(allowed, t, cx);
                copied_out = true;
                None
            }
            None => {
                let t = clipboard::read(allowed, cx);
                pasted = t.clone();
                t
            }
        };
        f.key(
            key,
            m.shift,
            word,
            command,
            e.keystroke.key_char.as_deref(),
            &mut clipboard,
        )
    };
    if copied_out {
        view.copied_from_field();
    }
    if edit.changed {
        view.edited(id, pasted.as_deref(), cx);
    }
    if edit.handled {
        cx.stop_propagation();
    }
    cx.notify();
}

// ---- drawing the text ---------------------------------------------------------------------------

/// What a field's box shows, apart from the caret and selection.
struct Face {
    mono: bool,
    shown: SharedString,
    placeholder: SharedString,
    /// The field is turned off.
    faint: bool,
}

fn shape(
    text: &SharedString,
    mono: bool,
    colour: Hsla,
    sel: Option<(usize, usize)>,
    window: &Window,
) -> ShapedLine {
    let face = font(if mono { FONT_MONO } else { FONT_BODY });
    let run = |len: usize, colour: Hsla| TextRun {
        len,
        font: face.clone(),
        color: colour,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let runs: Vec<TextRun> = match sel {
        Some((a, b)) if a < b => [(a, colour), (b - a, c(MAIN_TEXT)), (text.len() - b, colour)]
            .into_iter()
            .filter(|r| r.0 > 0)
            .map(|(len, colour)| run(len, colour))
            .collect(),
        _ => vec![run(text.len(), colour)],
    };
    window
        .text_system()
        .shape_line(text.clone(), px(BODY.size), &runs, None)
}

/// How far to scroll a line in a box this wide, from how far it was: only as far as brings the caret into
/// the box, so the text stays still under a pointer that is placing the caret or selecting.
fn scrolled(was: f32, caret_x: f32, line: f32, width: f32) -> f32 {
    // Room for the caret itself, after the last letter.
    let room = (width - 2.0).max(0.0);
    let most = (line - room).max(0.0);
    was.clamp((caret_x - room).max(0.0), caret_x.max(0.0))
        .min(most.max(caret_x - room))
}

/// The text offset in a field under a window x position, allowing for the field's scroll. A
/// position outside the field clamps to its start or end.
pub(super) fn offset_at<V: View>(view: &mut V, id: V::Field, x: Pixels, window: &Window) -> Option<usize> {
    let (bounds, mono, scroll) = *view.kit().field_bounds.borrow().get(&id)?;
    let f = view.field_mut(id)?;
    let shown: SharedString = f.shown().into();
    if shown.is_empty() {
        return Some(0);
    }
    let line = shape(&shown, mono, c(TEXT_BODY), None, window);
    let x = f32::from(x - bounds.origin.x) + scroll;
    Some(f.text_offset(line.closest_index_for_x(px(x.max(0.0)))))
}

/// Where each field's text was last drawn, whether it is mono, and how far it was scrolled.
pub(super) type Drawn<F> = Rc<RefCell<HashMap<F, (Bounds<Pixels>, bool, f32)>>>;

/// The field's text, selection and a steady caret, scrolled so the caret stays in view. Without focus
/// it shows the text's start.
fn line<F: Copy + Eq + std::hash::Hash + 'static>(
    f: Field,
    face: Face,
    focused: bool,
    id: F,
    drawn: Drawn<F>,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, cx: &mut App| {
            let line_h = px(BODY.line);
            let y = bounds.origin.y + (bounds.size.height - line_h) / 2.0;
            let (a, b) = f.selection();
            let (a, b, caret) = (f.shown_offset(a), f.shown_offset(b), f.shown_offset(f.caret));
            let text = shape(
                &face.shown,
                face.mono,
                c(if face.faint { TEXT_FAINT } else { TEXT_BODY }),
                (focused && a < b).then_some((a, b)),
                window,
            );
            let caret_x = f32::from(text.x_for_index(caret));
            let scroll = if focused {
                let was = drawn.borrow().get(&id).map_or(0.0, |(_, _, scroll)| *scroll);
                scrolled(was, caret_x, f32::from(text.width), f32::from(bounds.size.width))
            } else {
                0.0
            };
            drawn.borrow_mut().insert(id, (bounds, face.mono, scroll));
            let left = bounds.origin.x - px(scroll);
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                if focused && a < b {
                    let (xa, xb) = (text.x_for_index(a), text.x_for_index(b));
                    window.paint_quad(fill(
                        Bounds::new(point(left + xa, y), size(xb - xa, line_h)),
                        c(FOCUS),
                    ));
                }
                let (what, at) = if face.shown.is_empty() {
                    let hint = shape(&face.placeholder, face.mono, c(TEXT_FAINT), None, window);
                    (hint, bounds.origin.x)
                } else {
                    (text, left)
                };
                // A line that can't be drawn leaves the box empty; there is nothing better to do.
                let _ = what.paint(point(at, y), line_h, gpui::TextAlign::Left, None, window, cx);
                if focused && a == b {
                    window.paint_quad(fill(
                        Bounds::new(point(left + px(caret_x), y), size(px(1.5), line_h)),
                        c(FOCUS),
                    ));
                }
            });
        },
    )
    .flex_1()
    .h_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_line_moves_only_when_the_caret_leaves_the_box() {
        // A line 500 wide in a box 102 wide, so 100 of it shows beside the caret.
        let at = |was, caret| scrolled(was, caret, 500.0, 102.0);
        assert_eq!(at(0.0, 500.0), 400.0, "typing at the end keeps the end in view");
        // A click or a drag anywhere in what shows leaves it there.
        for caret in [400.0, 430.0, 500.0] {
            assert_eq!(at(400.0, caret), 400.0, "{caret}");
        }
        assert_eq!(at(400.0, 390.0), 390.0, "out at the left");
        assert_eq!(at(200.0, 310.0), 210.0, "out at the right");
        assert_eq!(at(400.0, 0.0), 0.0, "to the start");
        // Text that has been taken away leaves no gap after what is left.
        assert_eq!(scrolled(400.0, 300.0, 300.0, 102.0), 200.0);
        assert_eq!(scrolled(400.0, 60.0, 60.0, 102.0), 0.0, "it all fits");
    }
}
