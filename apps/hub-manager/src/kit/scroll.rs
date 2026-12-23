//! A scrolling area whose bar is always drawn when the content is taller than the view. The wheel
//! moves it, and so does Tab when it reaches a control that is out of view; the bar can't be dragged
//! yet.

use gpui::{canvas, div, fill, point, prelude::*, px, size, Bounds, Div, ElementId, SharedString};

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

/// The space kept between a control scrolled into view and the area's edge, with room for its ring.
const MARGIN: f32 = 12.0;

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
pub fn scroll_area<V: View>(view: &mut V, id: impl Into<SharedString>, content: impl IntoElement) -> Div {
    let id: SharedString = id.into();
    let handle = view.kit().scrolls.entry(id.clone()).or_default().clone();
    // Elements are laid out in order, so what a control inside `content` leaves here (see
    // `mark_reached`) is found by the bar, and nothing outside this area can be.
    let (before, after) = (view.kit().reached.clone(), view.kit().reached.clone());
    let area = handle.clone();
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
                    window.paint_quad(fill(at, c(LINE_EDGE)).corner_radii(px(SIZE_SCROLL_THUMB / 2.0)));
                },
            )
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(px(SIZE_SCROLL_BAR)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_control_out_of_view_is_scrolled_to_and_one_in_view_is_left() {
        assert_eq!(nudge(100.0, 500.0, 200.0, 232.0), 0.0);
        assert_eq!(nudge(100.0, 500.0, 600.0, 632.0), 144.0, "below");
        assert_eq!(nudge(100.0, 500.0, 50.0, 82.0), -62.0, "above");
        assert_eq!(nudge(100.0, 500.0, 480.0, 512.0), 24.0, "half in view");
        assert_eq!(nudge(100.0, 200.0, 150.0, 400.0), 38.0, "too tall: its top");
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
