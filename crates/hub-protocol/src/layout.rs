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

use crate::limits::*;
use crate::shapes::text_problem;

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

/// Reads a layout as a display does: every rule is checked, and a field it doesn't know is ignored. A
/// missing `text`, `value` or `percent` reads as `null`.
///
/// The parts are read in the order they are written, a part's own fields before the parts inside it, and
/// the first problem decides the answer.
pub fn read(data: &Value) -> Result<Layout, LayoutProblem> {
    Reader::new(false).layout(data)
}

/// Reads a layout as a hub does before sending it. As well as [`read`]'s rules, it refuses a field the
/// part doesn't have, `width` on a part that isn't directly in a row, and a part without its `text`,
/// `value` or `percent` (send `null` for one that isn't known).
pub fn read_strict(data: &Value) -> Result<Layout, LayoutProblem> {
    Reader::new(true).layout(data)
}

type Fields = serde_json::Map<String, Value>;

fn bad(path: &str, why: impl std::fmt::Display) -> LayoutProblem {
    LayoutProblem::Bad(format!("{path}: {why}"))
}

/// What a part is inside of.
#[derive(Clone, Copy, Default)]
struct Inside {
    /// Rows, columns and boxes, at any depth.
    depth: usize,
    a_row: bool,
    a_box: bool,
    /// Directly in a row.
    row_part: bool,
}

struct Reader {
    strict: bool,
    parts: usize,
}

impl Reader {
    fn new(strict: bool) -> Self {
        Self { strict, parts: 0 }
    }

    fn layout(&mut self, data: &Value) -> Result<Layout, LayoutProblem> {
        let Some(fields) = data.as_object() else {
            return Err(bad("data", "must be an object"));
        };
        self.known_fields("", fields, &["parts", "gap"])?;
        let gap = gap_of("", fields)?;
        let list = parts_of("", fields, usize::MAX)?;
        Ok(Layout {
            gap,
            parts: self.parts("", list, Inside::default())?,
        })
    }

    /// Reads the parts of `path`, which is empty at the root.
    fn parts(&mut self, path: &str, list: &[Value], inside: Inside) -> Result<Vec<Part>, LayoutProblem> {
        list.iter()
            .enumerate()
            .map(|(i, v)| self.part(&at(path, &format!("parts[{i}]")), v, inside))
            .collect()
    }

    /// Never more than [`MAX_LAYOUT_DEPTH`] + 1 deep, however deep `v` is.
    fn part(&mut self, path: &str, v: &Value, inside: Inside) -> Result<Part, LayoutProblem> {
        let Some(f) = v.as_object() else {
            return Err(bad(path, "must be an object"));
        };
        let Some(kind) = f.get("type").and_then(Value::as_str) else {
            return Err(bad(&at(path, "type"), "must be the name of a part"));
        };
        let own: &[&str] = match kind {
            "text" => &["text", "size", "colour", "align"],
            "number" => &["value", "decimals", "prefix", "unit", "size", "colour", "align"],
            "bar" => &["percent", "colour", "thin"],
            "box" | "column" => &["parts", "gap"],
            "row" => &["parts", "gap", "align"],
            _ => {
                return Err(LayoutProblem::UnknownPart(format!(
                    "{path}: there is no part called {kind:?}; use text, number, bar, box, row or column"
                )))
            }
        };
        self.parts += 1;
        if self.parts > MAX_LAYOUT_PARTS {
            return Err(bad(
                path,
                format!("a layout has at most {MAX_LAYOUT_PARTS} parts, counting rows, columns and boxes"),
            ));
        }
        let mut within = Inside {
            row_part: kind == "row",
            ..inside
        };
        if matches!(kind, "box" | "row" | "column") {
            within.depth += 1;
            if within.depth > MAX_LAYOUT_DEPTH {
                return Err(bad(
                    path,
                    format!("rows, columns and boxes go at most {MAX_LAYOUT_DEPTH} deep"),
                ));
            }
            if kind == "row" && std::mem::replace(&mut within.a_row, true) {
                return Err(bad(path, "a row can't be inside a row"));
            }
            if kind == "box" && std::mem::replace(&mut within.a_box, true) {
                return Err(bad(path, "a box can't be inside a box"));
            }
        }

        if self.strict {
            if inside.row_part {
                self.known_fields(path, f, &[&["type", "width"], own].concat())?;
            } else if kind != "row" && f.contains_key("width") {
                return Err(bad(
                    &at(path, "width"),
                    "only a part directly in a row has a width",
                ));
            } else {
                self.known_fields(path, f, &[&["type"], own].concat())?;
            }
            if let Some(name) = ["text", "value", "percent"]
                .iter()
                .find(|n| own.contains(n) && !f.contains_key(**n))
            {
                return Err(bad(
                    &at(path, name),
                    "missing; send null when there is nothing to show",
                ));
            }
        }

        // A row has no width: it can't be in a row.
        let width = if kind == "row" { None } else { width_of(path, f)? };
        Ok(match kind {
            "text" => Part::Text(Text {
                text: words(path, f, "text", MAX_TEXT_LEN)?,
                size: named(path, f, "size", &TEXT_SIZES)?,
                colour: named(path, f, "colour", &COLOURS)?,
                align: named(path, f, "align", &ALIGNS)?,
                width,
            }),
            "number" => Part::Number(Number {
                value: number(path, f, "value", |x| x.abs() <= MAX_BIG_NUMBER_ABS)
                    .map_err(|p| bad(&p, "a number is from -1e15 to 1e15, or null"))?,
                decimals: whole(path, f, "decimals", 0, MAX_DECIMALS)?,
                prefix: words(path, f, "prefix", MAX_PREFIX_LEN)?,
                unit: words(path, f, "unit", MAX_UNIT_LEN)?,
                size: number_size(path, f)?,
                colour: named(path, f, "colour", &COLOURS)?,
                align: named(path, f, "align", &ALIGNS)?,
                width,
            }),
            "bar" => Part::Bar(Bar {
                percent: number(path, f, "percent", |x| (0.0..=100.0).contains(&x))
                    .map_err(|p| bad(&p, "a bar needs a number from 0 to 100, or null"))?,
                colour: named(path, f, "colour", &COLOURS)?,
                thin: match present(f, "thin") {
                    None => None,
                    Some(Value::Bool(b)) => Some(*b),
                    Some(_) => return Err(bad(&at(path, "thin"), "must be true or false")),
                },
                width,
            }),
            "row" => {
                let gap = gap_of(path, f)?;
                let align = named(path, f, "align", &ROW_ALIGNS)?;
                let list = parts_of(path, f, MAX_ROW_PARTS)?;
                Part::Row(Row {
                    parts: self.parts(path, list, within)?,
                    gap,
                    align,
                })
            }
            _ => {
                let gap = gap_of(path, f)?;
                let list = parts_of(path, f, usize::MAX)?;
                let parts = self.parts(path, list, within)?;
                if kind == "box" {
                    Part::Box(BoxPart { parts, gap, width })
                } else {
                    Part::Column(Column { parts, gap, width })
                }
            }
        })
    }

    /// Refuses a field that isn't in `known`, for a hub.
    fn known_fields(&self, path: &str, f: &Fields, known: &[&str]) -> Result<(), LayoutProblem> {
        match f.keys().find(|k| !known.contains(&k.as_str())) {
            Some(k) if self.strict => {
                let hint = if k == "color" && known.contains(&"colour") {
                    "; did you mean colour?"
                } else {
                    ""
                };
                let path = if path.is_empty() { "data" } else { path };
                Err(bad(path, format!("unknown field {k:?}{hint}")))
            }
            _ => Ok(()),
        }
    }
}

const TEXT_SIZES: [(&str, TextSize); 6] = [
    ("small", TextSize::Small),
    ("small-bold", TextSize::SmallBold),
    ("body", TextSize::Body),
    ("body-bold", TextSize::BodyBold),
    ("large", TextSize::Large),
    ("title", TextSize::Title),
];
const COLOURS: [(&str, Colour); 5] = [
    ("text", Colour::Text),
    ("quiet", Colour::Quiet),
    ("good", Colour::Good),
    ("warning", Colour::Warning),
    ("bad", Colour::Bad),
];
const ALIGNS: [(&str, Align); 3] = [
    ("left", Align::Left),
    ("centre", Align::Centre),
    ("right", Align::Right),
];
const ROW_ALIGNS: [(&str, RowAlign); 3] = [
    ("top", RowAlign::Top),
    ("middle", RowAlign::Middle),
    ("bottom", RowAlign::Bottom),
];
/// The sizes only a number can have.
const NUMBER_PIXELS: [u8; 6] = [30, 38, 48, 60, 72, 88];

fn at(path: &str, name: &str) -> String {
    if path.is_empty() {
        name.into()
    } else {
        format!("{path}.{name}")
    }
}

/// A field that is there and isn't `null`.
fn present<'a>(f: &'a Fields, name: &str) -> Option<&'a Value> {
    f.get(name).filter(|v| !v.is_null())
}

fn parts_of<'a>(path: &str, f: &'a Fields, most: usize) -> Result<&'a [Value], LayoutProblem> {
    let path = at(path, "parts");
    let Some(list) = f.get("parts").and_then(Value::as_array) else {
        return Err(bad(&path, "must be a list of parts"));
    };
    if list.is_empty() {
        return Err(bad(&path, "must have at least one part"));
    }
    if list.len() > most {
        return Err(bad(&path, format!("a row has at most {most} parts")));
    }
    Ok(list)
}

fn words(path: &str, f: &Fields, name: &str, max: usize) -> Result<Option<String>, LayoutProblem> {
    match present(f, name) {
        None => Ok(None),
        Some(Value::String(s)) => match text_problem(s, max) {
            Some(why) => Err(bad(&at(path, name), why)),
            None => Ok(Some(s.clone())),
        },
        Some(_) => Err(bad(&at(path, name), "must be words, or null")),
    }
}

/// A number that `ok` allows. The error is the field's path, for the caller to say what it needs.
fn number(path: &str, f: &Fields, name: &str, ok: impl Fn(f64) -> bool) -> Result<Option<f64>, String> {
    match present(f, name) {
        None => Ok(None),
        Some(v) => match v.as_f64().filter(|x| x.is_finite() && ok(*x)) {
            Some(x) => Ok(Some(x)),
            None => Err(at(path, name)),
        },
    }
}

/// A whole number, which may be written as `2.0`.
fn whole_from(v: &Value, least: u8, most: u8) -> Option<u8> {
    v.as_f64()
        .filter(|x| x.fract() == 0.0 && (f64::from(least)..=f64::from(most)).contains(x))
        .map(|x| x as u8)
}

fn whole(path: &str, f: &Fields, name: &str, least: u8, most: u8) -> Result<Option<u8>, LayoutProblem> {
    match present(f, name) {
        None => Ok(None),
        Some(v) => match whole_from(v, least, most) {
            Some(n) => Ok(Some(n)),
            None => Err(bad(
                &at(path, name),
                format!("must be a whole number from {least} to {most}"),
            )),
        },
    }
}

fn gap_of(path: &str, f: &Fields) -> Result<Option<u8>, LayoutProblem> {
    whole(path, f, "gap", 0, MAX_LAYOUT_GAP)
}

fn width_of(path: &str, f: &Fields) -> Result<Option<Width>, LayoutProblem> {
    match present(f, "width") {
        None => Ok(None),
        Some(Value::String(s)) if s == "fit" => Ok(Some(Width::Fit)),
        Some(v) => match whole_from(v, 1, MAX_SHARE) {
            Some(n) => Ok(Some(Width::Share(n))),
            None => Err(bad(
                &at(path, "width"),
                format!("must be a whole number from 1 to {MAX_SHARE}, or \"fit\""),
            )),
        },
    }
}

fn number_size(path: &str, f: &Fields) -> Result<Option<NumberSize>, LayoutProblem> {
    match present(f, "size") {
        Some(v @ Value::Number(_)) => match whole_from(v, 0, 255).filter(|n| NUMBER_PIXELS.contains(n)) {
            Some(n) => Ok(Some(NumberSize::Pixels(n))),
            None => Err(bad(
                &at(path, "size"),
                "must be 30, 38, 48, 60, 72 or 88, or a text size's name",
            )),
        },
        _ => Ok(named(path, f, "size", &TEXT_SIZES)?.map(NumberSize::Named)),
    }
}

fn named<T: Copy>(
    path: &str,
    f: &Fields,
    name: &str,
    from: &[(&str, T)],
) -> Result<Option<T>, LayoutProblem> {
    let Some(v) = present(f, name) else {
        return Ok(None);
    };
    if let Some((_, found)) = from.iter().find(|(n, _)| v.as_str() == Some(n)) {
        return Ok(Some(*found));
    }
    let (last, rest) = from.split_last().expect("every list has names");
    let rest: Vec<&str> = rest.iter().map(|(n, _)| *n).collect();
    Err(bad(
        &at(path, name),
        format!("use {} or {}", rest.join(", "), last.0),
    ))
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
pub fn arrange(l: &Layout, width: i32, height: i32, m: &dyn Measure) -> Arranged {
    let once = |width: i32| {
        let mut a = Arranger { m, spots: Vec::new() };
        let gap = l.gap.unwrap_or(DEFAULT_GAP);
        let height = a.stack(&l.parts, gap, 0, 0, width.max(0));
        (a.spots, height)
    };
    let (spots, high) = once(width);
    if high <= height {
        return Arranged {
            spots,
            height: high,
            scrolls: false,
        };
    }
    let (spots, high) = once(width.saturating_sub(SCROLL_ROOM));
    Arranged {
        spots,
        height: high,
        scrolls: true,
    }
}

/// What to draw, in order, for a layout in a space `width` by `height`.
pub fn place(l: &Layout, width: i32, height: i32, m: &dyn Measure) -> Laid {
    fn draw(parts: &[Part], spots: &mut std::vec::IntoIter<Spot>, m: &dyn Measure, out: &mut Vec<Placed>) {
        for part in parts {
            let spot = spots.next().expect("a spot for each part");
            match part {
                Part::Text(t) => {
                    let colour = shown_colour(t.text.is_some(), t.colour);
                    draw_words(spot, colour, t.align, m, out);
                }
                Part::Number(n) => {
                    let colour = shown_colour(known(n.value).is_some(), n.colour);
                    draw_words(spot, colour, n.align, m, out);
                }
                Part::Bar(b) => out.push(Placed::Bar {
                    x: spot.x,
                    y: spot.y,
                    w: spot.w,
                    h: spot.h,
                    thousandths: known(b.percent).map(|p| (p.clamp(0.0, 100.0) * 10.0).round() as u16),
                    colour: b.colour.unwrap_or_default(),
                }),
                Part::Box(_) => out.push(Placed::Frame {
                    x: spot.x,
                    y: spot.y,
                    w: spot.w,
                    h: spot.h,
                }),
                Part::Row(_) | Part::Column(_) => {}
            }
            draw(part.parts(), spots, m, out);
        }
    }
    let a = arrange(l, width, height, m);
    let mut placed = Vec::new();
    draw(&l.parts, &mut a.spots.into_iter(), m, &mut placed);
    Laid {
        placed,
        height: a.height,
        scrolls: a.scrolls,
    }
}

fn draw_words(spot: Spot, colour: Colour, align: Option<Align>, m: &dyn Measure, out: &mut Vec<Placed>) {
    let font = spot.font.expect("words have a font");
    let high = m.line(font);
    let mut y = spot.y;
    for line in spot.lines {
        out.push(Placed::Words {
            x: spot.x,
            y,
            w: spot.w,
            font,
            colour,
            align: align.unwrap_or_default(),
            line,
        });
        y = y.saturating_add(high);
    }
}

/// A dash is grey, whatever colour was asked for.
fn shown_colour(known: bool, colour: Option<Colour>) -> Colour {
    if known {
        colour.unwrap_or_default()
    } else {
        Colour::Quiet
    }
}

fn known(x: Option<f64>) -> Option<f64> {
    x.filter(|x| x.is_finite())
}

/// A number with its prefix and unit, as it is drawn: `$64.10`, `-$5`, `82%`, `3.2 kW`, or [`DASH`].
pub fn number_words(n: &Number) -> String {
    let Some(value) = known(n.value) else {
        return DASH.into();
    };
    let places = usize::from(n.decimals.unwrap_or(0).min(MAX_DECIMALS));
    let digits = format!("{:.places$}", value.abs());
    // A small negative figure that rounds to nothing has no sign.
    let sign = if value < 0.0 && digits.contains(|c: char| ('1'..='9').contains(&c)) {
        "-"
    } else {
        ""
    };
    let prefix = n.prefix.as_deref().unwrap_or("");
    match n.unit.as_deref() {
        None | Some("") => format!("{sign}{prefix}{digits}"),
        Some(unit @ ("°" | "%")) => format!("{sign}{prefix}{digits}{unit}"),
        Some(unit) => format!("{sign}{prefix}{digits} {unit}"),
    }
}

/// The display's own fonts, largest first. A step down never changes one kind to the other.
const REGULAR: [u8; 3] = [24, 20, 16];
const STRONG: [u8; 9] = [88, 72, 60, 48, 38, 30, 26, 20, 16];

fn text_font(size: TextSize) -> Font {
    let (size, strong) = match size {
        TextSize::Small => (16, false),
        TextSize::SmallBold => (16, true),
        TextSize::Body => (20, false),
        TextSize::BodyBold => (20, true),
        TextSize::Large => (24, false),
        TextSize::Title => (26, true),
    };
    Font { size, strong }
}

/// `asked`, or the first smaller font that `fits`, or the smallest there is.
fn step_down(asked: Font, fits: impl Fn(Font) -> bool) -> Font {
    let sizes: &[u8] = if asked.strong { &STRONG } else { &REGULAR };
    let fonts = sizes.iter().filter(|s| **s <= asked.size).map(|s| Font {
        size: *s,
        strong: asked.strong,
    });
    let smallest = fonts.clone().next_back().unwrap_or(asked);
    fonts.into_iter().find(|f| fits(*f)).unwrap_or(smallest)
}

/// A line can break after any of these, as everywhere else on the display.
const BREAKS: [char; 10] = [' ', ',', '.', ';', ':', '-', '_', ')', ']', '}'];

/// The words of a text or number, whichever way it wraps.
struct Words<'a> {
    words: std::borrow::Cow<'a, str>,
    asked: Font,
    /// It shrinks to stay on one line, rather than only to keep its longest word whole.
    one_line: bool,
}

impl<'a> Words<'a> {
    fn of(part: &'a Part) -> Option<Self> {
        match part {
            Part::Text(t) => Some(Self {
                words: t.text.as_deref().unwrap_or(DASH).into(),
                asked: text_font(t.size.unwrap_or_default()),
                one_line: false,
            }),
            Part::Number(n) => Some(Self {
                words: number_words(n).into(),
                asked: match n.size.unwrap_or(NumberSize::Pixels(DEFAULT_NUMBER_SIZE)) {
                    NumberSize::Named(size) => text_font(size),
                    NumberSize::Pixels(size) => Font { size, strong: true },
                },
                one_line: true,
            }),
            _ => None,
        }
    }

    /// Its font and lines in a space `w` wide.
    fn wrap(&self, w: i32, m: &dyn Measure) -> (Font, Vec<String>) {
        let words = &*self.words;
        let wide = |s: &str, font| m.width(s.trim_end_matches(' '), font);
        let font = step_down(self.asked, |font| {
            if self.one_line {
                wide(words, font) <= w
            } else {
                words.split_inclusive(BREAKS).all(|word| wide(word, font) <= w)
            }
        });
        let fits = |from: usize, to: usize| wide(&words[from..to], font) <= w;

        let mut lines = Vec::new();
        let mut push = |from: usize, to: usize| lines.push(words[from..to].trim_end_matches(' ').to_string());
        // The line being filled is `words[start..end]`.
        let (mut start, mut end) = (0, 0);
        for word in words.split_inclusive(BREAKS) {
            let next = end + word.len();
            // A space stays at the end of its line, however long that is.
            if word != " " && !fits(start, next) {
                if start < end {
                    push(start, end);
                    start = end;
                }
                if !fits(start, next) {
                    for (i, letter) in word.char_indices() {
                        let (from, to) = (end + i, end + i + letter.len_utf8());
                        if from > start && letter != ' ' && !fits(start, to) {
                            push(start, from);
                            start = from;
                        }
                    }
                }
            }
            end = next;
        }
        push(start, end);
        (font, lines)
    }
}

/// How wide a `"fit"` part is, if it has all the room it wants.
fn natural_width(part: &Part, m: &dyn Measure) -> i32 {
    if let Some(w) = Words::of(part) {
        return m.width(&w.words, w.asked).max(0);
    }
    let inside = part.parts().iter().map(|p| natural_width(p, m));
    match part {
        Part::Bar(_) => LEAST_WIDTH,
        Part::Row(r) => inside.fold(gaps(r), i32::saturating_add),
        Part::Box(_) => inside.max().unwrap_or(0).saturating_add(2 * BOX_INSET),
        _ => inside.max().unwrap_or(0),
    }
}

fn gaps(r: &Row) -> i32 {
    i32::from(r.gap.unwrap_or(DEFAULT_GAP)) * (r.parts.len().max(1) as i32 - 1)
}

/// How wide each part of a row is, in a row `w` wide.
fn row_widths(r: &Row, w: i32, m: &dyn Measure) -> Vec<i32> {
    let mut left = (w - gaps(r)).max(0);
    let mut unplaced = r.parts.len() as i32;
    let mut widths = vec![0; r.parts.len()];
    for (part, width) in r.parts.iter().zip(&mut widths) {
        if part.width() == Some(Width::Fit) {
            unplaced -= 1;
            let most = (left - LEAST_WIDTH * unplaced).max(0);
            *width = natural_width(part, m).min(most);
            left -= *width;
        }
    }
    let shares: Vec<(usize, i32)> = r
        .parts
        .iter()
        .enumerate()
        .filter_map(|(i, part)| match part.width() {
            Some(Width::Fit) => None,
            Some(Width::Share(n)) => Some((i, i32::from(n))),
            None => Some((i, 1)),
        })
        .collect();
    let all: i32 = shares.iter().map(|(_, n)| n).sum();
    let mut rest = left;
    for (at, (i, n)) in shares.iter().enumerate() {
        widths[*i] = if at + 1 == shares.len() {
            rest
        } else {
            left * n / all.max(1)
        };
        rest -= widths[*i];
    }
    widths
}

struct Arranger<'a> {
    m: &'a dyn Measure,
    spots: Vec<Spot>,
}

impl Arranger<'_> {
    /// Puts parts one under the other, and returns how high they are together.
    fn stack(&mut self, parts: &[Part], gap: u8, x: i32, y: i32, w: i32) -> i32 {
        let mut high = 0i32;
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                high = high.saturating_add(i32::from(gap));
            }
            high = high.saturating_add(self.part(part, x, y.saturating_add(high), w));
        }
        high
    }

    /// Puts one part, and everything in it, and returns how high it is.
    fn part(&mut self, part: &Part, x: i32, y: i32, w: i32) -> i32 {
        let here = self.spots.len();
        self.spots.push(Spot {
            x,
            y,
            w,
            ..Spot::default()
        });
        let h = match part {
            Part::Text(_) | Part::Number(_) => {
                let words = Words::of(part).expect("a text or a number has words");
                let (font, lines) = words.wrap(w, self.m);
                let h = self.m.line(font).saturating_mul(lines.len() as i32);
                self.spots[here].font = Some(font);
                self.spots[here].lines = lines;
                h
            }
            Part::Bar(b) if b.thin == Some(true) => THIN_BAR_HEIGHT,
            Part::Bar(_) => BAR_HEIGHT,
            Part::Box(b) => {
                let gap = b.gap.unwrap_or(DEFAULT_INNER_GAP);
                let inner = (w - 2 * BOX_INSET).max(0);
                self.stack(
                    &b.parts,
                    gap,
                    x + BOX_INSET.min(w / 2),
                    y.saturating_add(BOX_INSET),
                    inner,
                )
                .saturating_add(2 * BOX_INSET)
            }
            Part::Column(c) => self.stack(&c.parts, c.gap.unwrap_or(DEFAULT_INNER_GAP), x, y, w),
            Part::Row(r) => self.row(r, x, y, w),
        };
        self.spots[here].h = h;
        h
    }

    fn row(&mut self, r: &Row, x: i32, y: i32, w: i32) -> i32 {
        let gap = i32::from(r.gap.unwrap_or(DEFAULT_GAP));
        let mut next = x;
        // Each part's own spots, and its height.
        let mut placed = Vec::with_capacity(r.parts.len());
        for (part, width) in r.parts.iter().zip(row_widths(r, w, self.m)) {
            let from = self.spots.len();
            let h = self.part(part, next.min(x + w), y, width);
            placed.push((from..self.spots.len(), h));
            next += width + gap;
        }
        let high = placed.iter().map(|(_, h)| *h).max().unwrap_or(0);
        for (spots, h) in placed {
            let down = match r.align.unwrap_or_default() {
                RowAlign::Top => 0,
                RowAlign::Middle => (high - h) / 2,
                RowAlign::Bottom => high - h,
            };
            for spot in &mut self.spots[spots] {
                spot.y = spot.y.saturating_add(down);
            }
        }
        high
    }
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
