//! First-time setup's steps, and pairing again. Wording and layout only: which one shows is the model's.

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, SharedString, Window};

use super::dialogs::column;
use super::{FieldId, Manager, RING};
use crate::kit::icon::Icon;
use crate::kit::tokens::*;
use crate::kit::{
    self, card, card_body, card_head, command_box, field_key, heading, narrow, pill, ruled_scroll_area,
    step_rail, step_row, text, window_padding, Button, Notice, Segmented, TextField, Tone, View,
};
use crate::model::{self, Busy, FirstDisplay, PairingHelp, SetupStep, PI_GUIDE_ADDRESS, RELEASES_ADDRESS};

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
/// Where an SSH command is typed on this computer, and where that is.
const TERMINAL: &str = if cfg!(windows) {
    "PowerShell (search for it in the Start menu)"
} else if cfg!(target_os = "macos") {
    "Terminal (in Applications, under Utilities)"
} else {
    "Terminal (in your list of apps)"
};
/// Connects to the Pi from there.
const SSH_COMMAND: &str = "ssh yourname@raspberrypi.local";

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
            SetupStep::Display => ("Add your first display", 3, self.display_step(window, cx)),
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
            .when(small, |d| {
                d.child(step_row("setup-steps", &STEPS, at).flex_none().mb(px(10.0)))
            })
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
            SetupStep::Install => Some(("I have the pairing code", true)),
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
                        "On this computer, get Raspberry Pi Imager from the Raspberry Pi website, \
                         `raspberrypi.com/software`. Use it to put Raspberry Pi OS Lite (64-bit) on the Pi's memory card.",
                    ))
                    .child(numbered(
                        2,
                        "In its settings, leave the Pi's name as it is (`raspberrypi`), or remember what you change it \
                         to. Choose a user name and password, set up your Wi-Fi unless the Pi will use \
                         a network cable, and turn on SSH, which is a way to type commands on the Pi from this computer.",
                    ))
                    .child(numbered(
                        3,
                        "Put the card in the Pi, plug it in and give it a few minutes to start.",
                    ))
                    .child(
                        text::small_code(&format!("More about it, in this project's guide: `{PI_GUIDE_ADDRESS}`"))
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
            "This is the harder way: you type everything by hand, as nothing copied on this computer can be pasted on \
             the Pi. If you can, choose “From this computer” instead. To carry on here, log in on the Pi. If it shows a \
             desktop, open Terminal from the bar at the top of the screen."
                .into()
        } else {
            format!(
                "On this computer, open {TERMINAL}. Paste this command there, change yourname to the user name you \
                 chose for the Pi, and press Enter:"
            )
            .into()
        };
        let ssh = (!at_the_pi).then(|| self.command("ssh-command", SSH_COMMAND, window, cx));
        // In the order they come.
        let from_here = (!at_the_pi).then(|| {
            [
                text::small_code(
                    "The first time, it shows a key fingerprint (a short code that identifies the Pi) and asks whether \
                     to continue. This checks that it really is your Pi: the guide named below says how to compare. Then \
                     type `yes` and press Enter.",
                ),
                text::muted(
                    "Then type the Pi's password. Nothing shows as you type it, which is normal, and you may be asked \
                     for it more than once.",
                ),
                text::small(
                    "If the Pi isn't found, use the name you gave the Pi in place of raspberrypi, or its address from your \
                     router's device list in place of raspberrypi.local.",
                ),
            ]
        });
        // Before the terminal on the Pi, as it is done from this computer's.
        let copy_first = (!downloads).then(|| {
            column()
                .gap(px(8.0))
                .child(text::section("1. Copy the hub's files onto the Pi"))
                .child(text::muted_code(
                    "This build of the app can't download them. Copy the `display-hub-pi` folder over yourself: the \
                     guide named below says how.",
                ))
                .into_any_element()
        });
        let by_hand = at_the_pi.then(|| {
            text::muted_code(&if downloads {
                format!(
                    "If the Pi has a web browser, you needn't type it: open `{RELEASES_ADDRESS}` there and copy it from \
                     the notes of the release this app came from. Otherwise type it exactly, all on one line. The Copy \
                     button here copies to this computer, not to the Pi."
                )
            } else {
                "Type it exactly. The Copy button here copies to this computer, not to the Pi.".into()
            })
        });
        let line = self.model.install_command();
        // Beside the heading, to be in view however long the command is.
        let copy = self.copy_button("install-copy", "Copy command", line.to_string(), window, cx);
        let command = command_box("install-copy-text", line);
        let after = if downloads {
            "It downloads the Hub software and installs it only if its checksum, a short code that proves the download \
             is the right file, matches the one built into this app. After about a minute it prints a pairing code: one \
             long line, with dh1 at its start."
        } else {
            "It takes about a minute, and ends by printing a pairing code: one long line, with dh1 at its start."
        };
        let next = if at_the_pi {
            " Leave it showing: you type it here in the next step."
        } else {
            " Copy it for the next step."
        };
        // What to do about each thing that can go wrong with it.
        let mut problems = Vec::new();
        if downloads {
            problems.push("If the download fails, check that the Pi is online, then run the command again.");
            problems.push(if at_the_pi {
                "If it says FAILED, the download doesn't match the checksum, so nothing was installed. Check that you \
                 typed the command exactly, then run it again. If it still says FAILED, don't install that file."
            } else {
                "If it says FAILED, the download doesn't match the checksum, so nothing was installed. Run the command \
                 again. If it still says FAILED, don't install that file."
            });
        }
        problems.push(
            "If the install stops with an error, its last lines say why. Put that right, then run the command again: it \
             is safe to run more than once.",
        );
        let more = format!("Every step in detail, in this project's guide: `{PI_GUIDE_ADDRESS}`");
        let (open_title, run_title) = match (downloads, at_the_pi) {
            (true, false) => (
                "1. Open a terminal on the Pi",
                "2. Paste this command there and press Enter",
            ),
            (true, true) => (
                "1. Open a terminal on the Pi",
                "2. Type this command there and press Enter",
            ),
            (false, false) => (
                "2. Open a terminal on the Pi",
                "3. Paste this command there and press Enter",
            ),
            (false, true) => (
                "2. Open a terminal on the Pi",
                "3. Type this command there and press Enter",
            ),
        };
        let mut parts: Vec<AnyElement> = copy_first.into_iter().collect();
        parts.push(
            column()
                .gap(px(8.0))
                .child(text::section(open_title))
                .child(place)
                .child(text::muted_code(&open))
                .children(ssh)
                .children(from_here.into_iter().flatten())
                .into_any_element(),
        );
        parts.push(
            column()
                .gap(px(8.0))
                .child(heading(run_title, Some(div().ml_auto().child(copy).into_any_element())).mb(px(0.0)))
                .child(command)
                .children(by_hand)
                .child(text::muted(format!("{after}{next}")))
                .children(problems.into_iter().map(text::small))
                .child(text::small_code(&more).text_color(c(TEXT_FAINT)))
                .into_any_element(),
        );
        parts
    }

    fn connect_step(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let hint = if self.model.setup.at_the_pi {
            "Typing it is the harder way: if you can, go back, choose “From this computer” and paste it instead. To type \
             it, enter the whole line the Pi printed, with dh1 at its start. Small and capital letters matter. If you \
             mistype it, the app says so and sends nothing. It works once, within 10 minutes."
        } else {
            "The whole line the Pi printed, with dh1 at its start. Paste it, or type it exactly as shown. It works once, \
             within 10 minutes. The clipboard is cleared once it's pasted."
        };
        let mut parts = self.pairing_form(hint, window, cx);
        if self.model.pairing_help.is_none() {
            parts.push(
                column()
                    .gap(px(8.0))
                    .child(text::muted(if self.model.setup.at_the_pi {
                        "No code, or it has expired? Type this on the Pi for a new one. The Copy button here copies to \
                         this computer, not to the Pi."
                    } else {
                        "No code, or it has expired? Run this on the Pi for a new one:"
                    }))
                    .child(self.new_pairing(window, cx))
                    .child(only_that_hub())
                    .into_any_element(),
            );
        }
        parts
    }

    fn display_step(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let known = self.model.first_display();
        let next = match known {
            FirstDisplay::Ready => {
                "Plug a display into this computer with its USB cable. The app then takes you through its name, your \
                 Wi-Fi and its Display firmware."
            }
            FirstDisplay::Checking => "Checking which displays the hub has.",
            FirstDisplay::Unreachable => {
                "The hub hasn't answered since this computer connected to it, so the app doesn't know yet whether \
                 it has displays. You can add one when it does."
            }
            FirstDisplay::Unknown => {
                "The app couldn't find out whether the hub has displays. Once it knows, you can add one."
            }
        };
        // Here too, as the notice can be dismissed. It stays while it checks, to keep the keyboard's place.
        let again = self.model.first_display_tried().then(|| {
            Button::secondary("setup-check-again", "Check for displays again")
                .enabled(self.model.busy.is_none())
                .on_click(|this: &mut Self, _, cx| {
                    let op = this.model.refresh();
                    this.run(op, cx);
                })
                .draw(self, window, cx)
        });
        // "Connected" is about now, so it isn't said while the hub can't be reached.
        let (tone, badge, said) = if self.model.online == Some(false) {
            (
                Tone::Quiet,
                "Set up with this hub",
                "This computer is set up to manage your hub.",
            )
        } else {
            (Tone::Good, "Connected", "This computer can now manage your hub.")
        };
        let mut parts = vec![
            div()
                .id("setup-paired")
                .role(Role::Status)
                .aria_label(format!("{badge}. {said}"))
                .child(pill(tone, badge))
                .flex()
                .into_any_element(),
            text::body(said).into_any_element(),
            text::muted(next).into_any_element(),
        ];
        parts.extend(again.map(|b| div().flex().child(b).into_any_element()));
        parts.push(text::small("You can also do this later, from Displays.").into_any_element());
        parts
    }

    fn pair_again(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let parts = self.pairing_form(
            "One long line, with dh1 at its start. It works once, within 10 minutes. The clipboard is cleared once it's pasted.",
            window,
            cx,
        );
        let pair = self.pair_button("Connect", window, cx);
        let form = step_card("Paste the code", parts);
        // How to get one after a problem is said in the form.
        let how = self
            .model
            .pairing_help
            .is_none()
            .then(|| self.how_to_pair_card(window, cx));
        // The scroll bar and the focus rings are beside the content, not over it.
        let content = div()
            .flex()
            .flex_col()
            .gap(px(SPACE_GAP))
            .px(px(SIZE_SCROLL_BAR))
            .py(px(RING))
            .child(form)
            .children(how);
        let body = ruled_scroll_area(self, "setup", content, SURFACE_WINDOW, cx).mx(px(-SIZE_SCROLL_BAR));
        div()
            .flex()
            .flex_1()
            .flex_col()
            .items_center()
            .min_h_0()
            .p(px(window_padding(window)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(px(WIDTH))
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .flex_col()
                            .gap(px(4.0))
                            .mb(px(SPACE_GAP - RING))
                            .child(text::setup_title("Connect to your hub again"))
                            .child(text::muted(
                                "This computer's sign-in to the hub no longer works. Connect again with a new pairing code.",
                            )),
                    )
                    .child(body)
                    .child(div().flex().flex_none().justify_end().pt(px(16.0)).child(pair)),
            )
    }

    fn pair_button(
        &mut self,
        words: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let pairing = matches!(self.model.busy, Some(Busy::Pairing { .. }));
        Button::main("pair", if pairing { "Connecting…" } else { words })
            .enabled(self.model.busy.is_none() && self.model.pairing_filled())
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
        let string = TextField::new(FieldId::Pairing, "Pairing code")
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
                .child(text::muted("Run this on the Pi for a new one:"))
                .child(self.new_pairing(window, cx))
                .child(text::section("Only if you didn't use that code yourself").mt(px(6.0)))
                .child(
                    Notice::new(
                        Tone::Bad,
                        "Someone else may have seen it.",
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
                    "It may show several: use the first, which looks like 192.168.1.20. Run this with it in place of \
                     <address>, and replace the code above with the new one it prints:",
                ))
                .child(self.new_pairing(window, cx)),
        })
    }

    /// The command for a new pairing string, wherever it shows.
    fn new_pairing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.command("new-pairing", self.model.new_pairing_command(), window, cx)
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
            vec![
                step(
                    "1.",
                    "On the Pi (at its own keyboard, or from this computer over SSH), run:",
                ),
                self.new_pairing(window, cx).into_any_element(),
                step(
                    "2.",
                    "It prints one long line, with dh1 at its start. That is the pairing code.",
                ),
                step("3.", "Paste it above, or type it exactly, and choose Connect."),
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

/// A step's card: its title, and its parts one under another.
fn step_card(title: &'static str, parts: Vec<AnyElement>) -> Div {
    card()
        .child(card_head(title, None, None))
        .child(card_body().pt(px(6.0)).child(column().children(parts)))
}

/// One of a few short steps.
fn numbered(n: usize, words: &'static str) -> Div {
    div()
        .flex()
        .gap(px(10.0))
        .child(text::muted(format!("{n}.")).flex_none().w(px(16.0)))
        .child(text::muted_code(words).flex_1().min_w_0())
}

fn only_that_hub() -> Div {
    text::small(
        "The code identifies your hub, so this app only ever talks to that hub. Anything else answering at that \
         address is refused before anything is sent.",
    )
}
