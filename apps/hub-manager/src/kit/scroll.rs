//! A scrolling area whose bar is always drawn when the content is taller than the view. The wheel
//! moves it; the bar can't be dragged yet.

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

/// `content` in an area that scrolls down when it doesn't fit. Size it as a flex child (`flex_1`
/// to fill, or nothing to be only as tall as its content). The bar is drawn over the right-hand
/// 12 px, so the content's own padding must leave that much there.
pub fn scroll_area<V: View>(view: &mut V, id: impl Into<SharedString>, content: impl IntoElement) -> Div {
    let id: SharedString = id.into();
    let handle = view.kit().scrolls.entry(id.clone()).or_default().clone();
    div()
        .relative()
        .flex()
        .flex_col()
        .min_h_0()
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
                |_, _, _| {},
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
