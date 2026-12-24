//! The component sheet, with every part of the kit in every state, and the preview sheets, with
//! every kind of page in every state and size.

use gpui::{div, prelude::*, px, AnyView, App, Context, Div, Window};

use hub_protocol::shapes::KIND_LAYOUT;
use hub_protocol::{DataQuality, List, ListItem, Page, PageContent, Timestamp};
use serde_json::{json, Value};

use super::sample::{meter, now, number, page, pages, top_bar, words, DAY, HOUR, MINUTE};
use crate::field::Field;
use crate::kit::icon::Icon;
use crate::kit::preview::{preview, size_at, Place, Screen, Showing, Status};
use crate::kit::tokens::*;
use crate::kit::{
    self, card, card_body, dot, heading, pill, progress, scroll_area, step_rail, step_strip, text,
    window_padding, Button, Kit, Menu, Notice, Pin, Segmented, TextField, Tick, Tone, View,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FieldId {
    Text,
    Focused,
    Empty,
    Wrong,
    Secret,
    Shown,
    Code,
}

struct Sheet {
    kit: Kit<Self>,
    fields: Vec<(FieldId, Field)>,
    two: usize,
    three: usize,
    ticked: bool,
    shown: Shown,
}

/// Which sheet it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Components,
    /// Each kind of page as a display draws it.
    Kinds,
    /// Pages at their limits.
    Full,
    /// What a page can say about itself, and the screens that aren't pages.
    States,
    Sizes,
    /// The three examples of a Custom layout page.
    Layout,
    /// What a Custom layout page does at its edges.
    LayoutStates,
    /// The screen a display shows while it installs an update.
    Updating,
}

pub fn view(shown: Shown, cx: &mut App) -> AnyView {
    cx.new(|cx| Sheet::new(shown, cx)).into()
}

impl View for Sheet {
    type Field = FieldId;

    fn kit(&mut self) -> &mut Kit<Self> {
        &mut self.kit
    }

    fn field_mut(&mut self, id: FieldId) -> Option<&mut Field> {
        self.fields.iter_mut().find(|(f, _)| *f == id).map(|(_, f)| f)
    }
}

/// The states a control is drawn in, and the end of its id in each.
const STATES: [(&str, Option<Pin>); 5] = [
    ("Rest", None),
    ("Hover", Some(Pin::Hovered)),
    ("Pressed", Some(Pin::Pressed)),
    ("Focus", Some(Pin::Focused)),
    ("Off", None),
];

type Make = fn(String, &'static str) -> Button<Sheet>;

const BUTTONS: &[(&str, Make)] = &[
    ("Main", |id, s| Button::main(id, s)),
    ("Main, icon", |id, s| Button::main(id, s).icon(Icon::Plus)),
    ("Secondary", |id, s| Button::secondary(id, s)),
    ("Link", |id, s| Button::link(id, s)),
    ("Danger", |id, s| Button::danger(id, s)),
    ("Danger, final", |id, s| Button::danger_final(id, s)),
    ("Small", |id, s| Button::secondary(id, s).small().icon(Icon::Copy)),
    ("Icon only", |id, s| Button::icon_only(id, Icon::More, s)),
    ("Pager", |id, s| Button::pager(id, Icon::Next, s)),
];

impl Render for Sheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        kit::screen(self, None, window, cx, |this, window, cx| {
            let bar = top_bar(1, true, true).draw(this, window, cx);
            let (title, note) = match this.shown {
                Shown::Components => ("Components", "Every part in every state"),
                Shown::Kinds => (
                    "Previews",
                    "Each kind of page, as Display firmware 0.1.1 draws it",
                ),
                Shown::Full => ("Previews, full pages", "Pages at their limits"),
                Shown::States => ("Previews, states", "What a display says about a page"),
                Shown::Sizes => ("Previews, sizes", "The same pages at every size"),
                Shown::Layout => ("Previews, Custom layout", "As Display firmware 0.2.0 draws it"),
                Shown::LayoutStates => (
                    "Previews, Custom layout states",
                    "Custom layout pages at their edges",
                ),
                Shown::Updating => (
                    "Previews, updating",
                    "While Display firmware 0.2.0 installs an update",
                ),
            };
            let head = kit::screen_head(title, note, window);
            let cards = match this.shown {
                Shown::Components => vec![
                    this.buttons(window, cx),
                    this.text_fields(window, cx),
                    this.choices(window, cx),
                    this.states(),
                    this.words(),
                    rail(),
                ],
                Shown::Kinds => vec![at_card_size(kinds(), window)],
                Shown::Full => vec![at_card_size(full_pages(), window)],
                Shown::States => vec![at_card_size(states(), window)],
                Shown::Sizes => sizes(window),
                Shown::Layout => layout_sizes(window),
                Shown::LayoutStates => vec![at_card_size(layout_states(), window)],
                Shown::Updating => updating(window),
            };
            let content = div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(SPACE_GAP))
                .px(px(window_padding(window)))
                .pb(px(SPACE_WINDOW))
                .children(cards);
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(bar)
                .child(head)
                .child(scroll_area(this, "sheet", content, cx).flex_1())
                .into_any_element()
        })
    }
}

fn titled(title: &'static str) -> Div {
    card_body().gap(px(12.0)).child(heading(title, None).mb_0())
}

fn row() -> Div {
    div().flex().flex_wrap().items_center().gap(px(12.0))
}

impl Sheet {
    fn new(shown: Shown, cx: &mut Context<Self>) -> Self {
        let mut kit = Kit::new(cx);
        for (state, pin) in STATES {
            if let Some(pin) = pin {
                for (kind, _) in BUTTONS {
                    kit.pin(format!("{kind}-{state}"), pin);
                }
                for on in [true, false] {
                    kit.pin(format!("tick-{state}-{on}"), pin);
                }
            }
        }
        kit.pin(kit::field_key::<Self>(FieldId::Focused), Pin::Focused);
        kit.pin("three-1", Pin::Hovered);
        kit.pin("three-2", Pin::Focused);
        let text = |s: &str| {
            let mut f = Field::new(200);
            f.set(s);
            f
        };
        let secret = |shown: bool| {
            let mut f = Field::secret(63);
            f.set("notarealpassword");
            f.revealed = shown;
            f
        };
        let mut focused = text("Selected words");
        focused.select_word(0);
        Self {
            kit,
            fields: vec![
                (FieldId::Text, text("Bedroom")),
                (FieldId::Focused, focused),
                (FieldId::Empty, text("")),
                (FieldId::Wrong, text("192.168.1")),
                (FieldId::Secret, secret(false)),
                (FieldId::Shown, secret(true)),
                (FieldId::Code, text("dh1.not-a-real-code")),
            ],
            two: 0,
            three: 0,
            ticked: true,
            shown,
        }
    }

    fn buttons(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut body = titled("Buttons");
        for (kind, make) in BUTTONS {
            let mut line = div()
                .flex()
                .items_center()
                .child(text::meta(*kind).flex_none().w(px(84.0)));
            for (state, _) in STATES {
                let button = make(format!("{kind}-{state}"), state)
                    .enabled(state != "Off")
                    .draw(self, window, cx);
                line = line.child(div().flex().flex_none().w(px(110.0)).child(button));
            }
            body = body.child(line);
        }
        card().flex_none().w(px(680.0)).child(body)
    }

    fn text_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let fields = [
            TextField::new(FieldId::Text, "Display name").hint("Up to 64 characters."),
            TextField::new(FieldId::Focused, "With focus and a selection"),
            TextField::new(FieldId::Empty, "Unit (optional)").placeholder("°C, kW, days"),
            TextField::new(FieldId::Wrong, "Hub address").error(Some("That isn't a complete address.")),
            TextField::new(FieldId::Secret, "Wi-Fi password"),
            TextField::new(FieldId::Shown, "Wi-Fi password, shown"),
            TextField::new(FieldId::Code, "Pairing code")
                .mono()
                .hint("It works once, within 10 minutes."),
        ];
        let mut body = titled("Text fields");
        for f in fields {
            body = body.child(f.draw(self, window, cx));
        }
        card().flex_none().w(px(320.0)).child(body)
    }

    fn choices(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut ticks = titled("Tick boxes and switches").child(
            Tick::new("tick-live", "Click to change", self.ticked)
                .on_toggle(|this: &mut Self, _, _| this.ticked = !this.ticked)
                .draw(self, window, cx),
        );
        for (state, _) in STATES {
            let mut pair = div().flex().gap(px(28.0));
            for on in [true, false] {
                let tick = Tick::new(format!("tick-{state}-{on}"), state, on)
                    .locked((state == "Off").then_some("Ten pages are ticked already"))
                    .draw(self, window, cx);
                pair = pair.child(tick.flex_1());
            }
            ticks = ticks.child(pair);
        }
        let two = Segmented::new(
            "two",
            "How you'll use the Pi",
            &["The Pi has a screen", "From this computer"],
            self.two,
        )
        .on_choose(|this: &mut Self, i, _, _| this.two = i)
        .draw(self, window, cx);
        let three = Segmented::new(
            "three",
            "Where the data comes from",
            &["Typed in", "A helper", "Sample data"],
            self.three,
        )
        .on_choose(|this: &mut Self, i, _, _| this.three = i)
        .draw(self, window, cx);
        let menu = Menu::new("sheet-more", "More")
            .item("Rename", |_, _, _| {})
            .rule()
            .danger("Remove…", |_, _, _| {})
            .draw(self, window, cx);
        card().flex_none().w(px(320.0)).child(
            ticks
                .child(two)
                .child(three)
                .child(row().child(text::small("A menu")).child(menu)),
        )
    }

    fn states(&mut self) -> Div {
        let tones = [
            (Tone::Good, "Up to date"),
            (Tone::Warn, "Update available"),
            (Tone::Bad, "Offline"),
            (Tone::Quiet, "Desk"),
        ];
        let icons = [
            Icon::Plus,
            Icon::Wifi,
            Icon::Gear,
            Icon::Previous,
            Icon::Next,
            Icon::Warning,
            Icon::More,
            Icon::Copy,
            Icon::Computer,
            Icon::Board,
            Icon::Display,
            Icon::Tick,
        ];
        card().flex_none().w(px(440.0)).child(
            titled("States")
                .child(row().children(tones.map(|(t, _)| dot(t))))
                .child(row().children(tones.map(|(t, words)| pill(t, words))))
                .child(
                    Notice::warning(
                        "Don't unplug Kitchen or turn it off.",
                        "It restarts by itself when it's done.",
                    )
                    .draw("n1"),
                )
                .child(
                    Notice::new(
                        Tone::Bad,
                        "Can't reach the hub.",
                        "Check the Raspberry Pi is switched on.",
                    )
                    .draw("n2"),
                )
                .child(Notice::new(Tone::Good, "Display found.", "On port COM7.").draw("n3"))
                .child(progress("p0", "Nothing yet", 0.0))
                .child(progress("p1", "Just started", 0.01))
                .child(progress("p2", "Under way", 0.46))
                .child(progress("p3", "Finished", 1.0))
                .children((0..3).map(|i| step_strip(3, i)))
                .child(row().children(icons.map(|i| i.draw(c(TEXT_MUTED))))),
        )
    }

    fn words(&mut self) -> Div {
        card().flex_none().w(px(320.0)).child(
            titled("Text")
                .child(text::setup_title("Setup title, 24"))
                .child(text::dialog_title("Dialog title, 18"))
                .child(text::title("Card title, 16"))
                .child(text::body("Body, 14"))
                .child(text::muted("Secondary body, 14"))
                .child(text::small("Small, 13"))
                .child(text::meta("Hints and times, 12")),
        )
    }
}

fn rail() -> Div {
    const STEPS: [&str; 4] = [
        "What you need",
        "Install the hub",
        "Connect this app",
        "Add a display",
    ];
    card()
        .flex_none()
        .w(px(320.0))
        .child(titled("Setup steps").child(step_rail("rail", &STEPS, 1)))
}

/// A screen with what it shows.
type Example = (&'static str, Screen);

fn showing(page: Page) -> Showing {
    Showing {
        page,
        now: Some(now()),
        place: Some(Place { page: 1, of: 4 }),
        status: None,
    }
}

fn plain(page: Page) -> Screen {
    Screen::Page(showing(page))
}

/// The same page with something changed.
fn with(page: Page, change: impl FnOnce(&mut Showing)) -> Screen {
    let mut s = showing(page);
    change(&mut s);
    Screen::Page(s)
}

fn list(lines: &[(&str, &str)]) -> List {
    List {
        items: lines
            .iter()
            .map(|(text, detail)| ListItem {
                text: text.to_string(),
                detail: (!detail.is_empty()).then(|| detail.to_string()),
            })
            .collect(),
    }
}

fn bins() -> Page {
    page(
        "This week",
        DataQuality::Manual,
        2 * HOUR,
        list(&[
            ("Rubbish", "Tue"),
            ("Recycling", "Thu"),
            ("Swimming", "Fri 4 pm"),
            ("Call the plumber", ""),
        ]),
    )
}

fn kinds() -> Vec<Example> {
    let mut five = pages();
    let weather = five.remove(4);
    let mut five = five.into_iter().map(plain);
    let mut next = || five.next().expect("four pages");
    vec![
        ("Meter", next()),
        ("Big number, with a unit", next()),
        ("Big number", next()),
        ("Short text", next()),
        ("List", plain(bins())),
        ("A custom kind", plain(weather)),
        (
            "Meter, with a note",
            with(
                page(
                    "Water tank",
                    DataQuality::Estimated,
                    5 * MINUTE,
                    meter(&[("Rain water", Some(62.5), None)]),
                ),
                |s| s.page.note = Some("Worked out from the last fill.".into()),
            ),
        ),
        (
            "During an update",
            with(pages().remove(0), |s| s.status = Some(Status::updating())),
        ),
    ]
}

fn full_pages() -> Vec<Example> {
    use DataQuality::{Demo, Manual, ProviderReported};
    let six = |resets: bool| {
        let at = |s: i64| resets.then_some(s);
        meter(&[
            ("Kitchen", Some(12.0), at(20 * MINUTE)),
            ("Lounge", Some(34.5), at(3 * HOUR)),
            ("Hot water", Some(90.0), at(5 * HOUR + 30 * MINUTE)),
            ("Heat pump", Some(100.0), at(30)),
            ("Garage", None, at(-5)),
            ("Workshop", Some(1.0), at(2 * DAY + 4 * HOUR)),
        ])
    };
    let middling = "The monthly allowance resets on the first, so plan big jobs for after that. The build \
                    machine is off at weekends.";
    // Close to the 280 characters a page may have.
    let long = "The monthly allowance resets on the first, so plan big jobs for after that. If it runs out \
                before then, use the small model for searches and tidy-ups, and keep the large one for \
                reviews. The build machine is off at weekends. Ask before you start anything that takes \
                an hour.";
    let eight = [
        ("Milk", "2 L"),
        ("Bread", ""),
        ("Eggs", "12"),
        ("Coffee beans", "500 g"),
        ("Apples", "6"),
        ("Washing powder", ""),
        ("Cat food", "3 tins"),
        ("Batteries", "AA"),
    ];
    let wordy = [
        (
            "Take the car to the garage for its warrant",
            "before the end of the month",
        ),
        ("Book the ferry", "with the trailer"),
        ("Ring the school about the camp forms", "by Friday"),
        (
            "Order firewood before the price goes up again",
            "two cubic metres",
        ),
        ("Return the library books to the desk", "a week overdue"),
    ];
    vec![
        ("Six bars", plain(page("Power", Demo, MINUTE, six(false)))),
        (
            "Six bars with resets",
            plain(page("Power", Demo, MINUTE, six(true))),
        ),
        (
            "Six bars, a note and a status line: cut off",
            with(page("Power", Demo, MINUTE, six(true)), |s| {
                s.page.note = Some("Sample figures.".into());
                s.status = Some(Status::updating());
            }),
        ),
        (
            "Text of more than 100 characters",
            plain(page("Allowance", Manual, DAY, words(middling))),
        ),
        (
            "About the longest text",
            plain(page("Allowance", Manual, DAY, words(long))),
        ),
        ("Eight lines", plain(page("Shopping", Manual, HOUR, list(&eight)))),
        (
            "Lines and details that wrap: cut off",
            plain(page("To do", Manual, HOUR, list(&wordy))),
        ),
        (
            "A number that needs a smaller size",
            plain(page(
                "Tokens today",
                ProviderReported,
                MINUTE,
                number(Some(1_234_567.8), 1, "tokens", "Since midnight"),
            )),
        ),
        (
            "A number too long for any size",
            plain(page(
                "Energy used",
                Manual,
                MINUTE,
                number(Some(999_999_999.123), 3, "kilowatt", ""),
            )),
        ),
        (
            "A long title",
            plain(page(
                "Ngā mihi o te wā – the family calendar for July",
                Manual,
                MINUTE,
                number(Some(4.0), 0, "", "birthdays this month"),
            )),
        ),
    ]
}

fn states() -> Vec<Example> {
    use DataQuality::{Manual, ProviderReported};
    let usage = || pages().remove(0);
    let problem = |words: &str, tone| {
        Some(Status {
            words: words.to_string().into(),
            tone,
        })
    };
    let custom = PageContent::custom("nearby-flights/1", serde_json::json!({}));
    vec![
        ("Stale", with(usage(), |s| s.page.stale_after_seconds = 60)),
        (
            "Unknown share",
            plain(page(
                "Allowance",
                ProviderReported,
                MINUTE,
                meter(&[("Five-hour", None, None), ("Weekly", Some(0.0), Some(3 * DAY))]),
            )),
        ),
        (
            "Unknown number",
            plain(page(
                "Cost today",
                ProviderReported,
                MINUTE,
                number(None, 0, "NZ$", "Not reported yet"),
            )),
        ),
        (
            "Unavailable",
            plain(Page::unavailable(
                "u",
                "Claude usage",
                "meter",
                1800,
                Some("There is no supported source for this yet.".into()),
            )),
        ),
        ("After a restart", with(usage(), |s| s.now = None)),
        (
            "Nothing listed",
            plain(page("This week", Manual, HOUR, list(&[]))),
        ),
        (
            "Unknown kind",
            plain(page("Flights", ProviderReported, MINUTE, custom)),
        ),
        (
            "Content it can't read",
            with(usage(), |s| s.page.data = Some(serde_json::json!({ "items": 3 }))),
        ),
        ("No pages", Screen::NoPages(None)),
        (
            "Hub not reachable",
            with(usage(), |s| {
                s.now = s.now.map(|t: Timestamp| t.plus_seconds(40 * MINUTE));
                s.status = problem("Can't reach the hub", Tone::Warn);
            }),
        ),
        (
            "Wrong hub",
            with(usage(), |s| {
                s.status = problem("Something else is answering as the hub", Tone::Bad);
            }),
        ),
    ]
}

// Custom layout pages. The three examples of the design: weather, home power and home server. Filled
// in, they are the shared sizing files that the preview and the display are held to.

/// The `data` of a shared sizing file's page, as a display gets it.
fn sizing(file: &str) -> Value {
    let mut all: Value = serde_json::from_str(file).expect("a sizing file");
    all["layout"].take()
}

pub(super) fn weather_filled() -> Value {
    sizing(include_str!("../../../../protocol/v1/layout/weather.json"))
}

pub(super) fn power_filled() -> Value {
    sizing(include_str!("../../../../protocol/v1/layout/home-power.json"))
}

pub(super) fn server_filled() -> Value {
    sizing(include_str!("../../../../protocol/v1/layout/home-server.json"))
}

/// The weather example's design, as the hub keeps it: braces name the helper's figures.
pub(super) fn weather_design() -> Value {
    let day = |n: u8| {
        let small = |key: &str| {
            json!({ "type": "text", "text": format!("{{{key}{n}}}"), "size": "small", "colour": "quiet",
                    "align": "centre" })
        };
        json!({ "type": "box", "parts": [
            small("day"),
            { "type": "number", "value": format!("{{high{n}}}"), "unit": "°", "size": 30, "align": "centre" },
            small("sky")
        ] })
    };
    json!({ "parts": [
        { "type": "row", "gap": 16, "parts": [
            { "type": "number", "value": "{now}", "unit": "°", "size": 72, "width": "fit" },
            { "type": "column", "width": 1, "parts": [
                { "type": "text", "text": "{sky}", "size": "title" },
                { "type": "text", "text": "Feels like {feels}°", "colour": "quiet" }
            ] }
        ] },
        { "type": "row", "gap": 8, "align": "top", "parts": [day(1), day(2), day(3)] },
        { "type": "row", "parts": [
            { "type": "text", "text": "Rain today", "width": 1 },
            { "type": "number", "value": "{rain}", "unit": "%", "size": "body-bold", "width": "fit" }
        ] },
        { "type": "bar", "percent": "{rain}" }
    ] })
}

/// What the weather helper sends.
pub(super) fn weather_figures() -> Value {
    json!({
        "now": 14, "sky": "Showers", "feels": 11, "rain": 70,
        "day1": "Thu", "high1": 16, "sky1": "Cloud",
        "day2": "Fri", "high2": 18, "sky2": "Sunny",
        "day3": "Sat", "high3": 12, "sky3": "Rain"
    })
}

/// The weather design with the wind where the rain was: a new figure, `wind`. It still fits the screen.
pub(super) fn windy_design() -> Value {
    let mut design = weather_design();
    // The last two parts are the rain's line and its bar.
    design["parts"].as_array_mut().expect("parts").truncate(2);
    with_parts(design, [wind_row(json!("{wind}"))])
}

/// The weather design with the wind and an outlook, which is more than the screen holds.
pub(super) fn tall_design() -> Value {
    let outlook = json!({ "type": "text", "text": "{outlook}" });
    with_parts(weather_design(), [wind_row(json!("{wind}")), outlook])
}

pub(super) fn tall_figures() -> Value {
    let mut figures = weather_figures();
    figures["wind"] = json!(25);
    figures["outlook"] = json!("Showers clear by evening.");
    figures
}

fn wind_row(value: Value) -> Value {
    json!({ "type": "row", "parts": [
        { "type": "text", "text": "Wind", "width": 1 },
        { "type": "number", "value": value, "unit": "km/h", "size": "body-bold", "width": "fit" }
    ] })
}

fn with_parts(mut layout: Value, more: impl IntoIterator<Item = Value>) -> Value {
    layout["parts"].as_array_mut().expect("parts").extend(more);
    layout
}

/// The weather page as it shows before its helper has said anything: a dash for every figure.
fn weather_dashes() -> Value {
    fn blank(part: &mut Value) {
        match part["type"].as_str() {
            Some("number") => part["value"] = Value::Null,
            Some("bar") => part["percent"] = Value::Null,
            Some("text") if part["text"] == "Feels like 11°" => part["text"] = json!("Feels like –°"),
            Some("text") if part["text"] != "Rain today" => part["text"] = Value::Null,
            _ => {}
        }
        if let Some(parts) = part.get_mut("parts").and_then(Value::as_array_mut) {
            parts.iter_mut().for_each(blank);
        }
    }
    let mut layout = weather_filled();
    blank(&mut layout);
    layout
}

fn layout_page(title: &str, data: Value) -> Page {
    let content = PageContent::custom(KIND_LAYOUT, data);
    page(title, DataQuality::ProviderReported, 6 * MINUTE, content)
}

fn layout_examples() -> Vec<Example> {
    vec![
        ("Weather", plain(layout_page("Weather", weather_filled()))),
        ("Home power", plain(layout_page("Home power", power_filled()))),
        ("Home server", plain(layout_page("Home server", server_filled()))),
    ]
}

fn layout_sizes(window: &Window) -> Vec<Div> {
    let all = layout_examples();
    [
        ("Its real size, 1.0", 1.0),
        ("In the page gallery, 0.4", 0.4),
        ("In the New page list, 0.16", 0.16),
    ]
    .into_iter()
    .map(|(name, scale)| {
        card()
            .max_w_full()
            .child(titled(name).child(draw_all(name, &all, scale, window)))
    })
    .collect()
}

fn layout_states() -> Vec<Example> {
    let tall = sizing(include_str!("../../../../protocol/v1/layout/longest-word.json"));
    let full = sizing(include_str!("../../../../protocol/v1/layout/32-parts.json"));
    let mut scrolls = weather_filled();
    scrolls = with_parts(
        scrolls,
        [
            wind_row(json!(25)),
            json!({ "type": "text", "text": "Showers clear by evening." }),
        ],
    );
    let unknown = json!({ "parts": [{ "type": "dial", "percent": 70 }] });
    vec![
        ("Dashes", plain(layout_page("Weather", weather_dashes()))),
        (
            "Stale",
            with(layout_page("Weather", weather_filled()), |s| {
                s.page.stale_after_seconds = 60;
            }),
        ),
        ("Taller than the screen", plain(layout_page("Weather", scrolls))),
        (
            "A long word takes a smaller size",
            plain(layout_page("Weather", tall)),
        ),
        ("32 parts", plain(layout_page("Rows", full))),
        ("A part it doesn't know", plain(layout_page("Weather", unknown))),
    ]
}

fn updating(window: &Window) -> Vec<Div> {
    let all = vec![("Updating", Screen::Updating)];
    [("Its real size, 1.0", 1.0), ("On a card, 0.62", 0.62)]
        .into_iter()
        .map(|(name, scale)| {
            card()
                .max_w_full()
                .child(titled(name).child(draw_all(name, &all, scale, window)))
        })
        .collect()
}

fn draw_all(name: &str, examples: &[Example], scale: f32, window: &Window) -> Div {
    let wide = size_at(scale).0;
    div()
        .flex()
        .flex_wrap()
        .items_start()
        .gap(px(20.0))
        .p(px(6.0))
        .children(examples.iter().enumerate().map(|(i, (words, screen))| {
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap(px(10.0))
                .w(px(wide))
                .child(preview(format!("{name}-{i}"), screen, scale, window))
                // There is no room for words under the smallest.
                .when(wide > 100.0, |d| d.child(text::meta(*words)))
        }))
}

fn at_card_size(examples: Vec<Example>, window: &Window) -> Div {
    card()
        .max_w_full()
        .child(card_body().child(draw_all("card", &examples, 0.62, window)))
}

fn sizes(window: &Window) -> Vec<Div> {
    let mut all = kinds();
    all.truncate(6);
    [
        ("In the page gallery, 0.4", 0.4),
        ("In the New page list, 0.16", 0.16),
        ("In a small window, 0.5", 0.5),
        ("On a card, 0.62", 0.62),
        ("Its real size, 1.0", 1.0),
    ]
    .into_iter()
    .map(|(name, scale)| {
        card()
            .max_w_full()
            .child(titled(name).child(draw_all(name, &all, scale, window)))
    })
    .collect()
}
