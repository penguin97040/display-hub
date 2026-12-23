//! Screens put together from the kit with the mock-up's made-up hub, to prove the kit against the
//! drawing. The real screens replace these.

use gpui::{div, prelude::*, px, AnyElement, AnyView, App, Context, Div, SharedString, Window};

use crate::field::Field;
use crate::kit::icon::Icon;
use crate::kit::preview::{preview, size_at, Bar, Body, Page, Place, Screen};
use crate::kit::tokens::*;
use crate::kit::{
    self, band, card, card_head, dot, field_key, heading, narrow, pill, scroll_area, step_strip, text,
    window_padding, Button, Dialog, Kit, Menu, Notice, Tab, TextField, Tick, Tone, TopBar, View, Width,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Update,
    Add,
}

/// What a scene starts with.
#[derive(Default)]
pub struct State {
    pub offline: bool,
    pub updating: bool,
    pub menu: bool,
    pub asking: Option<Ask>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FieldId {
    Name,
    Network,
    Password,
}

struct Display {
    id: &'static str,
    name: &'static str,
    seen: &'static str,
    current: bool,
    /// Which of [`pages`] it shows.
    ticked: Vec<bool>,
    showing: usize,
}

struct Sample {
    kit: Kit<Self>,
    state: State,
    section: usize,
    displays: Vec<Display>,
    name: Field,
    network: Field,
    password: Field,
}

pub fn view(state: State, cx: &mut App) -> AnyView {
    cx.new(|cx| Sample::new(state, cx)).into()
}

pub fn bar(label: &'static str, percent: f32, detail: &'static str) -> Bar {
    Bar {
        label: label.into(),
        percent,
        detail: detail.into(),
    }
}

/// The mock-up's five pages.
pub fn pages() -> Vec<Page> {
    let page = |title: &'static str, updated: &'static str, body: Body| Page {
        title: title.into(),
        body,
        updated: updated.into(),
    };
    let number = |value: &'static str, unit: &'static str, caption: &'static str| Body::BigNumber {
        value: value.into(),
        unit: unit.into(),
        caption: caption.into(),
    };
    vec![
        page(
            "Claude usage",
            "Updated 2 min ago",
            Body::Meter(vec![
                bar("Five-hour", 42.0, "Resets in 2 h 10 min"),
                bar("Weekly", 91.0, "Resets in 3 d 4 h"),
            ]),
        ),
        page(
            "Pi status",
            "Updated 4 min ago",
            number("40.8", "°C", "CPU temperature"),
        ),
        page(
            "Queenstown trip",
            "Updated 3 d ago",
            number("12", "", "days to go"),
        ),
        page(
            "Note",
            "Updated 1 d ago",
            Body::Note("Bins go out on Thursday night.".into()),
        ),
        page(
            "Weather",
            "Updated 6 min ago",
            Body::Weather {
                now: "14°".into(),
                sky: "Showers".into(),
                feels: "Feels like 11°".into(),
                days: [("Thu", "16°"), ("Fri", "18°"), ("Sat", "12°")]
                    .map(|(d, t)| (d.into(), t.into()))
                    .to_vec(),
                rain: bar("Rain today", 70.0, ""),
            },
        ),
    ]
}

/// The top bar with the mock-up's status dots.
pub fn top_bar(current: usize, hub_online: bool) -> TopBar {
    let hub = Tab::new("Hub");
    TopBar {
        tabs: vec![
            Tab::new("Displays").state(Tone::Warn, "An update is available"),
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

    /// Moves the lit tab only: every section shows the same cards here.
    fn section(&mut self, index: usize, _: &mut Window, _: &mut Context<Self>) {
        if index < 4 {
            self.section = index;
            self.kit.reset_scroll();
        }
    }
}

impl Render for Sample {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.state.menu) {
            kit::open_menu(self, "more-kitchen".into(), window, cx);
        }
        let dialog = self.state.asking.map(|ask| match ask {
            Ask::Update => update_dialog(),
            Ask::Add => add_dialog(),
        });
        kit::screen(self, dialog, window, cx, |this, window, cx| {
            let bar = top_bar(this.section, !this.state.offline).draw(this, window, cx);
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(bar)
                .children(this.offline_notice(window, cx))
                .child(this.head(window, cx))
                .child(this.cards(window, cx))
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
            state,
            section: 0,
            displays: vec![
                Display {
                    id: "desk",
                    name: "Desk",
                    seen: "1 min ago",
                    current: true,
                    ticked: vec![true, true, true, false, true],
                    showing: 0,
                },
                Display {
                    id: "kitchen",
                    name: "Kitchen",
                    seen: "3 min ago",
                    current: false,
                    ticked: vec![true, true, false, true, false],
                    showing: 0,
                },
            ],
            name: filled(Field::new(64), "Bedroom"),
            network: filled(Field::new(32), "Home-2G"),
            password: filled(Field::secret(63), "notarealpassword"),
        }
    }

    fn offline_notice(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.state.offline {
            return None;
        }
        let again = Button::secondary("try-again", "Try again")
            .small()
            .on_click(|this: &mut Self, _, _| this.state.offline = false)
            .draw(self, window, cx);
        let notice = Notice::new(
            Tone::Bad,
            "Can't reach the hub.",
            "Check the Raspberry Pi is switched on and on the same network as this computer. Your displays \
             keep showing their last pages.",
        )
        .action(again)
        .draw("offline");
        Some(
            div()
                .flex_none()
                .px(px(window_padding(window)))
                .pt(px(12.0))
                .child(notice),
        )
    }

    fn head(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let add = Button::main("add-display", "Add a display")
            .icon(Icon::Plus)
            .on_click(|this: &mut Self, _, _| this.state.asking = Some(Ask::Add))
            .draw(self, window, cx);
        let note = if self.state.offline {
            "Status unknown while the hub can't be reached"
        } else {
            "1 firmware update available"
        };
        kit::screen_head("2 displays", note, window).child(add)
    }

    fn cards(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let pad = px(window_padding(window));
        let stacked = narrow(window);
        let cards: Vec<Div> = (0..self.displays.len())
            .map(|i| self.display_card(i, window, cx))
            .collect();
        let grid = div()
            .flex()
            .when(stacked, |d| d.flex_col())
            .when(!stacked, |d| d.items_start())
            .gap(px(SPACE_GAP))
            .px(pad)
            .pb(px(SPACE_WINDOW))
            .children(
                cards
                    .into_iter()
                    .map(|c| if stacked { c.flex_none() } else { c.flex_1() }),
            );
        scroll_area(self, "displays", grid).flex_1()
    }

    fn display_card(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let (id, name, seen) = {
            let d = &self.displays[i];
            (d.id, d.name, d.seen)
        };
        let state = if self.state.offline {
            (Tone::Quiet, format!("Last check-in {seen}"))
        } else {
            (Tone::Good, format!("Online. Last check-in {seen}"))
        };
        let state = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .child(dot(state.0))
            .child(text::small(state.1))
            .into_any_element();
        let menu = Menu::new(format!("more-{id}"), format!("More for {name}"))
            .item("Rename", |_, _, _| {})
            .item("Reinstall firmware over USB…", |_, _, _| {})
            .item("Install another version…", |_, _, _| {})
            .rule()
            .danger("Remove display…", |_, _, _| {})
            .draw(self, window, cx)
            .into_any_element();
        let updating = self.state.updating && !self.displays[i].current;
        let preview = self.display_preview(i, updating, window, cx);
        let ticks = self.page_ticks(i, window, cx);
        let firmware = self.firmware_band(i, updating, window, cx);
        card()
            .child(card_head(name, Some(state), Some(menu)))
            .child(
                div()
                    .flex()
                    .gap(px(20.0))
                    .pt(px(10.0))
                    .px(px(SPACE_CARD))
                    .pb(px(SPACE_CARD))
                    .child(preview)
                    .child(ticks),
            )
            .child(firmware)
    }

    fn display_preview(
        &mut self,
        i: usize,
        updating: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let scale = if narrow(window) { 0.5 } else { 0.62 };
        let d = &self.displays[i];
        let shown: Vec<Page> = pages()
            .into_iter()
            .zip(&d.ticked)
            .filter_map(|(page, on)| on.then_some(page))
            .collect();
        let place = Place {
            page: d.showing.min(shown.len().saturating_sub(1)),
            of: shown.len(),
        };
        let id = d.id;
        let screen = if updating {
            Screen::Updating {
                version: "0.1.1".into(),
                done: 0.58,
            }
        } else {
            match shown.into_iter().nth(place.page) {
                Some(page) => Screen::Page(page, Some(place)),
                None => return div(),
            }
        };
        let under = if updating {
            text::small("On its screen while it updates").into_any_element()
        } else {
            let turn = move |by: usize| {
                move |this: &mut Self, _: &mut Window, _: &mut Context<Self>| {
                    this.displays[i].showing = (place.page + by) % place.of;
                }
            };
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    Button::pager(format!("previous-{id}"), Icon::Previous, "Previous page")
                        .on_click(turn(place.of - 1))
                        .draw(self, window, cx),
                )
                .child(text::small(format!(
                    "Preview, page {} of {}",
                    place.page + 1,
                    place.of
                )))
                .child(
                    Button::pager(format!("next-{id}"), Icon::Next, "Next page")
                        .on_click(turn(1))
                        .draw(self, window, cx),
                )
                .into_any_element()
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .w(px(size_at(scale).0))
            .child(preview(format!("preview-{id}"), &screen, scale))
            .child(under)
    }

    fn page_ticks(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let count = self.displays[i].ticked.iter().filter(|t| **t).count();
        let id = self.displays[i].id;
        let mut list = div()
            .flex()
            .flex_1()
            .flex_col()
            .min_w_0()
            .child(heading("Pages", Some(aside(format!("{count} of 10")))));
        for (n, page) in pages().into_iter().enumerate() {
            let on = self.displays[i].ticked[n];
            // A display always shows at least one page.
            let only = on && count == 1;
            list = list.child(
                Tick::new(format!("tick-{id}-{n}"), page.title, on)
                    .locked(only.then_some("A display shows at least one page"))
                    .on_toggle(move |this: &mut Self, _, _| {
                        let d = &mut this.displays[i];
                        d.ticked[n] = !d.ticked[n];
                        d.showing = 0;
                    })
                    .draw(self, window, cx),
            );
        }
        list.child(
            text::meta(
                "Tick the pages this display shows. Changes appear at its next check-in, within 5 minutes.",
            )
            .mt_auto()
            .pt(px(8.0)),
        )
    }

    fn firmware_band(
        &mut self,
        i: usize,
        updating: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        const TITLE: &str = "Display firmware";
        let name = self.displays[i].name;
        if updating {
            return band(TITLE, Some(aside("Updating, step 2 of 3")))
                .child(text::body("Downloading firmware 0.1.1"))
                .child(step_strip(3, 1).mt(px(8.0)).mb(px(12.0)))
                .child(
                    Notice::warning(
                        format!("Don't unplug {name} or turn it off."),
                        "It restarts by itself when it's done.",
                    )
                    .draw("updating"),
                );
        }
        if self.displays[i].current {
            let state = pill(Tone::Good, "Up to date").into_any_element();
            return band(TITLE, Some(state))
                .child(text::muted("Installed 0.1.1. Updated 22/12/2026 over Wi-Fi."));
        }
        let state = pill(Tone::Warn, "Update available").into_any_element();
        let update = Button::main("update-kitchen", "Update over Wi-Fi")
            .icon(Icon::Wifi)
            .on_click(|this: &mut Self, _, _| this.state.asking = Some(Ask::Update))
            .draw(self, window, cx);
        band(TITLE, Some(state)).child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    text::muted("Installed 0.1.0. Available 0.1.1.")
                        .flex_1()
                        .min_w_0(),
                )
                .child(update),
        )
    }
}

/// Words at the right-hand end of a heading.
fn aside(words: impl Into<SharedString>) -> AnyElement {
    text::small(words)
        .text_color(c(TEXT_FAINT))
        .ml_auto()
        .into_any_element()
}

fn dismiss(this: &mut Sample, _: &mut Window, _: &mut Context<Sample>) {
    this.state.asking = None;
}

fn update_dialog() -> Dialog<Sample> {
    Dialog::new("update", "Update Kitchen to firmware 0.1.1?")
        .start_on("cancel")
        .on_close(dismiss)
        .body(|_, _, _| {
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(text::muted(
                    "The update starts at Kitchen's next check-in, within 5 minutes, and takes a couple of minutes.",
                ))
                .child(
                    Notice::warning("Once it starts, don't unplug the display or turn it off.", "")
                        .draw("update-warning"),
                )
                .child(
                    text::small(
                        "If the new firmware doesn't start properly, the display goes back to 0.1.0 by itself.",
                    )
                    .text_color(c(TEXT_FAINT)),
                )
        })
        .buttons(|this, window, cx| {
            vec![
                Button::secondary("cancel", "Cancel")
                    .on_click(dismiss)
                    .draw(this, window, cx)
                    .into_any_element(),
                Button::main("update", "Update display")
                    .on_click(|this: &mut Sample, _, _| {
                        this.state.asking = None;
                        this.state.updating = true;
                    })
                    .draw(this, window, cx)
                    .into_any_element(),
            ]
        })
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
