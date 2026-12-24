//! The kit's icons: plain shapes drawn for this app on a 16 px grid, not taken from an icon set.
//!
//! GPUI draws an SVG as a mask tinted with the element's text colour, so the shapes are black.

use gpui::{prelude::*, px, svg, Hsla, SharedString, Svg};

use super::tokens::SIZE_ICON;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Plus,
    Wifi,
    Gear,
    Previous,
    Next,
    Warning,
    More,
    Copy,
    Computer,
    /// A small computer without a screen, such as a Raspberry Pi.
    Board,
    Display,
    Tick,
}

/// (icon, file name, shapes). Lines are 1.5 px with round ends;
const SHAPES: &[(Icon, &str, &str)] = &[
    (Icon::Plus, "plus", r#"<path d="M8 3.25v9.5M3.25 8h9.5"/>"#),
    // Three arcs round one point, each a quarter turn, and the point.
    (
        Icon::Wifi,
        "wifi",
        r#"<path d="M2.34 6.84A8 8 0 0 1 13.66 6.84M4.46 8.96A5 5 0 0 1 11.54 8.96"/><circle cx="8" cy="12.25" r="1.25" fill="black" stroke="none"/>"#,
    ),
    (
        Icon::Gear,
        "gear",
        r#"<circle cx="8" cy="8" r="4.25"/><circle cx="8" cy="8" r="1.25"/><path d="M8 3.75V2M8 14v-1.75M3.75 8H2M14 8h-1.75M5 5 3.76 3.76M12.24 12.24 11 11M5 11l-1.24 1.24M12.24 3.76 11 5"/>"#,
    ),
    (
        Icon::Previous,
        "previous",
        r#"<path d="M9.75 3.5 5.25 8l4.5 4.5"/>"#,
    ),
    (Icon::Next, "next", r#"<path d="M6.25 3.5 10.75 8l-4.5 4.5"/>"#),
    (
        Icon::Warning,
        "warning",
        r#"<path d="M8 2.25 14.5 13.5h-13zM8 6.5v3"/><circle cx="8" cy="11.5" r=".85" fill="black" stroke="none"/>"#,
    ),
    (
        Icon::More,
        "more",
        r#"<g fill="black" stroke="none"><circle cx="3.5" cy="8" r="1.1"/><circle cx="8" cy="8" r="1.1"/><circle cx="12.5" cy="8" r="1.1"/></g>"#,
    ),
    // A sheet, and the corner of the one behind it.
    (
        Icon::Copy,
        "copy",
        r#"<rect x="6" y="6" width="7.75" height="7.75" rx="1.5"/><path d="M3.25 10H2.25V2.25H10V3.25"/>"#,
    ),
    (
        Icon::Computer,
        "computer",
        r#"<rect x="2" y="3" width="12" height="8.25" rx="1.5"/><path d="M8 11.25V13.5M5.75 13.5h4.5"/>"#,
    ),
    (
        Icon::Board,
        "board",
        r#"<rect x="1.75" y="4.25" width="12.5" height="7.5" rx="1.5"/><path d="M4.75 8h.01M7.25 8h.01M9.75 8h1.5"/>"#,
    ),
    (
        Icon::Display,
        "display",
        r#"<rect x="3.75" y="1.75" width="8.5" height="12.5" rx="2"/><path d="M7 11.75h2"/>"#,
    ),
    (Icon::Tick, "tick", r#"<path d="M3.25 8.5 6.5 11.5 12.75 4.75"/>"#),
];

/// The SVG document for a kit asset path, such as `kit/plus.svg` (used by the app's asset source).
pub fn document(path: &str) -> Option<String> {
    let name = path.strip_prefix("kit/")?.strip_suffix(".svg")?;
    let (icon, _, shapes) = SHAPES.iter().find(|(_, n, _)| *n == name)?;
    // The tick is only ever drawn small, in a box, so its line is thicker to match.
    let line = if *icon == Icon::Tick { 2.2 } else { 1.5 };
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="{line}" stroke-linecap="round" stroke-linejoin="round">{shapes}</svg>"##
    ))
}

impl Icon {
    fn path(self) -> SharedString {
        let name = SHAPES.iter().find(|(i, ..)| *i == self).map_or("", |(_, n, _)| n);
        format!("kit/{name}.svg").into()
    }

    /// The icon at its usual size.
    pub fn draw(self, colour: Hsla) -> Svg {
        self.sized(SIZE_ICON, colour)
    }

    pub fn sized(self, size: f32, colour: Hsla) -> Svg {
        svg()
            .flex_none()
            .size(px(size))
            .path(self.path())
            .text_color(colour)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_has_a_document() {
        use Icon::*;
        for icon in [
            Plus, Wifi, Gear, Previous, Next, Warning, More, Copy, Computer, Board, Display, Tick,
        ] {
            assert!(document(&icon.path()).is_some(), "{icon:?}");
        }
        assert!(document("kit/none.svg").is_none());
    }
}
