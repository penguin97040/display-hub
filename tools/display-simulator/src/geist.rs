//! Geist as the display draws it: how wide words are and how high a line is, worked out from the font
//! files as the display's own drawing library does, and the letters' outlines for a picture.
//!
//! The display rounds each letter's width to a whole pixel, so widths here are added up the same way.

use hub_protocol::layout::{Font, Measure};
use ttf_parser::gpos::{PairAdjustment, PositioningSubtable};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

const REGULAR: &[u8] = include_bytes!("../../../assets/fonts/Geist-Regular.ttf");
const SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/Geist-SemiBold.ttf");

pub struct Geist {
    regular: Face<'static>,
    strong: Face<'static>,
}

impl Default for Geist {
    fn default() -> Self {
        let face = |bytes| Face::parse(bytes, 0).expect("the bundled fonts are whole");
        Self {
            regular: face(REGULAR),
            strong: face(SEMIBOLD),
        }
    }
}

impl Geist {
    fn face(&self, font: Font) -> &Face<'static> {
        if font.strong {
            &self.strong
        } else {
            &self.regular
        }
    }

    fn scale(&self, font: Font) -> f32 {
        f32::from(font.size) / f32::from(self.face(font).units_per_em())
    }

    /// Whether Geist has a letter for this. The display draws a hollow box for one it doesn't have.
    pub fn has(&self, c: char, strong: bool) -> bool {
        self.face(Font { size: 16, strong }).glyph_index(c).is_some()
    }

    /// Each letter and the pixels it takes, the space to the next letter included. `None` is a letter Geist
    /// doesn't have.
    fn letters(&self, words: &str, font: Font) -> Vec<(Option<GlyphId>, i32)> {
        let face = self.face(font);
        let scale = self.scale(font);
        let ids: Vec<Option<GlyphId>> = words.chars().map(|c| face.glyph_index(c)).collect();
        ids.iter()
            .enumerate()
            .map(|(i, id)| {
                let Some(id) = *id else {
                    return (None, self.line(font) / 2 + 2);
                };
                let next = ids.get(i + 1).copied().flatten().unwrap_or_default();
                let units = i32::from(face.glyph_hor_advance(id).unwrap_or(0)) + closer(face, id, next);
                (Some(id), (scale * units as f32 + 0.5) as i32)
            })
            .collect()
    }

    /// The outlines of one line of words as an SVG path. `x` is its left edge and `y` the top of its line.
    pub fn outline(&self, words: &str, font: Font, x: i32, y: i32) -> String {
        let face = self.face(font);
        let scale = self.scale(font);
        let below = (scale * f32::from(face.line_gap() - face.descender())) as i32;
        let mut path = Path {
            out: String::new(),
            x: x as f32,
            y: (y + self.line(font) - below) as f32,
            scale,
        };
        for (id, wide) in self.letters(words, font) {
            match id {
                Some(id) => drop(face.outline_glyph(id, &mut path)),
                None => path.hollow_box(y, wide - 2, self.line(font)),
            }
            path.x += wide as f32;
        }
        path.out
    }
}

impl Measure for Geist {
    fn width(&self, words: &str, font: Font) -> i32 {
        self.letters(words, font).iter().map(|(_, wide)| wide).sum()
    }

    fn line(&self, font: Font) -> i32 {
        let face = self.face(font);
        let units = i32::from(face.ascender()) - i32::from(face.descender()) + i32::from(face.line_gap());
        (self.scale(font) * units as f32) as i32
    }
}

/// How much closer (or further) this pair of letters sits than their own widths say, in the font's units.
fn closer(face: &Face, a: GlyphId, b: GlyphId) -> i32 {
    let Some(gpos) = face.tables().gpos else {
        return 0;
    };
    for lookup in gpos.lookups {
        for table in lookup.subtables.into_iter::<PositioningSubtable>() {
            let PositioningSubtable::Pair(pair) = table else {
                continue;
            };
            let Some(at) = pair.coverage().get(a) else {
                continue;
            };
            let found = match pair {
                PairAdjustment::Format1 { sets, .. } => sets.get(at).and_then(|s| s.get(b)),
                PairAdjustment::Format2 { classes, matrix, .. } => {
                    matrix.get((classes.0.get(a), classes.1.get(b)))
                }
            };
            if let Some((first, _)) = found {
                return i32::from(first.x_advance);
            }
        }
    }
    0
}

struct Path {
    out: String,
    x: f32,
    y: f32,
    scale: f32,
}

impl Path {
    /// What the display draws for a letter it doesn't have: a 1-pixel outline.
    fn hollow_box(&mut self, top: i32, w: i32, h: i32) {
        let x = self.x as i32 + 1;
        self.out += &format!(
            "M{x} {top}h{w}v{h}h-{w}ZM{} {}v{}h{}v-{}Z",
            x + 1,
            top + 1,
            h - 2,
            w - 2,
            h - 2
        );
    }

    fn at(&self, x: f32, y: f32) -> String {
        format!("{:.2} {:.2}", self.x + x * self.scale, self.y - y * self.scale)
    }
}

impl OutlineBuilder for Path {
    fn move_to(&mut self, x: f32, y: f32) {
        self.out += &format!("M{}", self.at(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.out += &format!("L{}", self.at(x, y));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.out += &format!("Q{} {}", self.at(x1, y1), self.at(x, y));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.out += &format!("C{} {} {}", self.at(x1, y1), self.at(x2, y2), self.at(x, y));
    }
    fn close(&mut self) {
        self.out.push('Z');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Widths and line heights the display's own drawing library gave for these fonts.
    #[test]
    fn words_are_as_wide_as_on_the_display() {
        let g = Geist::default();
        let fonts =
            [(16, false), (20, false), (26, true), (72, true)].map(|(size, strong)| Font { size, strong });
        for (words, wide) in [
            ("Weather", [61, 77, 106, 291]),
            ("Feels like 11°", [91, 113, 157, 435]),
            ("Backup drive is nearly full", [191, 236, 322, 895]),
            ("AY", [19, 24, 32, 89]),
            ("We", [23, 29, 40, 111]),
            ("42.5%", [46, 57, 78, 214]),
            ("1013 hPa", [65, 82, 110, 305]),
            ("Ōtorohanga", [86, 107, 146, 409]),
            ("–", [9, 12, 15, 43]),
            ("日本", [24, 30, 36, 96]),
            ("0.0 kW", [53, 66, 90, 247]),
        ] {
            assert_eq!(fonts.map(|f| g.width(words, f)), wide, "{words}");
        }
        let lines = [16, 20, 24, 26, 30, 38, 48, 60, 72, 88].map(|size| g.line(Font { size, strong: true }));
        assert_eq!(lines, [20, 26, 31, 33, 39, 49, 62, 78, 93, 114]);
        assert!(g.has('ā', false) && !g.has('日', false));
    }
}
