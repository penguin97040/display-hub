//! Reads a template file someone was given, which nothing about is trusted.
//!
//! The file is checked as raw JSON first, so what is refused never depends on what a field means. The
//! first problem in the order of [`import`] is the one reported.

use hub_protocol::json;
use serde::de::{DeserializeOwned, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::{Map, Value};
use unicode_normalization::char::is_combining_mark;

use crate::{
    check, Choice, Field, PageRecipe, Template, FORMAT, MAX_ERROR_LEN as MAX_DETAIL_LEN, MAX_TEMPLATE_BYTES,
    MAX_TEMPLATE_PAGES,
};

/// The longest a field name, and a whole place such as `pages[0].title`, is written in a detail. Short
/// enough that what is wrong there always fits too.
const MAX_NAME_IN_DETAIL: usize = 40;
const MAX_PLACE_IN_DETAIL: usize = 160;
/// The most combining marks (accents and the like) that may follow one another. More can pile up over
/// the text around them.
const MAX_MARKS: usize = 3;

/// A template read from a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Imported {
    /// Its `setup` is always `None`: a command from someone else's file is never shown or kept.
    pub template: Template,
    /// The file had a `setup`, which was left out.
    pub had_setup: bool,
}

/// Why a file can't be used. Any text from the file has been through [`quoted`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    TooBig {
        bytes: u64,
    },
    NotATemplate,
    /// Its `format` is newer than [`crate::FORMAT`].
    NewerFormat,
    /// It has hidden characters: where, and which.
    Hidden(String),
    /// Its id is a built-in template's.
    BuiltInId(String),
    TooManyPages(usize),
    /// A page's kind isn't one this app knows.
    UnknownKind(String),
    /// Any other mistake, in words for its maker.
    Mistake(String),
}

/// Reads and checks a template file.
pub fn import(bytes: &[u8]) -> Result<Imported, Refusal> {
    if bytes.len() > MAX_TEMPLATE_BYTES {
        return Err(Refusal::TooBig {
            bytes: bytes.len() as u64,
        });
    }
    let mut file = read_object(bytes).ok_or(Refusal::NotATemplate)?;
    check_format(file.get("format"))?;
    if let Some(found) = first_in_object(&file, &hidden_in) {
        return Err(Refusal::Hidden(quoted(&found.to_string(), MAX_DETAIL_LEN)));
    }
    if setups_in(bytes) > 1 {
        return Err(mistake("setup: this file has it more than once"));
    }
    // From here on nothing can quote the setup, as it is gone.
    let had_setup = file.remove("setup").is_some_and(|s| !s.is_null());

    if let Some(id) = file.get("id").and_then(Value::as_str) {
        if crate::built_in_template(id).is_some() {
            return Err(Refusal::BuiltInId(quoted(id, MAX_DETAIL_LEN)));
        }
    }
    let pages = file.get("pages").and_then(Value::as_array);
    if let Some(n) = pages.map(Vec::len).filter(|n| *n > MAX_TEMPLATE_PAGES) {
        return Err(Refusal::TooManyPages(n));
    }
    let kinds = pages
        .into_iter()
        .flatten()
        .filter_map(|p| p.get("kind")?.as_str());
    for kind in kinds {
        // A blank kind names nothing the app could be too old for. It is a mistake, found below.
        if !kind.trim().is_empty() && !check::known_kind(kind) {
            return Err(Refusal::UnknownKind(quoted(kind, MAX_DETAIL_LEN)));
        }
    }
    if let Some(found) = first_in_object(&file, &break_in) {
        return Err(mistake(&found.to_string()));
    }
    let template = read_template(file)?;
    template.check().map_err(|e| mistake(&e))?;
    Ok(Imported { template, had_setup })
}

/// Text from a file that may be hostile, cleaned to be shown as plain text and cut to `max` characters.
pub fn quoted(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut marks = 0;
    for (i, c) in text.chars().enumerate() {
        if i == max {
            // One more than fits: the last character kept makes way for the ellipsis.
            if out.pop().is_some() {
                out.push('…');
            }
            break;
        }
        marks = if is_combining_mark(c) { marks + 1 } else { 0 };
        out.push(match c {
            '\t' | '\n' | '\r' => ' ',
            c if is_hidden(c) => '?',
            _ if marks > MAX_MARKS => {
                marks = 0;
                '?'
            }
            c if c.is_whitespace() => ' ',
            c => c,
        });
    }
    out
}

fn mistake(detail: &str) -> Refusal {
    Refusal::Mistake(quoted(detail, MAX_DETAIL_LEN))
}

/// Without the byte-order mark Notepad can put first.
fn without_mark(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)
}

/// How many times the file itself has a `setup`. A JSON object keeps only the last of a repeated name, so
/// a real one followed by `null` would look like none.
fn setups_in(bytes: &[u8]) -> usize {
    struct Setups;

    impl<'de> Visitor<'de> for Setups {
        type Value = usize;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<usize, A::Error> {
            let mut n = 0;
            while let Some(name) = map.next_key::<String>()? {
                map.next_value::<IgnoredAny>()?;
                n += usize::from(name == "setup");
            }
            Ok(n)
        }
    }

    // It has been read as an object already, so this can't fail.
    serde_json::Deserializer::from_slice(without_mark(bytes))
        .deserialize_map(Setups)
        .unwrap_or(0)
}

/// The file as a JSON object with an `id` and `pages`.
fn read_object(bytes: &[u8]) -> Option<Map<String, Value>> {
    let mut de = serde_json::Deserializer::from_str(std::str::from_utf8(without_mark(bytes)).ok()?);
    let value = json::value(&mut de).ok()?;
    de.end().ok()?;
    match value {
        Value::Object(o) if o.contains_key("id") && o.contains_key("pages") => Some(o),
        _ => None,
    }
}

fn check_format(format: Option<&Value>) -> Result<(), Refusal> {
    match format {
        None => Err(mistake(&format!("format: missing; add \"format\": {FORMAT}"))),
        Some(v) if v.as_u64() == Some(FORMAT.into()) => Ok(()),
        Some(v) if v.as_f64().is_some_and(|n| n > FORMAT.into()) => Err(Refusal::NewerFormat),
        Some(_) => Err(mistake(&format!("format: needs to be {FORMAT}"))),
    }
}

/// Reads the settings and pages one at a time, so a mistake can say which it is in.
fn read_template(mut file: Map<String, Value>) -> Result<Template, Refusal> {
    let pages = list("pages", file.insert("pages".into(), Value::Array(Vec::new())))?;
    let settings = list("settings", file.remove("settings"))?;
    let mut template: Template = read("", Value::Object(file))?;
    for (i, mut setting) in settings.into_iter().enumerate() {
        let place = format!("settings[{i}]");
        let options = setting.as_object_mut().and_then(|s| s.remove("options"));
        let mut field: Field = read(&place, setting)?;
        let place = format!("{place}.options");
        for (j, option) in list(&place, options)?.into_iter().enumerate() {
            field
                .options
                .push(read::<Choice>(&format!("{place}[{j}]"), option)?);
        }
        template.settings.push(field);
    }
    for (i, page) in pages.into_iter().enumerate() {
        template
            .pages
            .push(read::<PageRecipe>(&format!("pages[{i}]"), page)?);
    }
    Ok(template)
}

fn list(place: &str, v: Option<Value>) -> Result<Vec<Value>, Refusal> {
    match v {
        None => Ok(Vec::new()),
        Some(Value::Array(a)) => Ok(a),
        Some(_) => Err(mistake(&format!("{place}: needs to be a list"))),
    }
}

/// Reads one object of the file, whose place in it is `place` (empty for the file itself).
fn read<T: DeserializeOwned>(place: &str, v: Value) -> Result<T, Refusal> {
    // Checked here because serde would also read a list, as the fields' values in order.
    let Value::Object(object) = &v else {
        return Err(mistake(&format!("{place}: needs to be an object")));
    };
    T::deserialize(&v).map_err(|e| {
        let why = e.to_string();
        let field = if why.starts_with("missing field") || why.starts_with("unknown field") {
            None // It names the field itself.
        } else {
            // serde doesn't say which field has the wrong type of value. It is the first that gives the
            // same error on its own.
            object.iter().find_map(|(k, v)| {
                let alone = Value::Object(Map::from_iter([(k.clone(), v.clone())]));
                let same = T::deserialize(&alone).is_err_and(|e| e.to_string() == why);
                same.then(|| quoted(k, MAX_NAME_IN_DETAIL))
            })
        };
        mistake(&match (place, field) {
            ("", None) => why,
            ("", Some(f)) => format!("{f}: {why}"),
            (p, None) => format!("{p}: {why}"),
            (p, Some(f)) => format!("{p}.{f}: {why}"),
        })
    })
}

/// Characters that can't be seen, or that change how the text around them reads: controls, joiners,
/// fillers, direction marks, variation selectors and tags. Stricter than the protocol's own list
/// (`hub_protocol::text`), which the Display firmware shares. Tabs and line breaks aren't disguises, so
/// they are refused as mistakes instead.
pub(crate) fn is_hidden(c: char) -> bool {
    (c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
            | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{13430}'..='\u{1343f}'
            | '\u{16fe4}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d159}'
            | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

/// Text without what an import would refuse as hidden.
pub(crate) fn without_hidden(s: &str) -> String {
    let (mut marks, mut started) = (0, false);
    s.chars()
        .filter(|c| !is_hidden(*c))
        .filter(|c| {
            marks = if is_combining_mark(*c) { marks + 1 } else { 0 };
            started |= marks == 0 && !c.is_whitespace();
            started && marks <= MAX_MARKS || c.is_whitespace()
        })
        .collect()
}

/// The first hidden character in some text, the start of too many combining marks in a row, or a mark with
/// nothing of its own to sit on: at the start (spaces there are trimmed) or straight after a placeholder.
/// Such marks could pile up once a title is filled in from several texts.
fn hidden_in(s: &str) -> Option<String> {
    let (mut marks, mut alone) = (0, true);
    for (i, c) in s.chars().enumerate() {
        if is_hidden(c) {
            return Some(format!("U+{:04X} at character {}", u32::from(c), i + 1));
        }
        marks = if is_combining_mark(c) { marks + 1 } else { 0 };
        if marks > 0 && alone {
            return Some(format!(
                "U+{:04X}, a combining mark on its own, at character {}",
                u32::from(c),
                i + 1
            ));
        }
        alone = c == '}' || (alone && c.is_whitespace());
        if marks > MAX_MARKS {
            return Some(format!(
                "more than {MAX_MARKS} combining marks in a row at character {}",
                i + 2 - marks
            ));
        }
    }
    None
}

/// The first tab or line break in some text.
fn break_in(s: &str) -> Option<String> {
    s.chars().enumerate().find_map(|(i, c)| match c {
        '\t' => Some(format!("a tab at character {}", i + 1)),
        '\n' | '\r' => Some(format!("a line break at character {}", i + 1)),
        _ => None,
    })
}

enum Step<'a> {
    Name(&'a str),
    Item(usize),
}

/// Something found in the file's text, and where. As text, it is the place, then what is there.
struct Found<'a> {
    /// The way there, innermost first.
    steps: Vec<Step<'a>>,
    /// The field name it is in, when it is in a name and not in a value.
    name: Option<&'a str>,
    what: String,
}

type Look<'l> = &'l dyn Fn(&str) -> Option<String>;

/// The first string or field name in which `look` finds something.
fn first_in<'a>(v: &'a Value, look: Look) -> Option<Found<'a>> {
    match v {
        Value::String(s) => look(s).map(|what| Found {
            steps: Vec::new(),
            name: None,
            what,
        }),
        Value::Array(a) => a.iter().enumerate().find_map(|(i, v)| {
            let mut found = first_in(v, look)?;
            found.steps.push(Step::Item(i));
            Some(found)
        }),
        Value::Object(o) => first_in_object(o, look),
        _ => None,
    }
}

fn first_in_object<'a>(o: &'a Map<String, Value>, look: Look) -> Option<Found<'a>> {
    o.iter().find_map(|(k, v)| {
        if let Some(what) = look(k) {
            return Some(Found {
                steps: Vec::new(),
                name: Some(k),
                what,
            });
        }
        let mut found = first_in(v, look)?;
        found.steps.push(Step::Name(k));
        Some(found)
    })
}

impl std::fmt::Display for Found<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        // Nothing the maker wrote in a setup is repeated, not even a field's name.
        if let Some(Step::Name("setup")) = self.steps.last() {
            let place = match self.steps.as_slice() {
                [Step::Name("help"), _] => "setup.help",
                [Step::Name("command"), _] => "setup.command",
                _ => "setup",
            };
            let of = self.name.map_or("", |_| " of a field name");
            return write!(f, "{place}: {}{of}", self.what);
        }
        let mut place = String::new();
        for step in self.steps.iter().rev() {
            match step {
                Step::Name(name) => {
                    if !place.is_empty() {
                        place.push('.');
                    }
                    place.push_str(&quoted(name, MAX_NAME_IN_DETAIL));
                }
                Step::Item(i) => place.push_str(&format!("[{i}]")),
            }
        }
        let long = place.chars().count();
        if long > MAX_PLACE_IN_DETAIL {
            // The end says the most.
            let end: String = place.chars().skip(long + 1 - MAX_PLACE_IN_DETAIL).collect();
            place = format!("…{end}");
        }
        if !place.is_empty() {
            write!(f, "{place}: ")?;
        }
        f.write_str(&self.what)?;
        match self.name {
            Some(name) => write!(f, " of the field name \"{}\"", quoted(name, MAX_NAME_IN_DETAIL)),
            None => Ok(()),
        }
    }
}
