//! A scrolling area whose bar is always drawn when the content is taller than the view. The wheel
//! moves it, and so do dragging the bar's thumb, a click above or below that, and Tab when it reaches a
//! control that is out of view.

use gpui::{
    canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, size, App, Bounds, Context,
    DispatchPhase, Div, ElementId, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, ScrollHandle,
    SharedString, Window,
};

use super::tokens::*;
use super::View;

/// The thumb's distance down its strip and its length, or `None` when everything fits.
/// `scrolled` runs from 0 to `content - view`.
fn thumb(view: f32, content: f32, scrolled: f32) -> Option<(f32, f32)> {
    // Under half a pixel is a rounding left-over, not something to scroll to.
    if view <= 0.0 || content - view < 0.5 {
        return None;
    }
    let length = (view * view / content).max(SIZE_SCROLL_THUMB_MIN).min(view);
    let share = (scrolled / (content - view)).clamp(0.0, 1.0);
    Some((share * (view - length), length))
}

/// How far to scroll to put the thumb's top at `top` in its strip: [`thumb`] the other way round.
fn scrolled_to(top: f32, view: f32, content: f32) -> f32 {
    let Some((_, length)) = thumb(view, content, 0.0) else {
        return 0.0;
    };
    let room = view - length;
    if room <= 0.0 {
        return 0.0;
    }
    (top / room).clamp(0.0, 1.0) * (content - view)
}

/// What a press at `y` down the strip does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Press {
    /// Takes hold of the thumb, this far below its top.
    Hold(f32),
    /// Scrolls to here: a page up or down, with a little of this one still in view.
    To(f32),
}

fn press(y: f32, view: f32, content: f32, scrolled: f32) -> Option<Press> {
    let (top, length) = thumb(view, content, scrolled)?;
    let page = view * 0.9;
    let most = content - view;
    Some(if y < top {
        Press::To((scrolled - page).max(0.0))
    } else if y > top + length {
        Press::To((scrolled + page).min(most))
    } else {
        Press::Hold(y - top)
    })
}

/// A thumb held by the mouse.
pub(super) struct Drag {
    area: ScrollHandle,
    /// How far below the thumb's top it was pressed.
    held: f32,
}

impl Drag {
    /// The pointer moved to `y`, in the window.
    pub(super) fn to(&self, y: Pixels) {
        let bounds = self.area.bounds();
        let (view, hidden) = measure(&self.area);
        let top = f32::from(y - bounds.top()) - self.held;
        scroll_to(&self.area, scrolled_to(top, view, view + hidden));
    }

    fn is_on(&self, area: &ScrollHandle) -> bool {
        self.area.bounds() == area.bounds()
    }
}

/// How tall an area is, and how much it can scroll.
fn measure(area: &ScrollHandle) -> (f32, f32) {
    (
        f32::from(area.bounds().size.height),
        f32::from(area.max_offset().y),
    )
}

fn scroll_to(area: &ScrollHandle, scrolled: f32) {
    area.set_offset(point(area.offset().x, px(-scrolled)));
}

/// Whether there is something out of view above, and below, in an area that can scroll by `hidden`.
fn beyond(hidden: f32, scrolled: f32) -> (bool, bool) {
    // As for `thumb`, less than half a pixel is a rounding left-over.
    (scrolled >= 0.5, hidden - scrolled >= 0.5)
}

/// How much of the content fades out at an edge that it goes on past: half a line, so that none looks cut
/// through, but a button or a last line that is still in view is not dimmed.
const FADE: f32 = 12.0;

/// As [`scroll_area`], with a hairline across each edge that content goes on past, and the content fading
/// towards it, for one that sits between things that stay put. `behind` is the colour it is on.
pub fn ruled_scroll_area<V: View>(
    view: &mut V,
    id: impl Into<SharedString>,
    content: impl IntoElement,
    behind: u32,
    cx: &mut Context<V>,
) -> Div {
    let id: SharedString = id.into();
    let area = view.kit().scrolls.entry(id.clone()).or_default().clone();
    // Painted after the content is laid out, so the sizes read here are this frame's.
    let rules = canvas(
        |_, _, _| {},
        move |at: Bounds<Pixels>, _, window, _| {
            let (_, hidden) = measure(&area);
            let (above, below) = beyond(hidden, -f32::from(area.offset().y));
            let line = |y| Bounds::new(point(at.left(), y), size(at.size.width, px(1.0)));
            let edges = [
                (above, at.top(), at.top(), 0.0),
                (below, at.bottom() - px(1.0), at.bottom() - px(FADE), 180.0),
            ];
            for (_, y, top, angle) in edges.into_iter().filter(|(on, ..)| *on) {
                // Not over the bar, which is on the right.
                let width = at.size.width - px(SIZE_SCROLL_BAR);
                let faded = Bounds::new(point(at.left(), top), size(width, px(FADE)));
                let behind = c(behind);
                let fade = linear_gradient(
                    angle,
                    linear_color_stop(behind.opacity(0.0), 0.0),
                    linear_color_stop(behind, 1.0),
                );
                window.paint_quad(fill(faded, fade));
                window.paint_quad(fill(line(y), c(LINE_RULE)));
            }
        },
    );
    scroll_area(view, id, content, cx).child(rules.absolute().top_0().left_0().size_full())
}

/// The space kept between a control scrolled into view and the area's edge: its ring clears the fade there.
const MARGIN: f32 = FADE + SIZE_FOCUS_GAP + SIZE_FOCUS_RING;

/// How far down to scroll, from the present position, to bring what lies between `top` and `bottom`
/// into a view between `from` and `to`. The top wins when it can't all be shown.
fn nudge(from: f32, to: f32, top: f32, bottom: f32) -> f32 {
    let (above, below) = (top - MARGIN - from, bottom + MARGIN - to);
    if above < 0.0 {
        above
    } else if below > 0.0 {
        below.min(above)
    } else {
        0.0
    }
}

/// `content` in an area that scrolls down when it doesn't fit. Size it as a flex child (`flex_1`
/// to fill, or nothing to be only as tall as its content). The bar is drawn over the right-hand
/// 12 px, so the content's own padding must leave that much there.
pub fn scroll_area<V: View>(
    view: &mut V,
    id: impl Into<SharedString>,
    content: impl IntoElement,
    cx: &mut Context<V>,
) -> Div {
    let id: SharedString = id.into();
    let handle = view.kit().scrolls.entry(id.clone()).or_default().clone();
    // Elements are laid out in order, so what a control inside `content` leaves here (see
    // `mark_reached`) is found by the bar, and nothing outside this area can be.
    let (before, after) = (view.kit().reached.clone(), view.kit().reached.clone());
    let (area, bar) = (handle.clone(), handle.clone());
    let held = view.kit().thumb.as_ref().is_some_and(|d| d.is_on(&handle));
    div()
        .relative()
        .flex()
        .flex_col()
        .min_h_0()
        .child(
            canvas(move |_, _, _| before.set(None), |_, _, _, _| {})
                .absolute()
                .size_0(),
        )
        .child(
            div()
                .id(ElementId::Name(id))
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&handle)
                .child(content),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .w(px(SIZE_SCROLL_BAR))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, e: &MouseDownEvent, _, cx| {
                        let (tall, hidden) = measure(&bar);
                        let y = f32::from(e.position.y - bar.bounds().top());
                        match press(y, tall, tall + hidden, -f32::from(bar.offset().y)) {
                            // Nothing to scroll, so there is no bar here.
                            None => return,
                            Some(Press::Hold(held)) => {
                                view.kit().thumb = Some(Drag {
                                    area: bar.clone(),
                                    held,
                                });
                            }
                            Some(Press::To(at)) => scroll_to(&bar, at),
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }),
                ),
        )
        .child(
            // Painted after the content is laid out, so the sizes read here are this frame's.
            canvas(
                move |_, window, cx| {
                    let Some(at) = after.take() else { return };
                    let view = area.bounds();
                    let by = nudge(
                        f32::from(view.top()),
                        f32::from(view.bottom()),
                        f32::from(at.top()),
                        f32::from(at.bottom()),
                    );
                    if by != 0.0 {
                        let now = area.offset();
                        let y = (now.y - px(by)).clamp(-area.max_offset().y, px(0.0));
                        area.set_offset(point(now.x, y));
                        // This frame is already laid out where it was.
                        window.defer(cx, |window, _| window.refresh());
                    }
                },
                move |strip: Bounds<gpui::Pixels>, _, window, _| {
                    let view = f32::from(strip.size.height);
                    let hidden = f32::from(handle.max_offset().y);
                    let scrolled = -f32::from(handle.offset().y);
                    let Some((top, length)) = thumb(view, view + hidden, scrolled) else {
                        return;
                    };
                    let inset = (SIZE_SCROLL_BAR - SIZE_SCROLL_THUMB) / 2.0;
                    let at = Bounds::new(
                        strip.origin + point(px(inset), px(top)),
                        size(px(SIZE_SCROLL_THUMB), px(length)),
                    );
                    window.paint_quad(
                        fill(at, c(if held { TEXT_FAINT } else { LINE_EDGE }))
                            .corner_radii(px(SIZE_SCROLL_THUMB / 2.0)),
                    );
                },
            )
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(px(SIZE_SCROLL_BAR)),
        )
}

/// Follows a thumb while it is dragged, wherever the pointer goes: over other controls, and past the
/// edge of the window. An element hears only of moves over itself, so this listens to the window's.
/// Letting go of it is `track_pointer`'s to handle, as for a pressed control.
pub(super) fn follow_drag<V: View>(cx: &mut Context<V>) -> impl IntoElement {
    let entity = cx.entity();
    let listen = move |_, _, window: &mut Window, _: &mut App| {
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            entity.update(cx, |view, cx| {
                let Some(drag) = &view.kit().thumb else { return };
                if e.dragging() {
                    drag.to(e.position.y);
                } else {
                    view.kit().thumb = None;
                }
                cx.notify();
            });
        });
    };
    canvas(|_, _, _| {}, listen).absolute().size_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edge_is_ruled_only_where_there_is_more_past_it() {
        assert_eq!(beyond(0.0, 0.0), (false, false), "it all fits");
        assert_eq!(beyond(80.0, 0.0), (false, true));
        assert_eq!(beyond(80.0, 40.0), (true, true));
        assert_eq!(beyond(80.0, 79.8), (true, false), "at its end, give or take");
    }

    #[test]
    fn a_control_out_of_view_is_scrolled_to_and_one_in_view_is_left() {
        assert_eq!(nudge(100.0, 500.0, 200.0, 232.0), 0.0);
        assert_eq!(nudge(100.0, 500.0, 600.0, 632.0), 148.0, "below");
        assert_eq!(nudge(100.0, 500.0, 50.0, 82.0), -66.0, "above");
        assert_eq!(nudge(100.0, 500.0, 480.0, 512.0), 28.0, "half in view");
        assert_eq!(nudge(100.0, 200.0, 150.0, 400.0), 34.0, "too tall: its top");
    }

    #[test]
    fn no_thumb_when_everything_fits() {
        assert_eq!(thumb(500.0, 500.0, 0.0), None);
        assert_eq!(thumb(500.0, 200.0, 0.0), None);
        assert_eq!(thumb(500.0, 500.3, 0.0), None);
        assert_eq!(thumb(0.0, 200.0, 0.0), None);
    }

    #[test]
    fn the_thumb_shows_how_much_is_in_view_and_where() {
        assert_eq!(thumb(400.0, 800.0, 0.0), Some((0.0, 200.0)));
        assert_eq!(thumb(400.0, 800.0, 200.0), Some((100.0, 200.0)));
        assert_eq!(thumb(400.0, 800.0, 400.0), Some((200.0, 200.0)));
    }

    #[test]
    fn dragging_the_thumb_scrolls_to_where_it_is_drawn() {
        for scrolled in [0.0, 130.0, 400.0] {
            let (top, _) = thumb(400.0, 800.0, scrolled).unwrap();
            assert_eq!(scrolled_to(top, 400.0, 800.0), scrolled);
        }
        assert_eq!(scrolled_to(-50.0, 400.0, 800.0), 0.0, "past the top");
        assert_eq!(scrolled_to(900.0, 400.0, 800.0), 400.0, "past the bottom");
        assert_eq!(scrolled_to(10.0, 400.0, 300.0), 0.0, "nothing to scroll");
        assert_eq!(scrolled_to(5.0, 20.0, 800.0), 0.0, "no room to move");
    }

    #[test]
    fn a_press_holds_the_thumb_or_turns_a_page() {
        // The thumb is from 100 to 300.
        assert_eq!(press(150.0, 400.0, 800.0, 200.0), Some(Press::Hold(50.0)));
        assert_eq!(press(50.0, 400.0, 800.0, 200.0), Some(Press::To(0.0)));
        assert_eq!(press(350.0, 400.0, 800.0, 200.0), Some(Press::To(400.0)));
        assert_eq!(
            press(390.0, 400.0, 4000.0, 0.0),
            Some(Press::To(360.0)),
            "a little of this page stays in view"
        );
        assert_eq!(press(10.0, 400.0, 300.0, 0.0), None);
    }

    #[test]
    fn the_thumb_stays_big_enough_to_see_and_inside_its_strip() {
        let (top, length) = thumb(400.0, 40_000.0, 39_600.0).unwrap();
        assert_eq!(length, SIZE_SCROLL_THUMB_MIN);
        assert_eq!(top + length, 400.0);
        // Scrolled past an end (content that just got shorter).
        assert_eq!(thumb(400.0, 800.0, 900.0), Some((200.0, 200.0)));
        assert_eq!(thumb(400.0, 800.0, -50.0), Some((0.0, 200.0)));
        // A view shorter than the smallest thumb.
        assert_eq!(thumb(20.0, 800.0, 780.0), Some((0.0, 20.0)));
    }
}
