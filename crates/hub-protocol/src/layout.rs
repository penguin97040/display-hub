//! `layout`: a Custom layout page. A few kinds of part, flowing down the page, and the rules that say
//! exactly where each one goes.
//!
//! What is here is a layout as a display gets it, with its figures already filled in. The design it was
//! made from, with a `{key}` where each figure goes, stays on the hub.
//!
//! [`place`] is used by the app's preview and the simulator. The firmware has the same rules in C, and
//! the files in `protocol/v1/layout/` hold the right answers for both. Its `README.md` says each rule in
//! words.

use serde::{Serialize, Serializer};
use serde_json::Value;

/// The space between parts when a layout doesn't say: at the root and in a row, and in a box or column.
pub const DEFAULT_GAP: u8 = 12;
pub const DEFAULT_INNER_GAP: u8 = 4;
/// A number's size when a layout doesn't say.
pub const DEFAULT_NUMBER_SIZE: u8 = 48;
/// From a box's outside to its parts, on every side: a 1-pixel outline and 12 pixels of space.
pub const BOX_INSET: i32 = 13;
/// How high a bar is, and a thin one.
pub const BAR_HEIGHT: i32 = 12;
pub const THIN_BAR_HEIGHT: i32 = 8;
/// The width a row keeps for each part it hasn't placed yet, and a bar's own width when it is `"fit"`.
pub const LEAST_WIDTH: i32 = 48;
/// How much narrower the parts are on a page that scrolls, to leave room for the scroll bar.
pub const SCROLL_ROOM: i32 = 10;
/// Shown for words or a number that isn't known.
pub const DASH: &str = "–";

/// A layout with its figures filled in. Made by [`read`], which checks every rule.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Layout {
    /// Pixels between parts. Absent means [`DEFAULT_GAP`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap: Option<u8>,
    /// From top to bottom.
    pub parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Part {
    Text(Text),
    Number(Number),
    Bar(Bar),
    Box(BoxPart),
    Row(Row),
    Column(Column),
}

/// Words, which wrap.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Text {
    /// `null` is shown as a grey dash.
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<TextSize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colour: Option<Colour>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<Align>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<Width>,
}

/// A number, which shrinks to stay on one line.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Number {
    /// `null` is shown as a grey dash, never as 0.
    pub value: Option<f64>,
    /// Decimal places to show, 0 to 3. Absent means 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u8>,
    /// Drawn tight against the number, such as `$`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Absent means [`DEFAULT_NUMBER_SIZE`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<NumberSize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colour: Option<Colour>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<Align>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<Width>,
}

/// A share from 0 to 100, as a bar.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Bar {
    /// `null` draws an empty bar.
    pub percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colour: Option<Colour>,
    /// 8 pixels high instead of 12.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thin: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<Width>,
}

/// An outline round its parts, which are on top of each other.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct BoxPart {
    pub parts: Vec<Part>,
    /// Absent means [`DEFAULT_INNER_GAP`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<Width>,
}

/// One to four parts, side by side.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Row {
    pub parts: Vec<Part>,
    /// Absent means [`DEFAULT_GAP`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<RowAlign>,
}

/// Parts on top of each other.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Column {
    pub parts: Vec<Part>,
    /// Absent means [`DEFAULT_INNER_GAP`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<Width>,
}

/// The named sizes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextSize {
    Small,
    SmallBold,
    #[default]
    Body,
    BodyBold,
    Large,
    Title,
}

/// A named size, or 30, 38, 48, 60, 72 or 88.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum NumberSize {
    Named(TextSize),
    Pixels(u8),
}

/// A colour's name. The exact colours are the display's own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Colour {
    /// White.
    #[default]
    Text,
    /// Grey.
    Quiet,
    /// Green.
    Good,
    /// Amber.
    Warning,
    /// Red.
    Bad,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    #[default]
    Left,
    Centre,
    Right,
}

/// Where a row's lower parts sit beside its tallest one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RowAlign {
    Top,
    #[default]
    Middle,
    Bottom,
}

/// How much of its row a part takes. Only a part directly in a row has one. Absent means one share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    /// 1 to 12, against the other parts' shares.
    Share(u8),
    /// As wide as its words on one line.
    Fit,
}

impl Serialize for Width {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Width::Share(n) => s.serialize_u8(*n),
            Width::Fit => s.serialize_str("fit"),
        }
    }
}

/// Why a layout can't be used. Each message starts with where, such as `parts[2].percent`.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LayoutProblem {
    /// A type of part this version doesn't know, so a display says it may need an update.
    #[error("{0}")]
    UnknownPart(String),
    /// Anything else.
    #[error("{0}")]
    Bad(String),
}

/// Reads a layout as a display does: every rule is checked, and a field it doesn't know is ignored.
pub fn read(_data: &Value) -> Result<Layout, LayoutProblem> {
    Err(LayoutProblem::Bad("not built yet".into()))
}

/// Reads a layout as a hub does before sending it. As well as [`read`]'s rules, it refuses a field the
/// part doesn't have, `width` on a part that isn't directly in a row, and a part without its `text`,
/// `value` or `percent` (send `null` for one that isn't known).
pub fn read_strict(data: &Value) -> Result<Layout, LayoutProblem> {
    read(data)
}

/// One of the display's fonts: Geist at this many pixels, regular or semibold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Font {
    pub size: u8,
    pub strong: bool,
}

/// How wide words are, and how high a line is, in whole pixels.
pub trait Measure {
    fn width(&self, words: &str, font: Font) -> i32;
    fn line(&self, font: Font) -> i32;
}

/// One thing to draw. Pixels from the top left of the space the page has for its figures.
#[derive(Clone, Debug, PartialEq)]
pub enum Placed {
    /// One line of words, already broken, in a space `w` wide. It is one line of its font high.
    Words {
        x: i32,
        y: i32,
        w: i32,
        font: Font,
        colour: Colour,
        align: Align,
        line: String,
    },
    /// `thousandths` of it is filled, from the left. `None` is an empty bar.
    Bar {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        thousandths: Option<u16>,
        colour: Colour,
    },
    /// A box's outline.
    Frame { x: i32, y: i32, w: i32, h: i32 },
}

/// A layout, ready to draw.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Laid {
    pub placed: Vec<Placed>,
    pub height: i32,
    /// It was taller than its space, so it scrolls and was laid out again [`SCROLL_ROOM`] narrower.
    pub scrolls: bool,
}

/// Where one part is, rows and columns included.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spot {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// The font a text or number is drawn in, after any step down.
    pub font: Option<Font>,
    /// Its words, broken into lines.
    pub lines: Vec<String>,
}

/// Every part's place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Arranged {
    /// One for each part, in the order they are written: a part, then the parts inside it.
    pub spots: Vec<Spot>,
    pub height: i32,
    pub scrolls: bool,
}

/// Works out where every part goes, in a space `width` by `height`.
pub fn arrange(_l: &Layout, _width: i32, _height: i32, _m: &dyn Measure) -> Arranged {
    Arranged::default()
}

/// What to draw, in order, for a layout in a space `width` by `height`.
pub fn place(_l: &Layout, _width: i32, _height: i32, _m: &dyn Measure) -> Laid {
    Laid::default()
}

/// A number with its prefix and unit, as it is drawn: `$64.10`, `-$5`, `82%`, `3.2 kW`, or [`DASH`].
pub fn number_words(_n: &Number) -> String {
    DASH.into()
}

impl Layout {
    /// How many parts there are, rows, columns and boxes included.
    pub fn part_count(&self) -> usize {
        fn count(parts: &[Part]) -> usize {
            parts.iter().map(|p| 1 + count(p.parts())).sum()
        }
        count(&self.parts)
    }
}

impl Part {
    /// The parts inside it, if it is a box, row or column.
    pub fn parts(&self) -> &[Part] {
        match self {
            Part::Text(_) | Part::Number(_) | Part::Bar(_) => &[],
            Part::Box(b) => &b.parts,
            Part::Row(r) => &r.parts,
            Part::Column(c) => &c.parts,
        }
    }

    /// The `width` it asks for in its row.
    pub fn width(&self) -> Option<Width> {
        match self {
            Part::Text(t) => t.width,
            Part::Number(n) => n.width,
            Part::Bar(b) => b.width,
            Part::Box(b) => b.width,
            Part::Row(_) => None,
            Part::Column(c) => c.width,
        }
    }
}
