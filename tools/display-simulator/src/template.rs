//! Checks a template file for its maker: whether the app would take it, what pages it makes, and how much of
//! the screen each Custom layout page fills with the file's sample figures.

use std::collections::BTreeSet;

use hub_core::layout::{check_design, fill};
use hub_core::Settings;
use hub_protocol::layout::{self, arrange, place, Laid, Layout, Part, Placed, Text, TextSize};
use hub_protocol::limits::MAX_TITLE_LEN;
use hub_protocol::shapes::{KIND_BIG_NUMBER, KIND_LAYOUT, KIND_LIST, KIND_METER, KIND_TEXT};
use hub_templates::{import, quoted, PageRecipe, Refusal, Template, MAX_TEMPLATE_BYTES, MAX_TEMPLATE_PAGES};
use serde_json::{json, Value};

use crate::geist::Geist;
use crate::svg::{self, Picture};

/// The longest a file's name is repeated.
pub const MAX_FILE_NAME: usize = 40;

/// A file that passed.
#[derive(Debug)]
pub struct Checked {
    /// What to tell its maker.
    pub said: Vec<String>,
    /// A picture of its Custom layout pages, if it has any.
    pub svg: Option<String>,
}

/// Checks a template file called `file`. The error is one line saying why it can't be used.
pub fn check(file: &str, bytes: &[u8]) -> Result<Checked, String> {
    let file = quoted(file, MAX_FILE_NAME);
    let cant = |why: String| format!("{file} can't be used: {why}");
    let got = import(bytes).map_err(|r| cant(reason(&r)))?;
    let g = Geist::default();
    let titles = titles(&got.template);
    let (mut pages, mut notes, mut pictures) = (Vec::new(), Vec::new(), Vec::new());
    for (p, title) in got.template.pages.iter().zip(titles) {
        let named = format!("{title} ({})", kind_name(&p.kind));
        if p.kind != KIND_LAYOUT {
            pages.push(named);
            continue;
        }
        let page = measured(&g, p, &title).map_err(cant)?;
        pages.push(format!(
            "{named}, {} {}, {} of {} pixels high",
            page.parts,
            if page.parts == 1 { "part" } else { "parts" },
            page.picture.laid.height,
            page.room
        ));
        notes.extend(page.notes.into_iter().map(|n| format!("{title}: {n}")));
        pictures.push(page.picture);
    }
    let n = pages.len();
    let sometimes = got.template.pages.iter().any(|p| p.when.is_some());
    let mut said = vec![format!(
        "{file} can be used. It makes {}{n} {}: {}.",
        if sometimes { "up to " } else { "" },
        if n == 1 { "page" } else { "pages" },
        pages.join("; ")
    )];
    said.append(&mut notes);
    if got.had_setup {
        said.push("It has a setup command, which the app leaves out when it imports the file.".into());
    }
    Ok(Checked {
        said,
        svg: (!pictures.is_empty()).then(|| svg::draw(&g, &pictures)),
    })
}

struct Measured {
    parts: usize,
    /// How high the space for the parts is.
    room: i32,
    picture: Picture,
    notes: Vec<String>,
}

fn measured(g: &Geist, p: &PageRecipe, title: &str) -> Result<Measured, String> {
    let nothing = json!({});
    let design = check_design(p.design.as_ref().unwrap_or(&Value::Null))?;
    let filled = fill(&design, p.sample.as_ref().unwrap_or(&nothing))?;
    let layout = layout::read(&filled.data).map_err(|e| e.to_string())?;

    // A title as it is written, with its placeholders, can be longer than any page's title.
    let title: String = title.chars().take(MAX_TITLE_LEN).collect();
    let title = title_lines(g, title.trim_end());
    let room = svg::room_height(g, title.len()).max(0);
    let laid = place(&layout, svg::ROOM_WIDTH, room, g);
    let mut notes = Vec::new();
    if laid.scrolls {
        notes.push("This page is taller than the screen, so it scrolls.".into());
    }
    if p.sample.is_none() && !filled.missing.is_empty() {
        notes.push("It has no sample figures, so every figure is a dash here.".into());
    } else if !filled.missing.is_empty() {
        notes.push(format!(
            "The sample leaves out {}, so it shows a dash.",
            filled.missing.join(", ")
        ));
    }
    if !filled.unused.is_empty() {
        notes.push(format!(
            "The design doesn't use {} from the sample.",
            filled.unused.join(", ")
        ));
    }
    let unknown = letters_missing(g, &laid);
    if !unknown.is_empty() {
        notes.push(format!(
            "The display's font has no letter for {}, so it draws a box instead.",
            unknown.into_iter().collect::<Vec<_>>().join(" ")
        ));
    }
    Ok(Measured {
        parts: layout.part_count(),
        room,
        picture: Picture { title, laid },
        notes,
    })
}

/// Letters in the page's words that the display's font doesn't have.
fn letters_missing(g: &Geist, laid: &Laid) -> BTreeSet<String> {
    laid.placed
        .iter()
        .filter_map(|p| match p {
            Placed::Words { line, font, .. } => Some((line, font.strong)),
            _ => None,
        })
        .flat_map(|(line, strong)| line.chars().filter(move |c| !g.has(*c, strong)))
        .map(String::from)
        .collect()
}

/// A page's title, broken into lines as the display does.
fn title_lines(g: &Geist, title: &str) -> Vec<String> {
    let l = Layout {
        gap: None,
        parts: vec![Part::Text(Text {
            text: Some(title.into()),
            size: Some(TextSize::Title),
            ..Text::default()
        })],
    };
    let mut a = arrange(&l, svg::ROOM_WIDTH, i32::MAX, g);
    a.spots.remove(0).lines
}

/// Each page's title. One that needs answers nobody has given is shown as it is written.
fn titles(t: &Template) -> Vec<String> {
    match t.make_pages(&Settings::new()) {
        Ok(made) if made.len() == t.pages.len() => made.into_iter().map(|p| p.title).collect(),
        _ => t.pages.iter().map(|p| p.title.clone()).collect(),
    }
}

fn kind_name(kind: &str) -> &str {
    match kind {
        KIND_METER => "Meter",
        KIND_BIG_NUMBER => "Big number",
        KIND_TEXT => "Short text",
        KIND_LIST => "List",
        KIND_LAYOUT => "Custom layout",
        own => own,
    }
}

fn reason(r: &Refusal) -> String {
    match r {
        // Only its start may have been read, so its size isn't known here.
        Refusal::TooBig { .. } => format!("it is too big; the most is {MAX_TEMPLATE_BYTES} bytes."),
        Refusal::NotATemplate => {
            "it isn't a template file, which is a JSON object with \"format\", \"id\" and \"pages\".".into()
        }
        Refusal::NewerFormat => "it was made for a newer version of Display Hub.".into(),
        Refusal::Hidden(at) => format!("it has hidden characters in its text: {at}"),
        Refusal::BuiltInId(id) => {
            format!("its id is one that comes with Display Hub ({id}). Give it a name of its own.")
        }
        Refusal::TooManyPages(n) => format!("it makes {n} pages; the most is {MAX_TEMPLATE_PAGES}."),
        Refusal::UnknownKind(kind) => format!("the app doesn't know this kind of page: {kind}"),
        Refusal::Mistake(why) => why.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_protocol::layout::Measure;

    #[test]
    fn a_long_title_leaves_less_room() {
        let g = Geist::default();
        assert_eq!(title_lines(&g, "Weather"), ["Weather"]);
        assert_eq!(svg::room_height(&g, 1), 293);
        let two = title_lines(&g, "The weather at the bach this weekend");
        assert_eq!(two.len(), 2);
        assert_eq!(svg::room_height(&g, 2), 293 - g.line(svg::TITLE));
    }
}
