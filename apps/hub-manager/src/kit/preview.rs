//! A display's own screen, drawn at any size as the firmware draws it.
//!
//! A preview shows what the display really shows, so the sizes, colours and wording here are the
//! firmware's (`firmware/main/ui_page.c`, `ui_text.c` and `ui.c`), not the app's design tokens. A page is
//! the protocol's own [`Page`], read as a display reads it.
//!
//! GPUI can't scale a group of elements, so a screen is first laid out in the display's own pixels as
//! a list of [`Mark`]s, lines of text already broken, and then each mark is drawn at the scale. The
//! words break in the same places and the figures are cut off at the same place whatever the size.
//!
//! Where it can still differ from the glass:
//! - A Custom layout page is measured from the font files exactly as the display does ([`GEIST`]), so its lines
//!   break, its sizes step down and it scrolls just as there. The letters themselves are drawn by the system,
//!   and a line of them can end a few pixels away from where the display's does.
//! - The other pages are measured as the system draws them. The display moves fewer pairs of digits together,
//!   so a line of those can break a word earlier or later there, and a big number that only just fits can be one
//!   size smaller.
//! - It draws a hollow box for a letter that Geist doesn't have. Here another font fills in.
//! - It moves the picture by up to 3 px every few minutes. Here it stays in the middle.
//!
//! Under about a third of the size no words can be read, so such a small one draws blocks for them, and
//! leaves out the smallest ([`Detail`]).

use std::sync::Arc;

use gpui::accesskit::Role;
use gpui::{
    div, font, prelude::*, px, Div, FontFeatures, FontWeight, Hsla, SharedString, Stateful, TextRun, Window,
};
use hub_core::freshness::{short_duration, Freshness};
use hub_protocol::layout::{self, Align, Colour, Font, Layout, Measure, Placed};
use hub_protocol::shapes::CantShow;
use hub_protocol::{BigNumber, DataQuality, List, Meter, Page, PageContent, TextBlock, Timestamp};

use super::geist::GEIST;
use super::status::Tone;
use super::tokens::{c, DISPLAY_BEZEL, DISPLAY_BEZEL_EDGE, DISPLAY_SCREEN, FONT_BODY};

/// The display's own colours, as 0xRRGGBBAA.
mod colour {
    pub const TEXT: u32 = 0xffffffff;
    /// Labels, notes, ages, captions and anything unknown.
    pub const QUIET: u32 = 0xa0a0a0ff;
    /// A stale age, a bar at 90% or more, and most problems.
    pub const WARNING: u32 = 0xffb000ff;
    /// The worst problems.
    pub const BAD: u32 = 0xff5040ff;
    /// Only a Custom layout page uses it.
    pub const GOOD: u32 = 0x40d060ff;
    /// Empty bars, the quality label's frame, the other pages' dots and the scroll bar.
    pub const DIM: u32 = 0x404040ff;
}

/// The layout, in the display's own pixels.
mod at {
    pub const SCREEN_WIDTH: f32 = 368.0;
    pub const SCREEN_HEIGHT: f32 = 448.0;
    pub const CORNER: f32 = 40.0;
    /// The rim round the screen, and then the thin line round that.
    pub const RIM: f32 = 5.0;
    pub const RIM_LINE: f32 = 1.5;

    /// The page's column.
    pub const LEFT: f32 = 16.0;
    pub const WIDTH: f32 = 336.0;
    pub const TOP: f32 = 22.0;
    pub const BOTTOM: f32 = 418.0;
    pub const GAP: f32 = 8.0;

    /// The quality label's frame, 1 px wide, and the space inside it.
    pub const LABEL_FRAME: f32 = 1.0;
    pub const LABEL_PAD_X: f32 = 6.0;
    pub const LABEL_PAD_Y: f32 = 2.0;

    /// Figures that don't fit give up this much of their width to the scroll bar.
    pub const SCROLL_ROOM: f32 = 10.0;
    pub const SCROLL_BAR: f32 = 3.0;

    pub const DOTS_MIDDLE: f32 = 430.0;
    pub const DOT: f32 = 6.0;
    pub const DOT_HERE: f32 = 8.0;
    pub const DOT_GAP: f32 = 8.0;

    /// Between a label or a line and what is at the end of its row.
    pub const ROW_GAP: f32 = 12.0;
    /// Between a compact bar and its reset text.
    pub const RESET_GAP: f32 = 10.0;
    pub const CAPTION_GAP: f32 = 4.0;
    /// The corners of a box on a Custom layout page.
    pub const BOX_CORNER: f32 = 12.0;
    /// Between the lines of one of the display's own screens.
    pub const SCREEN_GAP: f32 = 14.0;
    /// Added between the lines of a text page.
    pub const TEXT_SPACING: f32 = 4.0;
    /// The most of a list's row that its detail takes: 45% of the width, in whole pixels.
    pub const DETAIL_MOST: f32 = 151.0;
    pub const CARD_GAP: f32 = 10.0;

    /// The most bars that are drawn large, and the most in a small preview.
    pub const ROOMY_BARS: usize = 3;
    pub const ROOMY_LINES: usize = 5;
    /// The most lines of a list in a small preview.
    pub const THUMB_LINES: usize = 6;
    pub const LARGE_TEXT_CHARS: usize = 100;
    /// A bar at this many percent or more is amber.
    pub const HIGH_PERCENT: f64 = 90.0;
}

/// A font of the display's, with its line height.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Face {
    size: f32,
    line: f32,
    strong: bool,
}

const fn face(size: f32, line: f32, strong: bool) -> Face {
    Face { size, line, strong }
}

const SMALL: Face = face(16.0, 20.0, false);
const SMALL_BOLD: Face = face(16.0, 20.0, true);
const BODY: Face = face(20.0, 26.0, false);
const BODY_BOLD: Face = face(20.0, 26.0, true);
const LARGE: Face = face(24.0, 31.0, false);
const TITLE: Face = face(26.0, 33.0, true);
/// A big number's sizes: the first that fits on one line is used.
const BIG: [Face; 6] = [
    face(88.0, 114.0, true),
    face(72.0, 93.0, true),
    face(60.0, 78.0, true),
    face(48.0, 62.0, true),
    face(38.0, 49.0, true),
    face(30.0, 39.0, true),
];

/// The display's font for a part of a Custom layout page.
fn layout_face(font: Font) -> Face {
    let size = f32::from(font.size);
    let line = [SMALL, BODY, LARGE, TITLE]
        .into_iter()
        .chain(BIG)
        .find(|f| f.size == size)
        // There are no others. This is their proportion, in case there come to be.
        .map_or((size * 1.3).round(), |f| f.line);
    face(size, line, font.strong)
}

fn layout_colour(colour: Colour) -> u32 {
    match colour {
        Colour::Text => colour::TEXT,
        Colour::Quiet => colour::QUIET,
        Colour::Good => colour::GOOD,
        Colour::Warning => colour::WARNING,
        Colour::Bad => colour::BAD,
    }
}

/// Where a page is among its display's pages, counted from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub page: usize,
    pub of: usize,
}

/// The line a display adds at the foot of every page while something is going on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub words: SharedString,
    /// `Warn` and `Bad` are problems, which also colour the status screen's dot.
    pub tone: Tone,
}

impl Status {
    /// All that firmware older than 0.2.0 shows while it installs an update, at the foot of its pages.
    pub fn updating() -> Self {
        Self {
            words: "Updating its firmware".into(),
            tone: Tone::Quiet,
        }
    }

    fn problem(&self) -> bool {
        matches!(self.tone, Tone::Warn | Tone::Bad)
    }

    fn colour(&self) -> u32 {
        match self.tone {
            Tone::Warn => colour::WARNING,
            Tone::Bad => colour::BAD,
            Tone::Good | Tone::Quiet => colour::QUIET,
        }
    }
}

/// A page on the display's screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Showing {
    pub page: Page,
    /// The hub's clock now, which ages and resets are counted from. `None` for pages a display
    /// restored after a restart, whose age it can't know.
    pub now: Option<Timestamp>,
    /// For the page dots, which are left out without it.
    pub place: Option<Place>,
    pub status: Option<Status>,
}

/// What is on the display's screen.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Screen {
    Page(Showing),
    /// A display that has been given no pages.
    NoPages(Option<Status>),
    /// A page of this title whose kind this app doesn't know, for no display in particular: what draws it
    /// is the firmware of the displays that do.
    OwnDesign(SharedString),
    /// The display is installing an update, with firmware that has a whole screen for it (0.2.0 or newer).
    /// Older firmware shows its pages, with [`Status::updating`].
    Updating,
}

/// How much of a screen is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Detail {
    /// Exactly what the display draws.
    Full,
    /// The title and the figures, with plain blocks for words, apart from a big number.
    Thumb,
}

impl Detail {
    fn at(scale: f32) -> Self {
        if scale >= 0.38 {
            Self::Full
        } else {
            Self::Thumb
        }
    }
}

/// Measures words at the display's own size.
trait Ruler {
    fn width(&self, words: &str, face: Face) -> f32;
}

impl Ruler for Window {
    fn width(&self, words: &str, face: Face) -> f32 {
        if words.is_empty() {
            return 0.0;
        }
        let run = TextRun {
            len: words.len(),
            font: gpui::Font {
                weight: weight(face),
                features: features(),
                ..font(FONT_BODY)
            },
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        // Page text has no control characters, but this would panic on a line break.
        let words = words.replace(['\n', '\r'], " ");
        let line = self
            .text_system()
            .shape_line(words.into(), px(face.size), &[run], None);
        // The display rounds the space each letter takes to a whole pixel.
        let starts = line
            .runs
            .iter()
            .flat_map(|r| &r.glyphs)
            .map(|g| f32::from(g.position.x));
        let ends = starts.clone().skip(1).chain([f32::from(line.width)]);
        starts.zip(ends).map(|(from, to)| (to - from).round()).sum()
    }
}

/// The display moves pairs of letters together (kerning) and joins none into one. GPUI leaves the first off
/// on Windows, and has the second on everywhere.
fn features() -> FontFeatures {
    let of = [("kern", 1), ("liga", 0), ("clig", 0), ("calt", 0)];
    FontFeatures(Arc::new(of.map(|(tag, on)| (tag.to_string(), on)).to_vec()))
}

fn weight(face: Face) -> FontWeight {
    if face.strong {
        FontWeight::SEMIBOLD
    } else {
        FontWeight::NORMAL
    }
}

/// Breaks words into lines as the display does: after a space or one of its break characters, and
/// inside a word only when that is longer than a whole line.
fn wrap(ruler: &dyn Ruler, words: &str, face: Face, width: f32) -> Vec<String> {
    const BREAKS: [char; 9] = [' ', ',', '.', ';', ':', '-', '_', ')', '}'];
    let fits = |s: &str| ruler.width(s.trim_end(), face) <= width;
    let mut lines = Vec::new();
    let mut line = String::new();
    for part in words.split_inclusive(BREAKS) {
        if fits(&format!("{line}{part}")) {
            line.push_str(part);
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        if fits(part) {
            line.push_str(part);
            continue;
        }
        for ch in part.chars() {
            line.push(ch);
            if line.chars().count() > 1 && !fits(&line) {
                line.pop();
                lines.push(std::mem::replace(&mut line, ch.to_string()));
            }
        }
    }
    if !line.trim_end().is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines.iter().map(|l| l.trim_end().to_string()).collect()
}

/// A bar's share in words. Unknown is never 0%.
fn share_text(percent: Option<f64>) -> String {
    match percent.filter(|p| p.is_finite()) {
        None => "unknown".into(),
        Some(p) => {
            let p = p.clamp(0.0, 100.0);
            if p.fract() == 0.0 {
                format!("{p:.0}%")
            } else {
                format!("{p:.1}%")
            }
        }
    }
}

/// How much of a bar is filled, from 0 to 1 in thousandths, and in which colour.
fn bar_fill(percent: Option<f64>) -> (f32, u32) {
    let Some(p) = percent.filter(|p| p.is_finite()) else {
        return (0.0, colour::TEXT);
    };
    let high = p >= at::HIGH_PERCENT;
    (
        ((p.clamp(0.0, 100.0) * 10.0).round() / 1000.0) as f32,
        if high { colour::WARNING } else { colour::TEXT },
    )
}

/// When a bar resets, or nothing when that isn't known.
fn reset_text(at: Option<Timestamp>, now: Option<Timestamp>) -> Option<String> {
    let left = now?.seconds_until(at?);
    Some(match left {
        ..=0 => "Reset due".into(),
        1..=59 => "Resets in under a minute".into(),
        _ => format!("Resets in {}", short_duration(left)),
    })
}

/// A page's age in words, and whether it is stale.
fn age_text(page: &Page, now: Option<Timestamp>) -> (String, bool) {
    let Some(now) = now else {
        return ("Saved; age unknown".into(), false);
    };
    let ago = |seconds: i64| match seconds {
        ..=59 => "just now".to_string(),
        _ => format!("{} ago", short_duration(seconds)),
    };
    match Freshness::of(page, now, 0) {
        Freshness::Never => ("Never updated".into(), false),
        Freshness::Fresh { age_seconds } => (format!("Updated {}", ago(age_seconds)), false),
        Freshness::Stale { age_seconds } => (format!("Stale. Updated {}", ago(age_seconds)), true),
    }
}

/// A big number and its unit, or a dash when it isn't known.
fn number_text(b: &BigNumber) -> String {
    let Some(value) = b.value.filter(|v| v.is_finite()) else {
        return "–".into();
    };
    let places = usize::from(b.decimals.unwrap_or(0).min(3));
    let mut number = format!("{value:.places$}");
    // A small negative figure that rounds to nothing.
    if number.starts_with('-') && !number.contains(|c: char| ('1'..='9').contains(&c)) {
        number.remove(0);
    }
    match b.unit.as_deref().filter(|u| !u.is_empty()) {
        Some(unit) => format!("{number} {unit}"),
        None => number,
    }
}

/// The largest big-number size at which `words` fit on one line, or the smallest of all.
fn big_face(ruler: &dyn Ruler, words: &str) -> Face {
    let fits = |f: &Face| ruler.width(words, *f) <= at::WIDTH;
    BIG.into_iter().find(fits).unwrap_or(BIG[BIG.len() - 1])
}

fn quality_label(quality: DataQuality) -> &'static str {
    match quality {
        DataQuality::Demo => "DEMO",
        DataQuality::ProviderReported => "REPORTED",
        DataQuality::Estimated => "ESTIMATE",
        DataQuality::Manual => "MANUAL",
        DataQuality::Unavailable | DataQuality::Unrecognised => "UNAVAILABLE",
    }
}

/// One thing to draw, in the display's own pixels.
#[derive(Clone, Debug, PartialEq)]
enum Mark {
    /// One line of words in a box `w` wide.
    Words {
        x: f32,
        y: f32,
        w: f32,
        face: Face,
        colour: u32,
        words: String,
        /// Where in the box.
        align: Align,
    },
    Fill {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        colour: u32,
    },
    /// A 1 px outline.
    Frame {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
    },
}

/// Marks gathered from the top down. `y` is where the next one goes.
#[derive(Default)]
struct Column {
    marks: Vec<Mark>,
    y: f32,
    /// Whether it scrolls, for one that has already made room for the scroll bar if so.
    scrolls: Option<bool>,
}

impl Column {
    /// One line of words from `x`, in a box `w` wide.
    fn line(&mut self, x: f32, y: f32, w: f32, face: Face, colour: u32, words: String) {
        self.marks.push(Mark::Words {
            x,
            y,
            w,
            face,
            colour,
            words,
            align: Align::Left,
        });
    }

    /// The same, at the right-hand end of the box.
    fn end_line(&mut self, x: f32, y: f32, w: f32, face: Face, colour: u32, words: String) {
        self.line(x, y, w, face, colour, words);
        if let Some(Mark::Words { align, .. }) = self.marks.last_mut() {
            *align = Align::Right;
        }
    }

    fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, colour: u32) {
        self.marks.push(Mark::Fill {
            x,
            y,
            w,
            h,
            radius,
            colour,
        });
    }

    /// A bar, `share` full, from 0 to 1.
    fn bar(&mut self, y: f32, w: f32, h: f32, share: f32, colour: u32) {
        self.bar_at(0.0, y, w, h, share, colour);
    }

    fn bar_at(&mut self, x: f32, y: f32, w: f32, h: f32, share: f32, colour: u32) {
        self.fill(x, y, w, h, h / 2.0, colour::DIM);
        if share > 0.0 {
            self.fill(x, y, w * share, h, h / 2.0, colour);
        }
    }
}

/// A screen ready to draw. Everything is measured from the page column's left edge.
#[derive(Default)]
struct Drawing {
    marks: Vec<Mark>,
    /// What is in the figures area, from its own top. It is cut off at the area's bottom.
    figures: Vec<Mark>,
    /// The figures area's top and height.
    area: (f32, f32),
    /// The figures are higher than that.
    scrolls: bool,
}

struct Pen<'a> {
    ruler: &'a dyn Ruler,
    /// The same for a Custom layout page, whose rules ask in whole pixels.
    measure: &'a dyn Measure,
    detail: Detail,
}

impl Pen<'_> {
    fn full(&self) -> bool {
        self.detail == Detail::Full
    }

    /// A small preview has one size for all its words.
    fn face(&self, f: Face) -> Face {
        if self.full() {
            f
        } else {
            face(f.size.max(TITLE.size), f.line.max(TITLE.line), f.strong)
        }
    }

    /// Words over as many lines as they need, at the column's `y`, which moves below them.
    fn words(&self, to: &mut Column, w: f32, face: Face, colour: u32, words: &str) {
        for line in wrap(self.ruler, words, face, w) {
            let y = to.y;
            to.line(0.0, y, w, face, colour, line);
            to.y += face.line;
        }
    }

    fn meter(&self, m: &Meter, now: Option<Timestamp>, width: f32) -> Column {
        let roomy = !self.full() || m.items.len() <= at::ROOMY_BARS;
        let most = if self.full() { usize::MAX } else { at::ROOMY_BARS };
        let (font, strong, between, within, thick) = if roomy {
            (self.face(BODY), self.face(BODY_BOLD), 16.0, 6.0, 12.0)
        } else {
            (SMALL, SMALL_BOLD, 6.0, 3.0, 8.0)
        };
        let mut out = Column::default();
        for (i, item) in m.items.iter().take(most).enumerate() {
            if i > 0 {
                out.y += between;
            }
            let share = share_text(item.percent);
            let taken = self.ruler.width(&share, strong);
            let known = item.percent.is_some();
            let ink = if known { colour::TEXT } else { colour::QUIET };
            out.end_line(0.0, out.y, width, strong, ink, share);
            let room = (width - taken - at::ROW_GAP).max(1.0);
            self.words(&mut out, room, font, colour::TEXT, &item.label);
            out.y += within;

            let (filled, ink) = bar_fill(item.percent);
            let reset = reset_text(item.resets_at, now).filter(|_| self.full());
            match reset {
                Some(reset) if !roomy => {
                    let long = self.ruler.width(&reset, SMALL);
                    let bar = (width - long - at::RESET_GAP).max(0.0);
                    out.bar(out.y + (SMALL.line - thick) / 2.0, bar, thick, filled, ink);
                    out.end_line(0.0, out.y, width, SMALL, colour::QUIET, reset);
                    out.y += SMALL.line;
                }
                reset => {
                    out.bar(out.y, width, thick, filled, ink);
                    out.y += thick;
                    if let Some(reset) = reset {
                        out.y += within;
                        self.words(&mut out, width, SMALL, colour::QUIET, &reset);
                    }
                }
            }
        }
        out
    }

    fn big_number(&self, b: &BigNumber, width: f32, height: f32) -> Column {
        let mut out = Column::default();
        let words = number_text(b);
        let ink = if b.value.is_some() {
            colour::TEXT
        } else {
            colour::QUIET
        };
        self.words(&mut out, width, big_face(self.ruler, &words), ink, &words);
        if let Some(caption) = &b.caption {
            out.y += at::CAPTION_GAP;
            self.words(&mut out, width, self.face(BODY), colour::QUIET, caption);
        }
        // Centred from top to bottom.
        let down = ((height - out.y) / 2.0).max(0.0);
        for mark in &mut out.marks {
            if let Mark::Words { y, .. } = mark {
                *y += down;
            }
        }
        out
    }

    fn text(&self, t: &TextBlock, width: f32) -> Column {
        let large = t.text.chars().count() <= at::LARGE_TEXT_CHARS;
        let mut font = self.face(if large { LARGE } else { BODY });
        // The space is between the lines only, but under the last one it shows nothing.
        font.line += at::TEXT_SPACING;
        let mut out = Column::default();
        self.words(&mut out, width, font, colour::TEXT, &t.text);
        out.y -= at::TEXT_SPACING;
        out
    }

    fn list(&self, l: &List, width: f32) -> Column {
        let mut out = Column::default();
        if l.items.is_empty() {
            self.words(&mut out, width, self.face(BODY), colour::QUIET, "Nothing listed");
            return out;
        }
        let (font, between) = if !self.full() || l.items.len() <= at::ROOMY_LINES {
            (self.face(BODY), 10.0)
        } else {
            (SMALL, 7.0)
        };
        let most = if self.full() { usize::MAX } else { at::THUMB_LINES };
        for (i, item) in l.items.iter().take(most).enumerate() {
            if i > 0 {
                out.y += between;
            }
            let top = out.y;
            let detail = item.detail.as_ref().filter(|_| self.full());
            let mut room = width;
            let mut foot = top;
            if let Some(detail) = detail {
                let w = (self.ruler.width(detail, font) + 1.0).min(at::DETAIL_MOST);
                for line in wrap(self.ruler, detail, font, w) {
                    out.end_line(width - w, foot, w, font, colour::QUIET, line);
                    foot += font.line;
                }
                room = width - at::ROW_GAP - w;
            }
            self.words(&mut out, room, font, colour::TEXT, &item.text);
            out.y = out.y.max(foot);
        }
        out
    }

    /// A Custom layout page's parts, where the protocol's own rules put them: the display has the same rules.
    fn layout(&self, l: &Layout, width: f32, height: f32) -> Column {
        let laid = layout::place(l, width as i32, height as i32, self.measure);
        let mut out = Column {
            y: laid.height as f32,
            scrolls: Some(laid.scrolls),
            ..Default::default()
        };
        for placed in laid.placed {
            match placed {
                Placed::Words {
                    x,
                    y,
                    w,
                    font,
                    colour,
                    align,
                    line,
                } => out.marks.push(Mark::Words {
                    x: x as f32,
                    y: y as f32,
                    w: w as f32,
                    face: layout_face(font),
                    colour: layout_colour(colour),
                    words: line,
                    align,
                }),
                Placed::Bar {
                    x,
                    y,
                    w,
                    h,
                    thousandths,
                    colour,
                } => out.bar_at(
                    x as f32,
                    y as f32,
                    w as f32,
                    h as f32,
                    f32::from(thousandths.unwrap_or(0)) / 1000.0,
                    layout_colour(colour),
                ),
                Placed::Frame { x, y, w, h } => out.marks.push(Mark::Frame {
                    x: x as f32,
                    y: y as f32,
                    w: w as f32,
                    h: h as f32,
                    radius: at::BOX_CORNER,
                }),
            }
        }
        out
    }

    /// Lines of their own, one below another.
    fn lines(&self, lines: &[(&str, u32)], width: f32) -> Column {
        let mut out = Column::default();
        for (i, (words, ink)) in lines.iter().enumerate() {
            if i > 0 {
                out.y += at::CARD_GAP;
            }
            self.words(&mut out, width, self.face(BODY), *ink, words);
        }
        out
    }

    fn page(&self, s: &Showing) -> Drawing {
        let page = &s.page;
        // A custom kind is well formed, but only its maker's own firmware draws it.
        let content = match page.content() {
            Ok(Some(PageContent::Custom { .. })) => Err(CantShow::UnknownKind),
            other => other,
        };
        let label = content.is_ok().then(|| quality_label(page.data_quality));
        let (note, age) = match &content {
            Ok(Some(_)) => (page.note.as_deref(), Some(age_text(page, s.now))),
            _ => (None, None),
        };
        let fill = |width: f32, height: f32| match &content {
            Ok(Some(PageContent::Meter(m))) => self.meter(m, s.now, width),
            Ok(Some(PageContent::BigNumber(b))) => self.big_number(b, width, height),
            Ok(Some(PageContent::Text(t))) => self.text(t, width),
            Ok(Some(PageContent::List(l))) => self.list(l, width),
            Ok(Some(PageContent::Layout(l))) => self.layout(l, width, height),
            Ok(Some(PageContent::Custom { .. })) => Column::default(),
            Ok(None) => {
                let why = page.note.as_deref().unwrap_or("No data available");
                self.lines(&[(why, colour::TEXT)], width)
            }
            Err(why) => {
                let inks = [colour::TEXT, colour::QUIET];
                let lines: Vec<(&str, u32)> = why.card_lines().iter().copied().zip(inks).collect();
                self.lines(&lines, width)
            }
        };
        let mut out = self.column(label, &page.title, note, age, s.status.as_ref(), fill);
        if let Some(place) = s.place.filter(|_| self.full()) {
            out.marks
                .extend(dots(place.of + 1, place.page, s.status.as_ref()));
        }
        out
    }

    fn own_design(&self, title: &str) -> Drawing {
        let lines = [
            ("No preview here", colour::TEXT),
            ("The display draws this page itself.", colour::QUIET),
        ];
        self.column(None, title, None, None, None, |width, _| {
            self.lines(&lines, width)
        })
    }

    fn no_pages(&self, status: Option<&Status>) -> Drawing {
        let words = "Choose this display's pages in Display Hub.";
        let mut out = self.column(None, "No pages yet", None, None, status, |width, _| {
            self.lines(&[(words, colour::TEXT)], width)
        });
        if self.full() {
            out.marks.extend(dots(2, 0, status));
        }
        out
    }

    /// The column every page is in. The figures get the height that everything else leaves.
    fn column(
        &self,
        label: Option<&str>,
        title: &str,
        note: Option<&str>,
        age: Option<(String, bool)>,
        status: Option<&Status>,
        figures: impl Fn(f32, f32) -> Column,
    ) -> Drawing {
        let mut out = Column {
            y: at::TOP,
            ..Default::default()
        };
        if let Some(label) = label.filter(|_| self.full()) {
            let words = self.ruler.width(label, SMALL_BOLD);
            let (pad_x, pad_y) = (
                at::LABEL_FRAME + at::LABEL_PAD_X,
                at::LABEL_FRAME + at::LABEL_PAD_Y,
            );
            let high = SMALL_BOLD.line + 2.0 * pad_y;
            out.marks.push(Mark::Frame {
                x: 0.0,
                y: out.y,
                w: words + 2.0 * pad_x,
                h: high,
                radius: 0.0,
            });
            out.line(
                pad_x,
                out.y + pad_y,
                words,
                SMALL_BOLD,
                colour::QUIET,
                label.into(),
            );
            out.y += high + at::GAP;
        }
        self.words(&mut out, at::WIDTH, TITLE, colour::TEXT, title);

        let mut under = Column::default();
        if self.full() {
            let status = status.map(|s| (s.words.as_ref(), SMALL_BOLD, s.colour()));
            let age = age.as_ref().map(|(words, stale)| {
                let ink = if *stale { colour::WARNING } else { colour::QUIET };
                (words.as_str(), SMALL, ink)
            });
            let note = note.map(|n| (n, SMALL, colour::QUIET));
            for (words, font, ink) in [note, age, status].into_iter().flatten() {
                under.y += at::GAP;
                self.words(&mut under, at::WIDTH, font, ink, words);
            }
        }
        let bottom = at::BOTTOM - under.y;
        for mut mark in under.marks {
            if let Mark::Words { y, .. } = &mut mark {
                *y += bottom;
            }
            out.marks.push(mark);
        }

        let top = out.y + at::GAP;
        let height = (bottom - top).max(0.0);
        let mut inside = figures(at::WIDTH, height);
        let scrolls = inside.scrolls.unwrap_or(inside.y > height);
        if self.full() && scrolls && inside.scrolls.is_none() {
            inside = figures(at::WIDTH - at::SCROLL_ROOM, height);
        }
        // Once narrower they can come to fit, and then there is no bar.
        if self.full() && inside.y > height {
            // At the top of what can be scrolled. The length is LVGL's usual share.
            let long = height * (height / inside.y).min(1.0);
            out.fill(
                at::WIDTH - at::SCROLL_BAR,
                top,
                at::SCROLL_BAR,
                long,
                0.0,
                colour::DIM,
            );
        }
        Drawing {
            marks: out.marks,
            figures: inside.marks,
            area: (top, height),
            scrolls,
        }
    }

    /// The whole screen a display has for an update (`ui_update_stage_words` in `ui_text.c`). It names no
    /// version, as the display isn't told which it is getting.
    fn updating(&self) -> Drawing {
        let mut out = Column {
            y: at::TOP,
            ..Default::default()
        };
        let lines = [
            ("Updating", TITLE, colour::TEXT),
            (
                "Don't unplug or turn off this display.",
                BODY_BOLD,
                colour::WARNING,
            ),
            (
                "This can take up to 20 minutes. It restarts by itself.",
                BODY,
                colour::TEXT,
            ),
        ];
        for (words, face, ink) in lines {
            self.words(&mut out, at::WIDTH, self.face(face), ink, words);
            out.y += at::SCREEN_GAP;
        }
        Drawing {
            marks: out.marks,
            ..Default::default()
        }
    }

    fn screen(&self, screen: &Screen) -> Drawing {
        match screen {
            Screen::Page(s) => self.page(s),
            Screen::OwnDesign(title) => self.own_design(title),
            Screen::NoPages(status) => self.no_pages(status.as_ref()),
            Screen::Updating => self.updating(),
        }
    }
}

/// The page dots: one for each page, then one for the display's own status screen, which takes a
/// problem's colour.
fn dots(count: usize, here: usize, status: Option<&Status>) -> Vec<Mark> {
    let step = at::DOT + at::DOT_GAP;
    let wide = at::DOT_HERE + (count.max(1) - 1) as f32 * step;
    let mut x = (at::WIDTH - wide) / 2.0;
    let problem = status.filter(|s| s.problem()).map(Status::colour);
    (0..count)
        .map(|i| {
            let size = if i == here { at::DOT_HERE } else { at::DOT };
            let colour = match problem {
                Some(colour) if i == count - 1 => colour,
                _ if i == here => colour::TEXT,
                _ => colour::DIM,
            };
            let dot = Mark::Fill {
                x,
                y: at::DOTS_MIDDLE - size / 2.0,
                w: size,
                h: size,
                radius: size / 2.0,
                colour,
            };
            x += size + at::DOT_GAP;
            dot
        })
        .collect()
}

/// The space a preview takes up, without its rim.
pub fn size_at(scale: f32) -> (f32, f32) {
    (at::SCREEN_WIDTH * scale, at::SCREEN_HEIGHT * scale)
}

/// Whether a page is taller than the display's screen, so that it scrolls there.
pub fn scrolls(screen: &Screen, window: &Window) -> bool {
    let pen = Pen {
        ruler: window,
        measure: &*GEIST,
        detail: Detail::Full,
    };
    pen.screen(screen).scrolls
}

/// A display with this on its screen, `scale` times its real 368 × 448. The rim is drawn just
/// outside the element's own box.
pub fn preview(id: impl Into<SharedString>, screen: &Screen, scale: f32, window: &Window) -> Stateful<Div> {
    let detail = Detail::at(scale);
    let drawing = Pen {
        ruler: window,
        measure: &*GEIST,
        detail,
    }
    .screen(screen);
    let spoken = match screen {
        Screen::Page(s) => format!("Preview of {}", s.page.title),
        Screen::NoPages(_) => "Preview of a display with no pages".to_string(),
        Screen::OwnDesign(title) => format!("No preview of {title}"),
        Screen::Updating => "The display's screen while it updates".to_string(),
    };
    let s = |v: f32| px(v * scale);
    let rim = |out: f32, colour: u32| {
        div()
            .absolute()
            .top(s(-out))
            .right(s(-out))
            .bottom(s(-out))
            .left(s(-out))
            .rounded(s(at::CORNER + out))
            .bg(c(colour))
    };
    let draw = |marks: Vec<Mark>| {
        marks
            .into_iter()
            .map(|m| draw_mark(m, scale, detail, window))
            .collect::<Vec<_>>()
    };
    let (w, h) = size_at(scale);
    let (top, height) = drawing.area;
    div()
        .id(gpui::ElementId::Name(id.into()))
        .role(Role::Image)
        .aria_label(spoken)
        .relative()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .child(rim(at::RIM + at::RIM_LINE, DISPLAY_BEZEL_EDGE))
        .child(rim(at::RIM, DISPLAY_BEZEL))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .rounded(s(at::CORNER))
                .bg(c(DISPLAY_SCREEN)),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left(s(at::LEFT))
                .w(s(at::WIDTH))
                .h_full()
                .children(draw(drawing.marks))
                .child(
                    div()
                        .absolute()
                        .top(s(top))
                        .left_0()
                        .w_full()
                        .h(s(height))
                        .overflow_hidden()
                        .children(draw(drawing.figures)),
                ),
        )
}

fn draw_mark(mark: Mark, scale: f32, detail: Detail, ruler: &dyn Ruler) -> Div {
    let s = |v: f32| px(v * scale);
    let place = |x: f32, y: f32, w: f32, h: f32| div().absolute().left(s(x)).top(s(y)).w(s(w)).h(s(h));
    match mark {
        // Words that couldn't be read are plain blocks of the same length.
        Mark::Words {
            x,
            y,
            w,
            face,
            colour,
            words,
            align,
        } if detail == Detail::Thumb && face.size < BIG[BIG.len() - 1].size => {
            const THICK: f32 = 14.0;
            let long = ruler.width(&words, face).min(w);
            let x = match align {
                Align::Left => x,
                Align::Centre => x + (w - long) / 2.0,
                Align::Right => x + w - long,
            };
            place(x, y + (face.line - THICK) / 2.0, long, THICK)
                .rounded(s(THICK / 2.0))
                .bg(c(if colour == colour::TEXT {
                    colour::QUIET
                } else {
                    colour
                }))
        }
        Mark::Words {
            x,
            y,
            w,
            face,
            colour,
            words,
            align,
        } => place(x, y, w, face.line)
            .flex()
            .map(|d| match align {
                Align::Left => d,
                Align::Centre => d.justify_center(),
                Align::Right => d.justify_end(),
            })
            .text_size(s(face.size))
            .line_height(s(face.line))
            .font_weight(weight(face))
            .font_features(features())
            .text_color(c(colour))
            .whitespace_nowrap()
            .child(div().flex_none().child(words)),
        Mark::Fill {
            x,
            y,
            w,
            h,
            radius,
            colour,
        } => place(x, y, w, h).rounded(s(radius)).bg(c(colour)),
        Mark::Frame { x, y, w, h, radius } => place(x, y, w, h)
            .rounded(s(radius))
            .border(s(at::LABEL_FRAME))
            .border_color(c(colour::DIM)),
    }
}

#[cfg(test)]
mod tests {
    use hub_protocol::{ListItem, MeterItem, Snapshot};

    use super::*;

    /// Every letter is half as wide as the text size.
    struct Halves;

    impl Ruler for Halves {
        fn width(&self, words: &str, face: Face) -> f32 {
            words.chars().count() as f32 * face.size / 2.0
        }
    }

    const FULL: Pen = Pen {
        ruler: &Halves,
        measure: &Pretend,
        detail: Detail::Full,
    };

    /// A snapshot from the protocol's examples.
    fn example(name: &str) -> Snapshot {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../protocol/v1/examples/valid");
        serde_json::from_str(&std::fs::read_to_string(format!("{dir}/{name}.json")).unwrap()).unwrap()
    }

    fn drawn(snapshot: &Snapshot, page: usize) -> Drawing {
        FULL.page(&Showing {
            page: snapshot.pages[page].clone(),
            now: Some(snapshot.generated_at),
            place: Some(Place {
                page,
                of: snapshot.pages.len(),
            }),
            status: None,
        })
    }

    fn page(content: impl Into<PageContent>) -> Showing {
        let now = Timestamp::from_unix(1_800_000_000).unwrap();
        Showing {
            page: Page::with_content("p", "Title", DataQuality::Manual, Some(now), 1800, None, content),
            now: Some(now),
            place: None,
            status: None,
        }
    }

    /// Where words are drawn, and how: x, y, face, colour.
    #[track_caller]
    fn find(marks: &[Mark], wanted: &str) -> (f32, f32, Face, u32) {
        marks
            .iter()
            .find_map(|m| match m {
                Mark::Words {
                    x,
                    y,
                    face,
                    colour,
                    words,
                    ..
                } if words == wanted => Some((*x, *y, *face, *colour)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{wanted:?} isn't in {marks:?}"))
    }

    fn has(marks: &[Mark], wanted: &str) -> bool {
        marks
            .iter()
            .any(|m| matches!(m, Mark::Words { words, .. } if words == wanted))
    }

    fn fills(marks: &[Mark]) -> Vec<(f32, f32, u32)> {
        marks
            .iter()
            .filter_map(|m| match m {
                Mark::Fill { w, h, colour, .. } => Some((*w, *h, *colour)),
                _ => None,
            })
            .collect()
    }

    fn meters(count: usize, resets: bool) -> Showing {
        let mut s = page(TextBlock { text: "x".into() });
        let at = s.now.filter(|_| resets).map(|n| n.plus_seconds(3600));
        let items = (0..count)
            .map(|i| MeterItem::new(format!("m{i}"), format!("Item {i}"), Some(50.0), at))
            .collect();
        let made = page(Meter { items });
        s.page = made.page;
        s
    }

    #[test]
    fn a_preview_keeps_the_displays_shape() {
        assert_eq!(size_at(1.0), (368.0, 448.0));
        assert_eq!(size_at(0.5), (184.0, 224.0));
    }

    #[test]
    fn small_previews_are_drawn_more_simply() {
        for (scale, detail) in [
            (1.0, Detail::Full),
            (0.62, Detail::Full),
            (0.5, Detail::Full),
            (0.38, Detail::Full),
            (0.16, Detail::Thumb),
        ] {
            assert_eq!(Detail::at(scale), detail, "{scale}");
        }
        let thumb = Pen {
            ruler: &Halves,
            measure: &Pretend,
            detail: Detail::Thumb,
        };
        let d = thumb.page(&meters(6, true));
        assert!(!has(&d.marks, "MANUAL") && !has(&d.marks, "Updated just now"));
        assert!(has(&d.figures, "Item 2") && !has(&d.figures, "Item 3"));
    }

    #[test]
    fn the_column_is_where_the_firmware_puts_it() {
        let d = drawn(&example("all-shapes"), 0);
        assert!(d.marks.contains(&Mark::Frame {
            x: 0.0,
            y: 22.0,
            w: 8.0 * 8.0 + 14.0,
            h: 26.0,
            radius: 0.0,
        }));
        assert_eq!(find(&d.marks, "REPORTED"), (7.0, 25.0, SMALL_BOLD, colour::QUIET));
        assert_eq!(find(&d.marks, "Claude Max"), (0.0, 56.0, TITLE, colour::TEXT));
        assert_eq!(d.area, (97.0, 390.0 - 97.0));
        assert_eq!(
            find(&d.marks, "Updated just now"),
            (0.0, 398.0, SMALL, colour::QUIET)
        );
    }

    #[test]
    fn a_status_line_and_a_note_push_the_figures_up() {
        let mut s = meters(1, false);
        s.status = Some(Status::updating());
        let d = FULL.page(&s);
        assert_eq!(
            find(&d.marks, "Updating its firmware"),
            (0.0, 398.0, SMALL_BOLD, colour::QUIET)
        );
        assert_eq!(find(&d.marks, "Updated just now").1, 370.0);
        assert_eq!(d.area.0 + d.area.1, 362.0);
        s.page.note = Some("A note".into());
        let d = FULL.page(&s);
        assert_eq!(find(&d.marks, "A note").1, 342.0);
        assert_eq!(d.area.0 + d.area.1, 334.0);
    }

    #[test]
    fn up_to_three_bars_are_roomy_and_more_are_compact() {
        let height = |count, resets| {
            let s = meters(count, resets);
            let Ok(Some(PageContent::Meter(m))) = s.page.content() else {
                panic!("a meter")
            };
            FULL.meter(&m, s.now, at::WIDTH).y
        };
        assert_eq!(height(1, true), 70.0);
        assert_eq!(height(1, false), 44.0);
        assert_eq!(height(3, true), 242.0);
        assert_eq!(height(4, false), 4.0 * 31.0 + 3.0 * 6.0);
        assert_eq!(height(6, true), 288.0);

        let roomy = FULL.page(&meters(3, true)).figures;
        assert_eq!(find(&roomy, "Item 0").2, BODY);
        assert_eq!(fills(&roomy)[0], (336.0, 12.0, colour::DIM));
        let compact = FULL.page(&meters(4, true)).figures;
        assert_eq!(find(&compact, "Item 0").2, SMALL);
        let reset = Halves.width("Resets in 1 h", SMALL);
        assert_eq!(fills(&compact)[0], (336.0 - reset - 10.0, 8.0, colour::DIM));
    }

    #[test]
    fn a_bar_is_amber_from_ninety_percent_and_unknown_is_never_zero() {
        assert_eq!(bar_fill(Some(89.96)), (0.9, colour::TEXT));
        assert_eq!(bar_fill(Some(90.0)), (0.9, colour::WARNING));
        assert_eq!(bar_fill(Some(42.55)), (0.426, colour::TEXT));
        assert_eq!(bar_fill(None).0, 0.0);
        assert_eq!(share_text(Some(42.0)), "42%");
        assert_eq!(share_text(Some(42.5)), "42.5%");
        assert_eq!(share_text(None), "unknown");

        // Its second bar isn't known: only the track is drawn.
        let d = drawn(&example("all-shapes"), 0);
        assert_eq!(find(&d.figures, "unknown").3, colour::QUIET);
        assert_eq!(fills(&d.figures).len(), 3);
        assert!(has(&d.figures, "Resets in 2 h"));
    }

    #[test]
    fn a_big_number_is_as_large_as_fits_on_one_line() {
        // Half of 88 px a letter: 7 letters are 308 px, and 8 are 352.
        for (letters, size) in [
            (7, 88.0),
            (8, 72.0),
            (11, 60.0),
            (14, 48.0),
            (17, 38.0),
            (22, 30.0),
        ] {
            assert_eq!(big_face(&Halves, &"8".repeat(letters)).size, size, "{letters}");
        }
        assert_eq!(big_face(&Halves, &"8".repeat(40)).size, 30.0, "wrapped");

        let all = example("all-shapes");
        let d = drawn(&all, 1);
        let (x, y, face, ink) = find(&d.figures, "1234.5 k");
        assert_eq!((x, face.size, ink), (0.0, 72.0, colour::TEXT));
        let block = 93.0 + 4.0 + 26.0;
        assert_eq!(y, (d.area.1 - block) / 2.0);
        assert_eq!(find(&d.figures, "Since midnight").1, y + 97.0);
        // Unknown: a dash without its unit.
        let d = drawn(&all, 2);
        assert_eq!(find(&d.figures, "–").3, colour::QUIET);
    }

    #[test]
    fn numbers_are_written_as_the_display_writes_them() {
        let number = |value, decimals, unit: Option<&str>| {
            number_text(&BigNumber {
                value,
                decimals,
                unit: unit.map(Into::into),
                caption: None,
            })
        };
        assert_eq!(number(Some(40.84), Some(1), Some("°C")), "40.8 °C");
        assert_eq!(number(Some(-0.2), None, None), "0");
        assert_eq!(number(Some(-0.02), Some(1), Some("m")), "0.0 m");
        assert_eq!(number(Some(-1.5), Some(1), None), "-1.5");
        assert_eq!(number(None, Some(1), Some("m")), "–");
    }

    #[test]
    fn long_text_is_smaller_and_cut_off_with_a_scroll_bar() {
        let text = |n: usize| {
            FULL.page(&page(TextBlock {
                text: "word ".repeat(n / 5).trim_end().into(),
            }))
        };
        let size = |d: &Drawing| match &d.figures[0] {
            Mark::Words { face, .. } => (face.size, face.line),
            other => panic!("{other:?}"),
        };
        let short = text(100);
        assert_eq!(size(&short), (24.0, 35.0));
        assert!(fills(&short.marks).is_empty());
        let long = text(280);
        assert_eq!(size(&long), (20.0, 30.0));
        // 32 letters a line are 6 words: 10 lines are 296 px high, and only 293 fit.
        assert_eq!(fills(&long.marks).len(), 1, "a scroll bar");
        assert!(long
            .figures
            .iter()
            .all(|m| matches!(m, Mark::Words { w, .. } if *w == 326.0)));
    }

    #[test]
    fn a_list_gets_smaller_past_five_lines_and_its_details_keep_to_their_share() {
        let list = |count: usize, detail: &str| {
            FULL.page(&page(List {
                items: (0..count)
                    .map(|i| ListItem {
                        text: format!("Line {i}"),
                        detail: Some(detail.into()),
                    })
                    .collect(),
            }))
            .figures
        };
        assert_eq!(find(&list(5, "x"), "Line 4"), (0.0, 144.0, BODY, colour::TEXT));
        assert_eq!(find(&list(6, "x"), "Line 1"), (0.0, 27.0, SMALL, colour::TEXT));
        assert_eq!(find(&list(1, "ten"), "ten").0, 336.0 - 31.0);
        let wide = list(2, "a detail of many words");
        assert_eq!(find(&wide, "a detail of").0, 336.0 - 151.0);
        assert_eq!(find(&wide, "Line 1").1, 26.0 * 2.0 + 10.0);
        assert!(has(&list(0, ""), "Nothing listed"));
    }

    #[test]
    fn ages_are_worded_as_on_the_display() {
        let mut s = page(TextBlock { text: "x".into() });
        let start = s.now.unwrap();
        let mut age = |seconds: i64, stale_after: u32| {
            s.page.stale_after_seconds = stale_after;
            age_text(&s.page, Some(start.plus_seconds(seconds)))
        };
        let week = 604_800;
        for (seconds, words) in [
            (0, "Updated just now"),
            (59, "Updated just now"),
            (60, "Updated 1 min ago"),
            (12_000, "Updated 3 h 20 min ago"),
            (10_800, "Updated 3 h ago"),
            (187_200, "Updated 2 d 4 h ago"),
        ] {
            assert_eq!(age(seconds, week), (words.into(), false));
        }
        assert_eq!(age(1800, 1800), ("Updated 30 min ago".into(), false));
        assert_eq!(age(1860, 1800), ("Stale. Updated 31 min ago".into(), true));
        assert_eq!(age(30, 10), ("Stale. Updated just now".into(), true));
        assert_eq!(age_text(&s.page, None).0, "Saved; age unknown");
        s.page.updated_at = None;
        assert_eq!(age_text(&s.page, s.now).0, "Never updated");

        let stale = drawn(&example("stale-provider-reported"), 0);
        assert!(stale.marks.iter().any(|m| matches!(
            m,
            Mark::Words { words, colour, .. }
                if words.starts_with("Stale. Updated ") && *colour == colour::WARNING
        )));
    }

    #[test]
    fn resets_are_worded_as_on_the_display() {
        let now = Timestamp::from_unix(1_800_000_000).unwrap();
        let reset = |s: i64| reset_text(Some(now.plus_seconds(s)), Some(now)).unwrap();
        assert_eq!(reset(12_000), "Resets in 3 h 20 min");
        assert_eq!(reset(59), "Resets in under a minute");
        assert_eq!(reset(0), "Reset due");
        assert_eq!(reset_text(Some(now), None), None, "a saved page");
        assert_eq!(reset_text(None, Some(now)), None);
    }

    #[test]
    fn there_is_a_dot_for_every_page_and_one_for_the_status_screen() {
        let d = drawn(&example("demo-three-pages"), 1);
        let row = fills(&d.marks);
        let (on, off) = ((8.0, 8.0, colour::TEXT), (6.0, 6.0, colour::DIM));
        assert_eq!(row, [off, on, off, off]);

        let bad = Status {
            words: "Can't reach the hub".into(),
            tone: Tone::Warn,
        };
        let row = dots(11, 0, Some(&bad));
        assert_eq!(row.len(), 11);
        assert_eq!(fills(&row)[10], (6.0, 6.0, colour::WARNING));
        let (Mark::Fill { x: first, .. }, Mark::Fill { x: last, w, .. }) = (&row[0], &row[10]) else {
            panic!("dots")
        };
        assert_eq!(first + last + w, 336.0, "centred");
        assert_eq!(fills(&FULL.no_pages(None).marks).len(), 2);
    }

    #[test]
    fn a_page_the_display_cant_show_is_a_card() {
        let snapshot = example("custom-kind");
        let at = snapshot.pages.iter().position(|p| p.kind.contains('/')).unwrap();
        let d = drawn(&snapshot, at);
        assert_eq!(d.area.0, 63.0);
        assert!(!d.marks.iter().any(|m| matches!(m, Mark::Frame { .. })));
        assert!(has(&d.figures, "It may need a firmware update."));
        assert_eq!(
            find(&d.figures, "It may need a firmware update.").3,
            colour::QUIET
        );

        let mut s = meters(1, false);
        s.page.data = Some(serde_json::json!({"items": "none"}));
        let d = FULL.page(&s);
        assert_eq!(find(&d.figures, "This display can't show this").1, 0.0);
        assert!(!has(&d.figures, "It may need a firmware update."));
    }

    #[test]
    fn a_page_the_app_doesnt_know_isnt_said_to_be_one_a_display_cant_show() {
        let d = FULL.screen(&Screen::OwnDesign("Weather".into()));
        assert!(has(&d.marks, "Weather") && has(&d.figures, "No preview here"));
        assert!(!has(&d.figures, "This display can't show this"));
    }

    #[test]
    fn an_unavailable_page_says_why_and_has_no_age() {
        let mut s = page(TextBlock { text: "x".into() });
        s.page = Page::unavailable("p", "Title", "meter", 1800, Some("No source yet.".into()));
        let d = FULL.page(&s);
        assert!(has(&d.marks, "UNAVAILABLE") && has(&d.figures, "No source yet."));
        assert!(!has(&d.marks, "Never updated"));
        s.page.note = None;
        assert!(has(&FULL.page(&s).figures, "No data available"));
    }

    #[test]
    fn words_break_after_a_space_and_only_inside_one_that_is_too_long() {
        let lines = |s: &str| wrap(&Halves, s, BODY, 100.0);
        assert_eq!(lines("one two three"), ["one two", "three"]);
        assert_eq!(lines("exactly 10"), ["exactly 10"]);
        assert_eq!(lines("abcdefghijklm no"), ["abcdefghij", "klm no"]);
        assert_eq!(lines("well-known-thing"), ["well-", "known-", "thing"]);
        assert_eq!(lines(""), [""]);
    }

    /// The pretend font of `protocol/v1/layout/README.md`, for the figures only.
    struct Pretend;

    impl Measure for Pretend {
        fn width(&self, words: &str, font: Font) -> i32 {
            Halves.width(words, layout_face(font)).ceil() as i32
        }

        fn line(&self, font: Font) -> i32 {
            i32::from(font.size) * 5 / 4
        }
    }

    fn layout_page(data: serde_json::Value) -> Showing {
        let mut s = page(TextBlock { text: "x".into() });
        s.page.kind = hub_protocol::shapes::KIND_LAYOUT.into();
        s.page.data = Some(data);
        s
    }

    fn sizing_file(name: &str) -> serde_json::Value {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../protocol/v1/layout");
        serde_json::from_str(&std::fs::read_to_string(format!("{dir}/{name}.json")).unwrap()).unwrap()
    }

    /// The marks of a layout page go exactly where the shared sizing files say, which the display's own
    /// tests read too.
    #[test]
    fn a_layout_is_drawn_where_the_sizing_files_put_it() {
        for name in ["weather", "home-power", "home-server", "scrolls"] {
            let file = sizing_file(name);
            let l = layout::read(&file["layout"]).unwrap();
            let int = |v: &serde_json::Value| v.as_i64().unwrap() as f32;
            let (width, height) = (int(&file["width"]), int(&file["height"]));
            let drawn = FULL.layout(&l, width, height);
            assert_eq!(
                (drawn.y, drawn.scrolls),
                (int(&file["laid_height"]), file["scrolls"].as_bool())
            );

            let mut marks = drawn.marks.iter().peekable();
            for spot in file["spots"].as_array().unwrap() {
                let (x, y, w, h) = (int(&spot["x"]), int(&spot["y"]), int(&spot["w"]), int(&spot["h"]));
                match spot["type"].as_str().unwrap() {
                    "text" | "number" => {
                        let lines = spot["lines"].as_array().unwrap();
                        for (i, line) in lines.iter().enumerate() {
                            let Some(Mark::Words {
                                x: at_x,
                                y: at_y,
                                w: wide,
                                face,
                                words,
                                ..
                            }) = marks.next()
                            else {
                                panic!("{name}: words for {spot}")
                            };
                            let top = y + i as f32 * h / lines.len() as f32;
                            assert_eq!((*at_x, *at_y, *wide), (x, top, w), "{name}: {spot}");
                            assert_eq!(Some(words.as_str()), line.as_str(), "{name}");
                            assert_eq!(face.size, int(&spot["size"]), "{name}: {spot}");
                            assert_eq!(Some(face.strong), spot["strong"].as_bool(), "{name}: {spot}");
                        }
                    }
                    "bar" => {
                        let track = Mark::Fill {
                            x,
                            y,
                            w,
                            h,
                            radius: h / 2.0,
                            colour: colour::DIM,
                        };
                        assert_eq!(marks.next(), Some(&track), "{name}: {spot}");
                        let full =
                            |m: &&Mark| matches!(m, Mark::Fill { colour, .. } if *colour != colour::DIM);
                        marks.next_if(full);
                    }
                    "box" => assert!(
                        matches!(marks.next(), Some(Mark::Frame { x: a, y: b, w: c, h: d, .. })
                            if (*a, *b, *c, *d) == (x, y, w, h)),
                        "{name}: {spot}"
                    ),
                    _ => {}
                }
            }
            assert_eq!(marks.next(), None, "{name}: nothing else is drawn");
        }
    }

    #[test]
    fn a_layout_page_has_the_room_its_rules_are_written_for() {
        let d = FULL.page(&layout_page(sizing_file("weather")["layout"].clone()));
        assert_eq!(d.area, (97.0, 293.0));
        assert!(has(&d.marks, "MANUAL") && has(&d.marks, "Updated just now"));
        assert_eq!(find(&d.figures, "Showers").2, TITLE);
        assert_eq!(find(&d.figures, "Feels like 11°").3, colour::QUIET);
        let rain = d.figures.last().unwrap();
        assert!(
            matches!(rain, Mark::Fill { w, .. } if (w - 336.0 * 0.7).abs() < 0.01),
            "{rain:?}"
        );
    }

    /// `place` counts in the font files' line heights, and the lines are drawn in the faces'.
    #[test]
    fn a_layouts_lines_are_as_high_as_the_faces_they_are_drawn_in() {
        let regular = [16, 20, 24].map(|size| Font { size, strong: false });
        let strong = [16, 20, 26, 30, 38, 48, 60, 72, 88].map(|size| Font { size, strong: true });
        for font in regular.into_iter().chain(strong) {
            assert_eq!(GEIST.line(font) as f32, layout_face(font).line, "{font:?}");
        }
    }

    #[test]
    fn a_layout_makes_room_for_the_scroll_bar_once() {
        let line = serde_json::json!({"type": "text", "text": "A line"});
        let of = |n: usize| FULL.page(&layout_page(serde_json::json!({"parts": vec![line.clone(); n]})));
        // Lines of 25 and gaps of 12: eight are 284 high, and nine 321.
        let short = of(8);
        assert!(!short.scrolls && fills(&short.marks).is_empty());
        let long = of(9);
        assert!(long.scrolls);
        let wide = |d: &Drawing| match &d.figures[0] {
            Mark::Words { w, .. } => *w,
            other => panic!("{other:?}"),
        };
        assert_eq!((wide(&short), wide(&long)), (336.0, 326.0));
        assert_eq!(fills(&long.marks), [(3.0, 293.0 * (293.0 / 321.0), colour::DIM)]);
    }

    #[test]
    fn a_layouts_colours_and_dashes_are_the_displays() {
        let d = FULL.page(&layout_page(serde_json::json!({"parts": [
            {"type": "text", "text": "Fine", "colour": "good"},
            {"type": "text", "text": "Not fine", "colour": "bad"},
            {"type": "number", "value": null, "unit": "°", "colour": "good", "align": "centre"},
            {"type": "bar", "percent": null, "colour": "warning"},
        ]})));
        assert_eq!(find(&d.figures, "Fine").3, colour::GOOD);
        assert_eq!(find(&d.figures, "Not fine").3, colour::BAD);
        assert_eq!(find(&d.figures, "–").3, colour::QUIET);
        assert_eq!(fills(&d.figures).len(), 1, "an empty bar");
    }

    #[test]
    fn a_layout_with_a_part_this_app_doesnt_know_is_a_card() {
        let d = FULL.page(&layout_page(serde_json::json!({"parts": [{"type": "dial"}]})));
        assert!(has(&d.figures, "It may need a firmware update."));
    }

    #[test]
    fn the_updating_screen_says_not_to_unplug() {
        let d = FULL.screen(&Screen::Updating);
        assert_eq!(find(&d.marks, "Updating"), (0.0, 22.0, TITLE, colour::TEXT));
        let said: Vec<&str> = d
            .marks
            .iter()
            .filter_map(|m| match m {
                Mark::Words { words, colour, .. } if *colour == colour::WARNING => Some(words.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(said.join(" "), "Don't unplug or turn off this display.");
        assert!(d.figures.is_empty() && fills(&d.marks).is_empty(), "no dots");
    }
}
