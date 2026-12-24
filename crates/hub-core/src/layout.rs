//! Custom layout pages: the design the hub stores once, and the figures it fills in.
//!
//! A design is a layout whose words, numbers, bars and colours may name figures, as `{rain}`. A
//! helper sends a flat list of figures, and the hub fills them in when it builds what a display
//! gets, so a display never sees a brace that means anything.
//!
//! In a number's `value`, a bar's `percent` and any `colour`, a figure is the whole of the string. In
//! a text's `text` it can sit among other words. It can't go anywhere else. A figure is used as it is
//! and never searched for braces, so it is only ever words, a number or a colour's name.

use std::collections::BTreeSet;

use hub_protocol::layout::{read_strict, DASH};
use hub_protocol::limits::{
    MAX_BIG_NUMBER_ABS, MAX_DESIGN_BYTES, MAX_FIGURES, MAX_FIGURES_BYTES, MAX_FIGURE_NAME_LEN,
    MAX_LAYOUT_BYTES, MAX_TEXT_LEN,
};
use hub_protocol::text::{check_text, TextProblem};
use serde_json::{Map, Value};

/// A design that has been checked.
#[derive(Clone, Debug, PartialEq)]
pub struct Design(Value);

/// A design with its figures filled in.
#[derive(Clone, Debug, PartialEq)]
pub struct Filled {
    /// The page's `data`, as a display gets it.
    pub data: Value,
    /// Figures the design wants that weren't sent, so they show a dash. A colour isn't listed:
    /// leaving one out is normal.
    pub missing: Vec<String>,
    /// Figures that were sent, but that the design doesn't use.
    pub unused: Vec<String>,
}

/// Checks a design. The error is a sentence saying where it is wrong and how.
pub fn check_design(v: &Value) -> Result<Design, String> {
    // First, so that nothing after this meets a value nested deeper than the limit allows.
    let size = bytes(v);
    if size > MAX_DESIGN_BYTES {
        return Err(format!(
            "The design is {} bytes; the most is {}.",
            grouped(size),
            grouped(MAX_DESIGN_BYTES)
        ));
    }
    let none = Map::new();
    let mut filler = Filler::new(&none);
    // Every rule of a layout has to hold when no figure is known, which is how the page may start.
    let data = filler.design(v)?;
    read_strict(&data).map_err(|p| {
        // The root's own name in a page is `data`.
        let why = p.to_string();
        let why = why
            .strip_prefix("data:")
            .map_or(why.clone(), |w| format!("design:{w}"));
        format!("{why}.")
    })?;
    if filler.keys.len() > MAX_FIGURES {
        return Err(format!(
            "The design names {} different figures; the most is {MAX_FIGURES}.",
            filler.keys.len()
        ));
    }
    Ok(Design(v.clone()))
}

impl Design {
    /// The figures the design names, colours included.
    pub fn keys(&self) -> BTreeSet<String> {
        let none = Map::new();
        let mut filler = Filler::new(&none);
        // It was filled with nothing when it was checked.
        let _ = filler.design(&self.0);
        filler.keys
    }

    /// The design as it was given.
    pub fn as_value(&self) -> &Value {
        &self.0
    }
}

/// Checks a report's figures on their own: a flat object of words, numbers and nulls, and not too big to
/// store. The error is a sentence that names the figure, or is about them all.
pub fn check_figures(figures: &Value) -> Result<&Map<String, Value>, String> {
    let size = bytes(figures);
    let Some(figures) = figures.as_object() else {
        return Err("Send the figures as one object, such as {\"rain\": 40}.".into());
    };
    if figures.len() > MAX_FIGURES {
        return Err(format!(
            "That is {} figures; the most is {MAX_FIGURES}.",
            figures.len()
        ));
    }
    for (name, v) in figures {
        if !valid_name(name) {
            return Err(format!("{}.", bad_name(name)));
        }
        let why = match v {
            Value::Null => continue,
            Value::Number(n) => match n.as_f64() {
                Some(x) if x.abs() <= MAX_BIG_NUMBER_ABS => continue,
                _ => "a number is from -1e15 to 1e15, or null".to_string(),
            },
            Value::String(s) => match check_text(s, MAX_TEXT_LEN) {
                Ok(()) => continue,
                Err(TextProblem::Empty) => {
                    "these words are empty. Send null when there is nothing to show".into()
                }
                Err(p) => words_problem(&p, s),
            },
            Value::Bool(_) => "true and false can't be used here. Send words, a number or null".into(),
            Value::Array(_) => "a list can't be used here. Send words, a number or null".into(),
            Value::Object(_) => "an object can't be used here. Send words, a number or null".into(),
        };
        return Err(format!("{name}: {why}."));
    }
    // Counted whether a design uses them or not, because the hub stores them all.
    if size > MAX_FIGURES_BYTES {
        return Err(format!(
            "The figures are {} bytes; the most is {}.",
            grouped(size),
            grouped(MAX_FIGURES_BYTES)
        ));
    }
    Ok(figures)
}

/// Fills a flat object of figures into a design. The error is a sentence that names the figure.
pub fn fill(d: &Design, figures: &Value) -> Result<Filled, String> {
    let figures = check_figures(figures)?;
    let mut filler = Filler::new(figures);
    let data = filler.design(&d.0)?;
    let size = bytes(&data);
    if size > MAX_LAYOUT_BYTES {
        return Err(format!(
            "With these figures the page is {} bytes; the most is {}.",
            grouped(size),
            grouped(MAX_LAYOUT_BYTES)
        ));
    }
    // What a display gets always passes the display's own rules, whatever came before.
    read_strict(&data).map_err(|p| format!("{p}."))?;
    let missing = filler
        .shown
        .into_iter()
        .filter(|k| !figures.contains_key(k))
        .collect();
    let unused = figures
        .keys()
        .filter(|k| !filler.keys.contains(*k))
        .cloned()
        .collect();
    Ok(Filled {
        data,
        missing,
        unused,
    })
}

/// Puts figures in the place of their names.
struct Filler<'a> {
    figures: &'a Map<String, Value>,
    /// Every figure named so far.
    keys: BTreeSet<String>,
    /// Those of them that would show a dash or an empty bar when they aren't known.
    shown: BTreeSet<String>,
}

impl<'a> Filler<'a> {
    fn new(figures: &'a Map<String, Value>) -> Self {
        Self {
            figures,
            keys: BTreeSet::new(),
            shown: BTreeSet::new(),
        }
    }

    /// The design with its figures filled in. What isn't well formed is left as it is, for
    /// [`read_strict`] to say what is wrong.
    fn design(&mut self, v: &Value) -> Result<Value, String> {
        let mut out = v.clone();
        self.parts("", &mut out)?;
        Ok(out)
    }

    fn parts(&mut self, path: &str, v: &mut Value) -> Result<(), String> {
        let Some(list) = v.get_mut("parts").and_then(Value::as_array_mut) else {
            return Ok(());
        };
        for (i, part) in list.iter_mut().enumerate() {
            let dot = if path.is_empty() { "" } else { "." };
            self.part(&format!("{path}{dot}parts[{i}]"), part)?;
        }
        Ok(())
    }

    fn part(&mut self, path: &str, part: &mut Value) -> Result<(), String> {
        let kind = part
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if let Some(fields) = part.as_object_mut() {
            for (name, v) in fields.iter_mut() {
                let Value::String(s) = &*v else { continue };
                if !s.contains(['{', '}']) {
                    continue;
                }
                let at = format!("{path}.{name}");
                *v = match (kind.as_str(), name.as_str()) {
                    ("text", "text") => self.words(&at, s)?,
                    ("number", "value") => self.number(&at, s, "a number, or null", |_| true)?,
                    ("bar", "percent") => self.number(&at, s, "a number from 0 to 100, or null", |x| {
                        (0.0..=100.0).contains(&x)
                    })?,
                    ("text" | "number" | "bar", "colour") => self.colour(&at, s)?,
                    _ => {
                        return Err(format!(
                            "{at}: a figure can't go here. Figures go in text, value, percent and colour."
                        ))
                    }
                };
            }
        }
        self.parts(path, part)
    }

    /// The figure's value: `None` when it wasn't sent, or is null.
    fn figure(&mut self, name: &str) -> Option<&'a Value> {
        self.keys.insert(name.to_owned());
        self.figures.get(name).filter(|v| !v.is_null())
    }

    /// Words with figures among them. One that isn't known is a dash, and on its own it is `null`,
    /// which the display draws as a grey one.
    fn words(&mut self, at: &str, s: &str) -> Result<Value, String> {
        let mut out = String::new();
        let mut used = Vec::new();
        let mut rest = s;
        while let Some(i) = rest.find(['{', '}']) {
            out.push_str(&rest[..i]);
            let named = rest[i..].strip_prefix('{').and_then(|r| r.split_once('}'));
            let Some((name, after)) = named else {
                return Err(format!(
                    "{at}: every {{ and }} has to go round a figure's name, as in {{rain}}."
                ));
            };
            let name = figure_name(at, name)?;
            self.shown.insert(name.to_owned());
            let whole = out.is_empty() && used.is_empty() && after.is_empty();
            match self.figure(name) {
                None if whole => return Ok(Value::Null),
                None => out.push_str(DASH),
                Some(v) => out.push_str(&as_words(v)),
            }
            used.push(name);
            rest = after;
        }
        out.push_str(rest);
        // The design's own words were checked with it, so with figures it is they that broke this.
        if !self.figures.is_empty() {
            if let Err(p) = check_text(&out, MAX_TEXT_LEN) {
                used.dedup();
                let why = words_problem(&p, &out);
                return Err(format!("{}: with the words around it, {why}.", used.join(", ")));
            }
        }
        Ok(Value::String(out))
    }

    fn number(&mut self, at: &str, s: &str, needs: &str, ok: impl Fn(f64) -> bool) -> Result<Value, String> {
        let name = only_figure(at, s)?;
        self.shown.insert(name.to_owned());
        match self.figure(name) {
            None => Ok(Value::Null),
            Some(v) if v.as_f64().is_some_and(ok) => Ok(v.clone()),
            Some(_) => {
                let part = if at.ends_with(".percent") {
                    "a bar"
                } else {
                    "a number part"
                };
                Err(format!("{name}: {part} needs {needs}."))
            }
        }
    }

    /// `null` is the part's usual colour.
    fn colour(&mut self, at: &str, s: &str) -> Result<Value, String> {
        let name = only_figure(at, s)?;
        match self.figure(name) {
            None => Ok(Value::Null),
            Some(v) if matches!(v.as_str(), Some("text" | "quiet" | "good" | "warning" | "bad")) => {
                Ok(v.clone())
            }
            Some(_) => Err(format!("{name}: use text, quiet, good, warning or bad.")),
        }
    }
}

/// The name in a string that must be one figure and nothing else.
fn only_figure<'s>(at: &str, s: &'s str) -> Result<&'s str, String> {
    match s.strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
        Some(name) if !name.contains(['{', '}']) => figure_name(at, name),
        _ => Err(format!(
            "{at}: a figure has to be on its own here, as in \"{{rain}}\"."
        )),
    }
}

fn figure_name<'s>(at: &str, name: &'s str) -> Result<&'s str, String> {
    if valid_name(name) {
        Ok(name)
    } else {
        Err(format!("{at}: {}.", bad_name(name)))
    }
}

/// Whether `name` can name a figure: a lower-case letter, then lower-case letters, digits or `_`.
fn valid_name(name: &str) -> bool {
    name.len() <= MAX_FIGURE_NAME_LEN
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Quoted with its odd characters written out, and not at any length.
fn bad_name(name: &str) -> String {
    let start: String = name.chars().take(MAX_FIGURE_NAME_LEN + 1).collect();
    format!(
        "{start:?} can't name a figure. Use a lower-case letter, then lower-case letters, digits or _, up to \
         {MAX_FIGURE_NAME_LEN} characters"
    )
}

fn words_problem(p: &TextProblem, s: &str) -> String {
    match p {
        TextProblem::Empty => "there are no words".into(),
        TextProblem::TooLong => format!(
            "the words are {} characters; the most is {MAX_TEXT_LEN}",
            s.chars().count()
        ),
        TextProblem::ControlCharacter => {
            "the words hold a hidden character, such as a new line. Take it out".into()
        }
        TextProblem::NotNormalised => {
            "the words must be Unicode NFC, with no spaces at the start or end".into()
        }
    }
}

/// A figure among words. A number has at most three decimals, as a number part does, and no zeros after
/// them.
fn as_words(v: &Value) -> String {
    match v.as_f64() {
        Some(x) => {
            let s = format!("{x:.3}");
            match s.trim_end_matches('0').trim_end_matches('.') {
                "-0" => "0".into(),
                s => s.into(),
            }
        }
        None => v.as_str().unwrap_or(DASH).into(),
    }
}

/// A value's size as compact JSON.
fn bytes(v: &Value) -> usize {
    serde_json::to_vec(v).map_or(usize::MAX, |b| b.len())
}

/// `2410` as `2,410`. Only for numbers of bytes, which are under a million here.
fn grouped(n: usize) -> String {
    if n < 1000 {
        n.to_string()
    } else {
        format!("{},{:03}", n / 1000, n % 1000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_protocol::limits::MAX_LAYOUT_PARTS;
    use serde_json::json;

    fn weather() -> Design {
        check_design(&json!({"gap": 12, "parts": [
            {"type": "text", "text": "Feels like {feels}° in {town}", "colour": "{warmth}"},
            {"type": "row", "parts": [
                {"type": "number", "value": "{now}", "unit": "°", "width": "fit"},
                {"type": "text", "text": "{sky}"}
            ]},
            {"type": "bar", "percent": "{rain}"}
        ]}))
        .unwrap()
    }

    fn with(part: Value) -> Value {
        json!({ "parts": [part] })
    }

    fn refused(part: Value) -> String {
        check_design(&with(part)).unwrap_err()
    }

    #[test]
    fn figures_go_where_the_design_names_them() {
        let d = weather();
        let keys: Vec<String> = d.keys().into_iter().collect();
        assert_eq!(keys, ["feels", "now", "rain", "sky", "town", "warmth"]);
        let f = fill(
            &d,
            &json!({"feels": 16.5, "town": "Napier", "warmth": "good", "now": 18, "sky": "Fine",
                    "rain": 40, "humidity": 70}),
        )
        .unwrap();
        assert_eq!(
            f.data,
            json!({"gap": 12, "parts": [
                {"type": "text", "text": "Feels like 16.5° in Napier", "colour": "good"},
                {"type": "row", "parts": [
                    {"type": "number", "value": 18, "unit": "°", "width": "fit"},
                    {"type": "text", "text": "Fine"}
                ]},
                {"type": "bar", "percent": 40}
            ]})
        );
        assert!(f.missing.is_empty());
        assert_eq!(f.unused, ["humidity"]);
    }

    #[test]
    fn a_figure_that_isnt_known_shows_a_dash_and_only_one_not_sent_is_missing() {
        let f = fill(&weather(), &json!({"now": null, "town": null, "feels": 9})).unwrap();
        assert_eq!(
            f.data,
            json!({"gap": 12, "parts": [
                {"type": "text", "text": "Feels like 9° in –", "colour": null},
                {"type": "row", "parts": [
                    {"type": "number", "value": null, "unit": "°", "width": "fit"},
                    {"type": "text", "text": null}
                ]},
                {"type": "bar", "percent": null}
            ]})
        );
        // Not the colour.
        assert_eq!(f.missing, ["rain", "sky"]);
        assert!(f.unused.is_empty());
    }

    #[test]
    fn a_figure_is_only_ever_words() {
        let d = check_design(&json!({"parts": [
            {"type": "text", "text": "{a}"},
            {"type": "text", "text": "Now {a} and {b}"}
        ]}))
        .unwrap();
        let sneaky = r#"{b}","type":"box","parts":[{"type":"text"}]"#;
        let f = fill(&d, &json!({"a": sneaky, "b": "{a}"})).unwrap();
        assert_eq!(
            f.data,
            json!({"parts": [
                {"type": "text", "text": sneaky},
                {"type": "text", "text": format!("Now {sneaky} and {{a}}")}
            ]})
        );
    }

    #[test]
    fn numbers_among_words_read_as_a_person_would_write_them() {
        let d = check_design(&with(json!({"type": "text", "text": "{n}"}))).unwrap();
        for (n, words) in [
            (json!(8), "8"),
            (json!(8.0), "8"),
            (json!(-3.25), "-3.25"),
            (json!(0.1 + 0.2), "0.3"),
            (json!(-0.0001), "0"),
            (json!(100), "100"),
            (json!(1e15), "1000000000000000"),
        ] {
            assert_eq!(
                fill(&d, &json!({ "n": n })).unwrap().data["parts"][0]["text"],
                words
            );
        }
    }

    #[test]
    fn figures_keep_to_their_rules() {
        let d = weather();
        let long = "x".repeat(MAX_TEXT_LEN + 1);
        for (figures, why) in [
            (
                json!([1]),
                "Send the figures as one object, such as {\"rain\": 40}.",
            ),
            (
                json!({"rain": 101}),
                "rain: a bar needs a number from 0 to 100, or null.",
            ),
            (
                json!({"rain": "40"}),
                "rain: a bar needs a number from 0 to 100, or null.",
            ),
            (
                json!({"now": "warm"}),
                "now: a number part needs a number, or null.",
            ),
            (
                json!({"warmth": "red"}),
                "warmth: use text, quiet, good, warning or bad.",
            ),
            (
                json!({"warmth": 3}),
                "warmth: use text, quiet, good, warning or bad.",
            ),
            // Even one that the design doesn't use.
            (
                json!({"days": []}),
                "days: a list can't be used here. Send words, a number or null.",
            ),
            (
                json!({"day": {}}),
                "day: an object can't be used here. Send words, a number or null.",
            ),
            (
                json!({"on": true}),
                "on: true and false can't be used here. Send words, a number or null.",
            ),
            (
                json!({"sky": ""}),
                "sky: these words are empty. Send null when there is nothing to show.",
            ),
            (
                json!({"sky": long}),
                "sky: the words are 281 characters; the most is 280.",
            ),
            (
                json!({"big": 1.1e15}),
                "big: a number is from -1e15 to 1e15, or null.",
            ),
        ] {
            assert_eq!(fill(&d, &figures).unwrap_err(), why);
        }
        for (figures, start) in [
            (json!({"sky": "Fine\n"}), "sky: the words hold a hidden character"),
            (
                json!({"sky": "Fine\u{202e}"}),
                "sky: the words hold a hidden character",
            ),
            (json!({"sky": " Fine"}), "sky: the words must be Unicode NFC"),
            (json!({"Rain": 1}), "\"Rain\" can't name a figure."),
            (json!({"": 1}), "\"\" can't name a figure."),
            (json!({"9am": 1}), "\"9am\" can't name a figure."),
            (json!({"r\u{200b}": 1}), "\"r\\u{200b}\" can't name a figure."),
        ] {
            let e = fill(&d, &figures).unwrap_err();
            assert!(e.starts_with(start), "{e}");
        }
        // At the edge of each: a name of 32 characters, 32 figures, and 280 in the words once filled.
        let name = "a".repeat(MAX_FIGURE_NAME_LEN);
        assert!(check_figures(&json!({ name: 1 })).is_ok());
        assert!(check_figures(&json!({ "a".repeat(MAX_FIGURE_NAME_LEN + 1): 1 })).is_err());
        let many = |n: usize| Value::Object((0..n).map(|i| (format!("f{i}"), json!(i))).collect());
        assert!(check_figures(&many(MAX_FIGURES)).is_ok());
        assert_eq!(
            check_figures(&many(MAX_FIGURES + 1)).unwrap_err(),
            "That is 33 figures; the most is 32."
        );
        let d = check_design(&with(json!({"type": "text", "text": "In {town}"}))).unwrap();
        assert!(fill(&d, &json!({"town": "x".repeat(MAX_TEXT_LEN - 3)})).is_ok());
        assert_eq!(
            fill(&d, &json!({"town": "x".repeat(MAX_TEXT_LEN - 2)})).unwrap_err(),
            "town: with the words around it, the words are 281 characters; the most is 280."
        );
    }

    #[test]
    fn a_design_says_where_it_is_wrong() {
        for (part, why) in [
            (
                json!({"type": "text", "text": "{Rain}"}),
                "parts[0].text: \"Rain\" can't name a figure. Use a lower-case letter, then lower-case \
                 letters, digits or _, up to 32 characters.",
            ),
            (
                json!({"type": "text", "text": "Rain {rain"}),
                "parts[0].text: every { and } has to go round a figure's name, as in {rain}.",
            ),
            (
                json!({"type": "text", "text": "Rain} today"}),
                "parts[0].text: every { and } has to go round a figure's name, as in {rain}.",
            ),
            (
                json!({"type": "bar", "percent": "{rain}%"}),
                "parts[0].percent: a figure has to be on its own here, as in \"{rain}\".",
            ),
            (
                json!({"type": "text", "text": "Hi", "colour": "{a}{b}"}),
                "parts[0].colour: a figure has to be on its own here, as in \"{rain}\".",
            ),
            (
                json!({"type": "box", "parts": [{"type": "number", "value": 1, "unit": "{unit}"}]}),
                "parts[0].parts[0].unit: a figure can't go here. Figures go in text, value, percent and colour.",
            ),
            (
                json!({"type": "bar", "percent": 101}),
                "parts[0].percent: a bar needs a number from 0 to 100, or null.",
            ),
            (
                json!({"type": "row", "parts": [{"type": "row", "parts": []}]}),
                "parts[0].parts[0]: a row can't be inside a row.",
            ),
        ] {
            assert_eq!(refused(part), why);
        }
        assert!(refused(json!({"type": "text", "text": "a\u{202e}{b}"})).contains("control characters"));
        assert!(refused(json!({"type": "text", "text": "{b} "})).contains("spaces"));
        assert!(refused(json!({"type": "chart"})).contains("no part called \"chart\""));
        let unknown = check_design(&json!({"parts": [{"type": "text", "text": "a"}], "size": 1}));
        assert_eq!(unknown.unwrap_err(), "design: unknown field \"size\".");
        for v in [json!(null), json!([]), json!("x"), json!({})] {
            assert!(check_design(&v).is_err());
        }
    }

    #[test]
    fn a_design_keeps_to_its_limits() {
        // 2,048 bytes in all, to the byte.
        let sized = |n: usize| {
            let words = |len: usize| json!({"type": "text", "text": "x".repeat(len)});
            let mut v = json!({"parts": vec![words(280); 6]});
            let rest = n - bytes(&v) - bytes(&words(0)) - 1;
            v["parts"].as_array_mut().unwrap().push(words(rest));
            assert_eq!(bytes(&v), n);
            v
        };
        assert!(check_design(&sized(MAX_DESIGN_BYTES)).is_ok());
        assert_eq!(
            check_design(&sized(MAX_DESIGN_BYTES + 1)).unwrap_err(),
            "The design is 2,049 bytes; the most is 2,048."
        );
        // 32 different figures, however often each is used.
        let named = |n: usize| {
            let all: String = (0..n).map(|i| format!("{{f{i}}}")).collect();
            json!({"parts": [{"type": "text", "text": all}, {"type": "text", "text": "{f0}"}]})
        };
        assert_eq!(
            check_design(&named(MAX_FIGURES)).unwrap().keys().len(),
            MAX_FIGURES
        );
        assert_eq!(
            check_design(&named(MAX_FIGURES + 1)).unwrap_err(),
            "The design names 33 different figures; the most is 32."
        );
        let bars = |n: usize| json!({"parts": vec![json!({"type": "bar", "percent": "{a}"}); n]});
        assert!(check_design(&bars(MAX_LAYOUT_PARTS)).is_ok());
        assert!(check_design(&bars(MAX_LAYOUT_PARTS + 1)).is_err());
    }

    #[test]
    fn a_filled_page_too_big_is_refused() {
        let parts: Vec<Value> = (0..8)
            .map(|i| json!({"type": "text", "text": format!("{{f{i}}}")}))
            .collect();
        let d = check_design(&json!({ "parts": parts })).unwrap();
        let figures = |n: usize| {
            let each = |i: usize| n / 8 + usize::from(i < n % 8);
            Value::Object(
                (0..8)
                    .map(|i| (format!("f{i}"), json!("x".repeat(each(i)))))
                    .collect(),
            )
        };
        // Everything but the figures' own letters.
        let empty = bytes(&fill(&d, &figures(8)).unwrap().data) - 8;
        let f = fill(&d, &figures(MAX_LAYOUT_BYTES - empty)).unwrap();
        assert_eq!(bytes(&f.data), MAX_LAYOUT_BYTES);
        assert_eq!(
            fill(&d, &figures(MAX_LAYOUT_BYTES - empty + 210)).unwrap_err(),
            "With these figures the page is 2,410 bytes; the most is 2,200."
        );
    }

    #[test]
    fn figures_too_big_to_store_are_refused_whether_used_or_not() {
        let d = weather();
        let figures = |n: usize| {
            let named = |len: usize| {
                Value::Object(
                    (0..16)
                        .map(|i| (format!("f{i}"), json!("x".repeat(len))))
                        .collect(),
                )
            };
            let each = (n - bytes(&named(0))) / 16;
            let mut v = named(each);
            v["f0"] = json!("x".repeat(each + n - bytes(&v)));
            assert_eq!(bytes(&v), n);
            v
        };
        assert_eq!(fill(&d, &figures(MAX_FIGURES_BYTES)).unwrap().unused.len(), 16);
        assert_eq!(
            fill(&d, &figures(MAX_FIGURES_BYTES + 1)).unwrap_err(),
            "The figures are 4,097 bytes; the most is 4,096."
        );
    }

    /// Every figure used, under the longest names, with the filled-in page at its limit.
    #[test]
    fn figures_that_a_design_uses_are_never_too_big_to_store() {
        let name = |i: usize| format!("{}{i:02}", "n".repeat(MAX_FIGURE_NAME_LEN - 2));
        let text = |s: String| json!({"type": "text", "text": s});
        // Numbers with far more digits than a page shows, all in one text, then words.
        let numbers: String = (0..30).map(|i| format!("{{{}}}", name(i))).collect();
        let d = check_design(&json!({"parts": [
            text(numbers),
            text(format!("{{{}}}", name(30))),
            text(format!("{{{}}}", name(31))),
        ]}))
        .unwrap();
        let figures = |last: usize| {
            let mut v = Value::Object(
                (0..30)
                    .map(|i| (name(i), json!(-1.234_567_890_123_456_7e-300)))
                    .collect(),
            );
            v[name(30)] = json!("\u{1f327}".repeat(MAX_TEXT_LEN));
            v[name(31)] = json!(format!("{}{}", "\u{1f327}".repeat(230), "x".repeat(last)));
            v
        };
        let empty = bytes(&fill(&d, &figures(0)).unwrap().data);
        let most = figures(MAX_LAYOUT_BYTES - empty);
        assert_eq!(bytes(&fill(&d, &most).unwrap().data), MAX_LAYOUT_BYTES);
        let f = fill(&d, &most).unwrap();
        assert_eq!(d.keys().len(), MAX_FIGURES);
        assert!(f.missing.is_empty() && f.unused.is_empty());
        assert!(bytes(&most) > 3900, "{}", bytes(&most));
    }

    #[test]
    fn a_checked_design_can_always_be_filled_with_nothing() {
        for name in ["{a}", "{a}{b}{c}", "Now {a}", "plain"] {
            let d = check_design(&with(json!({"type": "text", "text": name, "colour": "{c}"}))).unwrap();
            let f = fill(&d, &json!({})).unwrap();
            assert!(bytes(&f.data) <= bytes(d.as_value()));
        }
    }
}
