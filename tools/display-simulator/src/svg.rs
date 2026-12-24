//! A picture of a Custom layout page as a display shows it, 368 by 448 pixels. Its letters are drawn as
//! shapes, so it looks the same whether or not a computer has the font.

use hub_protocol::layout::{Align, Colour, Font, Laid, Measure, Placed};

use crate::geist::Geist;

pub const WIDTH: i32 = 368;
pub const HEIGHT: i32 = 448;
/// The space for a page's parts: its width, and its height under a title of one line.
pub const ROOM_WIDTH: i32 = 336;

const LEFT: i32 = 16;
const TOP: i32 = 22;
const BOTTOM: i32 = 418;
const GAP: i32 = 8;
/// Around the label's words: a 1-pixel frame, then this much at the sides, and above and below.
const LABEL_X: i32 = 7;
const LABEL_Y: i32 = 3;
const BESIDE: i32 = 24;

const SMALL: Font = Font {
    size: 16,
    strong: false,
};
const LABEL: Font = Font {
    size: 16,
    strong: true,
};
pub const TITLE: Font = Font {
    size: 26,
    strong: true,
};
const DIM: &str = "#404040";

fn hex(c: Colour) -> &'static str {
    match c {
        Colour::Text => "#ffffff",
        Colour::Quiet => "#a0a0a0",
        Colour::Good => "#40d060",
        Colour::Warning => "#ffb000",
        Colour::Bad => "#ff5040",
    }
}

fn label_height(g: &Geist) -> i32 {
    g.line(LABEL) + 2 * LABEL_Y
}

/// How high the space for a page's parts is, under a title on this many lines and with no note.
pub fn room_height(g: &Geist, title_lines: usize) -> i32 {
    let title = g.line(TITLE) * title_lines as i32;
    BOTTOM - TOP - label_height(g) - title - g.line(SMALL) - 3 * GAP
}

/// One page to picture: its title, already broken into lines, and its parts where they go.
pub struct Picture {
    pub title: Vec<String>,
    pub laid: Laid,
}

/// The pages side by side, as an SVG file.
pub fn draw(g: &Geist, pages: &[Picture]) -> String {
    let wide = pages.len() as i32 * (WIDTH + BESIDE) - BESIDE;
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{wide}\" height=\"{HEIGHT}\" viewBox=\"0 0 {wide} {HEIGHT}\">\n"
    );
    for (i, page) in pages.iter().enumerate() {
        out += &format!("<g transform=\"translate({})\">\n", i as i32 * (WIDTH + BESIDE));
        out += &one(g, page, i);
        out += "</g>\n";
    }
    out + "</svg>\n"
}

fn one(g: &Geist, page: &Picture, n: usize) -> String {
    let words = |line: &str, font, x, y, colour: Colour| {
        format!(
            "<path fill=\"{}\" d=\"{}\"/>\n",
            hex(colour),
            g.outline(line, font, x, y)
        )
    };
    let mut out = format!("<rect width=\"{WIDTH}\" height=\"{HEIGHT}\" rx=\"40\" fill=\"#000000\"/>\n");
    let mut y = TOP;
    let label = "DEMO";
    out += &frame(LEFT, y, g.width(label, LABEL) + 2 * LABEL_X, label_height(g), 6);
    out += &words(label, LABEL, LEFT + LABEL_X, y + LABEL_Y, Colour::Text);
    y += label_height(g) + GAP;
    for line in &page.title {
        out += &words(line, TITLE, LEFT, y, Colour::Text);
        y += g.line(TITLE);
    }
    y += GAP;

    let room = room_height(g, page.title.len()).max(0);
    out += &format!(
        "<clipPath id=\"room{n}\"><rect x=\"{LEFT}\" y=\"{y}\" width=\"{ROOM_WIDTH}\" height=\"{room}\"/></clipPath>\n<g clip-path=\"url(#room{n})\">\n"
    );
    for p in &page.laid.placed {
        out += &match p {
            Placed::Words {
                x,
                y: top,
                w,
                font,
                colour,
                align,
                line,
            } => {
                let spare = (w - g.width(line, *font)).max(0);
                let before = match align {
                    Align::Left => 0,
                    Align::Centre => spare / 2,
                    Align::Right => spare,
                };
                words(line, *font, LEFT + x + before, y + top, *colour)
            }
            Placed::Bar {
                x,
                y: top,
                w,
                h,
                thousandths,
                colour,
            } => {
                let bar = |w: i32, fill: &str| {
                    format!(
                        "<rect x=\"{}\" y=\"{}\" width=\"{w}\" height=\"{h}\" rx=\"{}\" fill=\"{fill}\"/>\n",
                        LEFT + x,
                        y + top,
                        h / 2
                    )
                };
                let filled = w * i32::from(thousandths.unwrap_or(0)) / 1000;
                bar(*w, DIM)
                    + &if filled > 0 {
                        bar(filled, hex(*colour))
                    } else {
                        String::new()
                    }
            }
            Placed::Frame { x, y: top, w, h } => frame(LEFT + x, y + top, *w, *h, 12),
        };
    }
    out += "</g>\n";
    if page.laid.scrolls {
        // At the top of the page, as long as the share of it that shows.
        let long = (i64::from(room) * i64::from(room) / i64::from(page.laid.height.max(1))).max(3);
        out += &format!(
            "<rect x=\"{}\" y=\"{y}\" width=\"3\" height=\"{long}\" rx=\"1.5\" fill=\"{DIM}\"/>\n",
            LEFT + ROOM_WIDTH - 3
        );
    }
    out + &words(
        "Updated just now",
        SMALL,
        LEFT,
        BOTTOM - g.line(SMALL),
        Colour::Quiet,
    )
}

/// A 1-pixel outline, inside the space given.
fn frame(x: i32, y: i32, w: i32, h: i32, round: i32) -> String {
    format!(
        "<rect x=\"{x}.5\" y=\"{y}.5\" width=\"{}\" height=\"{}\" rx=\"{round}\" fill=\"none\" stroke=\"{DIM}\"/>\n",
        (w - 1).max(0),
        (h - 1).max(0)
    )
}
