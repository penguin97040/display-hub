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
    for (word, spaces) in spaced(command) {
        // The pieces of a word sit flush; only its end gets the gap, as a margin rather than a trailing
        // space, which a line end would drop.
        let parts = command_parts(word);
        let last = parts.len() - 1;
        for (i, part) in parts.into_iter().enumerate() {
            // A part goes to the next line whole if it fits there, and only then breaks inside.
            let part = div().flex().flex_wrap().max_w_full().children(
                chunks(part)
                    .into_iter()
                    .map(|c| div().whitespace_nowrap().child(c)),
            );
            words = words.child(if i == last {
                part.mr(space * spaces as f32)
            } else {
                part
            });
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

/// The words of a command, each with how many spaces follow it: more than one mustn't start a line.
fn spaced(command: &str) -> Vec<(&str, usize)> {
    let mut out: Vec<(&str, usize)> = Vec::new();
    for word in command.split(' ') {
        match out.last_mut() {
            Some((_, spaces)) if word.is_empty() => *spaces += 1,
            _ => out.push((word, 1)),
        }
    }
    out
}

/// The most characters a piece of a command shows without a place to break.
const PIECE_MAX: usize = 24;

/// `word` split after each "/" when it is long enough to need it. Every character is kept, in order;
/// only how it is shown changes, never what is copied.
fn command_parts(word: &str) -> Vec<&str> {
    if word.chars().count() <= PIECE_MAX {
        return vec![word];
    }
    word.split_inclusive('/').collect()
}

/// A part cut every [`PIECE_MAX`] characters if it is longer than that (a checksum, say), so a narrow
/// window can always wrap it.
fn chunks(part: &str) -> Vec<String> {
    let chars: Vec<char> = part.chars().collect();
    match chars.len() {
        0 => vec![String::new()],
        _ => chars.chunks(PIECE_MAX).map(|c| c.iter().collect()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command_pieces(word: &str) -> Vec<String> {
        command_parts(word).into_iter().flat_map(chunks).collect()
    }

    #[test]
    fn two_spaces_stay_at_the_end_of_the_word_before_them() {
        assert_eq!(
            spaced("echo 'abc  file' | x"),
            [("echo", 1), ("'abc", 2), ("file'", 1), ("|", 1), ("x", 1)]
        );
    }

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
        // The file's name is one part, which breaks inside only where it doesn't fit on a line.
        assert_eq!(
            command_parts(url).last(),
            Some(&"display-hub-pi-arm64-0.1.0.tar.gz'")
        );
    }
}
