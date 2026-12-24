//! `layout` against the shared files in `protocol/v1/layout/`, which the firmware's tests read too, and
//! against random input.

use std::path::Path;

use hub_protocol::layout::*;
use hub_protocol::limits::*;
use hub_protocol::{CantShow, DataQuality, Page, PageContent, Timestamp};
use serde_json::{json, Value};

fn files(folder: &str) -> Vec<(String, Value)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../protocol/v1/layout")
        .join(folder);
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            let name = p.file_stem().unwrap().to_string_lossy().into_owned();
            let v =
                serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"));
            (name, v)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(!out.is_empty(), "no files in {folder:?}");
    out
}

/// The pretend font of `protocol/v1/layout/README.md`.
struct Pretend;

impl Measure for Pretend {
    fn width(&self, words: &str, font: Font) -> i32 {
        words.chars().count() as i32 * i32::from(font.size) / 2
    }
    fn line(&self, font: Font) -> i32 {
        i32::from(font.size) * 5 / 4
    }
}

fn int(v: &Value) -> i32 {
    v.as_i64().unwrap_or_else(|| panic!("not a whole number: {v}")) as i32
}

/// Every part's type, in the order they are written.
fn types(parts: &Value, out: &mut Vec<String>) {
    for p in parts.as_array().unwrap() {
        out.push(p["type"].as_str().unwrap().into());
        if let Some(inside) = p.get("parts") {
            types(inside, out);
        }
    }
}

#[test]
fn every_part_goes_where_the_sizing_files_say() {
    for (name, f) in files("") {
        let l = read_strict(&f["layout"]).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(read(&f["layout"]).as_ref(), Ok(&l), "{name}");
        let (width, height) = (int(&f["width"]), int(&f["height"]));
        let got = arrange(&l, width, height, &Pretend);
        let mut kinds = Vec::new();
        types(&f["layout"]["parts"], &mut kinds);
        assert_eq!(
            (got.spots.len(), l.part_count()),
            (kinds.len(), kinds.len()),
            "{name}"
        );
        let spots: Vec<Value> = got
            .spots
            .iter()
            .zip(&kinds)
            .map(|(s, kind)| {
                json!({"type": kind, "x": s.x, "y": s.y, "w": s.w, "h": s.h,
                    "size": s.font.map_or(0, |f| f.size), "strong": s.font.is_some_and(|f| f.strong),
                    "lines": s.lines})
            })
            .collect();
        let wanted = f["spots"].as_array().unwrap();
        for (i, (got, want)) in spots.iter().zip(wanted).enumerate() {
            assert_eq!(got, want, "{name}: spot {i}");
        }
        assert_eq!(spots.len(), wanted.len(), "{name}");
        assert_eq!(
            (got.height, got.scrolls),
            (int(&f["laid_height"]), f["scrolls"].as_bool().unwrap()),
            "{name}"
        );

        // What is drawn is those same places.
        let laid = place(&l, width, height, &Pretend);
        assert_eq!((laid.height, laid.scrolls), (got.height, got.scrolls), "{name}");
        let mut drawn = laid.placed.into_iter();
        for (s, kind) in got.spots.iter().zip(&kinds) {
            match kind.as_str() {
                "bar" => assert!(
                    matches!(drawn.next(), Some(Placed::Bar { x, y, w, h, .. }) if (x, y, w, h) == (s.x, s.y, s.w, s.h)),
                    "{name}"
                ),
                "box" => assert_eq!(
                    drawn.next(),
                    Some(Placed::Frame {
                        x: s.x,
                        y: s.y,
                        w: s.w,
                        h: s.h
                    }),
                    "{name}"
                ),
                "row" | "column" => {}
                _ => {
                    for (i, words) in s.lines.iter().enumerate() {
                        let Some(Placed::Words {
                            x, y, w, font, line, ..
                        }) = drawn.next()
                        else {
                            panic!("{name}: a line is missing");
                        };
                        assert_eq!((x, w, Some(font), &line), (s.x, s.w, s.font, words), "{name}");
                        assert_eq!(y, s.y + i as i32 * Pretend.line(font), "{name}");
                    }
                }
            }
        }
        assert_eq!(drawn.next(), None, "{name}");
    }
}

#[test]
fn each_layout_limit_holds_at_its_edge() {
    for (file, f) in files("limits") {
        for case in f["cases"].as_array().unwrap() {
            let name = format!("{file}: {}", case["name"]);
            let display = match read(&case["data"]) {
                Ok(_) => "ok",
                Err(LayoutProblem::Bad(_)) => "bad_data",
                Err(LayoutProblem::UnknownPart(_)) => "unknown_kind",
            };
            assert_eq!(display, case["display"], "{name}");
            let hub = match read_strict(&case["data"]) {
                Ok(_) => "ok",
                Err(_) => "refused",
            };
            assert_eq!(hub, case["hub"], "{name}");
        }
    }
}

fn page(data: Value) -> Page {
    Page {
        id: "a".into(),
        title: "T".into(),
        kind: "layout".into(),
        data_quality: DataQuality::Manual,
        updated_at: Some(Timestamp::parse("2026-11-10T20:00:00Z").unwrap()),
        stale_after_seconds: 1800,
        note: None,
        data: Some(data),
    }
}

/// The hub's schema and its code say the same of every limit case, but for what a schema can't say.
#[test]
fn the_schema_and_the_code_agree_on_layouts() {
    let schema: Value = serde_json::from_slice(
        &std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol/v1/snapshot.schema.json"))
            .unwrap(),
    )
    .unwrap();
    let schema = jsonschema::validator_for(&schema).unwrap();
    let valid = |data: &Value| {
        schema.is_valid(&json!({"protocol_version": 1, "message_type": "dashboard.snapshot",
            "generated_at": "2026-11-10T20:00:00Z", "refresh_after_seconds": 300, "pages": [page(data.clone())]}))
    };
    for (name, f) in files("") {
        assert!(valid(&f["layout"]), "{name}");
        // What a hub writes from a layout it has read is the same layout.
        let l = read_strict(&f["layout"]).unwrap();
        let (kind, data) = PageContent::from(l.clone()).into_wire();
        assert_eq!(kind, "layout");
        assert!(valid(&data), "{name}");
        assert_eq!(read_strict(&data), Ok(l), "{name}");
    }
    // Counting every part, how deep they go, and Unicode NFC.
    let cant_say = [
        "33 with the containers counted",
        "4 columns",
        "row, column, box, column",
        "4 deep in a later part",
        "a row in a column in a row",
        "a box in a box",
        "a box in a row in a box",
        "not NFC",
    ];
    for (file, f) in files("limits") {
        for case in f["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let wanted = case["hub"] == "ok" || cant_say.contains(&name);
            assert_eq!(valid(&case["data"]), wanted, "{file}: {name}");
        }
    }
}

/// An unknown part is the card that says an update may help. A hub is told which part it is.
#[test]
fn an_unknown_part_is_the_card_with_the_update_hint() {
    let p = page(json!({"parts": [{"type": "text", "text": "a"}, {"type": "gauge"}]}));
    assert_eq!(p.content(), Err(CantShow::UnknownKind));
    let Err(CantShow::BadData(why)) = p.check() else {
        panic!("a hub must not send it")
    };
    assert!(why.contains("parts[1]") && why.contains("gauge"), "{why}");
    let p = page(json!({"parts": [{"type": "bar", "percent": 101}]}));
    assert!(matches!(p.content(), Err(CantShow::BadData(_))));
}

#[test]
fn a_refusal_says_where_and_what_is_wanted() {
    for (data, wanted) in [
        (
            json!({"parts": [{"type": "text", "text": "a", "color": "good"}]}),
            r#"parts[0]: unknown field "color"; did you mean colour?"#,
        ),
        (
            json!({"parts": [{"type": "row", "parts": [{"type": "bar", "percent": 101}]}]}),
            "parts[0].parts[0].percent: a bar needs a number from 0 to 100, or null",
        ),
        (
            json!({"parts": [{"type": "text", "text": "a", "colour": "red"}]}),
            "parts[0].colour: use text, quiet, good, warning or bad",
        ),
        (
            json!({"parts": [{"type": "text", "text": "a", "width": 1}]}),
            "parts[0].width: only a part directly in a row has a width",
        ),
        (json!({"parts": []}), "parts: must have at least one part"),
        (json!([]), "data: must be an object"),
    ] {
        assert_eq!(read_strict(&data).unwrap_err().to_string(), wanted);
    }
}

/// The app and the hub check a design's words with the same rule as a page's.
#[test]
fn each_hidden_character_is_refused_in_a_design() {
    let hidden = ('\u{0}'..='\u{1f}')
        .chain('\u{7f}'..='\u{9f}')
        .chain('\u{200b}'..='\u{200f}')
        .chain('\u{202a}'..='\u{202e}')
        .chain('\u{2060}'..='\u{2064}')
        .chain('\u{2066}'..='\u{2069}')
        .chain(['\u{feff}', '\u{fff9}', '\u{fffa}', '\u{fffb}']);
    for c in hidden {
        for part in [
            json!({"type": "text", "text": format!("a{c}b")}),
            json!({"type": "number", "value": 1, "prefix": format!("a{c}b")}),
            json!({"type": "number", "value": 1, "unit": format!("a{c}b")}),
        ] {
            let data = json!({ "parts": [part] });
            assert!(matches!(read(&data), Err(LayoutProblem::Bad(_))), "{c:?}");
            assert!(read_strict(&data).is_err(), "{c:?}");
        }
    }
}

#[test]
fn dashes_are_grey_and_bars_fill_in_thousandths() {
    let l = read(&json!({"parts": [
        {"type": "text", "text": null, "colour": "good"},
        {"type": "number", "value": null, "colour": "bad", "align": "right"},
        {"type": "bar", "percent": null, "colour": "warning"},
        {"type": "bar", "percent": 0},
        {"type": "bar", "percent": 93.26, "colour": "warning"},
        {"type": "bar", "percent": 100}]}))
    .unwrap();
    let mut fills = Vec::new();
    for p in place(&l, 336, 293, &Pretend).placed {
        match p {
            Placed::Words { colour, line, .. } => assert_eq!((colour, line.as_str()), (Colour::Quiet, DASH)),
            Placed::Bar { thousandths, .. } => fills.push(thousandths),
            Placed::Frame { .. } => unreachable!(),
        }
    }
    assert_eq!(fills, [None, Some(0), Some(933), Some(1000)]);
}

/// With the longest id, title and note, the largest `data` a hub allows still fits in a page.
#[test]
fn the_largest_layout_fits_a_page_with_the_longest_title_and_note() {
    let mut p = page(json!({ "pad": "" }));
    p.id = "p".repeat(MAX_ID_LEN);
    p.title = "😀".repeat(MAX_TITLE_LEN);
    p.note = Some("😀".repeat(MAX_NOTE_LEN));
    p.data_quality = DataQuality::ProviderReported;
    p.stale_after_seconds = *STALE_AFTER_RANGE.end();
    p.data = Some(json!({ "pad": "x".repeat(MAX_LAYOUT_BYTES - r#"{"pad":""}"#.len()) }));
    assert!(p.size() <= MAX_PAGE_BYTES, "{} bytes", p.size());
}

/// A small generator of made-up numbers, the same every time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }

    fn pick(&mut self, from: &[Value]) -> Value {
        from[self.roll(from.len() as u64) as usize].clone()
    }

    fn words(&mut self, most: u64) -> Value {
        let letters: Vec<char> = "ab c-d.e m–w°😀)]} ".chars().collect();
        let n = self.roll(most) + 1;
        let s: String = (0..n)
            .map(|_| letters[self.roll(letters.len() as u64) as usize])
            .collect();
        json!(format!("a{}", s.trim_end()))
    }

    /// Mostly a good part, and now and then a bad one.
    fn part(&mut self, depth: u64) -> Value {
        let mut p = match self.roll(if depth > 4 { 3 } else { 7 }) {
            0 => {
                let most = if self.roll(4) == 0 { 279 } else { 20 };
                json!({"type": "text", "text": self.words(most)})
            }
            1 => {
                json!({"type": "number", "value": self.pick(&[json!(0), json!(-1e15), json!(12.5), json!(null), json!(1e15)]),
                "decimals": self.roll(4), "size": self.pick(&[json!(88), json!("large"), json!(48), json!("small")])})
            }
            2 => json!({"type": "bar", "percent": self.roll(101), "thin": self.roll(2) == 0}),
            k => {
                let n = self.roll(5) + u64::from(self.roll(20) > 0);
                let parts: Vec<Value> = (0..n).map(|_| self.part(depth + 1)).collect();
                let kind = ["box", "row", "column", "column"][k as usize - 3];
                json!({"type": kind, "parts": parts, "gap": self.roll(33)})
            }
        };
        if self.roll(2) == 0 {
            p["width"] = self.pick(&[json!(1), json!(12), json!("fit"), json!(3)]);
        }
        if self.roll(150) == 0 {
            p["type"] = self.pick(&[json!("gauge"), json!(1), json!(null)]);
        }
        p
    }
}

/// Random layouts, good and bad, in spaces of every size: reading never crashes, and placing always
/// ends, with every part inside the page's width.
#[test]
fn placing_always_ends() {
    let mut dice = Dice(0x5eed_1234_abcd_0001);
    let mut good = 0;
    for _ in 0..1500 {
        let parts: Vec<Value> = (0..dice.roll(6) + 1).map(|_| dice.part(0)).collect();
        let data = json!({ "parts": parts, "gap": dice.roll(33) });
        let Ok(l) = read(&data) else { continue };
        good += 1;
        for (width, height) in [(336, 293), (336, 0), (60, 293), (1, 1), (0, 0), (-5, -5)] {
            let a = arrange(&l, width, height, &Pretend);
            let room = if a.scrolls { width - SCROLL_ROOM } else { width }.max(0);
            assert_eq!(a.spots.len(), l.part_count());
            for s in &a.spots {
                assert!(s.x >= 0 && s.y >= 0 && s.w >= 0 && s.h > 0, "{s:?} of {data}");
                assert!(s.x + s.w <= room, "{s:?} past {room} of {data}");
                assert!(s.y + s.h <= a.height, "{s:?} below {} of {data}", a.height);
            }
            assert_eq!(place(&l, width, height, &Pretend).height, a.height);
        }
    }
    assert!(good > 200, "only {good} of the random layouts were good");
}

/// Every letter but the spaces at line ends is drawn, once, in order.
#[test]
fn wrapping_never_loses_a_letter() {
    let mut dice = Dice(77);
    for _ in 0..2000 {
        let words = dice.words(60);
        let l = read(&json!({"parts": [{"type": "text", "text": words}]})).unwrap();
        let width = dice.roll(200) as i32;
        let a = arrange(&l, width, 10_000, &Pretend);
        let s = &a.spots[0];
        let solid = |s: &str| s.replace(' ', "");
        assert_eq!(solid(&s.lines.concat()), solid(words.as_str().unwrap()));
        for line in &s.lines {
            assert!(
                !line.is_empty() && !line.ends_with(' ') && !line.starts_with(' '),
                "{:?}",
                s.lines
            );
            let fits = Pretend.width(line, s.font.unwrap()) <= width;
            assert!(fits || line.chars().count() == 1, "{line:?} in {width}");
        }
    }
}

/// Cut short or damaged anywhere, a layout's JSON is refused or read, and never crashes.
#[test]
fn cut_short_and_damaged_layouts_never_crash() {
    for (_, f) in files("") {
        let text = f["layout"].to_string();
        let mut dice = Dice(9);
        for at in (0..text.len()).filter(|i| text.is_char_boundary(*i)) {
            assert!(serde_json::from_str::<Value>(&text[..at]).is_err());
            let mut bytes = text.clone().into_bytes();
            bytes[at] = b"0{}[]\",:a-"[dice.roll(10) as usize];
            if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                if let Ok(l) = read(&v) {
                    place(&l, 336, 293, &Pretend);
                }
            }
        }
    }
    // Deeper than any limit, and only refused.
    let mut deep = json!({"type": "text", "text": "a"});
    for _ in 0..100 {
        deep = json!({"type": "column", "parts": [deep]});
    }
    assert!(matches!(
        read(&json!({ "parts": [deep] })),
        Err(LayoutProblem::Bad(_))
    ));
}
