//! The design tokens as constants: colours as 0xRRGGBBAA, and sizes in px at 1x.
//!
//! The values are written out here so the app has no build step. A test checks every one against
//! `design/tokens.json`, and that neither file has a value the other lacks.

use gpui::{rgba, Hsla};

pub const FONT_BODY: &str = "Geist";
/// Only for things typed or copied.
pub const FONT_MONO: &str = "Geist Mono";

/// A text size with its line height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Type {
    pub size: f32,
    pub line: f32,
}

/// A token's colour, ready to draw with.
pub fn c(token: u32) -> Hsla {
    rgba(token).into()
}

macro_rules! colours {
    ($($(#[$doc:meta])* $name:ident = $value:literal, $path:literal;)*) => {
        $($(#[$doc])* pub const $name: u32 = $value;)*
        #[cfg(test)]
        const COLOURS: &[(&str, u32)] = &[$(($path, $name)),*];
    };
}

macro_rules! sizes {
    ($($(#[$doc:meta])* $name:ident = $value:literal, $path:literal;)*) => {
        $($(#[$doc])* pub const $name: f32 = $value;)*
        #[cfg(test)]
        const SIZES: &[(&str, f32)] = &[$(($path, $name)),*];
    };
}

macro_rules! types {
    ($($(#[$doc:meta])* $name:ident = $size:literal / $line:literal, $path:literal;)*) => {
        $($(#[$doc])* pub const $name: Type = Type { size: $size, line: $line };)*
        #[cfg(test)]
        const TYPES: &[(&str, Type)] = &[$(($path, $name)),*];
    };
}

colours! {
    /// The window. Two layers only: this, and cards on it.
    SURFACE_WINDOW = 0x131416ff, "surface.window";
    /// Cards and dialogs. Never a card inside a card.
    SURFACE_CARD = 0x1b1c1fff, "surface.card";
    /// Hovered rows and outlined buttons, the chosen tab or option, menus, quiet pills.
    SURFACE_RAISED = 0x26282cff, "surface.raised";
    /// A hovered or keyboard-chosen menu item, and a pressed outlined button.
    SURFACE_RAISED_HOVER = 0x34363cff, "surface.raisedHover";
    /// The inside of fields, option switches, command boxes and progress bars.
    SURFACE_WELL = 0x0d0e10ff, "surface.well";
    /// Over the window while a dialog is open.
    SURFACE_SCRIM = 0x040405b3, "surface.scrim";
    /// Under menus and dialogs.
    SURFACE_SHADOW = 0x0000008c, "surface.shadow";
    /// 1px card edges and dividers. Never the only sign of a control.
    LINE_RULE = 0x2b2d31ff, "line.rule";
    /// The edge of menus and dialogs, and menu dividers.
    LINE_RAISED = 0x3a3c42ff, "line.raised";
    /// Outlines of fields, tick boxes and buttons, and the scroll bar: at least 3:1 on the window and on cards.
    LINE_EDGE = 0x666973ff, "line.edge";
    /// Main text.
    TEXT_BODY = 0xedededff, "text.body";
    /// Secondary text and labels.
    TEXT_MUTED = 0xa1a1a1ff, "text.muted";
    /// Hints and times. Still at least 4.5:1 on the window and on cards.
    TEXT_FAINT = 0x8f8f8fff, "text.faint";
    /// The keyboard focus ring, the caret and selected text. Nothing else is blue.
    FOCUS = 0x52a8ffff, "focus";
    /// Main buttons and ticked boxes.
    MAIN_FILL = 0xedededff, "main.fill";
    /// A hovered main button.
    MAIN_HOVER = 0xffffffff, "main.hover";
    /// A pressed main button.
    MAIN_PRESS = 0xc9c9c9ff, "main.press";
    /// Text and ticks on the main fill.
    MAIN_TEXT = 0x0a0a0aff, "main.text";
    /// Status dots and finished steps.
    GOOD_SOLID = 0x4cc86aff, "good.solid";
    /// Text on the good tint.
    GOOD_TEXT = 0x74d98cff, "good.text";
    /// A tick on the solid colour.
    GOOD_ON_SOLID = 0x06220eff, "good.onSolid";
    /// A pill's fill.
    GOOD_TINT = 0x4cc86a21, "good.tint";
    /// A message box's fill.
    GOOD_PANEL = 0x4cc86a17, "good.panel";
    /// A message box's edge.
    GOOD_OUTLINE = 0x4cc86a59, "good.outline";
    /// Status dots and the warning icon.
    WARN_SOLID = 0xf5ab2eff, "warn.solid";
    /// Text on the warning tint.
    WARN_TEXT = 0xf8c264ff, "warn.text";
    /// Text in a warning box.
    WARN_BODY = 0xf6d28fff, "warn.body";
    /// A pill's fill.
    WARN_TINT = 0xf5ab2e24, "warn.tint";
    /// A warning box's fill.
    WARN_PANEL = 0xf5ab2e1a, "warn.panel";
    /// A warning box's edge.
    WARN_OUTLINE = 0xf5ab2e66, "warn.outline";
    /// Status dots and the final button that removes something.
    BAD_SOLID = 0xff5a4fff, "bad.solid";
    /// That button, hovered.
    BAD_HOVER = 0xff7369ff, "bad.hover";
    /// That button, pressed.
    BAD_PRESS = 0xe0493fff, "bad.press";
    /// Error text, and the names of actions that remove something.
    BAD_TEXT = 0xff8b82ff, "bad.text";
    /// Text on the solid colour.
    BAD_ON_SOLID = 0x1a0806ff, "bad.onSolid";
    /// An error box's fill.
    BAD_PANEL = 0xff5a4f1a, "bad.panel";
    /// An error box's edge.
    BAD_OUTLINE = 0xff5a4f66, "bad.outline";
    /// The edge of an outlined button that removes something.
    BAD_BUTTON_OUTLINE = 0xff5a4f8c, "bad.buttonOutline";
    /// A display's own screen in a preview: the darkest thing in the window.
    DISPLAY_SCREEN = 0x000000ff, "display.screen";
    /// The rim round the screen.
    DISPLAY_BEZEL = 0x030304ff, "display.bezel";
    /// The thin line round the rim.
    DISPLAY_BEZEL_EDGE = 0x3a3c42ff, "display.bezelEdge";
    /// Main text on the screen.
    DISPLAY_TEXT = 0xffffffff, "display.text";
    /// Small text on the screen.
    DISPLAY_MUTED = 0xa0a0a0ff, "display.muted";
    /// The empty part of a bar.
    DISPLAY_TRACK = 0x262626ff, "display.track";
    /// A box in a custom layout.
    DISPLAY_BOX = 0x161616ff, "display.box";
    /// A page dot that isn't the current page.
    DISPLAY_DOT = 0x404040ff, "display.dot";
    /// A bar at 90% or more, and warnings.
    DISPLAY_AMBER = 0xffb000ff, "display.amber";
    /// Good news.
    DISPLAY_GREEN = 0x40d060ff, "display.green";
}

sizes! {
    /// Tick boxes.
    RADIUS_TICK = 4.0, "radius.tick";
    /// Buttons, fields, tabs and menu items.
    RADIUS_CONTROL = 6.0, "radius.control";
    /// Message boxes and option switches.
    RADIUS_BOX = 8.0, "radius.box";
    /// Cards and menus.
    RADIUS_CARD = 10.0, "radius.card";
    RADIUS_DIALOG = 12.0, "radius.dialog";
    /// Buttons, fields and rows.
    SIZE_CONTROL = 32.0, "size.control";
    SIZE_CONTROL_SMALL = 28.0, "size.controlSmall";
    /// Previous and next under a preview.
    SIZE_PAGER_BUTTON = 24.0, "size.pagerButton";
    SIZE_TOP_BAR = 48.0, "size.topBar";
    SIZE_ICON = 16.0, "size.icon";
    SIZE_TICK_BOX = 16.0, "size.tickBox";
    SIZE_DOT = 8.0, "size.dot";
    SIZE_PILL = 22.0, "size.pill";
    SIZE_PROGRESS = 6.0, "size.progress";
    SIZE_STEP_STRIP = 4.0, "size.stepStrip";
    /// The strip a scroll bar sits in.
    SIZE_SCROLL_BAR = 12.0, "size.scrollBar";
    /// The thumb's width.
    SIZE_SCROLL_THUMB = 8.0, "size.scrollThumb";
    /// The shortest the thumb gets.
    SIZE_SCROLL_THUMB_MIN = 32.0, "size.scrollThumbMin";
    SIZE_FOCUS_RING = 2.0, "size.focusRing";
    /// Between a control and its focus ring.
    SIZE_FOCUS_GAP = 2.0, "size.focusGap";
    SIZE_DIALOG = 440.0, "size.dialog";
    SIZE_DIALOG_WIDE = 560.0, "size.dialogWide";
    SIZE_DIALOG_EXTRA_WIDE = 720.0, "size.dialogExtraWide";
    /// The narrowest a menu gets.
    SIZE_MENU = 212.0, "size.menu";
    /// Below this window width, cards stack and the window padding is smaller.
    SIZE_NARROW = 900.0, "size.narrow";
    /// Window padding.
    SPACE_WINDOW = 24.0, "space.window";
    SPACE_WINDOW_NARROW = 16.0, "space.windowNarrow";
    /// Card padding.
    SPACE_CARD = 16.0, "space.card";
    /// Between cards.
    SPACE_GAP = 16.0, "space.gap";
    /// Dialog padding.
    SPACE_DIALOG = 20.0, "space.dialog";
}

types! {
    /// Hints, times and pills.
    META = 12.0 / 16.0, "meta";
    /// Field labels, buttons and secondary text.
    SMALL = 13.0 / 18.0, "small";
    /// Body text. In SemiBold, a section heading inside a card.
    BODY = 14.0 / 20.0, "body";
    /// Card and screen titles, in SemiBold.
    TITLE = 16.0 / 24.0, "title";
    /// Dialog titles, in SemiBold.
    DIALOG_TITLE = 18.0 / 24.0, "dialogTitle";
    /// First-time setup titles, in SemiBold.
    SETUP_TITLE = 24.0 / 32.0, "setupTitle";
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn tokens() -> Value {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens.json");
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// Every token under `v`, as (dotted path, `$value`), in the file's order.
    fn leaves(v: &Value, path: &str, out: &mut Vec<(String, Value)>) {
        for (k, child) in v.as_object().unwrap() {
            if k.starts_with('$') {
                continue;
            }
            let path = if path.is_empty() {
                k.clone()
            } else {
                format!("{path}.{k}")
            };
            match child.get("$value") {
                Some(value) => out.push((path, value.clone())),
                None => leaves(child, &path, out),
            }
        }
    }

    /// The tokens in one group, sorted by path.
    fn group(name: &str, prefix: &str) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        leaves(&tokens()[name], prefix, &mut out);
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn px(v: &Value) -> f32 {
        assert_eq!(v["unit"], "px");
        v["value"].as_f64().unwrap() as f32
    }

    #[test]
    fn colours_match_the_token_file_both_ways() {
        let file: Vec<(String, u32)> = group("color", "")
            .into_iter()
            .map(|(path, v)| {
                let hex = v.as_str().unwrap().trim_start_matches('#');
                let n = u32::from_str_radix(hex, 16).unwrap();
                (path, if hex.len() == 6 { n << 8 | 0xff } else { n })
            })
            .collect();
        let mut here: Vec<(String, u32)> = COLOURS.iter().map(|(p, v)| (p.to_string(), *v)).collect();
        here.sort();
        assert_eq!(here, file);
    }

    #[test]
    fn sizes_match_the_token_file_both_ways() {
        let mut file: Vec<(String, f32)> = ["radius", "size", "space"]
            .iter()
            .flat_map(|g| group(g, g))
            .map(|(path, v)| (path, px(&v)))
            .collect();
        file.sort_by(|a, b| a.0.cmp(&b.0));
        let mut here: Vec<(String, f32)> = SIZES.iter().map(|(p, v)| (p.to_string(), *v)).collect();
        here.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(here, file);
    }

    #[test]
    fn type_matches_the_token_file_both_ways() {
        let t = tokens();
        assert_eq!(t["font"]["family"]["body"]["$value"][0], FONT_BODY);
        assert_eq!(t["font"]["family"]["mono"]["$value"][0], FONT_MONO);
        let file: Vec<(String, Type)> = group("typography", "")
            .into_iter()
            .map(|(path, v)| {
                let (size, line) = (px(&v["fontSize"]), px(&v["lineHeight"]));
                (path, Type { size, line })
            })
            .collect();
        let mut here: Vec<(String, Type)> = TYPES.iter().map(|(p, v)| (p.to_string(), *v)).collect();
        here.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(here, file);
        let allowed = [12.0, 13.0, 14.0, 16.0, 18.0, 24.0];
        assert!(here.iter().all(|(_, t)| allowed.contains(&t.size)));
    }

    fn channels(v: u32) -> [f64; 4] {
        v.to_be_bytes().map(|b| f64::from(b) / 255.0)
    }

    /// `top` as it looks over an opaque `under`.
    fn over(top: u32, under: u32) -> [f64; 3] {
        let (t, u) = (channels(top), channels(under));
        [0, 1, 2].map(|i| t[i] * t[3] + u[i] * (1.0 - t[3]))
    }

    /// The WCAG contrast ratio of two colours.
    fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
        let light = |c: [f64; 3]| {
            let [r, g, b] = c.map(|v| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[track_caller]
    fn at_least(ratio: f64, top: u32, under: [f64; 3]) {
        let got = contrast([0, 1, 2].map(|i| channels(top)[i]), under);
        assert!(got >= ratio, "{top:08x} is {got:.2}:1, below {ratio}:1");
    }

    fn solid(v: u32) -> [f64; 3] {
        over(v, v)
    }

    #[test]
    fn the_contrast_sum_is_right() {
        assert!((contrast([0.0; 3], [1.0; 3]) - 21.0).abs() < 0.01);
    }

    #[test]
    fn text_is_readable_on_every_surface_it_sits_on() {
        for surface in [SURFACE_WINDOW, SURFACE_CARD] {
            for text in [TEXT_BODY, TEXT_MUTED, TEXT_FAINT, BAD_TEXT] {
                at_least(4.5, text, solid(surface));
            }
            for (text, tint) in [
                (GOOD_TEXT, GOOD_TINT),
                (WARN_TEXT, WARN_TINT),
                (WARN_BODY, WARN_PANEL),
                (TEXT_BODY, WARN_PANEL),
                (TEXT_BODY, GOOD_PANEL),
                (TEXT_BODY, BAD_PANEL),
            ] {
                at_least(4.5, text, over(tint, surface));
            }
        }
        for fill in [MAIN_FILL, MAIN_HOVER, MAIN_PRESS] {
            at_least(4.5, MAIN_TEXT, solid(fill));
        }
        for fill in [BAD_SOLID, BAD_HOVER, BAD_PRESS] {
            at_least(4.5, BAD_ON_SOLID, solid(fill));
        }
        for text in [TEXT_BODY, TEXT_MUTED, BAD_TEXT] {
            at_least(4.5, text, solid(SURFACE_RAISED));
        }
        at_least(4.5, TEXT_BODY, solid(SURFACE_RAISED_HOVER));
        at_least(4.5, TEXT_FAINT, solid(SURFACE_WELL));
    }

    #[test]
    fn outlines_and_the_focus_ring_stand_out() {
        for surface in [SURFACE_WINDOW, SURFACE_CARD, SURFACE_WELL] {
            at_least(3.0, LINE_EDGE, solid(surface));
            at_least(3.0, FOCUS, solid(surface));
        }
    }
}
