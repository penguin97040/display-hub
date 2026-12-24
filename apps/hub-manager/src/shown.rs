//! What a page holds, in words and figures for the manager to draw, without any GPUI.
//!
//! A screen reader is told a page's content from this: bars for a meter, the
//! number for a big number, the words for text, and the lines of a list. A custom kind is drawn by its
//! display's own design, so the manager only says so.

use hub_core::api::PageView;
use hub_core::freshness::short_duration;
use hub_core::Source;
use hub_protocol::layout::{self, Layout, Part};
use hub_protocol::shapes::{
    classify_kind, KindClass, KIND_BIG_NUMBER, KIND_LAYOUT, KIND_LIST, KIND_METER, KIND_TEXT,
};
use hub_protocol::{BigNumber, List, Meter, PageContent, TextBlock, Timestamp};
use serde_json::Value;

/// What the manager says for a page it can't draw itself.
pub const CUSTOM_CARD: &str = "This page is drawn by its display's own design.";

/// One bar of a meter.
#[derive(Clone, Debug, PartialEq)]
pub struct MetricRow {
    pub label: String,
    pub used_percent: Option<f64>,
    pub resets: String,
}

/// One line of a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListLine {
    pub text: String,
    pub detail: Option<String>,
}

/// A page's content, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    /// Nothing stored yet.
    Empty,
    Meter(Vec<MetricRow>),
    BigNumber {
        /// The number with its unit, or a dash when it isn't known.
        value: String,
        caption: Option<String>,
    },
    Text(String),
    List(Vec<ListLine>),
    /// A custom kind: only the display's own design knows how to draw it.
    Custom,
    /// Stored content that doesn't read as its kind.
    Unreadable,
}

impl Shown {
    /// Content already read as its kind. `now` is the hub's clock, for how long until a meter resets.
    pub fn from_content(content: &PageContent, now: Option<Timestamp>) -> Shown {
        match content {
            PageContent::Meter(m) => Shown::meter(m, now),
            PageContent::BigNumber(b) => Shown::BigNumber {
                value: big_number_text(b),
                caption: b.caption.clone(),
            },
            PageContent::Text(t) => Shown::Text(t.text.clone()),
            PageContent::List(l) => Shown::list(l),
            PageContent::Layout(l) => Shown::layout(l),
            PageContent::Custom { .. } => Shown::Custom,
        }
    }

    /// What a page on the hub holds. A Custom layout page's figures are filled into its design first, as the
    /// hub does.
    pub fn of_page(p: &PageView, now: Option<Timestamp>) -> Shown {
        let data = p.content.as_ref().and_then(|c| c.data.as_ref());
        let (Some(design), Some(figures)) = (&p.design, data.filter(|d| !d.is_null())) else {
            return Shown::of_data(&p.kind, data, now);
        };
        let filled = hub_core::layout::check_design(design).and_then(|d| hub_core::layout::fill(&d, figures));
        filled.map_or(Shown::Unreadable, |f| Shown::of_data(&p.kind, Some(&f.data), now))
    }

    /// Stored `data` of a page of this kind. Read leniently, as a display does: nothing here checks
    /// the data, because the hub already did.
    pub fn of_data(kind: &str, data: Option<&Value>, now: Option<Timestamp>) -> Shown {
        let Some(data) = data.filter(|d| !d.is_null()) else {
            return Shown::Empty;
        };
        match classify_kind(kind) {
            KindClass::Custom | KindClass::Invalid => Shown::Custom,
            KindClass::Shape => {
                let read = |kind: &str| -> Option<PageContent> {
                    let v = data.clone();
                    Some(match kind {
                        KIND_METER => PageContent::Meter(serde_json::from_value::<Meter>(v).ok()?),
                        KIND_BIG_NUMBER => {
                            PageContent::BigNumber(serde_json::from_value::<BigNumber>(v).ok()?)
                        }
                        KIND_TEXT => PageContent::Text(serde_json::from_value::<TextBlock>(v).ok()?),
                        KIND_LIST => PageContent::List(serde_json::from_value::<List>(v).ok()?),
                        KIND_LAYOUT => PageContent::Layout(hub_protocol::layout::read(data).ok()?),
                        _ => return None,
                    })
                };
                read(kind).map_or(Shown::Unreadable, |c| Shown::from_content(&c, now))
            }
        }
    }

    /// The content in one line, for a screen reader, which can't read the picture of it.
    pub fn words(&self) -> String {
        match self {
            Shown::Empty => "Nothing on it yet".into(),
            Shown::Meter(bars) => bars
                .iter()
                .map(|b| match b.used_percent {
                    Some(p) => format!("{} {}%", b.label, p.round()),
                    None => format!("{} unknown", b.label),
                })
                .collect::<Vec<_>>()
                .join(", "),
            Shown::BigNumber { value, caption } => match caption {
                Some(c) => format!("{value}, {c}"),
                None => value.clone(),
            },
            Shown::Text(t) => t.clone(),
            Shown::List(lines) => lines
                .iter()
                .map(|l| match &l.detail {
                    Some(d) => format!("{}, {d}", l.text),
                    None => l.text.clone(),
                })
                .collect::<Vec<_>>()
                .join("; "),
            Shown::Custom => CUSTOM_CARD.trim_end_matches('.').into(),
            Shown::Unreadable => "What it holds can't be read".into(),
        }
    }

    /// The words of a Custom layout, part by part in the order they are drawn.
    fn layout(l: &Layout) -> Shown {
        let mut words = Vec::new();
        layout_words(&l.parts, &mut words);
        Shown::Text(words.join(", "))
    }

    fn meter(m: &Meter, now: Option<Timestamp>) -> Shown {
        if m.items.is_empty() {
            return Shown::Empty;
        }
        Shown::Meter(
            m.items
                .iter()
                .map(|it| MetricRow {
                    label: it.label.clone(),
                    used_percent: it.percent,
                    resets: resets_text(it.resets_at, now),
                })
                .collect(),
        )
    }

    fn list(l: &List) -> Shown {
        if l.items.is_empty() {
            return Shown::Empty;
        }
        Shown::List(
            l.items
                .iter()
                .map(|it| ListLine {
                    text: it.text.clone(),
                    detail: it.detail.clone(),
                })
                .collect(),
        )
    }
}

fn layout_words(parts: &[Part], out: &mut Vec<String>) {
    for part in parts {
        match part {
            Part::Text(t) => out.push(t.text.clone().unwrap_or_else(|| "–".into())),
            Part::Number(n) => out.push(layout::number_words(n)),
            Part::Bar(b) => out.extend(b.percent.map(|p| format!("bar at {}%", p.round()))),
            Part::Box(b) => layout_words(&b.parts, out),
            Part::Row(r) => layout_words(&r.parts, out),
            Part::Column(c) => layout_words(&c.parts, out),
        }
    }
}

/// "Resets in 3 h 20 min", "Reset due", or nothing when it isn't known.
pub fn resets_text(at: Option<Timestamp>, now: Option<Timestamp>) -> String {
    match (at, now) {
        (Some(at), Some(now)) => {
            let left = now.seconds_until(at);
            if left <= 0 {
                "Reset due".into()
            } else {
                format!("Resets in {}", short_duration(left))
            }
        }
        _ => String::new(),
    }
}

/// A big number as a display writes it: its decimal places, then its unit. A dash when unknown,
/// never 0.
pub fn big_number_text(b: &BigNumber) -> String {
    let Some(v) = b.value else {
        return "–".into();
    };
    let places = usize::from(b.decimals.unwrap_or(0).min(3));
    let number = format!("{v:.places$}");
    match b.unit.as_deref().filter(|u| !u.is_empty()) {
        Some(u) => format!("{number} {u}"),
        None => number,
    }
}

/// A page's kind in plain words.
pub fn kind_label(kind: &str) -> String {
    match kind {
        KIND_METER => "Meter".into(),
        KIND_BIG_NUMBER => "Big number".into(),
        KIND_TEXT => "Short text".into(),
        KIND_LIST => "List".into(),
        KIND_LAYOUT => "Custom layout".into(),
        // Its code is for its maker: shown apart from this, where it is shown at all.
        _ => "Own design".into(),
    }
}

/// Where a page's content comes from, in plain words.
pub fn origin_text(source: Source, feed: Option<&str>) -> String {
    match (source, feed) {
        (Source::Manual, _) => "Typed in".into(),
        (Source::Demo, _) => "Sample data".into(),
        (Source::Helper, Some(feed)) => format!("Filled by a helper (feed {feed})"),
        (Source::Helper, None) => "Filled by a helper".into(),
        (Source::None, _) => "Nothing yet".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn kinds_read_in_plain_words() {
        assert_eq!(kind_label("meter"), "Meter");
        assert_eq!(kind_label("big_number"), "Big number");
        assert_eq!(kind_label("text"), "Short text");
        assert_eq!(kind_label("list"), "List");
        assert_eq!(kind_label("layout"), "Custom layout");
        assert_eq!(kind_label("nearby-flights/1"), "Own design");
    }

    #[test]
    fn content_reads_out_in_one_line() {
        let read = |kind, data| Shown::of_data(kind, Some(&data), None).words();
        let bars = json!({"items":[{"id":"a","label":"Tank","percent":null},{"id":"b","label":"Bath","percent":42.5}]});
        assert_eq!(read("meter", bars), "Tank unknown, Bath 43%");
        let number = json!({"value": 40.8, "decimals": 1, "unit": "°C", "caption": "CPU"});
        assert_eq!(read("big_number", number), "40.8 °C, CPU");
        let list = json!({"items":[{"text":"Bins","detail":"Tuesday"},{"text":"Milk"}]});
        assert_eq!(read("list", list), "Bins, Tuesday; Milk");
        assert_eq!(Shown::Empty.words(), "Nothing on it yet");
    }

    #[test]
    fn origins_say_where_the_content_comes_from() {
        assert_eq!(origin_text(Source::Manual, None), "Typed in");
        assert_eq!(origin_text(Source::Demo, Some("x")), "Sample data");
        assert_eq!(
            origin_text(Source::Helper, Some("pi-status")),
            "Filled by a helper (feed pi-status)"
        );
    }

    #[test]
    fn each_shape_reads_back_and_unknown_stays_unknown() {
        let meter = json!({"items":[{"id":"a","label":"Tank","percent":null},{"id":"b","label":"Bath","percent":42.5}]});
        let Shown::Meter(rows) = Shown::of_data("meter", Some(&meter), None) else {
            panic!("meter")
        };
        assert_eq!(rows[0].used_percent, None, "unknown is not zero");
        assert_eq!(rows[1].used_percent, Some(42.5));

        let big = json!({"value": 21.456, "decimals": 1, "unit": "°C"});
        assert_eq!(
            Shown::of_data("big_number", Some(&big), None),
            Shown::BigNumber {
                value: "21.5 °C".into(),
                caption: None
            }
        );
        let unknown = json!({"value": null});
        assert_eq!(
            Shown::of_data("big_number", Some(&unknown), None),
            Shown::BigNumber {
                value: "–".into(),
                caption: None
            }
        );
        assert_eq!(
            Shown::of_data("text", Some(&json!({"text": "Back at 3"})), None),
            Shown::Text("Back at 3".into())
        );
        let list = json!({"items":[{"text":"Bins","detail":"Tuesday"},{"text":"Post"}]});
        let Shown::List(lines) = Shown::of_data("list", Some(&list), None) else {
            panic!("list")
        };
        assert_eq!(lines[0].detail.as_deref(), Some("Tuesday"));
        assert_eq!(lines[1].detail, None);

        assert_eq!(Shown::of_data("meter", None, None), Shown::Empty);
        assert_eq!(
            Shown::of_data("meter", Some(&json!({"items": []})), None),
            Shown::Empty
        );
        assert_eq!(
            Shown::of_data("text", Some(&json!({"nope": 1})), None),
            Shown::Unreadable
        );
        assert_eq!(
            Shown::of_data("nearby-flights/1", Some(&json!({"x": 1})), None),
            Shown::Custom
        );
    }

    #[test]
    fn a_layouts_words_are_read_in_order_with_its_figures() {
        let mut p = crate::model::tests::layout_page(serde_json::json!({ "parts": [
            { "type": "text", "text": "Tank {name}" },
            { "type": "row", "parts": [
                { "type": "number", "value": "{level}", "unit": "%" },
                { "type": "bar", "percent": "{level}" },
            ]},
        ]}));
        assert_eq!(Shown::of_page(&p, None), Shown::Empty);
        p.content.as_mut().unwrap().data = Some(serde_json::json!({ "name": "A", "level": 42 }));
        let Shown::Text(words) = Shown::of_page(&p, None) else {
            panic!("{:?}", Shown::of_page(&p, None))
        };
        assert!(
            words.starts_with("Tank A, 42") && words.ends_with("bar at 42%"),
            "{words}"
        );
    }
}
