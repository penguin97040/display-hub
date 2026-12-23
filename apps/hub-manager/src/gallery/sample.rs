//! The mock-up's made-up pages, for every scene that needs some, and two dialogs no real screen has:
//! one step of the drawn Add a display, and one to try the keyboard in. The pages are the protocol's
//! own, as the hub would send them.

use gpui::{div, prelude::*, px, AnyView, App, Context, Window};
use hub_protocol::{BigNumber, DataQuality, Meter, MeterItem, Page, PageContent, TextBlock, Timestamp};

use crate::field::Field;
use crate::kit::icon::Icon;
use crate::kit::tokens::*;
use crate::kit::{
    self, field_key, text, Button, Dialog, Kit, Menu, Notice, Tab, TextField, Tone, TopBar, View, Width,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Add,
    /// A form whose main button turns itself off, with a "…" menu in it.
    Work,
}

/// What a scene starts with.
pub struct State {
    /// The dialog that is open, and that "Open it again" opens.
    pub ask: Ask,
    /// The work [`Ask::Work`] starts is under way, so the buttons that start it are off.
    pub busy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FieldId {
    Name,
    Network,
    Password,
}

struct Sample {
    kit: Kit<Self>,
    asking: Option<Ask>,
    state: State,
    section: usize,
    name: Field,
    network: Field,
    password: Field,
}

pub fn view(state: State, cx: &mut App) -> AnyView {
    cx.new(|cx| Sample::new(state, cx)).into()
}

/// The hub's clock in every sample.
pub fn now() -> Timestamp {
    Timestamp::parse("2026-12-22T20:00:00Z").expect("a valid time")
}

pub const MINUTE: i64 = 60;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;

/// A page last updated `age` seconds ago, which stays fresh for a week.
pub fn page(title: &str, quality: DataQuality, age: i64, content: impl Into<PageContent>) -> Page {
    let id = title.to_lowercase().replace(' ', "-");
    let updated = now().plus_seconds(-age);
    Page::with_content(id, title, quality, Some(updated), 604_800, None, content)
}

/// Bars, each with a label, a share and the seconds until it resets.
pub fn meter(bars: &[(&str, Option<f64>, Option<i64>)]) -> Meter {
    Meter {
        items: bars
            .iter()
            .enumerate()
            .map(|(i, (label, percent, resets))| {
                let resets = resets.map(|s| now().plus_seconds(s));
                MeterItem::new(format!("bar-{i}"), *label, *percent, resets)
            })
            .collect(),
    }
}

pub fn number(value: Option<f64>, decimals: u8, unit: &str, caption: &str) -> BigNumber {
    let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
    BigNumber {
        value,
        decimals: Some(decimals),
        unit: some(unit),
        caption: some(caption),
    }
}

pub fn words(text: &str) -> TextBlock {
    TextBlock { text: text.into() }
}

/// The mock-up's five pages. Weather is a custom kind, which no display can draw yet.
pub fn pages() -> Vec<Page> {
    use DataQuality::{Manual, ProviderReported};
    vec![
        page(
            "Claude usage",
            ProviderReported,
            2 * MINUTE,
            meter(&[
                ("Five-hour", Some(42.0), Some(2 * HOUR + 10 * MINUTE)),
                ("Weekly", Some(91.0), Some(3 * DAY + 4 * HOUR)),
            ]),
        ),
        page(
            "Pi status",
            ProviderReported,
            4 * MINUTE,
            number(Some(40.8), 1, "°C", "CPU temperature"),
        ),
        page(
            "Queenstown trip",
            Manual,
            3 * DAY,
            number(Some(12.0), 0, "", "days to go"),
        ),
        page("Note", Manual, DAY, words("Bins go out on Thursday night.")),
        page(
            "Weather",
            ProviderReported,
            6 * MINUTE,
            PageContent::custom("weather/1", serde_json::json!({ "now": 14 })),
        ),
    ]
}

/// The top bar with the mock-up's status dots.
pub fn top_bar(current: usize, hub_online: bool, update: bool) -> TopBar {
    let hub = Tab::new("Hub");
    TopBar {
        working: None,
        tabs: vec![
            if update {
                Tab::new("Displays").state(Tone::Warn, "An update is available")
            } else {
                Tab::new("Displays")
            },
            Tab::new("Pages"),
            if hub_online {
                hub.state(Tone::Good, "Hub online")
            } else {
                hub.state(Tone::Bad, "Can't reach the hub")
            },
            Tab::new("Settings").icon(Icon::Gear),
        ],
        current,
    }
}

impl View for Sample {
    type Field = FieldId;

    fn kit(&mut self) -> &mut Kit<Self> {
        &mut self.kit
    }

    fn field_mut(&mut self, id: FieldId) -> Option<&mut Field> {
        Some(match id {
            FieldId::Name => &mut self.name,
            FieldId::Network => &mut self.network,
            FieldId::Password => &mut self.password,
        })
    }

    /// Moves the lit tab only.
    fn section(&mut self, index: usize, _: &mut Window, _: &mut Context<Self>) {
        if index < 4 {
            self.section = index;
            self.kit.reset_scroll();
        }
    }
}

impl Render for Sample {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.asking.map(|ask| match ask {
            Ask::Add => add_dialog(),
            Ask::Work => work_dialog(self.state.busy),
        });
        kit::screen(self, dialog, window, cx, |this, window, cx| {
            let bar = top_bar(this.section, true, true).draw(this, window, cx);
            let open = Button::main("open", "Open it again")
                .icon(Icon::Plus)
                .enabled(!this.state.busy)
                .on_click(|this: &mut Self, _, _| this.asking = Some(this.state.ask))
                .draw(this, window, cx);
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(bar)
                .child(kit::screen_head("A dialog", "", window).child(open))
                .into_any_element()
        })
    }
}

impl Sample {
    fn new(state: State, cx: &mut Context<Self>) -> Self {
        let filled = |mut f: Field, text: &str| {
            f.set(text);
            f
        };
        Self {
            kit: Kit::new(cx),
            asking: Some(state.ask),
            state,
            section: 0,
            name: filled(Field::new(64), "Bedroom"),
            network: filled(Field::new(32), "Home-2G"),
            password: filled(Field::secret(63), "notarealpassword"),
        }
    }
}

fn dismiss(this: &mut Sample, _: &mut Window, _: &mut Context<Sample>) {
    this.asking = None;
}

fn add_dialog() -> Dialog<Sample> {
    Dialog::new("add", "Name it and give it your Wi-Fi")
        .width(Width::Wide)
        .steps(&["Connect", "Name and Wi-Fi", "Install", "Done"], 1)
        .start_on(field_key::<Sample>(FieldId::Name))
        .on_close(dismiss)
        .body(|this, window, cx| {
            let name = TextField::new(FieldId::Name, "Display name").draw(this, window, cx);
            let network = TextField::new(FieldId::Network, "Wi-Fi network").draw(this, window, cx);
            let password = TextField::new(FieldId::Password, "Wi-Fi password").draw(this, window, cx);
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(name)
                .child(div().flex().gap(px(12.0)).child(network).child(password))
                .child(
                    text::small(
                        "Displays use 2.4 GHz Wi-Fi only. The password goes to the display over the USB cable and \
                         nowhere else.",
                    )
                    .text_color(c(TEXT_FAINT)),
                )
                .child(
                    Notice::warning(
                        "Installing erases everything on the display.",
                        "It takes about two minutes.",
                    )
                    .draw("erase-warning"),
                )
        })
        .buttons(|this, window, cx| {
            vec![
                Button::quiet("back", "Back")
                    .draw(this, window, cx)
                    .into_any_element(),
                div().flex_1().into_any_element(),
                Button::secondary("cancel", "Cancel")
                    .on_click(dismiss)
                    .draw(this, window, cx)
                    .into_any_element(),
                Button::main("install", "Erase and install")
                    .draw(this, window, cx)
                    .into_any_element(),
            ]
        })
}

/// Not a real dialog: it holds what the keyboard could get lost in. Its main button turns itself off
/// and may be off from the start, its secret field has a button inside, and it has a "…" menu.
fn work_dialog(busy: bool) -> Dialog<Sample> {
    Dialog::new("work", "Change the Wi-Fi password")
        .start_on("work")
        .on_close(dismiss)
        .body(move |this, window, cx| {
            let menu = Menu::new("more-work", "More for this password")
                .item("Clear it", |this: &mut Sample, _, _| this.password.set(""))
                .item("Add a display…", |this: &mut Sample, _, _| {
                    this.asking = Some(Ask::Add);
                })
                .draw(this, window, cx);
            let password = TextField::new(FieldId::Password, "Wi-Fi password").draw(this, window, cx);
            let words = if busy {
                "Sending it to Kitchen."
            } else {
                "Kitchen needs the new one."
            };
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(text::muted(words).flex_1())
                        .child(menu),
                )
                .child(password)
        })
        .buttons(move |this, window, cx| {
            vec![
                Button::secondary("cancel", "Cancel")
                    .on_click(dismiss)
                    .draw(this, window, cx)
                    .into_any_element(),
                Button::main("work", if busy { "Sending" } else { "Send" })
                    .enabled(!busy)
                    .on_click(|this: &mut Sample, _, _| this.state.busy = true)
                    .draw(this, window, cx)
                    .into_any_element(),
            ]
        })
}
