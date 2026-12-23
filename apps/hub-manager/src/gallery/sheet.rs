//! The component sheet: every part of the kit in every state, and the display preview at each size.

use gpui::{div, prelude::*, px, AnyElement, AnyView, App, Context, Div, Window};

use super::sample::{pages, top_bar};
use crate::field::Field;
use crate::kit::icon::Icon;
use crate::kit::preview::{preview, Place, Screen};
use crate::kit::tokens::*;
use crate::kit::{
    self, card, card_body, dot, heading, pill, progress, scroll_area, step_strip, text, window_padding,
    Button, Kit, Menu, Notice, Pin, Segmented, TextField, Tick, Tone, View,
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
    previews: bool,
}

pub fn components(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Sheet::new(false, cx)).into()
}

pub fn previews(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Sheet::new(true, cx)).into()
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
    ("Quiet", |id, s| Button::quiet(id, s)),
    ("Danger", |id, s| Button::danger(id, s)),
    ("Danger, final", |id, s| Button::danger_final(id, s)),
    ("Small", |id, s| Button::secondary(id, s).small().icon(Icon::Copy)),
    ("Icon only", |id, s| Button::icon_only(id, Icon::More, s)),
    ("Pager", |id, s| Button::pager(id, Icon::Next, s)),
];

impl Render for Sheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        kit::screen(self, None, window, cx, |this, window, cx| {
            let bar = top_bar(1, true).draw(this, window, cx);
            let head = if this.previews {
                kit::screen_head("Previews", "The display's screen at each size", window)
            } else {
                kit::screen_head("Components", "Every part in every state", window)
            };
            let cards = if this.previews {
                this.preview_cards()
            } else {
                vec![
                    this.buttons(window, cx),
                    this.text_fields(window, cx),
                    this.choices(window, cx),
                    this.states(),
                    this.words(),
                ]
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
                .child(scroll_area(this, "sheet", content).flex_1())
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
    fn new(previews: bool, cx: &mut Context<Self>) -> Self {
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
            previews,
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
                .hint("It works once and lasts 10 minutes."),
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

    fn preview_cards(&mut self) -> Vec<Div> {
        let mut screens: Vec<Screen> = pages()
            .into_iter()
            .enumerate()
            .map(|(page, p)| Screen::Page(p, Some(Place { page, of: 5 })))
            .collect();
        screens.push(Screen::Updating {
            version: "0.1.1".into(),
            done: 0.58,
        });
        let sizes: [(&'static str, f32); 5] = [
            ("On a card, 0.62", 0.62),
            ("In a small window, 0.5", 0.5),
            ("In the page gallery, 0.4", 0.4),
            ("In the New page list, 0.16", 0.16),
            ("Its real size, 1.0", 1.0),
        ];
        sizes
            .into_iter()
            .map(|(name, scale)| {
                let drawn: Vec<AnyElement> = screens
                    .iter()
                    .enumerate()
                    .map(|(i, s)| preview(format!("{name}-{i}"), s, scale).into_any_element())
                    .collect();
                card().max_w_full().child(
                    titled(name).child(div().flex().flex_wrap().gap(px(20.0)).p(px(6.0)).children(drawn)),
                )
            })
            .collect()
    }
}
