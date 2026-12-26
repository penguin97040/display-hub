//! The `template` command: what it tells a template's maker, and its picture.

use std::process::{Command, Output};

use display_simulator::template::check;
use serde_json::{json, Value};

/// The three examples' designs, as `protocol/v1/layout` has them with their figures already in.
const EXAMPLES: [(&str, &str, &str); 3] = [
    (
        "Weather",
        include_str!("../../../protocol/v1/layout/weather.json"),
        "22 parts",
    ),
    (
        "Home power",
        include_str!("../../../protocol/v1/layout/home-power.json"),
        "16 parts",
    ),
    (
        "Home server",
        include_str!("../../../protocol/v1/layout/home-server.json"),
        "21 parts",
    ),
];

fn template(title: &str, design: Value, sample: Value) -> Value {
    json!({
        "format": 1, "id": "weather/1", "name": "Weather", "description": "The weather.",
        "pages": [{"title": title, "kind": "layout", "source": "helper", "feed": "weather",
                   "design": design, "sample": sample}]
    })
}

fn said(file: &Value) -> Vec<String> {
    check("weather.json", file.to_string().as_bytes()).unwrap().said
}

#[test]
fn the_examples_pass_and_fit_on_the_screen() {
    for (title, file, parts) in EXAMPLES {
        let file: Value = serde_json::from_str(file).unwrap();
        let got = check(
            "weather.json",
            template(title, file["layout"].clone(), json!({}))
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        let start = format!("weather.json can be used. It makes 1 page: {title} (Custom layout), {parts}, ");
        let rest = got.said[0]
            .strip_prefix(&start)
            .unwrap_or_else(|| panic!("{:?}", got.said));
        let high: i32 = rest
            .strip_suffix(" of 293 pixels high.")
            .unwrap()
            .parse()
            .unwrap();
        assert!((200..=293).contains(&high), "{title}: {high}");
        assert_eq!(got.said.len(), 1, "{:?}", got.said);
        let svg = got.svg.unwrap();
        assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>\n"));
        assert!(svg.contains("<path ") && !svg.contains("<text") && !svg.contains("NaN"));
    }
}

#[test]
fn what_its_maker_should_know_is_said() {
    let design = json!({"parts": [{"type": "text", "text": "{sky}"}, {"type": "number", "value": "{wind}"}]});
    let got = said(&template(
        "Weather",
        design.clone(),
        json!({"sky": "Fine \u{2600}", "rain": 3}),
    ));
    assert_eq!(
        got[1..],
        [
            "Weather: The sample leaves out wind, so it shows a dash.",
            "Weather: The design doesn't use rain from the sample.",
            "Weather: The display's font has no letter for \u{2600}, so it draws a box instead.",
        ]
    );
    let mut none = template("Weather", design, json!(null));
    none["setup"] = json!({"help": "SECRET", "command": "SECRET"});
    let got = said(&none);
    assert_eq!(
        got[1..],
        [
            "Weather: It has no sample figures, so every figure is a dash here.",
            "It has a setup command, which the app leaves out when it imports the file.",
        ]
    );
    let words = json!({"parts": [{"type": "text", "text": "Hello"}]});
    assert_eq!(
        said(&template("Weather", words, json!(null))).len(),
        1,
        "there is nothing to leave out"
    );
    let tall: Vec<Value> = (0..5)
        .map(|n| json!({"type": "number", "value": n, "size": 72}))
        .collect();
    let got = said(&template("Weather", json!({"parts": tall}), json!({})));
    assert_eq!(
        got[1..],
        ["Weather: This page is taller than the screen, so it scrolls."]
    );
}

#[test]
fn other_kinds_are_named_and_have_no_picture() {
    let starter = include_bytes!("../../../starters/helper/template.json");
    let got = check("template.json", starter).unwrap();
    assert_eq!(
        got.said[0],
        "template.json can be used. It makes 1 page: My helper (Short text)."
    );
    assert!(got.svg.is_none());
}

#[test]
fn a_refusal_gives_the_imports_own_reason() {
    let row = json!({"type": "row", "parts": [{"type": "row", "parts": [{"type": "text", "text": "A"}]}]});
    let file = template("Weather", json!({"parts": [row]}), json!({}));
    let why = check("weather.json", file.to_string().as_bytes()).unwrap_err();
    assert!(
        why.starts_with(
            "weather.json can't be used: pages[0].design.parts[0].parts[0]: a row can't be inside a row"
        ),
        "{why}"
    );
    let why = check("a\u{202e}b.json", b"no").unwrap_err();
    assert!(
        why.starts_with("a?b.json can't be used: it isn't a template file"),
        "{why}"
    );
}

#[test]
fn the_command_draws_a_picture_and_fails_for_a_file_that_cant_be_used() {
    let dir = tempfile::tempdir().unwrap();
    let (good, bad, svg) = (
        dir.path().join("weather.json"),
        dir.path().join("bad.json"),
        dir.path().join("weather.svg"),
    );
    let design = json!({"parts": [{"type": "text", "text": "{sky}"}]});
    let file = template("Weather", design, json!({"sky": "Showers"})).to_string();
    std::fs::write(&good, &file).unwrap();
    std::fs::write(&bad, "{}").unwrap();
    let run = |args: &[&std::path::Path]| -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_display-simulator"));
        c.arg("template").args(args).output().unwrap()
    };
    let flag = std::path::Path::new("--svg");

    let out = run(&[&good, flag, &svg]);
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .starts_with("weather.json can be used."));
    assert!(std::fs::read_to_string(&svg).unwrap().starts_with("<svg "));

    let out = run(&[&bad]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stderr)
        .unwrap()
        .contains("bad.json can't be used: "));
    assert_eq!(run(&[&dir.path().join("none.json")]).status.code(), Some(1));

    // The picture never writes over the template, whatever that is called and however its path is written.
    assert_eq!(run(&[&good, flag, &good]).status.code(), Some(1));
    assert_eq!(std::fs::read_to_string(&good).unwrap(), file);
    let (named, inner) = (dir.path().join("t.svg"), dir.path().join("inner"));
    std::fs::write(&named, &file).unwrap();
    std::fs::create_dir(&inner).unwrap();
    for same in [named.clone(), inner.join("..").join("t.svg")] {
        let out = run(&[&named, flag, &same]);
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8(out.stderr)
            .unwrap()
            .contains("the template's own file name"));
        assert_eq!(std::fs::read_to_string(&named).unwrap(), file);
    }

    let big = dir.path().join("big.json");
    std::fs::write(&big, " ".repeat(100_000)).unwrap();
    let out = run(&[&big]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stderr)
        .unwrap()
        .contains("it is too big; the most is 16384 bytes."));
}

/// A title that needs answers is measured no longer than a page's title can be.
#[test]
fn a_long_title_pattern_still_leaves_room() {
    let mut file = template(
        "",
        json!({"parts": [{"type": "text", "text": "Hello"}]}),
        json!(null),
    );
    file["settings"] = json!([{"key": "town", "label": "Town", "type": "text", "required": true}]);
    let title = format!("{{town}} {}", "WWWW ".repeat(38)).trim_end().to_string();
    assert_eq!(title.chars().count(), 196);
    file["pages"][0]["title"] = json!(title);
    let got = said(&file);
    assert_eq!(got.len(), 1, "it doesn't scroll: {got:?}");
    let room = got[0]
        .rsplit_once(" of ")
        .unwrap()
        .1
        .strip_suffix(" pixels high.")
        .unwrap();
    assert!(room.parse::<i32>().unwrap() > 100, "{got:?}");
}
