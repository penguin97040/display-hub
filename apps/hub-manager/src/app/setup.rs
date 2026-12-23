//! What shows until the app is paired: the first-run guide, or pairing again. Wording and layout only.

use gpui::{div, prelude::*, px, AnyElement, Context, Div, Window};

use super::dialogs::column;
use super::{FieldId, Manager, RING};
use crate::kit::tokens::*;
use crate::kit::{
    card, card_body, card_head, command_box, dot, pill, scroll_area, text, window_padding, Button, TextField,
    Tone,
};
use crate::model;

/// How wide the steps get: lines longer than this are hard to read.
const WIDTH: f32 = 720.0;

impl Manager {
    pub(super) fn setup(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let first = self.model.first_run();
        let (title, lead) = if first {
            (
                "Set up Display Hub",
                "Three short steps get your hub going. On the Pi there's just one command to run.",
            )
        } else {
            (
                "Pair with your hub",
                "This PC's credential no longer works. Pair again with a new string from the hub.",
            )
        };
        let form = self.pairing_card(first, window, cx);
        let cards = if first {
            vec![
                needs_card(),
                self.install_card(window, cx),
                form,
                new_string_card(),
            ]
        } else {
            vec![form, how_to_pair_card()]
        };
        let content = div()
            .flex()
            .flex_col()
            .items_center()
            .px(px(window_padding(window)))
            .pt(px(SPACE_WINDOW + RING))
            .pb(px(SPACE_WINDOW))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_GAP))
                    .w_full()
                    .max_w(px(WIDTH))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(text::setup_title(title))
                            .child(text::muted(lead)),
                    )
                    .children(cards),
            );
        div()
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .child(scroll_area(self, "setup", content, cx).flex_1())
    }

    fn install_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let (before, after, more) = if self.model.install_downloads() {
            (
                "The hub keeps your pages and sends them to your displays. Open a terminal on the Pi (connecting \
                 over SSH from this PC is easiest, so you can paste) and run this one line:",
                "It downloads the hub's files for this version of the app, checks them against the checksum built \
                 into this app, and installs them only if they match. It takes about a minute, and ends by printing \
                 a pairing string for the next step.",
                "Every step in detail, and how to copy the files over yourself instead: docs/install.md and \
                 docs/deploy-raspberry-pi.md on the project's GitHub page.",
            )
        } else {
            (
                "The hub keeps your pages and sends them to your displays. First copy the display-hub-pi \
                 folder onto the Pi (the full guide says how). Then open a terminal on the Pi and run this \
                 one command:",
                "It takes about a minute, and ends by printing a pairing string for the next step.",
                "Every step in detail, including getting the files: docs/deploy-raspberry-pi.md.",
            )
        };
        let (line, copied) = (self.model.install_command(), self.model.install_copied);
        let command = self.copy_command("install-copy", line, copied, window, cx, |this| {
            this.model.copy_install();
        });
        step_card(
            "2. Set up the hub on the Pi",
            None,
            vec![
                text::muted(before).into_any_element(),
                command.into_any_element(),
                text::muted(after).into_any_element(),
                text::small(more).text_color(c(TEXT_FAINT)).into_any_element(),
            ],
        )
    }

    fn pairing_card(&mut self, first: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let idle = self.model.busy.is_none();
        let string = TextField::new(FieldId::Pairing, "Pairing string")
            .placeholder("dh1.…")
            .hint(
                "It starts with dh1. and works once, for 10 minutes. The clipboard is cleared once it's pasted.",
            )
            .mono()
            .draw(self, window, cx);
        let name = TextField::new(FieldId::PcName, "This PC's name on the hub")
            .hint("So you can tell it apart if you connect another computer later.")
            .draw(self, window, cx);
        let paste = Button::secondary("paste", "Paste")
            .enabled(idle)
            .on_click(|this: &mut Self, _, cx| this.paste_pairing(cx))
            .draw(self, window, cx);
        let pair = Button::main("pair", "Pair")
            .enabled(idle)
            .on_click(|this: &mut Self, _, cx| {
                let op = this.model.submit_pairing();
                this.run(op, cx);
            })
            .draw(self, window, cx);
        let mut parts = Vec::new();
        if first {
            parts.push(
                text::muted(
                    "The pairing string is a one-time code that lets this app manage your hub. The installer on the \
                     Pi printed it at the end. Copy that whole line, starting with dh1., and paste it here.",
                )
                .into_any_element(),
            );
        }
        parts.push(
            div()
                .flex()
                .items_start()
                .gap(px(8.0))
                .child(string.flex_1())
                // Level with the box, which is under its label.
                .child(paste.mt(px(SMALL.line + 6.0)))
                .into_any_element(),
        );
        parts.push(name.into_any_element());
        parts.push(div().flex().child(pair).into_any_element());
        let title = if first {
            "3. Connect this app to your hub"
        } else {
            "Paste the string"
        };
        step_card(title, Some("Works once"), parts)
    }

    /// Takes the pairing string from the clipboard, and clears it from there: it is a secret.
    fn paste_pairing(&mut self, cx: &mut Context<Self>) {
        // The gallery leaves the clipboard alone.
        if self.ctx.is_some() {
            if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                self.model.pairing.set(t.trim());
                if t.trim().starts_with("dh1.") {
                    self.copy(String::new(), cx);
                }
            }
        }
        self.kit.focus_on("pair");
    }
}

/// A step's card: its title, a short state, and its parts one under another.
fn step_card(title: &'static str, state: Option<&'static str>, parts: Vec<AnyElement>) -> Div {
    card()
        .child(card_head(
            title,
            state.map(|s| pill(Tone::Quiet, s).into_any_element()),
            None,
        ))
        .child(card_body().pt(px(6.0)).child(column().children(parts)))
}

fn needs_card() -> Div {
    let needs = [
        "A computer that stays on all the time. A Raspberry Pi is the best choice, and it's what this guide uses.",
        "A Display Hub screen. You'll add it a little later, from this app.",
        "This PC, on the same home network as the Pi.",
    ];
    let mut parts = vec![text::muted(
        "Display Hub has a small hub that runs all day, and this app that manages it. For that you need:",
    )
    .into_any_element()];
    parts.extend(needs.map(|need| {
        div()
            .flex()
            .items_start()
            .gap(px(10.0))
            .child(dot(Tone::Quiet).mt(px((BODY.line - SIZE_DOT) / 2.0)))
            .child(text::body(need).flex_1().min_w_0())
            .into_any_element()
    }));
    step_card("1. What you need", None, parts)
}

fn new_string_card() -> Div {
    step_card(
        "If the string has gone",
        None,
        vec![
            text::muted(
                "A string only lasts 10 minutes and works once. If yours has run out or the screen has cleared, make \
                 a new one by running this on the Pi:",
            )
            .into_any_element(),
            command_box("new-pairing", model::NEW_PAIRING_COMMAND).into_any_element(),
            only_that_hub().into_any_element(),
        ],
    )
}

fn how_to_pair_card() -> Div {
    let step = |n: &'static str, words: &'static str| {
        div()
            .flex()
            .gap(px(10.0))
            .child(text::muted(n).flex_none().w(px(16.0)))
            .child(text::body(words).flex_1().min_w_0())
            .into_any_element()
    };
    step_card(
        "How to get one",
        None,
        vec![
            step("1.", "On the Pi, over SSH, run:"),
            command_box("new-pairing", model::NEW_PAIRING_COMMAND).into_any_element(),
            step("2.", "Copy the whole line it prints, starting with dh1."),
            step("3.", "Paste it here and choose Pair."),
            only_that_hub().into_any_element(),
        ],
    )
}

fn only_that_hub() -> Div {
    text::small(
        "The string carries the hub's key, so this app only ever talks to that hub. Anything else answering at that \
         address is refused before anything is sent.",
    )
}
