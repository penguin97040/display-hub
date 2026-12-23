//! Something to copy, such as a command, in a box of its own.

use std::sync::Arc;

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, Div, ElementId, FontFeatures, SharedString, Stateful};

use super::text::sized;
use super::tokens::*;

/// The command in a well, wrapped so that all of it shows. Put its Copy button beside or under it.
pub fn command_box(id: impl Into<SharedString>, command: &str) -> Stateful<Div> {
    copy_box(id, "Command to run", command)
}

/// The same for anything else that is only copied, such as a one-time string. `what` says what it is,
/// for a screen reader.
pub fn copy_box(id: impl Into<SharedString>, what: &str, command: &str) -> Stateful<Div> {
    // One mono space.
    let space = px(SMALL.size * 0.6);
    let mut words = sized(div(), SMALL)
        .flex()
        .flex_wrap()
        .font_family(FONT_MONO)
        // No ligatures: "--run" must read as two hyphens, not one long dash that crowds its space.
        .font_features(FontFeatures(Arc::new(vec![
            ("calt".to_string(), 0),
            ("liga".to_string(), 0),
        ])))
        .text_color(c(TEXT_BODY));
    for word in command.split(' ') {
        // The pieces of a word sit flush; only its end gets the gap, as a margin rather than a trailing
        // space, which a line end would drop.
        let pieces = command_pieces(word);
        let last = pieces.len() - 1;
        for (i, piece) in pieces.into_iter().enumerate() {
            let piece = div().whitespace_nowrap().child(piece);
            words = words.child(if i == last { piece.mr(space) } else { piece });
        }
    }
    div()
        .id(ElementId::Name(id.into()))
        .role(Role::Group)
        .aria_label(format!("{what}: {command}"))
        .min_w_0()
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(c(SURFACE_WELL))
        .border_1()
        .border_color(c(LINE_RULE))
        .child(words)
}

/// The most characters a piece of a command shows without a place to break.
const PIECE_MAX: usize = 24;

/// `word` split after each "/" when it is long enough to need it, then any piece still longer than
/// [`PIECE_MAX`] (a checksum, say) cut every [`PIECE_MAX`] characters, so a narrow window can
/// always wrap it. Every character is kept, in order; only how it is shown changes, never what is
/// copied.
pub fn command_pieces(word: &str) -> Vec<String> {
    if word.chars().count() <= PIECE_MAX {
        return vec![word.to_string()];
    }
    word.split_inclusive('/')
        .flat_map(|part| {
            let chars: Vec<char> = part.chars().collect();
            chars
                .chunks(PIECE_MAX)
                .map(|c| c.iter().collect::<String>())
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_path_breaks_after_slashes_and_keeps_every_character() {
        let path = "/usr/local/share/display-hub/helpers/pi-status";
        let pieces = command_pieces(path);
        assert_eq!(pieces.concat(), path);
        assert!(pieces.len() > 1 && pieces[..pieces.len() - 1].iter().all(|p| p.ends_with('/')));
        assert_eq!(command_pieces("--run"), ["--run"]);
        assert_eq!(command_pieces("display-hub-helper"), ["display-hub-helper"]);
    }

    #[test]
    fn a_long_unbroken_piece_is_cut_so_it_can_wrap() {
        // A checksum as the install line quotes it: 65 characters, no space or slash.
        let sha = format!("'{}", "0123456789abcdef".repeat(4));
        let pieces = command_pieces(&sha);
        assert_eq!(pieces.concat(), sha);
        assert_eq!(
            pieces.iter().map(|p| p.chars().count()).collect::<Vec<_>>(),
            [24, 24, 17]
        );
        // Exactly the limit stays whole; one more is cut.
        let at = "a".repeat(PIECE_MAX);
        assert_eq!(command_pieces(&at), [at.as_str()]);
        assert_eq!(command_pieces(&format!("{at}b")), [at, "b".to_string()]);
        // Cut by characters, never inside one.
        let wide = "é".repeat(30);
        let pieces = command_pieces(&wide);
        assert_eq!(pieces.concat(), wide);
        assert!(pieces.iter().all(|p| p.chars().count() <= PIECE_MAX));
    }

    #[test]
    fn a_long_address_breaks_at_slashes_and_inside_long_parts() {
        let url = "'https://github.com/owner/repo/releases/download/v0.1.0/\
                   display-hub-pi-arm64-0.1.0.tar.gz'";
        let pieces = command_pieces(url);
        assert_eq!(pieces.concat(), url);
        assert!(pieces.iter().all(|p| p.chars().count() <= PIECE_MAX));
        assert!(pieces.contains(&"owner/".to_string()));
    }
}
