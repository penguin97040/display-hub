//! A display's own screen, drawn at any size.
//!
//! GPUI can't scale a group of elements, so every size here is in the display's own pixels and is
//! multiplied by the scale as it is drawn. The sizes are all in [`at`]. They follow the approved
//! mock-up for now, and are to be tightened to the firmware's exact drawing rules.
//!
//! Text under about 10 px can't be read, so a small preview is a simpler drawing, not a smaller
//! one ([`Detail`]).

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, relative, Div, FontWeight, SharedString, Stateful};

use super::tokens::*;

/// The layout, in the display's own pixels.
mod at {
    pub const WIDTH: f32 = 368.0;
    pub const HEIGHT: f32 = 448.0;
    pub const CORNER: f32 = 40.0;
    /// The rim round the screen, and then the thin line round that.
    pub const RIM: f32 = 5.0;
    pub const RIM_LINE: f32 = 1.5;
    pub const PAD_TOP: f32 = 22.0;
    pub const PAD_SIDE: f32 = 16.0;
    pub const PAD_BOTTOM: f32 = 14.0;

    /// Line height as a share of the text size.
    pub const LINE: f32 = 1.25;
    pub const TITLE: f32 = 26.0;
    pub const TITLE_GAP: f32 = 14.0;
    pub const TEXT: f32 = 20.0;
    pub const SMALL: f32 = 16.0;
    pub const NOTE: f32 = 24.0;
    /// The big number, with its line exactly as tall as the text.
    pub const BIG: f32 = 88.0;
    pub const UNIT: f32 = 38.0;
    pub const UNIT_GAP: f32 = 6.0;
    /// How far the unit is lifted off the bottom of the number's line, so both stand on one
    /// baseline: half the difference in size, times what Geist leaves under its baseline there
    /// (1 + descent - ascent, with 0.295 and 1.005 em).
    pub const UNIT_LIFT: f32 = (BIG - UNIT) / 2.0 * 0.29;
    pub const NUMBER_TOP: f32 = 26.0;
    pub const CAPTION_TOP: f32 = 10.0;

    pub const BAR: f32 = 12.0;
    pub const BAR_LABEL_GAP: f32 = 6.0;
    pub const BAR_DETAIL_GAP: f32 = 5.0;
    pub const BAR_GAP: f32 = 16.0;
    /// A bar at this many percent or more is amber.
    pub const BAR_HOT: f32 = 90.0;

    pub const NOW_GAP: f32 = 16.0;
    pub const NOW_TOP: f32 = 2.0;
    pub const NOW_BOTTOM: f32 = 18.0;
    pub const DAY_GAP: f32 = 8.0;
    pub const DAY_CORNER: f32 = 12.0;
    pub const DAY_PAD_X: f32 = 12.0;
    pub const DAY_PAD_Y: f32 = 10.0;
    pub const DAY_TEXT: f32 = 26.0;

    pub const FOOT_GAP: f32 = 10.0;
    pub const DOT: f32 = 6.0;
    pub const DOT_NOW: f32 = 8.0;
    pub const DOT_GAP: f32 = 6.0;

    pub const WARNING_TOP: f32 = 18.0;
    pub const UPDATE_BAR_TOP: f32 = 26.0;

    /// Text sizes that replace the smaller ones above in a [`super::Detail::Tile`].
    pub const TILE_TEXT: f32 = 26.0;
    /// A line of text in a [`super::Detail::Thumb`], where words are drawn as plain blocks.
    pub const BLOCK: f32 = 14.0;
    pub const BLOCK_GAP: f32 = 14.0;
}

/// The smallest text drawn, in the window's px.
const TEXT_MIN: f32 = 10.0;

/// One bar of a meter page.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub label: SharedString,
    pub percent: f32,
    /// The small line under it, such as "Resets in 2 h 10 min". Can be empty.
    pub detail: SharedString,
}

/// A page's content.
#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Meter(Vec<Bar>),
    BigNumber {
        value: SharedString,
        unit: SharedString,
        caption: SharedString,
    },
    Note(SharedString),
    /// The sample custom layout.
    Weather {
        now: SharedString,
        sky: SharedString,
        feels: SharedString,
        days: Vec<(SharedString, SharedString)>,
        rain: Bar,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub title: SharedString,
    pub body: Body,
    /// The foot of the page, such as "Updated 2 min ago".
    pub updated: SharedString,
}

/// Where a page is among its display's pages, counted from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub page: usize,
    pub of: usize,
}

/// What is on the display's screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    /// A page, with the page dots when its place is known.
    Page(Page, Option<Place>),
    /// Installing a firmware version, from 0 to 1.
    Updating { version: SharedString, done: f32 },
}

/// How much of a screen is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Detail {
    /// All of it.
    Full,
    /// Larger words, without the small lines, the foot and the dots.
    Tile,
    /// Shapes only, apart from a big number.
    Thumb,
}

impl Detail {
    fn at(scale: f32) -> Self {
        if scale >= 0.5 {
            Self::Full
        } else if scale >= TEXT_MIN / at::TILE_TEXT {
            Self::Tile
        } else {
            Self::Thumb
        }
    }
}

/// The space a preview takes up, without its rim.
pub fn size_at(scale: f32) -> (f32, f32) {
    (at::WIDTH * scale, at::HEIGHT * scale)
}

/// A display with this on its screen, `scale` times its real 368 × 448. The rim is drawn just
/// outside the element's own box.
pub fn preview(id: impl Into<SharedString>, screen: &Screen, scale: f32) -> Stateful<Div> {
    let p = Pen {
        scale,
        detail: Detail::at(scale),
    };
    let (w, h) = size_at(scale);
    let spoken = match screen {
        Screen::Page(page, _) => format!("Preview of {}", page.title),
        Screen::Updating { .. } => "The display's screen while it updates".to_string(),
    };
    div()
        .id(gpui::ElementId::Name(id.into()))
        .role(Role::Image)
        .aria_label(spoken)
        .relative()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .child(p.rim(at::RIM + at::RIM_LINE, DISPLAY_BEZEL_EDGE))
        .child(p.rim(at::RIM, DISPLAY_BEZEL))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .pt(p.px(at::PAD_TOP))
                .px(p.px(at::PAD_SIDE))
                .pb(p.px(at::PAD_BOTTOM))
                .rounded(p.px(at::CORNER))
                .bg(c(DISPLAY_SCREEN))
                .text_color(c(DISPLAY_TEXT))
                .children(match screen {
                    Screen::Page(page, place) => p.page(page, *place),
                    Screen::Updating { version, done } => p.updating(version, *done),
                }),
        )
}

struct Pen {
    scale: f32,
    detail: Detail,
}

impl Pen {
    fn px(&self, v: f32) -> gpui::Pixels {
        px(v * self.scale)
    }

    fn rim(&self, out: f32, colour: u32) -> Div {
        let inset = self.px(-out);
        div()
            .absolute()
            .top(inset)
            .right(inset)
            .bottom(inset)
            .left(inset)
            .rounded(self.px(at::CORNER + out))
            .bg(c(colour))
    }

    /// A text size, never too small to read.
    fn text_size(&self, size: f32) -> f32 {
        let size = if self.detail == Detail::Tile {
            size.max(at::TILE_TEXT)
        } else {
            size
        };
        (size * self.scale).max(TEXT_MIN)
    }

    fn text(&self, size: f32, words: &SharedString) -> Div {
        if self.detail == Detail::Thumb {
            return self.block(words, size);
        }
        let size = self.text_size(size);
        div()
            .text_size(px(size))
            .line_height(px(size * at::LINE))
            .child(words.clone())
    }

    fn strong(&self, size: f32, words: &SharedString) -> Div {
        self.text(size, words).font_weight(FontWeight::SEMIBOLD)
    }

    /// Words as a plain block, about as long as they'd be.
    fn block(&self, words: &SharedString, size: f32) -> Div {
        let long = words.chars().count() as f32 * size * 0.55;
        div()
            .flex_none()
            .h(self.px(at::BLOCK))
            .w(self.px(long))
            .max_w(relative(1.0))
            .rounded(self.px(at::BLOCK / 2.0))
            .bg(c(DISPLAY_MUTED))
    }

    /// The small grey text, which only a full drawing has.
    fn small(&self, words: &SharedString) -> Option<Div> {
        (self.detail == Detail::Full && !words.is_empty())
            .then(|| self.text(at::SMALL, words).text_color(c(DISPLAY_MUTED)))
    }

    fn title(&self, words: &SharedString) -> Div {
        self.strong(at::TITLE, words).mb(self.px(at::TITLE_GAP))
    }

    fn track(&self, share: f32, colour: u32) -> Div {
        let r = self.px(at::BAR / 2.0);
        div()
            .flex_none()
            .w_full()
            .h(self.px(at::BAR))
            .rounded(r)
            .bg(c(DISPLAY_TRACK))
            .child(
                div()
                    .h_full()
                    .w(relative(share.clamp(0.0, 1.0)))
                    .rounded(r)
                    .bg(c(colour)),
            )
    }

    fn bar(&self, bar: &Bar) -> Div {
        let hot = bar.percent >= at::BAR_HOT;
        let percent: SharedString = format!("{:.0}%", bar.percent).into();
        div()
            .flex()
            .flex_col()
            .mb(self.px(at::BAR_GAP))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(self.px(at::BAR_LABEL_GAP))
                    .mb(self.px(at::BAR_LABEL_GAP))
                    .child(self.text(at::TEXT, &bar.label).min_w_0().truncate())
                    .child(self.text(at::TEXT, &percent).flex_none()),
            )
            .child(self.track(
                bar.percent / 100.0,
                if hot { DISPLAY_AMBER } else { DISPLAY_TEXT },
            ))
            .children(self.small(&bar.detail).map(|d| d.mt(self.px(at::BAR_DETAIL_GAP))))
    }

    /// The 88 px number, which stays a number in every drawing.
    fn big(&self, words: &SharedString) -> Div {
        div()
            .flex_none()
            .text_size(self.px(at::BIG))
            .line_height(self.px(at::BIG))
            .font_weight(FontWeight::SEMIBOLD)
            .child(words.clone())
    }

    fn page(&self, page: &Page, place: Option<Place>) -> Vec<Div> {
        let mut out = vec![self.title(&page.title)];
        match &page.body {
            Body::Meter(bars) => out.extend(bars.iter().map(|b| self.bar(b))),
            Body::BigNumber { value, unit, caption } => {
                let unit = (!unit.is_empty()).then(|| {
                    div()
                        .flex_none()
                        .text_size(self.px(at::UNIT))
                        .line_height(self.px(at::UNIT))
                        .mb(self.px(at::UNIT_LIFT))
                        .child(unit.clone())
                });
                out.push(
                    div()
                        .flex()
                        .items_end()
                        .gap(self.px(at::UNIT_GAP))
                        .mt(self.px(at::NUMBER_TOP))
                        .child(self.big(value))
                        .children(unit),
                );
                if !caption.is_empty() {
                    out.push(self.text(at::TEXT, caption).mt(self.px(at::CAPTION_TOP)));
                }
            }
            Body::Note(words) if self.detail == Detail::Thumb => {
                // Two lines of it are enough to say "text".
                for part in [0.9, 0.6] {
                    out.push(
                        self.block(words, at::NOTE)
                            .w(relative(part))
                            .mb(self.px(at::BLOCK_GAP)),
                    );
                }
            }
            Body::Note(words) => out.push(self.text(at::NOTE, words)),
            Body::Weather {
                now,
                sky,
                feels,
                days,
                rain,
            } => {
                out.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(self.px(at::NOW_GAP))
                        .mt(self.px(at::NOW_TOP))
                        .mb(self.px(at::NOW_BOTTOM))
                        .child(self.big(now))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.text(at::TEXT, sky))
                                .children(self.small(feels)),
                        ),
                );
                out.push(
                    div()
                        .flex()
                        .gap(self.px(at::DAY_GAP))
                        .mb(self.px(at::NOW_BOTTOM))
                        .children(days.iter().map(|(day, warm)| self.day(day, warm))),
                );
                out.push(self.bar(rain));
            }
        }
        if self.detail == Detail::Full {
            out.push(
                self.foot(self.small(&page.updated))
                    .children(place.map(|p| self.dots(p))),
            );
        }
        out
    }

    fn day(&self, day: &SharedString, warm: &SharedString) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .px(self.px(at::DAY_PAD_X))
            .py(self.px(at::DAY_PAD_Y))
            .rounded(self.px(at::DAY_CORNER))
            .bg(c(DISPLAY_BOX))
            // Without words the box says enough.
            .child(self.text(at::SMALL, day).text_color(c(DISPLAY_MUTED)))
            .child(
                self.strong(at::DAY_TEXT, warm)
                    .when(self.detail == Detail::Thumb, |d| {
                        d.mt(self.px(at::BLOCK_GAP / 2.0))
                    }),
            )
    }

    fn foot(&self, small: Option<Div>) -> Div {
        div()
            .mt_auto()
            .flex()
            .flex_col()
            .flex_none()
            .gap(self.px(at::FOOT_GAP))
            .children(small)
    }

    /// One dot a page, and one for the display's own status screen after them.
    fn dots(&self, place: Place) -> Div {
        div()
            .flex()
            .items_center()
            .justify_center()
            .gap(self.px(at::DOT_GAP))
            .children((0..=place.of).map(|i| {
                let on = i == place.page;
                let size = self.px(if on { at::DOT_NOW } else { at::DOT });
                div().flex_none().size(size).rounded(size / 2.0).bg(c(if on {
                    DISPLAY_TEXT
                } else {
                    DISPLAY_DOT
                }))
            }))
    }

    fn updating(&self, version: &SharedString, done: f32) -> Vec<Div> {
        let mut out = vec![
            self.title(&"Updating".into()),
            self.text(at::TEXT, &format!("Installing firmware {version}.").into()),
            self.strong(at::TEXT, &"Don't unplug or turn off this display.".into())
                .mt(self.px(at::WARNING_TOP))
                .map(|d| match self.detail {
                    Detail::Thumb => d.bg(c(DISPLAY_AMBER)),
                    _ => d.text_color(c(DISPLAY_AMBER)),
                }),
            div()
                .mt(self.px(at::UPDATE_BAR_TOP))
                .child(self.track(done, DISPLAY_TEXT)),
        ];
        if self.detail == Detail::Full {
            out.push(self.foot(self.small(&"It restarts by itself when it's done.".into())));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pen(scale: f32) -> Pen {
        Pen {
            scale,
            detail: Detail::at(scale),
        }
    }

    #[test]
    fn a_preview_keeps_the_displays_shape() {
        assert_eq!(size_at(1.0), (368.0, 448.0));
        assert_eq!(size_at(0.5), (184.0, 224.0));
        let (w, h) = size_at(0.62);
        assert!((w / h - 368.0 / 448.0).abs() < 1e-6);
    }

    #[test]
    fn small_previews_are_drawn_more_simply() {
        assert_eq!(Detail::at(1.0), Detail::Full);
        assert_eq!(Detail::at(0.62), Detail::Full);
        assert_eq!(Detail::at(0.5), Detail::Full);
        assert_eq!(Detail::at(0.4), Detail::Tile);
        assert_eq!(Detail::at(0.16), Detail::Thumb);
    }

    #[test]
    fn words_are_never_too_small_to_read() {
        for scale in [0.4, 0.45, 0.5, 0.62, 1.0] {
            for size in [at::SMALL, at::TEXT, at::NOTE, at::TITLE] {
                assert!(pen(scale).text_size(size) >= TEXT_MIN, "{size} at {scale}");
            }
        }
        // At a readable scale nothing is changed.
        assert_eq!(pen(1.0).text_size(at::SMALL), 16.0);
    }
}
