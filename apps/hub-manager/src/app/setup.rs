//! First-time setup's steps, and pairing again. Wording and layout only: which one shows is the model's.

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, SharedString, Window};

use super::dialogs::column;
use super::{FieldId, Manager, RING};
use crate::kit::icon::Icon;
use crate::kit::tokens::*;
use crate::kit::{
    self, card, card_body, card_head, command_box, field_key, heading, narrow, pill, ruled_scroll_area,
    scroll_area, step_names, step_rail, text, window_padding, Button, Notice, Segmented, TextField, Tone,
    View,
};
use crate::model::{self, PairingHelp, SetupStep};

/// How wide pairing again gets: lines longer than this are hard to read.
const WIDTH: f32 = 720.0;
/// How wide the steps get, with the list of them beside.
const FRAME: f32 = 860.0;
const RAIL: f32 = 208.0;
const RAIL_GAP: f32 = 56.0;
/// A step is at least this tall, so that its buttons don't jump far from one step to the next.
const STEP_HEIGHT: f32 = 372.0;
/// A window lower than this has no such height to spare, and a step fills it.
const LOW_WINDOW: f32 = 640.0;
const STEPS: [&str; 4] = [
    "What you need",
    "Install the hub",
    "Connect this app",
    "Add a display",
];
/// The button that leads on.
const NEXT: &str = "setup-next";
/// Where an SSH command is typed on this computer.
const TERMINAL: &str = if cfg!(windows) { "PowerShell" } else { "Terminal" };

impl Manager {
    pub(super) fn setup(&mut self, step: SetupStep, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let (title, at, parts) = match step {
            SetupStep::PairAgain => return self.pair_again(window, cx),
            SetupStep::Need => ("What you need", 0, self.need_step(window, cx)),
            SetupStep::Install => (
                "Install the hub on your Raspberry Pi",
                1,
                self.install_step(window, cx),
            ),
            SetupStep::Connect => ("Connect this app to your hub", 2, self.connect_step(window, cx)),
            SetupStep::Display => ("Add your first display", 3, self.display_step()),
        };
        let buttons = self.setup_buttons(step, window, cx);
        let small = narrow(window);
        let pad = window_padding(window);
        let low = f32::from(window.viewport_size().height) < LOW_WINDOW;
        // The scroll bar and the focus rings are beside the content, not over it.
        let content = column()
            .gap(px(14.0))
            .px(px(SIZE_SCROLL_BAR))
            .py(px(RING))
            .children(parts);
        let body = ruled_scroll_area(self, "setup", content, SURFACE_WINDOW, cx).mx(px(-SIZE_SCROLL_BAR));
        let inner = div()
            .flex()
            .flex_1()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .when(!low, |d| d.min_h(px(STEP_HEIGHT)))
            .when(small, |d| d.child(step_names(&STEPS, at).flex_none().mb(px(8.0))))
            .child(text::setup_title(title).flex_none().mb(px(14.0 - RING)))
            .child(body)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .pt(px(16.0))
                    .children(buttons),
            );
        let rail = (!small).then(|| {
            div()
                .flex_none()
                .w(px(RAIL))
                .child(text::muted("Set up Display Hub").mb(px(14.0)))
                .child(step_rail("setup-steps", &STEPS, at))
        });
        div()
            .flex()
            .flex_1()
            .flex_col()
            .items_center()
            .when(!low, |d| d.justify_center())
            .min_h_0()
            .p(px(pad))
            .child(
                div()
                    .flex()
                    .gap(px(RAIL_GAP))
                    .w_full()
                    .max_w(px(FRAME))
                    // Its buttons at the foot of a low window, whatever the step.
                    .when(low, |d| d.flex_1())
                    .min_h_0()
                    .children(rail)
                    .child(inner),
            )
    }

    /// The way back at the left, or an empty space, and the way on at the right.
    fn setup_buttons(
        &mut self,
        step: SetupStep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let left = match step {
            SetupStep::Need | SetupStep::PairAgain => None,
            SetupStep::Install | SetupStep::Connect => Some(
                Button::secondary("setup-back", "Back")
                    .enabled(!self.model.working())
                    .on_click(|this: &mut Self, _, _| {
                        this.model.setup_go(false);
                        this.kit.focus_on(NEXT);
                    }),
            ),
            SetupStep::Display => None,
        };
        let next = match step {
            SetupStep::Need => Some(("Continue", true)),
            SetupStep::Install => Some(("I have the pairing string", true)),
            SetupStep::Display => Some(("Add your first display", self.model.first_display_ready())),
            SetupStep::Connect | SetupStep::PairAgain => None,
        };
        let on = match next {
            Some((words, ready)) => Button::main(NEXT, words)
                .enabled(ready)
                .on_click(move |this: &mut Self, _, _| match step {
                    SetupStep::Display => this.model.open_enrol(),
                    _ => {
                        this.model.setup_go(true);
                        this.kit
                            .focus_on(if this.model.setup_step() == Some(SetupStep::Connect) {
                                field_key::<Self>(FieldId::Pairing)
                            } else {
                                NEXT.into()
                            });
                    }
                })
                .draw(self, window, cx),
            None => self.pair_button("Connect to hub", window, cx),
        };
        let later = (step == SetupStep::Display).then(|| {
            Button::secondary("setup-later", "Not now")
                .on_click(|this: &mut Self, _, _| this.model.first_display_later())
                .draw(self, window, cx)
        });
        let left = left.map(|b| b.draw(self, window, cx));
        vec![
            div().flex().children(left).into_any_element(),
            div()
                .flex()
                .gap(px(8.0))
                .children(later)
                .child(on)
                .into_any_element(),
        ]
    }

    fn need_step(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let needs = [
            (
                Icon::Board,
                "A Raspberry Pi that stays switched on",
                "This becomes your hub. It stores your pages and sends them to your displays, so this computer can \
                 be off.",
            ),
            (
                Icon::Display,
                "A Display Hub display and a USB cable",
                "You add it in the last step.",
            ),
            (
                Icon::Wifi,
                "Everything on the same home network",
                "The Pi, the display and this computer.",
            ),
        ];
        let rows = needs.into_iter().enumerate().map(|(i, (icon, what, why))| {
            div()
                .flex()
                .items_start()
                .gap(px(12.0))
                .py(px(12.0))
                .when(i > 0, |d| d.border_t_1().border_color(c(LINE_RULE)))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(32.0))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(c(SURFACE_RAISED))
                        .child(icon.draw(c(TEXT_MUTED))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(text::section(what))
                        .child(text::small(why)),
                )
        });
        let showing = self.model.setup.pi_help;
        let words = if showing {
            "Hide the steps"
        } else {
            "How to get a Pi ready"
        };
        let more = Button::link("setup-pi-help", words)
            .on_click(|this: &mut Self, _, _| this.model.setup.pi_help = !this.model.setup.pi_help)
            .draw(self, window, cx);
        let mut parts = vec![
            div().children(rows).into_any_element(),
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(text::small("Haven't set up your Pi yet?"))
                .child(more)
                .into_any_element(),
        ];
        if showing {
            parts.push(
                column()
                    .gap(px(6.0))
                    .child(numbered(
                        1,
                        "On this computer, use Raspberry Pi Imager to put Raspberry Pi OS Lite (64-bit) on the Pi's \
                         memory card.",
                    ))
                    .child(numbered(
                        2,
                        "In its settings, choose a user name and password, set up your Wi-Fi unless the Pi will use \
                         a network cable, and turn on SSH.",
                    ))
                    .child(numbered(
                        3,
                        "Put the card in the Pi, plug it in and give it a few minutes to start.",
                    ))
                    .child(
                        text::small_code("More about it: `docs/deploy-raspberry-pi.md` on the project's GitHub page.")
                            .text_color(c(TEXT_FAINT)),
                    )
                    .into_any_element(),
            );
        }
        parts
    }

    fn install_step(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let downloads = self.model.install_downloads();
        let at_the_pi = self.model.setup.at_the_pi;
        let place = Segmented::new(
            "setup-terminal",
            "Where you use the Pi from",
            &["From this computer", "The Pi has a screen and keyboard"],
            usize::from(at_the_pi),
        )
        .on_choose(|this: &mut Self, i, _, _| this.model.setup.at_the_pi = i == 1)
        .draw(self, window, cx);
        let open: SharedString = if at_the_pi {
            "On the Pi, log in. If it shows a desktop, open Terminal from the bar at the top of the screen. The \
             command below has to be typed there exactly, unless you can copy it over: using this computer is easier."
                .into()
        } else {
            format!(
                "On this computer, open {TERMINAL} and run `ssh yourname@raspberrypi.local`, with the user name you \
                 chose for the Pi. Then type the Pi's password. Nothing shows as you type it, which is normal."
            )
            .into()
        };
        let trust = (!at_the_pi).then(|| {
            text::small_code(
                "The first time, it shows the Pi's key fingerprint and asks if you trust it. If you can, compare it \
                 with the Pi's own: `docs/deploy-raspberry-pi.md` says how.",
            )
        });
        let copy_first = (!downloads).then(|| {
            text::muted_code(
                "First copy the `display-hub-pi` folder onto the Pi: `docs/deploy-raspberry-pi.md` says how.",
            )
        });
        let line = self.model.install_command();
        // Beside the heading, to be in view however long the command is.
        let copy = self.copy_button("install-copy", "Copy command", line.to_string(), window, cx);
        let command = command_box("install-copy-text", line);
        let (after, more) = if downloads {
            (
                "It downloads the hub software, installs it only if it matches the checksum built into this app, and \
                 after about a minute prints a pairing string for the next step.",
                "Every step in detail, and how to copy the files over yourself instead: `docs/install.md` and \
                 `docs/deploy-raspberry-pi.md` on the project's GitHub page.",
            )
        } else {
            (
                "It takes about a minute, and ends by printing a pairing string for the next step.",
                "Every step in detail, including getting the files: `docs/deploy-raspberry-pi.md`.",
            )
        };
        let paste = if at_the_pi {
            "2. Run this command there"
        } else {
            "2. Paste this command there and press Enter"
        };
        vec![
            column()
                .gap(px(8.0))
                .child(text::section("1. Open a terminal on the Pi"))
                .child(place)
                .child(text::muted_code(&open))
                .children(trust)
                .into_any_element(),
            column()
                .gap(px(8.0))
                .child(heading(paste, Some(div().ml_auto().child(copy).into_any_element())).mb(px(0.0)))
                .children(copy_first)
                .child(command)
                .child(text::muted(after))
                .child(text::small_code(more).text_color(c(TEXT_FAINT)))
                .into_any_element(),
        ]
    }

    fn connect_step(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut parts = self.pairing_form(
            "The line the installer printed, starting with dh1. It works once and lasts 10 minutes. The clipboard is \
             cleared once it's pasted.",
            window,
            cx,
        );
        parts.push(
            column()
                .gap(px(8.0))
                .child(text::muted(
                    "No string, or it has expired? Run this on the Pi for a new one:",
                ))
                .child(self.command("new-pairing", model::NEW_PAIRING_COMMAND, window, cx))
                // What to do about a problem needs the room more.
                .children(self.model.pairing_help.is_none().then(only_that_hub))
                .into_any_element(),
        );
        parts
    }

    fn display_step(&mut self) -> Vec<AnyElement> {
        let next = if self.model.first_display_ready() {
            "Plug a display into this computer with its USB cable. The app then takes you through its name, your Wi-Fi \
             and its firmware."
        } else if self.model.online == Some(false) {
            "The hub hasn't answered since, so the app doesn't know yet whether it has displays. You can add one when it \
             does."
        } else {
            "Checking which displays the hub has."
        };
        vec![
            div()
                .id("setup-paired")
                .role(Role::Status)
                .aria_label("Paired. This computer can now manage your hub.")
                .child(pill(Tone::Good, "Paired"))
                .flex()
                .into_any_element(),
            text::body("This computer can now manage your hub.").into_any_element(),
            text::muted(next).into_any_element(),
            text::small("You can also do this later, from Displays.").into_any_element(),
        ]
    }

    fn pair_again(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut parts = self.pairing_form(
            "It starts with dh1. and works once, for 10 minutes. The clipboard is cleared once it's pasted.",
            window,
            cx,
        );
        let pair = self.pair_button("Pair", window, cx);
        parts.push(div().flex().child(pair).into_any_element());
        let form = step_card("Paste the string", Some("Works once"), parts);
        let how = self.how_to_pair_card(window, cx);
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
                            .child(text::setup_title("Pair with your hub"))
                            .child(text::muted(
                                "This PC's credential no longer works. Pair again with a new pairing string.",
                            )),
                    )
                    .child(form)
                    .child(how),
            );
        div()
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .child(scroll_area(self, "setup", content, cx).flex_1())
    }

    fn pair_button(
        &mut self,
        words: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        Button::main("pair", words)
            .enabled(self.model.busy.is_none())
            .on_click(|this: &mut Self, _, cx| this.send_form(FieldId::Pairing, cx))
            .draw(self, window, cx)
    }

    /// The pairing string, what to do about one that didn't work, and this computer's name.
    fn pairing_form(
        &mut self,
        hint: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let string = TextField::new(FieldId::Pairing, "Pairing string")
            .placeholder("dh1.…")
            .hint(hint)
            .error(self.wrong_with(FieldId::Pairing))
            .mono()
            .enabled(!self.model.working())
            .draw(self, window, cx);
        let help = self.pairing_help(window, cx);
        let name = TextField::new(FieldId::PcName, "Name for this computer")
            .hint("So you can tell it apart if you connect another computer later.")
            .error(self.wrong_with(FieldId::PcName))
            .enabled(!self.model.working())
            .draw(self, window, cx);
        let paste = Button::secondary("paste", "Paste")
            .enabled(self.model.busy.is_none())
            .on_click(|this: &mut Self, _, cx| this.paste_pairing(cx))
            .draw(self, window, cx);
        let mut parts = vec![div()
            .flex()
            .items_start()
            .gap(px(8.0))
            .child(string.flex_1())
            // Level with the box, which is under its label.
            .child(paste.mt(px(SMALL.line + 6.0)))
            .into_any_element()];
        parts.extend(help.map(IntoElement::into_any_element));
        parts.push(name.into_any_element());
        parts
    }

    /// What more there is to do about a string that didn't work.
    fn pairing_help(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        Some(match self.model.pairing_help? {
            PairingHelp::Used => column()
                .child(
                    Notice::new(
                        Tone::Bad,
                        "If you didn't use it yourself, someone else may have seen it.",
                        "The hub has recorded this attempt as an alarm.",
                    )
                    .draw("string-used"),
                )
                .child(text::muted(
                    "To see which computers can manage the hub, run this on the Pi:",
                ))
                .child(self.command("used-list", model::ADMIN_LIST_COMMAND, window, cx))
                .child(text::muted(
                    "Cut off any you don't recognise, with its id from that list in place of <id>:",
                ))
                .child(self.command("used-revoke", model::ADMIN_REVOKE_COMMAND, window, cx)),
            PairingHelp::ByAddress => column()
                .child(text::muted(
                    "To use the Pi's address instead of its name, run this on the Pi to see it:",
                ))
                .child(self.command("pi-address", model::ADDRESS_COMMAND, window, cx))
                .child(text::muted(
                    "Then make a pairing string with that address in place of <address>:",
                ))
                .child(self.command("pair-by-address", model::PAIR_BY_ADDRESS_COMMAND, window, cx)),
        })
    }

    fn how_to_pair_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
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
                self.command("new-pairing", model::NEW_PAIRING_COMMAND, window, cx)
                    .into_any_element(),
                step("2.", "Copy the whole line it prints, starting with dh1."),
                step("3.", "Paste it here and choose Pair."),
                only_that_hub().into_any_element(),
            ],
        )
    }

    /// Takes the pairing string from the clipboard, and clears it from there: it is a secret.
    fn paste_pairing(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = kit::clipboard::read(self.may_use_clipboard(), cx) {
            self.model.pairing.set(t.trim());
            self.model.typing();
            if model::is_pairing_string(&t) {
                self.copy(None, String::new(), cx);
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

/// One of a few short steps.
fn numbered(n: usize, words: &'static str) -> Div {
    div()
        .flex()
        .gap(px(10.0))
        .child(text::muted(format!("{n}.")).flex_none().w(px(16.0)))
        .child(text::muted(words).flex_1().min_w_0())
}

fn only_that_hub() -> Div {
    text::small(
        "The string carries the hub's key, so this app only ever talks to that hub. Anything else answering at that \
         address is refused before anything is sent.",
    )
}
