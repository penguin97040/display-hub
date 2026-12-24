//! How wide Geist's words are and how high its lines are on a display, worked out from the bundled font files as
//! the display's own drawing library does.
//!
//! The display rounds each letter's width to a whole pixel, so widths here are added up the same way.

use std::sync::LazyLock;

use hub_protocol::layout::{Font, Measure};
use ttf_parser::gpos::{PairAdjustment, PositioningSubtable};
use ttf_parser::{Face, GlyphId};

use crate::assets::{GEIST_REGULAR, GEIST_SEMIBOLD};

/// The bundled Geist, read once.
pub static GEIST: LazyLock<Geist> = LazyLock::new(|| {
    let face = |bytes| Face::parse(bytes, 0).expect("the bundled fonts are whole");
    Geist {
        regular: face(GEIST_REGULAR),
        strong: face(GEIST_SEMIBOLD),
    }
});

pub struct Geist {
    regular: Face<'static>,
    strong: Face<'static>,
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
}

impl Measure for Geist {
    fn width(&self, words: &str, font: Font) -> i32 {
        let face = self.face(font);
        let scale = self.scale(font);
        let mut letters = words.chars().map(|c| face.glyph_index(c)).peekable();
        let mut wide = 0;
        while let Some(letter) = letters.next() {
            wide += match letter {
                Some(id) => {
                    let next = letters.peek().copied().flatten().unwrap_or_default();
                    let units = i32::from(face.glyph_hor_advance(id).unwrap_or(0)) + closer(face, id, next);
                    (scale * units as f32 + 0.5) as i32
                }
                // The display draws a hollow box for a letter Geist doesn't have.
                None => self.line(font) / 2 + 2,
            };
        }
        wide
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Widths and line heights the display's own drawing library gave for these fonts.
    #[test]
    fn words_are_as_wide_as_on_the_display() {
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
            assert_eq!(fonts.map(|f| GEIST.width(words, f)), wide, "{words}");
        }
        let lines =
            [16, 20, 24, 26, 30, 38, 48, 60, 72, 88].map(|size| GEIST.line(Font { size, strong: true }));
        assert_eq!(lines, [20, 26, 31, 33, 39, 49, 62, 78, 93, 114]);
    }
}
