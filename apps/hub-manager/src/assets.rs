//! Embedded assets: the fonts, and the kit's icons.

use std::borrow::Cow;

use gpui::{App, AssetSource, SharedString, TextRenderingMode};

pub const GEIST_REGULAR: &[u8] = include_bytes!("../../../assets/fonts/Geist-Regular.ttf");
pub const GEIST_SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/Geist-SemiBold.ttf");
const GEIST_MONO: &[u8] = include_bytes!("../../../assets/fonts/GeistMono-Regular.ttf");

/// Loads the bundled fonts and sets how text is smoothed.
pub fn set_up_text(cx: &mut App) {
    // Greyscale smoothing: subpixel colour fringes look worse with light text on black.
    cx.set_text_rendering_mode(TextRenderingMode::Grayscale);
    cx.text_system()
        .add_fonts(vec![
            Cow::Borrowed(GEIST_REGULAR),
            Cow::Borrowed(GEIST_SEMIBOLD),
            Cow::Borrowed(GEIST_MONO),
        ])
        .expect("the bundled fonts load");
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(crate::kit::icon::document(path).map(|svg| Cow::Owned(svg.into_bytes())))
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}
