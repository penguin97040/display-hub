//! The old look's values, as 0xRRGGBB and px at 1x. This file is removed when the screens are
//! rewritten with `kit`, whose `tokens.rs` holds the new ones.

/// Page and panel fill.
pub const BLACK: u32 = 0x000000;
/// 1px rules and panel edges. Never text (1.5:1).
pub const LINE: u32 = 0x2c2c2c;
/// Labels and secondary text (6.5:1 on black).
pub const MUTED: u32 = 0x8f8f8f;
/// Primary text (18.8:1 on black).
pub const TEXT: u32 = 0xf2f2f2;
/// The single accent. At most 5% of any view at rest; black text on it, never white.
pub const BEAK: u32 = 0xdb7700;
/// Static pattern: idle cells and every eighth cell. Never text.
pub const FIELD_REST: u32 = 0x2c2c2c;
pub const FIELD_NODE: u32 = 0x4d4d4d;

pub const FONT_BODY: &str = "Geist";
pub const FONT_MONO: &str = "Geist Mono";

/// Static pattern pitch: a 2px square every 14px, a 4px square every 112px.
pub const PATTERN_PITCH: f32 = 14.0;
pub const PATTERN_NODE_PITCH: f32 = 112.0;

/// Label: 0.7rem mono, 0.1em tracking, upper case.
pub const LABEL_SIZE: f32 = 11.2;
pub const LABEL_TRACKING_EM: f32 = 0.1;
/// Button text: 0.8rem mono, 0.08em tracking, upper case.
pub const BUTTON_SIZE: f32 = 12.8;
pub const BUTTON_TRACKING_EM: f32 = 0.08;
pub const BODY_SIZE: f32 = 17.0;
pub const H2_SIZE: f32 = 24.0;
/// Minimum touch target.
pub const TARGET_MIN: f32 = 44.0;
pub const PANEL_GAP: f32 = 16.0;
/// The nominal value; layouts use the guide's `clamp()` (`ui::Metrics`).
#[allow(dead_code)]
pub const PANEL_PAD: f32 = 24.0;
/// Corner tick length on panels (0.75rem) and its stroke.
pub const TICK: f32 = 12.0;
pub const TICK_STROKE: f32 = 2.0;
