//! Writes a page as a template file, without its figures or anyone's answers.

use hub_core::layout;
use hub_core::model::clean_title;
use hub_core::Source;
use hub_protocol::shapes::KIND_LAYOUT;
use serde_json::Value;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use crate::import::{import, without_hidden, Refusal};
use crate::placeholder::{self, Piece};
use crate::{PageRecipe, Template, FORMAT, MAX_TEMPLATE_BYTES};

/// The longest name part of an exported template's id.
const MAX_ID_NAME_LEN: usize = 48;

/// The page to write.
#[derive(Clone, Copy, Debug)]
pub struct ExportPage<'a> {
    pub title: &'a str,
    pub kind: &'a str,
    pub source: Source,
    pub feed: Option<&'a str>,
    /// The design the hub holds, for a Custom layout page.
    pub design: Option<&'a Value>,
}

/// The page as a template file's JSON. `template` is the one it was made from, if this computer has it, and
/// `sample` the made-up figures to use when that has none. The error is a sentence.
pub fn export(
    page: ExportPage<'_>,
    template: Option<&Template>,
    sample: Option<Value>,
) -> Result<String, String> {
    let mut out = match exported_from(&page, template) {
        Some((t, recipe)) => from_template(t, recipe),
        None => from_page(&page),
    };
    for p in &mut out.pages {
        if p.kind == KIND_LAYOUT {
            put_design(&page, p, sample.as_ref())?;
        } else if p.sample.is_none() {
            p.sample = sample.clone();
        }
    }
    let json = write(&out).ok_or("This page can't be written as a template file.")?;
    match import(json.as_bytes()) {
        Ok(_) => Ok(json),
        Err(Refusal::TooBig { .. }) => Err(format!(
            "This page is too big for a template file, which may be at most {} KB.",
            MAX_TEMPLATE_BYTES / 1024
        )),
        Err(Refusal::Mistake(why) | Refusal::Hidden(why)) => {
            Err(format!("This page can't be written as a template file: {why}"))
        }
        Err(_) => Err("This page can't be written as a template file.".into()),
    }
}

/// Gives a layout page the design the hub holds, which may be newer than the template's, and figures that
/// suit it: the template's own if they still fit, or else `sample`, or else none.
fn put_design(page: &ExportPage<'_>, p: &mut PageRecipe, sample: Option<&Value>) -> Result<(), String> {
    if let Some(design) = page.design {
        p.design = Some(design.clone());
    }
    let design = p
        .design
        .as_ref()
        .ok_or("This page can't be written as a template file: the hub didn't send its design.")?;
    let design = layout::check_design(design)
        .map_err(|why| format!("This page can't be written as a template file: {why}"))?;
    let fits = |s: &Value| layout::fill(&design, s).is_ok();
    p.sample = p
        .sample
        .take()
        .filter(fits)
        .or_else(|| sample.cloned().filter(fits));
    Ok(())
}

/// What [`export`] writes this page from: its template and the page in it that made this one. With `None` it
/// writes the page's own title and feed instead, and either may be made from an answer. Either way, a
/// layout page's design is the one the hub holds, which never has an answer in it.
pub fn exported_from<'t>(
    page: &ExportPage<'_>,
    template: Option<&'t Template>,
) -> Option<(&'t Template, &'t PageRecipe)> {
    template.and_then(|t| Some((t, recipe_of(page, t)?)))
}

/// Laid out to be read, or on one line when only that fits.
fn write(t: &Template) -> Option<String> {
    let spaced = serde_json::to_string_pretty(t).ok()? + "\n";
    if spaced.len() <= MAX_TEMPLATE_BYTES {
        return Some(spaced);
    }
    serde_json::to_string(t).ok()
}

fn from_page(page: &ExportPage<'_>) -> Template {
    // The format has no way to write a real brace.
    let title = without_hidden(page.title).replace('{', "(").replace('}', ")");
    let title = clean_title(&title).unwrap_or_else(|| "Page".into());
    Template {
        format: Some(FORMAT),
        id: id_from(&title),
        name: title.clone(),
        description: "One page, exported from Display Hub.".into(),
        setup: None,
        settings: Vec::new(),
        pages: vec![PageRecipe {
            title,
            kind: page.kind.into(),
            source: page.source.slug().into(),
            feed: page.feed.map(Into::into),
            when: None,
            sample: None,
            design: page.design.cloned(),
        }],
    }
}

/// The template's form and one of its pages, both as the template has them, so no answer gets in.
fn from_template(t: &Template, recipe: &PageRecipe) -> Template {
    // The page's own title may be made of answers, so the id can't come from it.
    let title_is_fixed = placeholder::parse(&recipe.title).is_ok_and(|p| !placeholder::has_slots(&p));
    let named = if title_is_fixed { &recipe.title } else { &t.name };
    Template {
        format: Some(FORMAT),
        id: id_from(named),
        setup: None,
        pages: vec![PageRecipe {
            when: None,
            ..recipe.clone()
        }],
        ..t.clone()
    }
}

/// The page of the template that made this page: of its kind, with its design if one has it, and nearest in
/// its feed, then its title, then its source. The owner may have changed any of those since, so none has to match.
fn recipe_of<'t>(page: &ExportPage<'_>, t: &'t Template) -> Option<&'t PageRecipe> {
    let nearness = |p: &PageRecipe| {
        let feed = match (&p.feed, page.feed) {
            (Some(pattern), Some(feed)) => fit(pattern, feed),
            (None, None) => Some(0),
            _ => None,
        };
        (
            p.design.as_ref() == page.design,
            feed,
            fit(&p.title, page.title),
            fit(&p.source, page.source.slug()),
        )
    };
    // The first of the nearest: `max_by_key` alone would give the last.
    t.pages
        .iter()
        .rev()
        .filter(|p| p.kind == page.kind)
        .max_by_key(|p| nearness(p))
}

/// Whether text could be this pattern with its placeholders filled in, and how much of it the pattern spells
/// out.
fn fit(pattern: &str, text: &str) -> Option<usize> {
    let pieces = placeholder::parse(pattern).ok()?;
    let (mut rest, mut spelt, mut after_slot) = (text, 0, false);
    for (i, piece) in pieces.iter().enumerate() {
        let Piece::Text(t) = piece else {
            after_slot = true;
            continue;
        };
        rest = if !after_slot {
            rest.strip_prefix(t.as_str())?
        } else if i + 1 == pieces.len() {
            rest.strip_suffix(t.as_str()).map(|_| "")?
        } else {
            rest.split_once(t.as_str())?.1
        };
        spelt += t.len();
        after_slot = false;
    }
    (after_slot || rest.is_empty()).then_some(spelt)
}

/// A template id from a title: "Tēnā koe" gives `tena-koe/1`. It is never a built-in's, which an import
/// would refuse.
fn id_from(title: &str) -> String {
    let mut name = String::new();
    let letters = title
        .nfd()
        .filter(|c| !is_combining_mark(*c) && !matches!(c, '\'' | '’'));
    for c in letters {
        if name.len() == MAX_ID_NAME_LEN {
            break;
        }
        if c.is_ascii_alphanumeric() {
            name.push(c.to_ascii_lowercase());
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let name = match name.trim_end_matches('-') {
        "" => "page",
        n => n,
    };
    let id = format!("{name}/1");
    if crate::built_in_template(&id).is_some() {
        return format!("{name}-page/1");
    }
    id
}
