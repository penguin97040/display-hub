//! Importing a template file from someone else, and exporting a page as one.

use hub_core::{Settings, Source};
use hub_templates::{
    built_in, built_in_template, export, exported_from, import, quoted, ExportPage, Imported, Refusal,
    Template, MAX_TEMPLATE_BYTES,
};
use serde_json::{json, Value};
use unicode_normalization::char::is_combining_mark;

const STARTER: &str = include_str!("../../../starters/helper/template.json");

/// A file that uses every field of the format.
fn full() -> Value {
    json!({
        "format": 1,
        "id": "garden/1",
        "name": "Garden",
        "description": "Soil and rain for one bed.",
        "setup": {"help": "Run this once.", "command": "sudo display-hub-helper add garden"},
        "settings": [
            {"key": "bed", "label": "Bed", "help": "Which bed.", "type": "choice", "required": true,
             "default": "north",
             "options": [{"value": "north", "label": "North bed"}, {"value": "south", "label": "South bed"}]},
            {"key": "name", "label": "Name", "type": "text", "max_length": 20, "default": "Veges"},
            {"key": "shows", "label": "Shows", "type": "multi_choice", "min": 1, "max": 2, "default": ["rain"],
             "options": [{"value": "soil", "label": "Soil"},
                         {"value": "rain", "label": "Rain", "when": {"bed": ["north", "south"]}}]}
        ],
        "pages": [
            {"title": "{name|bed.label}", "kind": "meter", "source": "helper", "feed": "garden-{bed}",
             "when": {"shows": "soil"},
             "sample": {"items": [{"id": "soil", "label": "Soil", "percent": 40}]}},
            {"title": "Rain", "kind": "big_number", "source": "manual",
             "sample": {"value": 3, "unit": "mm", "caption": "Today"}},
            {"title": "Jobs", "kind": "list", "source": "manual",
             "sample": {"items": [{"text": "Weed", "detail": "Soon"}]}},
            {"title": "Birds", "kind": "birds/1", "source": "helper", "feed": "birds",
             "sample": {"seen": ["Tui", {"name": "Kea"}]}},
            {"title": "Weather", "kind": "layout", "source": "helper", "feed": "weather",
             "design": {"gap": 8, "parts": [
                 {"type": "row", "parts": [
                     {"type": "number", "value": "{now}", "unit": "°", "size": 72, "width": "fit"},
                     {"type": "text", "text": "Feels like {feels}°", "colour": "{warmth}", "align": "right"}]},
                 {"type": "box", "parts": [{"type": "bar", "percent": "{rain}"}]}]},
             "sample": {"now": 14, "feels": 11, "rain": 70, "warmth": "good"}}
        ]
    })
}

fn read(v: &Value) -> Result<Imported, Refusal> {
    import(v.to_string().as_bytes())
}

/// The file with the value at a JSON pointer changed, or added to its object.
fn with(pointer: &str, v: Value) -> Value {
    let mut file = full();
    let (parent, name) = pointer.rsplit_once('/').unwrap();
    match file.pointer_mut(parent).unwrap() {
        Value::Object(o) => drop(o.insert(name.into(), v)),
        list => list[name.parse::<usize>().unwrap()] = v,
    }
    file
}

fn without(pointer: &str) -> Value {
    let mut file = full();
    let (parent, name) = pointer.rsplit_once('/').unwrap();
    let object = file.pointer_mut(parent).unwrap().as_object_mut().unwrap();
    object.remove(name).unwrap();
    file
}

fn mistake(v: &Value) -> String {
    match read(v) {
        Err(Refusal::Mistake(why)) => why,
        other => panic!("not a mistake: {other:?}"),
    }
}

/// Written out here as well, so a slip in the crate's own list shows.
const HIDDEN: [(u32, u32); 28] = [
    (0x00, 0x08),
    (0x0b, 0x0c),
    (0x0e, 0x1f),
    (0x7f, 0x9f),
    (0xad, 0xad),
    (0x34f, 0x34f),
    (0x61c, 0x61c),
    (0x115f, 0x1160),
    (0x17b4, 0x17b5),
    (0x180b, 0x180f),
    (0x200b, 0x200f),
    (0x2028, 0x202e),
    (0x2060, 0x206f),
    (0x2800, 0x2800),
    (0x3164, 0x3164),
    (0xfe00, 0xfe0f),
    (0xfeff, 0xfeff),
    (0xffa0, 0xffa0),
    (0xfff0, 0xfffb),
    (0x13430, 0x1343f),
    (0x16fe4, 0x16fe4),
    (0x1bca0, 0x1bca3),
    (0x1d159, 0x1d159),
    (0x1d173, 0x1d17a),
    (0xe0000, 0xe0000),
    (0xe0001, 0xe007f),
    (0xe0100, 0xe01ef),
    (0xe0fff, 0xe0fff),
];

fn hidden(c: char) -> bool {
    HIDDEN.iter().any(|(a, b)| (*a..=*b).contains(&u32::from(c))) || ('\u{e0000}'..='\u{e0fff}').contains(&c)
}

/// Nothing that can't be seen, no control of any kind, and no pile of accents.
fn clean(s: &str) -> bool {
    let mut marks = 0;
    s.chars().all(|c| {
        marks = if is_combining_mark(c) { marks + 1 } else { 0 };
        !hidden(c) && !c.is_control() && marks <= 3
    })
}

fn payload(r: &Refusal) -> &str {
    match r {
        Refusal::Hidden(s) | Refusal::BuiltInId(s) | Refusal::UnknownKind(s) | Refusal::Mistake(s) => s,
        Refusal::TooBig { .. } | Refusal::NotATemplate | Refusal::NewerFormat | Refusal::TooManyPages(_) => {
            ""
        }
    }
}

/// Every string in the file, or every field name, with `change` made to it: one file for each, with the
/// place changed.
fn each_text(names: bool, change: &dyn Fn(&str) -> String) -> Vec<(String, Value)> {
    fn places(v: &Value, at: String, names: bool, out: &mut Vec<String>) {
        match v {
            Value::String(_) if !names => out.push(at),
            Value::Array(a) => {
                for (i, v) in a.iter().enumerate() {
                    places(v, format!("{at}/{i}"), names, out);
                }
            }
            Value::Object(o) => {
                for (k, v) in o {
                    if names {
                        out.push(format!("{at}/{k}"));
                    }
                    places(v, format!("{at}/{k}"), names, out);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    places(&full(), String::new(), names, &mut found);
    let change_at = |place: String| {
        let mut file = full();
        if names {
            let (parent, name) = place.rsplit_once('/').unwrap();
            let object = file.pointer_mut(parent).unwrap().as_object_mut().unwrap();
            let v = object.remove(name).unwrap();
            object.insert(change(name), v);
        } else {
            let text = file.pointer_mut(&place).unwrap();
            *text = change(text.as_str().unwrap()).into();
        }
        (place, file)
    };
    found.into_iter().map(change_at).collect()
}

#[test]
fn a_file_that_uses_everything_is_read() {
    let got = read(&full()).unwrap();
    assert!(got.had_setup);
    let mut plain = full();
    plain.as_object_mut().unwrap().remove("setup");
    assert_eq!(got.template, Template::parse(&plain.to_string()).unwrap());
    assert!(!read(&plain).unwrap().had_setup);

    // Notepad's byte-order mark is dropped, but only one, and only at the start.
    let text = full().to_string();
    assert_eq!(import(format!("\u{feff}{text}").as_bytes()), Ok(got));
    assert_eq!(
        import(format!("\u{feff}\u{feff}{text}").as_bytes()),
        Err(Refusal::NotATemplate)
    );
}

#[test]
fn the_built_ins_and_the_starter_pass_but_for_the_name() {
    for t in built_in() {
        assert_eq!(t.format, Some(1), "{}", t.id);
        let mut v = serde_json::to_value(&t).unwrap();
        assert_eq!(read(&v), Err(Refusal::BuiltInId(t.id.clone())));
        v["id"] = json!("mine/1");
        let mut expected = t;
        expected.id = "mine/1".into();
        expected.setup = None;
        assert_eq!(read(&v).unwrap().template, expected);
    }
    let starter = import(STARTER.as_bytes()).unwrap();
    assert!(starter.had_setup);
    assert!(starter.template.pages[0].sample.is_some());
}

#[test]
fn what_isnt_a_template_is_refused() {
    for bytes in [
        &b""[..],
        b"hello",
        b"{",
        b"[]",
        b"null",
        b"{}",
        br#"{"id": "a/1"}"#,
        br#"{"pages": []}"#,
        br#"{"id": "a/1", "pages": []} x"#,
        b"\xff\xfe{\x00}\x00",
        b"{\"id\": \"\xff\", \"pages\": []}",
        b"PK\x03\x04",
    ] {
        assert_eq!(import(bytes), Err(Refusal::NotATemplate), "{bytes:?}");
    }
    let mut big = full().to_string().into_bytes();
    big.resize(MAX_TEMPLATE_BYTES, b' ');
    assert!(import(&big).is_ok());
    big.push(b' ');
    assert_eq!(import(&big), Err(Refusal::TooBig { bytes: 16_385 }));
}

#[test]
fn the_format_must_be_said_and_known() {
    assert_eq!(mistake(&without("/format")), "format: missing; add \"format\": 1");
    for newer in [json!(2), json!(4_294_967_297_u64), json!(1.5), json!(1e300)] {
        assert_eq!(
            read(&with("/format", newer.clone())),
            Err(Refusal::NewerFormat),
            "{newer}"
        );
    }
    for wrong in [
        json!(0),
        json!(-1),
        json!("1"),
        json!(null),
        json!([1]),
        json!(true),
    ] {
        assert_eq!(mistake(&with("/format", wrong)), "format: needs to be 1");
    }
}

/// Each file has its own problem and every later one, so the order is what decides.
#[test]
fn the_first_problem_in_order_is_the_one_reported() {
    let mut file = full();
    file["pages"][0]["sample"] = json!({"items": []});
    let sample = file.clone();
    file["pages"][1]["title"] = json!("{nope}");
    let check = file.clone();
    file["pages"][1]["colour"] = json!("red");
    let field = file.clone();
    file["pages"][2]["kind"] = json!("gauge");
    let kind = file.clone();
    let mut pages = file["pages"].as_array().unwrap().clone();
    pages.resize(14, pages[1].clone());
    file["pages"] = json!(pages);
    let many = file.clone();
    file["id"] = json!("meter/1");
    let id = file.clone();
    file["setup"]["help"] = json!("a\u{200b}");
    let hidden = file.clone();
    file["format"] = json!(2);
    let newer = file.clone();
    file.as_object_mut().unwrap().remove("pages");
    let not = file.clone();

    assert!(mistake(&sample).starts_with("pages[0].sample: "));
    assert!(mistake(&check).starts_with("Page 2: its title names"));
    assert!(mistake(&field).starts_with("pages[1]: unknown field `colour`"));
    assert_eq!(read(&kind), Err(Refusal::UnknownKind("gauge".into())));
    assert_eq!(read(&many), Err(Refusal::TooManyPages(14)));
    assert_eq!(read(&id), Err(Refusal::BuiltInId("meter/1".into())));
    assert_eq!(
        read(&hidden),
        Err(Refusal::Hidden("setup.help: U+200B at character 2".into()))
    );
    assert_eq!(read(&newer), Err(Refusal::NewerFormat));
    assert_eq!(read(&not), Err(Refusal::NotATemplate));
    file["description"] = json!("x".repeat(MAX_TEMPLATE_BYTES));
    assert!(matches!(read(&file), Err(Refusal::TooBig { .. })));
}

#[test]
fn too_many_pages_wins_over_a_mistake_in_one() {
    assert_eq!(
        read(&with("/pages", json!(vec![7; 11]))),
        Err(Refusal::TooManyPages(11))
    );
    let page = json!({"title": "Note", "kind": "text", "source": "manual"});
    assert!(read(&with("/pages", json!(vec![page; 10]))).is_ok());
    assert_eq!(
        mistake(&with("/pages", json!([]))),
        "A template makes 1 to 10 pages."
    );
}

#[test]
fn a_built_in_name_is_refused() {
    for t in built_in() {
        assert_eq!(read(&with("/id", json!(t.id))), Err(Refusal::BuiltInId(t.id)));
    }
    // Only the exact name: a near one isn't a template id at all, or is the maker's own.
    assert!(mistake(&with("/id", json!("Meter/1"))).contains("needs a name and a version"));
    assert!(mistake(&with("/id", json!("meter/1 "))).contains("needs a name and a version"));
    assert!(read(&with("/id", json!("my-meter/1"))).is_ok());
}

#[test]
fn a_kind_the_app_doesnt_know_is_said_before_its_fields() {
    let chart = json!({"title": "A", "kind": "chart", "source": "manual", "chart": {"parts": []}});
    assert_eq!(
        read(&with("/pages/3", chart)),
        Err(Refusal::UnknownKind("chart".into()))
    );
    assert_eq!(
        read(&with("/pages/0/kind", json!("Meter"))),
        Err(Refusal::UnknownKind("Meter".into()))
    );
    assert!(mistake(&with("/pages/0/kind", json!(""))).starts_with("Page 1: its kind"));
    assert!(mistake(&with("/pages/0/kind", json!(5))).starts_with("pages[0].kind: invalid type"));
}

#[test]
fn a_mistake_says_where_it_is() {
    for (file, said) in [
        (with("/colour", json!("red")), "unknown field `colour`"),
        (with("/name", json!(5)), "name: invalid type: integer `5`"),
        (with("/id", json!(null)), "id: invalid type: null"),
        (without("/name"), "missing field `name`"),
        (with("/settings", json!(null)), "settings: needs to be a list"),
        (with("/pages", json!({})), "pages: needs to be a list"),
        (
            with("/settings/1", json!(["a", "A"])),
            "settings[1]: needs to be an object",
        ),
        (
            with("/pages/1", json!(["A", "text", "manual"])),
            "pages[1]: needs to be an object",
        ),
        (without("/pages/1/title"), "pages[1]: missing field `title`"),
        (
            with("/pages/1/title", json!(5)),
            "pages[1].title: invalid type: integer `5`",
        ),
        (
            with("/settings/1/max_length", json!(-1)),
            "settings[1].max_length: invalid value",
        ),
        (
            with("/settings/1/type", json!("colour")),
            "settings[1].type: unknown variant `colour`",
        ),
        (
            with("/settings/0/options", json!({})),
            "settings[0].options: needs to be a list",
        ),
        (
            without("/settings/0/options/1/label"),
            "settings[0].options[1]: missing field `label`",
        ),
        (with("/settings/0/key", json!("Bed")), "Setting \"Bed\": a key is"),
        (
            with("/pages/1/title", json!("a\nb")),
            "pages[1].title: a line break at character 2",
        ),
        (
            with("/settings/1/default", json!("\ta")),
            "settings[1].default: a tab at character 1",
        ),
        (
            with("/pages/1/feed\r", json!("a")),
            "pages[1]: a line break at character 5 of the field name \"feed \"",
        ),
    ] {
        let why = mistake(&file);
        assert!(why.starts_with(said), "{said:?} doesn't start {why:?}");
    }
}

#[test]
fn a_sample_follows_the_rules_a_helper_does() {
    for (page, sample, said) in [
        (0, json!({"items": []}), "pages[0].sample: "),
        (
            0,
            json!({"items": [{"id": "a", "label": "A", "percent": 101}]}),
            "pages[0].sample: items[0].percent: must be 0-100",
        ),
        (1, json!({"value": 1, "colour": "red"}), "pages[1].sample: "),
        (1, json!("3"), "pages[1].sample: "),
        (
            2,
            json!({"items": [{"text": "x".repeat(49)}]}),
            "pages[2].sample: items[0].text",
        ),
        (3, json!([1]), "pages[3].sample: data: must be an object"),
        (
            3,
            json!({"a": "x".repeat(3100)}),
            "pages[3].sample: too big: a page may be at most 3072 bytes",
        ),
    ] {
        let why = mistake(&with(&format!("/pages/{page}/sample"), sample));
        assert!(why.starts_with(said), "{said:?} doesn't start {why:?}");
    }
    let text = json!({"title": "A", "kind": "text", "source": "manual", "sample": {"text": "Hello"}});
    assert!(read(&with("/pages/0", text.clone())).is_ok());
    let mut wrong = text;
    wrong["sample"] = json!({"value": 1});
    assert!(mistake(&with("/pages/0", wrong)).starts_with("pages[0].sample: "));
}

fn layout_page(design: Value) -> Value {
    json!({"title": "A", "kind": "layout", "source": "demo", "design": design})
}

#[test]
fn a_layout_page_has_a_design_and_no_other_page_does() {
    let text = json!({"parts": [{"type": "text", "text": "Hello"}]});
    assert!(read(&with("/pages/0", layout_page(text.clone()))).is_ok());
    for (at, v, said) in [
        (
            "/pages/0/design",
            text,
            "pages[0].design: only a page of kind layout has one",
        ),
        ("/pages/4/design", json!(null), "pages[4].design: missing"),
        ("/pages/4/design", json!("SECRET"), "pages[4].design"),
        ("/pages/4/design", json!({"parts": []}), "pages[4].design.parts: "),
        ("/pages/4/design/gap", json!(33), "pages[4].design.gap: "),
        (
            "/pages/4/design/colour",
            json!("bad"),
            "pages[4].design: unknown field",
        ),
        (
            "/pages/4/design/parts/0/parts/1/text",
            json!("{Feels}"),
            "pages[4].design.parts[0].parts[1].text: ",
        ),
        (
            "/pages/4/design/parts/1/parts/0",
            json!({"type": "gauge", "value": 3}),
            "pages[4].design.parts[1].parts[0]: there is no part called",
        ),
        (
            "/pages/4/sample/rain",
            json!(101),
            "pages[4].sample: rain: a bar needs",
        ),
        (
            "/pages/4/sample/warmth",
            json!("pink"),
            "pages[4].sample: warmth: use text, quiet",
        ),
        ("/pages/4/sample/now", json!([1]), "pages[4].sample: now: a list"),
        (
            "/pages/4/sample",
            json!({"items": [1]}),
            "pages[4].sample: items: a list",
        ),
        (
            "/pages/4/source",
            json!("manual"),
            "Page 5: its source could be \"manual\", but a layout page",
        ),
        (
            "/pages/4/source",
            json!("none"),
            "Page 5: its source could be \"none\", but a layout page",
        ),
    ] {
        let why = mistake(&with(at, v));
        assert!(why.starts_with(said), "{at}: {said:?} doesn't start {why:?}");
    }
}

#[test]
fn a_design_over_a_limit_is_refused() {
    let text = |s: &str| json!({"type": "text", "text": s});
    let many = |n: usize| json!({"parts": (0..n).map(|_| text("A")).collect::<Vec<_>>()});
    let inside = |n: usize| {
        let part = (0..n).fold(text("A"), |p, _| json!({"type": "column", "parts": [p]}));
        json!({ "parts": [part] })
    };
    let row = |n: usize| json!({"parts": [{"type": "row", "parts": vec![text("A"); n]}]});
    let words = |n: usize| json!({"parts": [text(&"a".repeat(n))]});
    let gap = |n: usize| json!({"gap": n, "parts": [text("A")]});
    let figures = |n: usize| {
        let names: Vec<String> = (0..n).map(|i| format!("{{k{i}}}")).collect();
        json!({ "parts": [text(&names.join(" "))] })
    };
    // Words that make the design exactly this long as compact JSON.
    let bytes = |n: usize| {
        let mut parts: Vec<Value> = (0..7).map(|_| text(&"a".repeat(250))).collect();
        parts.push(text("a"));
        let short = json!({ "parts": parts }).to_string().len();
        parts[7] = text(&"a".repeat(n - short + 1));
        let design = json!({ "parts": parts });
        assert_eq!(design.to_string().len(), n);
        design
    };
    for (what, fits, over) in [
        ("parts", many(32), many(33)),
        ("nesting", inside(3), inside(4)),
        ("a row", row(4), row(5)),
        ("words", words(280), words(281)),
        ("gap", gap(32), gap(33)),
        ("figures", figures(32), figures(33)),
        ("bytes", bytes(2048), bytes(2049)),
    ] {
        let got = read(&with("/pages/0", layout_page(fits)));
        assert!(got.is_ok(), "{what}: {got:?}");
        let why = mistake(&with("/pages/0", layout_page(over)));
        assert!(why.starts_with("pages[0].design"), "{what}: {why}");
    }
    // A sample that fits its own rules can still make the page too big.
    let mut big =
        layout_page(json!({"parts": (0..10).map(|i| text(&format!("{{k{i}}}"))).collect::<Vec<_>>()}));
    big["sample"] = (0..10)
        .map(|i| (format!("k{i}"), json!("a".repeat(280))))
        .collect();
    let why = mistake(&with("/pages/0", big));
    assert!(
        why.starts_with("pages[0].sample: With these figures the page is "),
        "{why}"
    );
}

#[test]
fn a_file_with_two_setups_is_refused() {
    let whole = full().to_string();
    let body = whole.strip_prefix('{').unwrap();
    for first in [
        r#""setup":null"#,
        r#""setup":{"help":"SECRET","command":"SECRET"}"#,
        r#""\u0073etup":"SECRET""#,
    ] {
        let twice = format!("{{{first},{body}");
        let said = Err(Refusal::Mistake("setup: this file has it more than once".into()));
        assert_eq!(import(twice.as_bytes()), said, "{first}");
        let marked = [b"\xEF\xBB\xBF", twice.as_bytes()].concat();
        assert_eq!(import(&marked), said, "{first}");
    }
    // A setting may be called that, as often as there are settings.
    let named = with("/settings/1/key", json!("setup"));
    assert!(!matches!(read(&named), Err(Refusal::Mistake(why)) if why.starts_with("setup")));
}

#[test]
fn an_imported_file_never_keeps_its_setup() {
    for (setup, had) in [
        (json!({"help": "SECRET words", "command": "SECRET command"}), true),
        // Broken ones are dropped unread too, so no refusal can repeat them.
        (json!({"SECRET": "SECRET"}), true),
        (json!("SECRET"), true),
        (json!(null), false),
    ] {
        let got = read(&with("/setup", setup)).unwrap();
        assert_eq!((&got.template.setup, got.had_setup), (&None, had));
        assert!(!format!("{got:?}").contains("SECRET"));
        assert!(!serde_json::to_string(&got.template).unwrap().contains("setup"));
    }
    for (setup, said) in [
        (
            json!({"help": "a", "command": "SECRET\u{202e}"}),
            "setup.command: U+202E at character 7",
        ),
        (
            json!({"SECRET": {"SECRET": ["SECRET\u{202e}"]}}),
            "setup: U+202E at character 7",
        ),
    ] {
        assert_eq!(read(&with("/setup", setup)), Err(Refusal::Hidden(said.into())));
    }
    // A name inside a setup isn't repeated either.
    match read(&with("/setup", json!({"SECRET\u{202e}": 1}))) {
        Err(Refusal::Hidden(why)) => assert_eq!(why, "setup: U+202E at character 7 of a field name"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn each_hidden_character_is_refused_in_each_field() {
    // Every one of them in one field.
    for c in HIDDEN
        .iter()
        .flat_map(|(a, b)| *a..=*b)
        .filter_map(char::from_u32)
    {
        assert_eq!(
            read(&with("/pages/0/title", json!(format!("Wea{c}ther")))),
            Err(Refusal::Hidden(format!(
                "pages[0].title: U+{:04X} at character 4",
                u32::from(c)
            )))
        );
    }
    // One of each range, and a pile of accents, in every field and in every name.
    let mut hiding: Vec<String> = HIDDEN
        .iter()
        .map(|(a, _)| char::from_u32(*a).unwrap().to_string())
        .collect();
    hiding.push("\u{301}\u{302}\u{303}\u{304}".into());
    for h in &hiding {
        for names in [false, true] {
            let files = each_text(names, &|s| format!("{s}{h}"));
            assert!(files.len() > 30);
            for (place, file) in files {
                let got = read(&file);
                match place.as_str() {
                    // Without these names it isn't a template, or doesn't say its format.
                    "/id" | "/pages" if names => assert_eq!(got, Err(Refusal::NotATemplate)),
                    "/format" if names => assert!(matches!(got, Err(Refusal::Mistake(_)))),
                    _ => assert!(
                        matches!(got, Err(Refusal::Hidden(_))),
                        "{h:?} at {place}: {got:?}"
                    ),
                }
            }
        }
    }
    // Ordinary writing in any language is fine, and so are three marks in a row.
    for fine in [
        "Tēnā koe",
        "日本語",
        "שלום",
        "안녕",
        "a\u{301}\u{302}\u{303}b",
        "21 °C 🌧",
    ] {
        assert!(read(&with("/settings/1/default", json!(fine))).is_ok(), "{fine}");
    }
    assert_eq!(
        read(&with("/name", json!("ab\u{301}\u{302}\u{303}\u{304}\u{305}"))),
        Err(Refusal::Hidden(
            "name: more than 3 combining marks in a row at character 3".into()
        ))
    );
}

#[test]
fn a_refusal_never_repeats_a_hidden_character() {
    for h in [
        "\u{202e}",
        "\u{0}",
        "\u{e0041}",
        "\u{301}\u{301}\u{301}\u{301}\u{301}",
        "\n",
        "\t",
    ] {
        for names in [false, true] {
            for (place, file) in each_text(names, &|s| format!("{h}{s}{h}")) {
                let why = match read(&file) {
                    Err(why) => why,
                    // A tab or line break in a setup goes with it.
                    Ok(_) if place.starts_with("/setup") && matches!(h, "\n" | "\t") => continue,
                    Ok(_) => panic!("{h:?} at {place} got in"),
                };
                assert!(clean(payload(&why)), "{place}: {why:?}");
            }
        }
    }
    // However long the names around it are, what is wrong and where is still said.
    let long = "x".repeat(500);
    let mut v = json!({format!("{long}\u{202e}"): 1});
    for _ in 0..20 {
        v = json!({&long: [v]});
    }
    match read(&with("/pages/3/sample", v)) {
        Err(Refusal::Hidden(why)) => {
            assert!(why.chars().count() <= 300);
            assert!(why.starts_with('…'), "{why}");
            assert!(
                why.contains(": U+202E at character 501 of the field name \"xxx"),
                "{why}"
            );
        }
        other => panic!("{other:?}"),
    }
    // Long text from the file is cut in the others.
    for file in [
        with("/pages/0/kind", json!(long)),
        with(&format!("/{long}"), json!(1)),
    ] {
        let why = read(&file).unwrap_err();
        assert_eq!(payload(&why).chars().count(), 300, "{why:?}");
    }
}

#[test]
fn quoted_text_is_always_clean_and_short() {
    assert_eq!(quoted("weather.json", 40), "weather.json");
    assert_eq!(quoted("a\u{202e}b\nc\u{a0}d", 40), "a?b c d");
    assert_eq!(quoted("日本語です", 5), "日本語です");
    assert_eq!(quoted("日本語です", 4), "日本語…");
    assert_eq!((quoted("ab", 1), quoted("ab", 0)), ("…".into(), String::new()));
    let every: Vec<char> = ('\0'..=char::MAX).collect();
    for some in every.chunks(4096) {
        assert!(clean(&quoted(&some.iter().collect::<String>(), usize::MAX)));
    }
    let piled = quoted(&"\u{301}".repeat(50), 300);
    assert!(clean(&piled));
    assert_eq!(quoted(&piled, 300), piled);
}

#[test]
fn deep_and_private_json_is_refused() {
    let around = |v: &str| format!(r#"{{"format":1,"id":"a/1","pages":[],"x":{v}}}"#);
    for deep in [
        "[".repeat(8000) + &"]".repeat(8000),
        r#"{"a":"#.repeat(2000) + "1" + &"}".repeat(2000),
        "[".repeat(8000),
    ] {
        assert_eq!(import(around(&deep).as_bytes()), Err(Refusal::NotATemplate));
    }
    for name in [
        "$serde_json::private::RawValue",
        "$serde_json::private::Number",
        r"\u0024serde_json::private::RawValue",
    ] {
        let private = format!(r#"{{"{name}":"{{\"a\":1}}"}}"#);
        assert_eq!(import(around(&private).as_bytes()), Err(Refusal::NotATemplate));
    }
}

/// The same numbers every run (xorshift).
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

#[test]
fn random_and_cut_short_files_never_crash() {
    let look = |bytes: &[u8]| match import(bytes) {
        Ok(got) => {
            assert_eq!(got.template.setup, None);
            got.template.check().unwrap();
        }
        Err(why) => {
            let said = payload(&why);
            assert!(clean(said) && said.chars().count() <= 300, "{why:?}");
        }
    };
    let whole = full().to_string();
    for end in 0..whole.len() {
        assert_eq!(import(&whole.as_bytes()[..end]), Err(Refusal::NotATemplate));
    }
    let mut n = Numbers(0x5eed);
    for _ in 0..2000 {
        let len = n.below(200);
        let noise: Vec<u8> = (0..len).map(|_| n.below(256) as u8).collect();
        look(&noise);
    }
    // A good file with a few bytes changed, or a piece taken out or repeated.
    let pieces: [&[u8]; 12] = [
        b"\"",
        b"{",
        b"}",
        b"[",
        b"]",
        b",",
        b"null",
        b"-1",
        b"1e999",
        b"\\u202e",
        b"\\ud800",
        b"\xe2\x80\xae",
    ];
    for _ in 0..4000 {
        let mut bytes = whole.clone().into_bytes();
        for _ in 0..=n.below(3) {
            let at = n.below(bytes.len());
            let end = (at + n.below(12)).min(bytes.len());
            match n.below(4) {
                0 => bytes[at] = n.below(256) as u8,
                1 => drop(bytes.drain(at..end)),
                2 => {
                    let again = bytes[at..end].to_vec();
                    bytes.splice(at..at, again);
                }
                _ => drop(bytes.splice(at..end, pieces[n.below(pieces.len())].iter().copied())),
            }
        }
        look(&bytes);
    }
    // Any value where another belongs.
    let odd = [
        json!(null),
        json!(true),
        json!(-1),
        json!(1e300),
        json!(u64::MAX),
        json!(""),
        json!("{"),
        json!("{bed}"),
        json!([]),
        json!([[]]),
        json!({}),
        json!({"bed": {}}),
    ];
    let mut places = vec![String::new()];
    let mut i = 0;
    while i < places.len() {
        let at = places[i].clone();
        match full().pointer(&at).unwrap() {
            Value::Object(o) => places.extend(o.keys().map(|k| format!("{at}/{k}"))),
            Value::Array(a) => places.extend((0..a.len()).map(|n| format!("{at}/{n}"))),
            _ => {}
        }
        i += 1;
    }
    for place in &places {
        for v in &odd {
            let mut file = full();
            *file.pointer_mut(place).unwrap() = v.clone();
            look(file.to_string().as_bytes());
        }
    }
}

/// A template with one multi-choice setting, `a`, whose 20 options are as long as they may be and all
/// chosen.
fn long_answers(title: &str, feed: &str) -> Value {
    let value = |i: usize| format!("{}{i:02}", "x".repeat(46));
    let label = |i: usize| format!("{}{i:02}", "語".repeat(46));
    let options: Vec<Value> = (0..20)
        .map(|i| json!({"value": value(i), "label": label(i)}))
        .collect();
    let all: Vec<String> = (0..20).map(value).collect();
    json!({
        "format": 1, "id": "long/1", "name": "Long", "description": "Long answers.",
        "settings": [{"key": "a", "label": "A", "type": "multi_choice", "default": all, "options": options}],
        "pages": [{"title": title, "kind": "text", "source": "manual", "feed": feed}]
    })
}

#[test]
fn placeholders_cant_build_a_huge_title_or_feed() {
    let many = "{a}".repeat(2500);
    for (title, feed, what) in [("A", many.as_str(), "feed"), (many.as_str(), "a", "title")] {
        let file = long_answers(title, feed);
        assert!(file.to_string().len() <= MAX_TEMPLATE_BYTES);
        assert_eq!(
            mistake(&file),
            format!("Page 1: its {what} can be at most 200 characters, placeholders and all.")
        );
    }
    let nine = "{a}".repeat(9);
    for (title, feed, what) in [("A", nine.as_str(), "feed"), (nine.as_str(), "a", "title")] {
        assert_eq!(
            mistake(&long_answers(title, feed)),
            format!("Page 1: its {what} can have at most 8 placeholders.")
        );
    }
    assert!(mistake(&long_answers(&format!("{{a}}{}", "x".repeat(198)), "a")).contains("at most 200"));

    // At the limits, what comes back is small, whichever way it goes.
    let eight = "{a.label}".repeat(8);
    let full = format!("{eight}{}", "x".repeat(200 - eight.len()));
    let made = |title: &str, feed: &str| {
        let t = read(&long_answers(title, feed)).unwrap().template;
        t.make_pages(&Settings::new())
    };
    for (title, feed, what) in [("A", full.as_str(), "feed"), (full.as_str(), "a", "title")] {
        assert_eq!(
            made(title, feed).unwrap_err(),
            format!("These settings would make a page's {what} far too long. Shorten the longer answers.")
        );
    }
    let e = made("A", "{a}").unwrap_err();
    assert!(e.starts_with("These settings would give the feed \"xxx"), "{e}");
    assert!(e.ends_with("joined by single hyphens.") && e.len() <= 300, "{e}");
    // One answer as long as it can be still makes a page, its title cut to fit.
    let pages = made("{a.label}", "a").unwrap();
    assert_eq!(pages[0].title.chars().count(), 48);
    assert!(serde_json::to_string(&pages).unwrap().len() < 2048);
}

#[test]
fn accents_cant_pile_up_by_joining_texts() {
    for (file, said) in [
        (
            with("/settings/1/default", json!("\u{301}\u{302}\u{303}")),
            "settings[1].default: U+0301, a combining mark on its own, at character 1",
        ),
        // The space would be trimmed.
        (
            with("/settings/1/default", json!(" \u{301}")),
            "settings[1].default: U+0301, a combining mark on its own, at character 2",
        ),
        (
            with("/pages/1/title", json!("{name}\u{301}")),
            "pages[1].title: U+0301, a combining mark on its own, at character 7",
        ),
        (
            with("/pages/3/sample", json!({"\u{301}a": 1})),
            "pages[3].sample: U+0301, a combining mark on its own, at character 1 of the field name \"\u{301}a\"",
        ),
    ] {
        assert_eq!(read(&file), Err(Refusal::Hidden(said.into())));
    }
}

fn page<'a>(title: &'a str, kind: &'a str, source: Source, feed: Option<&'a str>) -> ExportPage<'a> {
    ExportPage {
        title,
        kind,
        source,
        feed,
        design: None,
    }
}

#[test]
fn a_page_without_a_template_comes_back_the_same() {
    for (kind, sample) in [
        ("text", Some(json!({"text": "Sample"}))),
        ("big_number", Some(json!({"value": 12}))),
        ("flights/1", None),
    ] {
        for (source, feed) in [(Source::Helper, Some("weather")), (Source::Manual, None)] {
            let file = export(page("Weather", kind, source, feed), None, sample.clone()).unwrap();
            let t = import(file.as_bytes()).unwrap().template;
            assert_eq!((t.id.as_str(), t.name.as_str()), ("weather/1", "Weather"));
            assert_eq!(t.pages[0].sample, sample);
            let made = t.make_pages(&Settings::new()).unwrap();
            assert_eq!(made.len(), 1);
            assert_eq!(
                (
                    made[0].title.as_str(),
                    made[0].kind.as_str(),
                    made[0].source,
                    made[0].feed.as_deref()
                ),
                ("Weather", kind, source, feed)
            );
        }
    }
    // What the format refuses is said, not written.
    let e = export(page("Weather", "text", Source::Helper, None), None, None).unwrap_err();
    assert_eq!(
        e,
        "This page can't be written as a template file: Page 1: it can take content from a helper, so it needs a feed."
    );
    assert!(export(page("A", "gauge", Source::Manual, None), None, None).is_err());
}

#[test]
fn an_export_gets_a_usable_title_and_name() {
    let long = "x".repeat(48);
    for (title, id, written) in [
        ("Tēnā koe, Aroha!", "tena-koe-aroha/1", "Tēnā koe, Aroha!"),
        ("Today's {rain}", "todays-rain/1", "Today's (rain)"),
        ("天気", "page/1", "天気"),
        ("Meter", "meter-page/1", "Meter"),
        ("Sun\u{fe0f}ny\u{ad}", "sunny/1", "Sunny"),
        ("\u{3164}", "page/1", "Page"),
        (" \u{301}Rain", "rain/1", "Rain"),
        (long.as_str(), &format!("{long}/1"), long.as_str()),
    ] {
        let file = export(page(title, "text", Source::Manual, None), None, None).unwrap();
        let t = import(file.as_bytes()).unwrap().template;
        assert_eq!((t.id.as_str(), t.pages[0].title.as_str()), (id, written));
    }
}

#[test]
fn an_export_keeps_the_form_and_only_the_page_it_made() {
    let mut t = read(&full()).unwrap().template;
    t.setup = Template::parse(&full().to_string()).unwrap().setup;
    let answers = json!({"bed": "south", "name": "Private words", "shows": ["soil"]});
    let made = t.make_pages(answers.as_object().unwrap()).unwrap();
    for (made, recipe) in made.iter().zip(&t.pages) {
        let from = page(&made.title, &made.kind, made.source, made.feed.as_deref());
        let file = export(from, Some(&t), Some(json!({"text": "Not this"}))).unwrap();
        for private in ["rivate", "Not this", "setup", "sudo", "garden-south"] {
            assert!(!file.contains(private), "{private} in {file}");
        }
        let got = import(file.as_bytes()).unwrap().template;
        assert_eq!(got.settings, t.settings);
        assert_eq!(got.pages.len(), 1);
        assert_eq!(got.pages[0].title, recipe.title);
        assert_eq!(got.pages[0].sample, recipe.sample);
        assert_eq!(got.pages[0].when, None);
    }
    // A title made of answers gives the id nothing: the template's name does.
    let file = export(
        page("Private words", "meter", Source::Helper, Some("garden-south")),
        Some(&t),
        None,
    );
    assert_eq!(import(file.unwrap().as_bytes()).unwrap().template.id, "garden/1");

    // A template that makes no page of this kind didn't make it.
    let file = export(page("Note", "text", Source::Manual, None), Some(&t), None).unwrap();
    assert!(import(file.as_bytes()).unwrap().template.settings.is_empty());
}

#[test]
fn what_an_export_is_made_from_is_what_it_holds() {
    let t = Template::parse(
        r#"{"id": "weather/1", "name": "Weather", "description": "A town's weather.",
            "settings": [{"key": "town", "label": "Town", "type": "text", "default": "Hall"}],
            "pages": [{"title": "{town}", "kind": "list", "source": "helper", "feed": "weather"}]}"#,
    )
    .unwrap();
    for (kind, from_template) in [("list", true), ("big_number", false)] {
        let from = page("Oamaru", kind, Source::Helper, Some("weather"));
        assert_eq!(exported_from(&from, Some(&t)).is_some(), from_template, "{kind}");
        assert!(exported_from(&from, None).is_none());
        let file = export(from, Some(&t), None).unwrap();
        // The template's questions, or the answer in the page's title: never both.
        assert_eq!(!file.contains("Oamaru"), from_template, "{file}");
        let got = import(file.as_bytes()).unwrap().template;
        assert_eq!(!got.settings.is_empty(), from_template, "{file}");
    }
}

#[test]
fn an_export_finds_the_right_page_of_several() {
    let t = Template::parse(
        r#"{"id": "house/1", "name": "House", "description": "Rooms.",
            "settings": [{"key": "room", "label": "Room", "type": "text", "default": "Hall"}],
            "pages": [
              {"title": "{room}", "kind": "text", "source": "helper", "feed": "house"},
              {"title": "Heat in {room}", "kind": "text", "source": "helper", "feed": "house"},
              {"title": "Damp in {room} now", "kind": "text", "source": "helper", "feed": "house"},
              {"title": "Heat in {room}", "kind": "text", "source": "helper", "feed": "attic"},
              {"title": "Notes", "kind": "text", "source": "manual"}
            ]}"#,
    )
    .unwrap();
    for (title, source, feed, n) in [
        ("Kitchen", Source::Helper, Some("house"), 0),
        ("Heat in Kitchen", Source::Helper, Some("house"), 1),
        ("Damp in Kitchen now", Source::Helper, Some("house"), 2),
        ("Heat in Kitchen", Source::Helper, Some("attic"), 3),
        ("Renamed", Source::Helper, Some("attic"), 3),
        ("Notes", Source::Manual, None, 4),
        ("Renamed", Source::Demo, None, 4),
    ] {
        let file = export(page(title, "text", source, feed), Some(&t), None).unwrap();
        let got = import(file.as_bytes()).unwrap().template;
        assert_eq!(
            (&got.pages[0].title, &got.pages[0].feed),
            (&t.pages[n].title, &t.pages[n].feed),
            "{title}"
        );
    }
}

#[test]
fn a_page_from_a_built_in_can_be_exported_and_imported() {
    for t in built_in() {
        let mut answers = Settings::new();
        if t.field("title").is_some() {
            answers.insert("title".into(), json!("Private words"));
        }
        let made = t.make_pages(&answers).unwrap();
        assert!(!made.is_empty(), "{}", t.id);
        for p in made {
            let from = page(&p.title, &p.kind, p.source, p.feed.as_deref());
            let file = export(from, Some(&t), None).unwrap();
            assert!(!file.contains("rivate"), "{file}");
            let got = import(file.as_bytes()).unwrap().template;
            assert!(built_in_template(&got.id).is_none());
            assert_eq!(got.settings, t.settings);
        }
    }
}

fn weather_design(words: &str) -> Value {
    json!({"parts": [{"type": "text", "text": words}, {"type": "bar", "percent": "{rain}"}]})
}

#[test]
fn an_exported_layout_has_the_hubs_design() {
    let design = weather_design("{sky}");
    let sample = json!({"sky": "Sample", "rain": 60});
    // A computer without the template.
    let from = ExportPage {
        design: Some(&design),
        ..page("Weather", "layout", Source::Helper, Some("weather"))
    };
    let file = export(from, None, Some(sample.clone())).unwrap();
    let t = import(file.as_bytes()).unwrap().template;
    assert_eq!(t.pages[0].design.as_ref(), Some(&design));
    assert_eq!(t.pages[0].sample.as_ref(), Some(&sample));
    let again = &t.make_pages(&Settings::new()).unwrap()[0];
    assert_eq!(
        (&again.design, &again.kind[..]),
        (&Some(design.clone()), "layout")
    );

    // Figures that don't suit the design are left out rather than refused.
    let file = export(from, None, Some(json!({"rain": "Wet"}))).unwrap();
    assert_eq!(import(file.as_bytes()).unwrap().template.pages[0].sample, None);

    let without = page("Weather", "layout", Source::Helper, Some("weather"));
    let why = export(without, None, None).unwrap_err();
    assert!(why.contains("the hub didn't send its design"), "{why}");
}

#[test]
fn an_exported_layout_keeps_its_form_but_not_an_older_design() {
    let file = json!({
        "format": 1, "id": "weather/1", "name": "Weather", "description": "The weather.",
        "settings": [{"key": "town", "label": "Town", "type": "text", "required": true}],
        "pages": [
            {"title": "{town}", "kind": "layout", "source": "helper", "feed": "weather",
             "design": weather_design("{sky}"), "sample": {"sky": "Showers", "rain": 70}},
            {"title": "{town}", "kind": "layout", "source": "helper", "feed": "weather",
             "design": weather_design("Later: {later}"), "sample": {"later": "Fine", "rain": 5}}
        ]
    });
    let t = read(&file).unwrap().template;
    let exported = |design: &Value| {
        let from = ExportPage {
            design: Some(design),
            ..page("Oamaru", "layout", Source::Helper, Some("weather"))
        };
        assert!(exported_from(&from, Some(&t)).is_some());
        let file = export(from, Some(&t), Some(json!({"rain": 60}))).unwrap();
        assert!(!file.contains("Oamaru"), "no answer gets in: {file}");
        import(file.as_bytes()).unwrap().template
    };
    // The page with the same design is the one it came from.
    for n in 0..2 {
        let recipe = &t.pages[n];
        let got = exported(recipe.design.as_ref().unwrap());
        assert_eq!(got.settings, t.settings);
        assert_eq!(
            (&got.pages[0].design, &got.pages[0].sample),
            (&recipe.design, &recipe.sample)
        );
    }
    // Replaced since, by one in which the template's own figures don't fit.
    let newer =
        json!({"parts": [{"type": "number", "value": "{sky}"}, {"type": "bar", "percent": "{rain}"}]});
    let got = exported(&newer);
    assert_eq!(got.pages[0].design.as_ref(), Some(&newer));
    assert_eq!(got.pages[0].sample, Some(json!({"rain": 60})));
}
