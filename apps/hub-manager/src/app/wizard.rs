//! Add a display: the wizard, drawn. Its steps and safeguards are the model's (`model/wizard.rs`).

use std::time::{Duration, Instant};

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, SharedString, Window};

use super::dialogs::{column, maker_note, signed_by};
use super::{FieldId, Manager};
use crate::firmware::{hardware_words, InstallError, Signer, SignerKind};
use crate::guidance;
use crate::kit::tokens::*;
use crate::kit::{
    self, field_key, heading, list_row, progress, step_rail, text, Button, Dialog, Notice, Segmented,
    TextField, Width,
};
use crate::model::{Busy, EnrolStage, FindNext, PackageRow, PackageSource, Picked, PortOp, PortState, Route};
use crate::worker;

const PORT_HINT: &str = "Such as COM5, /dev/ttyACM0 or /dev/cu.usbmodem1101. Enter adds it to the list.";
const BOOT_HINT: &str =
    "If that doesn't help, unplug the cable, hold the display's BOOT button while you plug it back in, then let go.";
const KEY_FINGERPRINT: &str = "Key fingerprint (a short code that identifies the key)";

impl Manager {
    // ---- the ports ----------------------------------------------------------------------------------

    /// Starts looking at the ports, if the wizard is on a step that chooses one and nothing looks yet. It
    /// goes on until that step is over.
    pub(super) fn watch_ports(&mut self, cx: &mut Context<Self>) {
        if self.watching || self.ctx.is_none() || !self.model.watching_ports() {
            return;
        }
        self.watching = true;
        cx.spawn(async move |this, cx| loop {
            let going = this.update(cx, |this, cx| {
                this.look_at_ports(cx);
                this.watching = this.model.watching_ports();
                this.watching
            });
            if !matches!(going, Ok(true)) {
                break;
            }
            cx.background_executor().timer(Duration::from_millis(500)).await;
        })
        .detach();
    }

    /// Does whatever is next to do with the ports.
    pub(super) fn look_at_ports(&mut self, cx: &mut Context<Self>) {
        let Some(ctx) = self.ctx.clone() else { return };
        while let Some(op) = self.model.port_work(Instant::now()) {
            let asked = op.clone();
            if matches!(op, PortOp::Probe(_)) {
                // Its row may say something else until now.
                cx.notify();
            }
            let handle = worker::spawn(worker::look(ctx.clone(), op));
            cx.spawn(async move |this, cx| {
                let news = handle.await.unwrap_or_else(|_| asked.failed());
                let _ = this.update(cx, |this, cx| {
                    if this.model.port_news(news, Instant::now()) {
                        cx.notify();
                    }
                    this.look_at_ports(cx);
                });
            })
            .detach();
        }
    }

    // ---- the dialog ---------------------------------------------------------------------------------

    pub(super) fn wizard(&mut self) -> Dialog<Self> {
        let e = &self.model.enrol;
        let stage = e.stage.clone();
        let file = e.route == Route::File;
        let installed = self.model.pending_keys().map(|p| p.name.clone());
        let title = match &stage {
            EnrolStage::Form | EnrolStage::Ready if installed.is_some() => {
                format!("Finish setting up {}", installed.unwrap_or_default())
            }
            EnrolStage::Form | EnrolStage::Ready if file => "Save the setup details as a file".into(),
            EnrolStage::Find if e.display.is_some() => "Reinstall firmware over USB".into(),
            EnrolStage::Find => "Add a display".to_string(),
            EnrolStage::Choose => "Choose what to install".into(),
            EnrolStage::Form => "Name it and give it Wi-Fi".into(),
            EnrolStage::Installing { port } => format!("Installing Display firmware on {port}"),
            EnrolStage::Ready => "Send the setup details".into(),
            EnrolStage::Waiting { .. } => "Waiting for the display".into(),
            EnrolStage::Joined { name } => format!("{name} has checked in"),
        };
        let (step, screen) = match &stage {
            EnrolStage::Find => (0, 0),
            EnrolStage::Choose => (1, 1),
            EnrolStage::Form => (1, 2),
            EnrolStage::Installing { .. } => (2, 3),
            EnrolStage::Ready => (2, 4),
            EnrolStage::Waiting { .. } => (2, 5),
            EnrolStage::Joined { .. } => (3, 6),
        };
        let mut dialog = Dialog::new("enrol", title).width(Width::Wide);
        if file {
            dialog = dialog.start_on(field_key::<Self>(self.first_detail()));
        } else {
            dialog = dialog.steps(&["Connect", "Name and Wi-Fi", "Set up", "Done"], step);
        }
        dialog = dialog.at(screen);
        // Stopping part way would leave the display with no firmware.
        if !matches!(stage, EnrolStage::Installing { .. }) {
            dialog = dialog.on_close(|this: &mut Self, _, _| this.model.escape());
        }
        let buttons = stage.clone();
        dialog
            .body(move |this, window, cx| {
                let out = column().children(this.joined_meanwhile());
                match stage {
                    EnrolStage::Find => this.find_step(out, window, cx),
                    EnrolStage::Choose => this.install_choose(out, window, cx),
                    EnrolStage::Form => this.details_step(out, window, cx),
                    EnrolStage::Installing { .. } => this.stages(out, false),
                    EnrolStage::Ready if this.sending() => this.stages(out, false),
                    EnrolStage::Ready => this.ready_step(out, window, cx),
                    EnrolStage::Waiting { how } => this.waiting_step(out, &how),
                    EnrolStage::Joined { .. } => out
                        .children(this.model.kept_its_place().map(|name| {
                            text::body(format!("{name} keeps its name and pages."))
                        }))
                        .children(
                            this.model
                                .added_beside()
                                .map(|old| text::body(guidance::still_in_use(old, true))),
                        )
                        .child(text::muted(
                            "If this display is showing your pages, you can unplug it, and power it from any USB charger \
                             within reach of your Wi-Fi. To choose which pages it shows, use its card under Displays.",
                        ))
                        .children(this.old_card(window, cx)),
                }
            })
            .buttons(move |this, window, cx| this.wizard_buttons(buttons, window, cx))
    }

    fn wizard_buttons(
        &mut self,
        stage: EnrolStage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let idle = self.model.busy.is_none();
        let working = self.model.working();
        let can_leave = self.model.can_leave();
        let mut out = Vec::new();
        let mut left: Vec<Button<Self>> = Vec::new();
        if self.model.can_go_back() {
            left.push(
                Button::secondary("enrol-back", "Back")
                    .enabled(!working)
                    .on_click(|this: &mut Self, _, _| this.model.go_back()),
            );
        }
        // One that may be this display has checked in.
        let joined = self.model.may_have_joined();
        let done = || {
            Button::main("enrol-done", "Done")
                .enabled(can_leave)
                .on_click(|this: &mut Self, _, _| this.model.escape())
        };
        let main = match &stage {
            EnrolStage::Find => {
                left.extend(self.find_link());
                let next = self.model.find_main();
                let label = if next == FindNext::CheckAgain {
                    "Check again"
                } else {
                    "Continue"
                };
                Some(
                    Button::main("enrol-next", label)
                        .enabled(next != FindNext::Nothing)
                        .on_click(|this: &mut Self, _, cx| {
                            this.model.find_go_on();
                            this.start_details();
                            this.look_at_ports(cx);
                        }),
                )
            }
            // Each way to go on has a button of its own.
            EnrolStage::Choose => None,
            EnrolStage::Form => {
                left.extend(self.another_link(idle));
                let label = if self.model.installs() {
                    "Erase and install"
                } else if self.model.enrol.route == Route::File {
                    "Create setup details"
                } else {
                    "Set up display"
                };
                Some(
                    Button::main("enrol-create", label)
                        .enabled(idle)
                        .on_click(|this: &mut Self, _, cx| this.send_form(FieldId::EnrolName, cx)),
                )
            }
            // It goes on by itself.
            EnrolStage::Installing { .. } => Some(Button::main("enrol-next", "Continue").enabled(false)),
            EnrolStage::Ready if self.sending() => {
                Some(Button::main("enrol-next", "Continue").enabled(false))
            }
            EnrolStage::Ready => {
                if self.model.enrol.route == Route::File {
                    Some(
                        Button::main("bundle-save", "Save as a file…")
                            .enabled(idle)
                            .on_click(|this: &mut Self, _, cx| this.prompt_save(cx)),
                    )
                } else {
                    left.extend(self.another_link(idle));
                    let words = match (self.model.enrol.tried, self.leaves_keys_out()) {
                        (false, false) => "Send",
                        (false, true) => "Send without keys",
                        (true, false) => "Send again",
                        (true, true) => "Send again without keys",
                    };
                    let send = |b: Button<Self>, on| {
                        b.enabled(on).on_click(|this: &mut Self, _, cx| {
                            let op = this.model.send_chosen();
                            this.run(op, cx);
                        })
                    };
                    let can = idle && self.model.can_send();
                    if joined {
                        // Most likely it has them, and nothing more is to be done.
                        left.push(send(Button::link("enrol-send", words), can));
                        Some(done())
                    } else {
                        Some(send(Button::main("enrol-send", words), can))
                    }
                }
            }
            EnrolStage::Waiting { .. } => {
                let now = Instant::now();
                if self.model.check_in_late(now) || self.model.check_in_unknown(now) {
                    left.push(
                        Button::link("enrol-restart", "Set it up again")
                            .enabled(!working)
                            .on_click(|this: &mut Self, _, _| this.model.set_up_again()),
                    );
                }
                Some(
                    Button::main("enrol-close", "Close")
                        .enabled(can_leave)
                        .on_click(|this: &mut Self, _, _| this.model.escape()),
                )
            }
            EnrolStage::Joined { .. } => {
                left.push(
                    Button::secondary("enrol-add", "Add another")
                        .enabled(!working)
                        .on_click(|this: &mut Self, _, _| this.model.open_enrol()),
                );
                Some(done())
            }
        };
        for b in left {
            out.push(b.draw(self, window, cx).into_any_element());
        }
        out.push(div().flex_1().into_any_element());
        if matches!(
            stage,
            EnrolStage::Find | EnrolStage::Choose | EnrolStage::Form | EnrolStage::Ready
        ) {
            // The dialog has said it can be closed, so nothing is cancelled. One step has a button for that.
            if !(joined && stage == EnrolStage::Ready) {
                out.push(self.close_button(if joined { "Close" } else { "Cancel" }, window, cx));
            }
        }
        out.extend(main.map(|b| b.draw(self, window, cx).into_any_element()));
        out
    }

    /// After an install, there is that display to finish first: a way to leave it for another.
    fn another_link(&self, idle: bool) -> Option<Button<Self>> {
        self.model.pending_keys()?;
        Some(
            Button::link("enrol-another", "Set up a different display")
                .enabled(idle)
                .on_click(|this: &mut Self, _, _| this.model.set_up_another()),
        )
    }

    /// Whether keys wait from an install, but won't go to the port that "Send" sends to.
    fn leaves_keys_out(&self) -> bool {
        let e = &self.model.enrol;
        let port = match e.other_port.trimmed() {
            "" => e.port.as_deref(),
            typed => Some(typed),
        };
        let withheld = |include: bool| !include || port.is_some_and(|port| !self.model.keys_may_go(port));
        self.model.pending_keys().is_some_and(|p| withheld(p.include))
    }

    fn sending(&self) -> bool {
        matches!(self.model.busy, Some(Busy::Sending { .. }))
    }

    /// Puts the caret in the first field, once the details step is there.
    pub(super) fn start_details(&mut self) {
        if self.model.enrol.stage == EnrolStage::Form {
            self.kit.focus_on(field_key::<Self>(self.first_detail()));
        }
    }

    /// The first field there that can be typed in.
    fn first_detail(&self) -> FieldId {
        match self.model.name_kept() {
            Some(_) => FieldId::Ssid,
            None => FieldId::EnrolName,
        }
    }

    // ---- 1: find the display ------------------------------------------------------------------------

    fn find_step(&mut self, out: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let words = self.model.reinstall_words().unwrap_or_else(|| {
            "Plug the display into this computer with a USB cable. The app sees it by itself.".into()
        });
        let reinstall = self.model.enrol.display.is_some();
        let list = self.port_list(true, window, cx);
        let state = self.port_said();
        // With no port at all, the list says it.
        let tips = self.model.needs_port_tips() && !self.model.port_rows().is_empty();
        let tips = tips.then(|| {
            text::small(format!(
                "If your display isn't found: try another cable (some only charge) or another USB port. {BOOT_HINT}"
            ))
            .text_color(c(TEXT_FAINT))
        });
        let other = self.other_port(window, cx);
        let file = (!reinstall).then(|| {
            Button::link("enrol-file", "Save the setup details as a file instead…")
                .enabled(!self.model.working())
                .on_click(|this: &mut Self, _, _| {
                    this.model.save_as_file();
                    this.start_details();
                })
                .draw(self, window, cx)
        });
        out.child(text::muted(words))
            .child(list)
            .children(state)
            .children(tips)
            .child(other)
            .children(file.map(|b| div().flex().child(b)))
    }

    /// The ports to choose from, with what is on each if the app asks.
    fn port_list(&mut self, asked: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let rows = self.model.port_rows();
        let out = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(heading("USB ports", None).mb_0());
        if rows.is_empty() {
            if !self.model.ports_listed() {
                return out.child(text::muted("Looking for USB ports."));
            }
            if !asked {
                return out.child(text::muted("None now."));
            }
            return out
                .child(
                    Notice::warning(
                        "The app doesn't see a display plugged in.",
                        "Check both ends of the cable. Some cables only charge, so if nothing appears here, try \
                         another cable or another USB port.",
                    )
                    .draw("no-ports"),
                )
                .child(text::small(BOOT_HINT).text_color(c(TEXT_FAINT)));
        }
        let labels: Vec<String> = rows
            .iter()
            .map(|r| {
                let what = if r.description.is_empty() {
                    r.name.clone()
                } else {
                    format!("{} · {}", r.name, r.description)
                };
                let state = match r.state {
                    _ if !asked => return what,
                    PortState::Checking => "checking…",
                    PortState::New(_) => "display found",
                    PortState::SetUp(_) => "display, already set up",
                    PortState::Silent { answered: false } => "no answer",
                    PortState::Silent { answered: true } => "not understood",
                    PortState::Failed(_) => "couldn't be used",
                    PortState::Unsteady => "keeps disconnecting",
                    PortState::Away => "not there now",
                };
                // What it is matters most, and the system's words for it can be long.
                let system = Some(&r.description).filter(|d| !d.is_empty());
                let system = system.map(|d| format!(" · {d}")).unwrap_or_default();
                format!("{} · {state}{system}", r.name)
            })
            .collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let chosen = rows.iter().position(|r| r.chosen).unwrap_or(usize::MAX);
        let names: Vec<String> = rows.into_iter().map(|r| r.name).collect();
        let list = Segmented::new("ports", "The display's USB port", &labels, chosen)
            // A list, however few there are.
            .within(0.0)
            .enabled(!self.model.working())
            .on_choose(move |this: &mut Self, i, _, _| this.model.choose_port(&names[i]))
            .draw(self, window, cx);
        out.child(list)
    }

    fn other_port(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let others = self.model.other_ports();
        let field = TextField::new(FieldId::OtherPort, "Or type a port")
            .hint(PORT_HINT)
            .mono()
            .draw(self, window, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(field)
            .when(!others.is_empty(), |d| {
                d.child(
                    text::small(format!(
                        "Also on this computer, but not USB: {}. The app doesn't check those by itself.",
                        others.join(", ")
                    ))
                    .text_color(c(TEXT_FAINT)),
                )
            })
    }

    /// What the port chosen means, and what to do about it.
    fn port_said(&self) -> Option<AnyElement> {
        let Some(port) = self.model.enrol.port.clone() else {
            let words = match self.model.port_rows().len() {
                0 => return None,
                1 => "Choose the port once your display is plugged in to it.",
                _ => {
                    "Choose the port your display is on. If you don't know which, unplug the display and see which \
                     one goes."
                }
            };
            return Some(text::muted(words).into_any_element());
        };
        let reinstall = self.model.enrol.display.is_some();
        let runs = |d: &hub_protocol::device::DeviceInfo| {
            let hardware = hardware_words(&d.device_type, std::slice::from_ref(&d.hardware_revision));
            format!("It has Display firmware {} for {hardware}", d.firmware_version)
        };
        let stopped = self.model.stopped_here();
        if let Some(InstallError::WrongBoard { wanted, is }) = stopped {
            let (lead, rest) = guidance::wrong_board(wanted, is.as_ref(), true);
            // Said already, above the buttons, until something else is said there.
            if self.model.notice.as_ref().is_some_and(|n| n.title == lead) {
                return None;
            }
            return Some(Notice::warning(lead, rest).draw("port-said").into_any_element());
        }
        let notice = match self.model.port_state(&port) {
            PortState::Checking => {
                return Some(
                    text::muted(format!(
                        "Asking what is on {port}. This can take 10 seconds."
                    ))
                    .into_any_element(),
                )
            }
            PortState::New(_) | PortState::SetUp(_) if self.model.wrong_board().is_some() => {
                let Some(InstallError::WrongBoard { wanted, is }) = self.model.wrong_board() else {
                    return None;
                };
                let (lead, rest) = guidance::wrong_board(&wanted, is.as_ref(), false);
                Notice::warning(lead, rest)
            }
            PortState::New(d) | PortState::SetUp(d) if reinstall => match self.model.the_one_words() {
                Some(words) => Notice::new(
                    kit::Tone::Good,
                    words,
                    format!(
                        "{}. Installing erases everything on it, so it needs its Wi-Fi details again.",
                        runs(&d)
                    ),
                ),
                None => Notice::new(
                    kit::Tone::Good,
                    format!("Display found on {port}."),
                    format!("{}. Check it is the one to reinstall: everything on it is erased.", runs(&d)),
                ),
            },
            PortState::New(d) => Notice::new(
                kit::Tone::Good,
                format!("Display found on {port}."),
                format!("{}, and is ready to set up.", runs(&d)),
            ),
            PortState::SetUp(d) => Notice::warning(
                format!("The display on {port} is already set up."),
                format!(
                    "{}. To set it up again as it is, clear its settings, then check again. {} Or install its Display \
                     firmware again.",
                    runs(&d),
                    guidance::CLEAR_SETTINGS
                ),
            ),
            PortState::Silent { answered } => Notice::warning(
                if answered {
                    format!("What is on {port} didn't answer in a way this app understands.")
                } else {
                    format!("Nothing answered on {port}.")
                },
                "If it is your display, continue to install Display firmware on it. Check that it isn't something \
                 else plugged in here, as installing erases it.",
            ),
            PortState::Away => {
                return Some(
                    text::muted(format!(
                        "{port} isn't there now. The display may be restarting, which takes a few seconds."
                    ))
                    .into_any_element(),
                )
            }
            PortState::Unsteady => Notice::warning(
                format!("{port} keeps disconnecting."),
                "Try another cable or USB port first. If it keeps happening, the display may have nothing installed on \
                 it: unplug the cable, hold its BOOT button while you plug it back in, let go, then check again.",
            ),
            PortState::Failed(why) => Notice::warning(
                format!("{port} couldn't be used."),
                guidance::port_failed(&why, false),
            ),
        };
        Some(notice.draw("port-said").into_any_element())
    }

    /// What else can be done with the port chosen, beside the main button.
    fn find_link(&self) -> Option<Button<Self>> {
        let port = self.model.enrol.port.as_ref()?;
        let install = |words| {
            Button::link("enrol-install", words).on_click(|this: &mut Self, _, _| {
                this.model.find_install();
                this.start_details();
            })
        };
        let check = Button::link("enrol-check", "Check again").on_click(|this: &mut Self, _, cx| {
            this.model.check_again();
            this.look_at_ports(cx);
        });
        let link = match (self.model.port_state(port), self.model.find_next()) {
            (PortState::Checking | PortState::Away, _) => return None,
            (_, FindNext::Install) => check,
            // The main button checks again, and nothing installs on it.
            _ if self.model.wrong_board().is_some() => return None,
            (PortState::Failed(_) | PortState::Unsteady, _) => install("Install Display firmware anyway…"),
            _ => install("Install Display firmware again…"),
        };
        Some(link.enabled(!self.model.working()))
    }

    // ---- 2: its details -----------------------------------------------------------------------------

    fn details_step(&mut self, out: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let keys = self.pending_keys(window, cx);
        // Those of a maker the app doesn't know have to be seen before the main button is pressed, so they go
        // where even a small window shows them.
        let unknown = |p: &crate::model::PendingKeys| p.keys.iter().any(|k| k.kind == SignerKind::Unknown);
        let first = self.model.pending_keys().is_some_and(unknown);
        let installs = self.model.installs();
        let port = self.model.enrol.port.clone().unwrap_or_default();
        // The hub gives it that name, whatever was typed before.
        let kept = self.model.name_kept().map(str::to_string);
        if let Some(name) = kept.as_ref().filter(|n| **n != self.model.enrol.name.text) {
            self.model.enrol.name.set(name);
        }
        let name = TextField::new(FieldId::EnrolName, "Display name")
            .enabled(kept.is_none())
            .hint(match kept {
                Some(_) => "It takes its old place on the hub, so it keeps this name. To change it afterwards, choose Rename… \
                            in its … menu.",
                None => "",
            })
            .error(self.wrong_with(FieldId::EnrolName))
            .draw(self, window, cx);
        let ssid = TextField::new(FieldId::Ssid, "Wi-Fi network")
            .hint(if installs {
                "Needed: installing erases the display's Wi-Fi settings. Displays use 2.4 GHz Wi-Fi only."
            } else if self.model.pending_keys().is_some() {
                "Needed: installing erased the display's Wi-Fi settings. Displays use 2.4 GHz Wi-Fi only."
            } else {
                "Needed to reach the hub. Displays use 2.4 GHz Wi-Fi only."
            })
            .error(self.wrong_with(FieldId::Ssid))
            .draw(self, window, cx);
        let password = TextField::new(FieldId::Password, "Wi-Fi password")
            .hint("Empty for an open network.")
            .error(self.wrong_with(FieldId::Password))
            .draw(self, window, cx);
        let words = if self.model.enrol.route == Route::File {
            format!(
                "Only for a display whose maker's instructions say it can load a setup file. {} The file holds the \
                 hub's details, a one-time secret and your Wi-Fi password, so keep it to yourself.",
                guidance::OFFICIAL_NEEDS_USB
            )
        } else {
            format!(
                "Keep the display plugged in on {port}. The app sends it this name and network, the hub's details and a \
                 one-time secret. The password goes over the USB cable to the display and nowhere else."
            )
        };
        let why = self.model.enrol.why.clone();
        let why = why.map(|n| self.said(&n).draw("details-why"));
        let (firmware, about) = if installs {
            self.firmware_chosen(&port, window, cx).unzip()
        } else {
            (None, None)
        };
        let file = self.model.enrol.route == Route::File;
        let (above, below) = if first { (keys, None) } else { (None, keys) };
        out.children(why)
            .children(above)
            .children(self.takes_a_place())
            .children(file.then(|| text::muted(words.clone())))
            .children(firmware)
            .child(name)
            .child(side_by_side(ssid, password))
            .children((!file).then(|| text::small(words)))
            .children(below)
            .children(about)
    }

    /// That the setup details take another display's place on the hub, while they do.
    fn takes_a_place(&self) -> Option<AnyElement> {
        let words = self.model.place_warning()?;
        let (lead, rest) = guidance::first_sentence(&words);
        let notice = Notice::warning(lead.to_string(), rest.to_string());
        Some(notice.draw("takes-a-place").into_any_element())
    }

    /// The firmware to install, with a way to choose another: what goes above the details, and the rest about
    /// it for below them.
    fn firmware_chosen(
        &mut self,
        port: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Div, Div)> {
        let (loaded, signer) = self.model.enrol.loaded.clone().zip(self.model.install_signer())?;
        let man = &loaded.checked.manifest;
        let mut fits = format!(
            "For {}.",
            hardware_words(&man.device_type, &man.hardware_revisions)
        );
        if let Some(u) = &man.usb_install {
            fits.push_str(&format!(
                " It needs an {} board with at least {} MB of flash memory.",
                u.chip,
                u.min_flash_bytes / (1024 * 1024)
            ));
        }
        let maker = self.model.asks_maker().then(|| {
            TextField::new(FieldId::InstallMaker, "Your name for this maker (optional)")
                .hint(
                    "Saved on the hub, and shown beside displays and Display firmware files from this maker.",
                )
                .error(self.wrong_with(FieldId::InstallMaker))
                .draw(self, window, cx)
        });
        let again = Button::link("install-again", "Choose other Display firmware")
            .enabled(self.model.busy.is_none())
            .on_click(|this: &mut Self, _, _| this.model.choose_again())
            .draw(self, window, cx)
            .ml_auto()
            .into_any_element();
        let warning = self.model.wrong_hardware().map(|words| {
            let (lead, rest) = guidance::first_sentence(&words);
            Notice::warning(lead.to_string(), rest.to_string()).draw("wrong-hardware")
        });
        let unlisted = self.model.port_unlisted(port).then(|| {
            let (lead, rest) = guidance::cant_watch(port);
            Notice::warning(lead, rest).draw("cant-watch")
        });
        let above = column()
            .child(heading("To install", Some(again)).mb_0())
            .child(text::body(loaded.friendly_title(self.model.signer_labels())))
            .children(warning)
            .children(unlisted)
            .child(text::muted(format!(
                "Installing erases everything on the display on {port}. The app asks before it starts."
            )));
        let below = column()
            .child(heading("About this Display firmware", None).mb_0())
            .child(text::small(fits))
            .children(man.summary.clone().map(maker_note))
            .child(who_signed(&signer))
            .children(maker);
        Some((above, below))
    }

    fn install_choose(&mut self, out: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let idle = self.model.busy.is_none();
        let mut out = out.child(text::muted(
            "Afterwards the display trusts the maker of the Display firmware you choose, so it can update over Wi-Fi.",
        ));
        // The official firmware that came with the app goes first: no file to find.
        let official = self.model.bundled().map(|b| {
            let man = &b.loaded.checked.manifest;
            let fits = self.model.fits_here(&man.device_type, &man.hardware_revisions);
            (b.version().to_string(), b.board.described(), fits)
        });
        let has_official = official.is_some();
        if let Some((version, board, fits)) = official {
            let button = Button::main(
                "install-official",
                format!("Use official Display firmware {version}"),
            )
            .enabled(idle)
            .on_click(|this: &mut Self, _, _| {
                this.model.use_bundled();
                this.start_details();
            })
            .draw(self, window, cx);
            out = out
                .child(text::body(format!(
                    "Official Display firmware {version} came with the app. It is for {board}."
                )))
                .children(made_for(fits))
                .child(div().flex().child(button))
                .child(heading("Display firmware from another maker", None).mb_0());
        }
        let file = if has_official {
            Button::secondary("install-file", "Choose a file…")
        } else {
            Button::main("install-file", "Choose a file…")
        }
        .enabled(idle)
        .on_click(|this: &mut Self, _, cx| {
            let opened = this.model.enrol.opened;
            this.prompt_open(cx, move |path| Picked::Package(path, opened));
        })
        .draw(self, window, cx);
        out = out.child(div().flex().child(file));
        let usable: Vec<PackageRow> = self
            .model
            .package_rows()
            .into_iter()
            .filter(PackageRow::for_usb_install)
            .collect();
        if !usable.is_empty() {
            // The one that came with the app isn't another to choose: the button above uses it.
            let another = usable.iter().any(|p| !p.came_with_app);
            let words = if another {
                "Or one on the hub"
            } else {
                "On the hub"
            };
            out = out.child(heading(words, None).mb_0());
        }
        let mut list = div().flex().flex_col();
        for (i, p) in usable.into_iter().enumerate() {
            let id = p.id.clone();
            let title = p.title();
            if p.came_with_app {
                let same =
                    text::small("The same official Display firmware as above. The hub has a copy of it.");
                list = list.child(list_row(
                    i == 0,
                    text::body(title),
                    vec![same.into_any_element()],
                    Vec::new(),
                ));
                continue;
            }
            let button = Button::secondary(format!("install-hub-{}", p.id), "Use this")
                .spoken(format!("Use {title}"))
                .small()
                .enabled(idle)
                .on_click(move |this: &mut Self, _, cx| {
                    let op = this.model.load_package(PackageSource::Hub(id.clone()));
                    this.run(op, cx);
                })
                .draw(self, window, cx);
            let hardware = hardware_words(&p.device_type, &p.hardware_revisions);
            let fits = self.model.fits_here(&p.device_type, &p.hardware_revisions);
            let mut lines = vec![text::small(format!("For {hardware}.")).into_any_element()];
            lines.extend(made_for(fits).map(IntoElement::into_any_element));
            lines.extend(signed_by(&p.signer));
            list = list.child(list_row(
                i == 0,
                text::body(title),
                lines,
                vec![button.into_any_element()],
            ));
        }
        out.child(list)
    }

    /// In Add a display: the keys waiting from an install, and a way to leave them out.
    fn pending_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.model.pending_keys()?.clone();
        if !self.model.keys_may_go(&p.port) {
            // Nothing to choose: they don't go, whichever port is chosen.
            let (lead, rest) = guidance::keys_withheld(&p.name, &p.port, !self.model.port_unlisted(&p.port));
            return Some(
                Notice::warning(lead, rest)
                    .draw("keys-withheld")
                    .into_any_element(),
            );
        }
        let mut keys: Vec<String> = Vec::new();
        for words in p.keys.iter().map(guidance::signer_words) {
            // Several may go by one name, as the official ones do.
            if !keys.contains(&words) {
                keys.push(words);
            }
        }
        // In the order they are named. The app vouches for the official ones itself.
        let prints: Vec<Div> = p
            .keys
            .iter()
            .filter(|k| p.include && k.kind != SignerKind::Official)
            .map(|k| {
                div()
                    .flex()
                    .flex_col()
                    .child(text::small(KEY_FINGERPRINT).text_color(c(TEXT_FAINT)))
                    .child(text::fingerprint(k.fingerprint.clone()))
            })
            .collect();
        let (lead, rest, label) = if p.include {
            (
                format!("{} will accept updates signed by {}.", p.name, keys.join("; ")),
                format!(
                    "Its maker's trusted firmware keys, which show who made an update, go to it on {} with these \
                     details. Without them it accepts no updates until its Display firmware is installed again.",
                    p.port
                ),
                "Leave them out",
            )
        } else {
            (
                format!(
                    "{} won't accept updates until its Display firmware is installed again.",
                    p.name
                ),
                "Its maker's trusted firmware keys are left out. With them, it accepts that maker's updates over Wi-Fi."
                    .to_string(),
                "Include them",
            )
        };
        let include = !p.include;
        let toggle = Button::secondary("pending-keys", label)
            .small()
            .enabled(self.model.busy.is_none())
            .on_click(move |this: &mut Self, _, _| this.model.include_pending_keys(include))
            .draw(self, window, cx);
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .flex_col()
                        .gap(px(4.0))
                        .min_w_0()
                        .child(text::small_lead(&lead, &rest))
                        .children(prints),
                )
                .child(toggle)
                .into_any_element(),
        )
    }

    // ---- 3: installing, sending and waiting ---------------------------------------------------------

    /// How far it has got, as a list with one of its steps lit.
    fn stages(&self, out: Div, waiting: bool) -> Div {
        let installing = matches!(self.model.enrol.stage, EnrolStage::Installing { .. });
        let at = self.model.install_progress();
        let (stages, now) = if self.model.shows_install() {
            // Sent again after an install, that is where it got to.
            guidance::install_stages(&at, waiting)
        } else {
            guidance::setup_stages(waiting)
        };
        let names: Vec<&str> = stages.iter().map(String::as_str).collect();
        let rail = step_rail("setup-stages", &names, now);
        out.child(
            div()
                .id("setup-progress")
                .role(Role::Status)
                .aria_label(SharedString::from(stages[now].clone()))
                .child(rail),
        )
        .when(installing, |d| {
            d.child(progress(
                "install-bar",
                "Display firmware installed",
                guidance::install_done(&at),
            ))
        })
        .when(!waiting, |d| {
            d.child(
                Notice::warning(
                    if installing {
                        "Don't unplug or turn off the display, and leave the app open until it finishes."
                    } else {
                        "Keep the cable plugged in, and leave the app open until it finishes."
                    },
                    "",
                )
                .draw("installing"),
            )
        })
    }

    /// The setup details are made, but the display hasn't taken them.
    fn ready_step(&mut self, out: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let left = self.model.setup_expires_in(Instant::now()).unwrap_or(0);
        let left = hub_core::short_duration(left.max(0));
        if self.model.enrol.route == Route::File {
            return out.child(text::muted(format!(
                "The setup details are ready, and work for {left} more. Save them as a file, then load it as the \
                 display maker's instructions say, before they run out. {}",
                guidance::OFFICIAL_NEEDS_USB
            )))
            .children(self.takes_a_place());
        }
        if self.model.may_have_joined() {
            // Most likely it has them, so only that is said, not how to send them again.
            return out.children(self.several_joined());
        }
        let keys = self.pending_keys(window, cx);
        let gone = self.model.port_gone().map(|port| {
            Notice::warning(
                format!("{port} isn't there now."),
                "Plug the display back in, or choose the port it is on.",
            )
            .draw("port-gone")
        });
        let waits = self.model.pending_keys().map(|p| p.port.as_str());
        let not_taken = guidance::if_not_taken(waits.is_some_and(|p| self.model.keys_may_go(p)));
        let ports = self.port_list(false, window, cx);
        let other = self.other_port(window, cx);
        out.child(text::muted(format!(
            "The setup details are ready, and work for {left} more. Sending them erases nothing. \
             {not_taken}"
        )))
        .children(self.takes_a_place())
        .children(keys)
        .children(gone)
        .child(ports)
        .child(other)
    }

    /// That displays have joined which may be this one, when the app can't tell.
    fn several_joined(&self) -> Option<AnyElement> {
        let n = self.model.several_joined()?;
        let called = self.model.names_sent(None).unwrap_or_default();
        let (lead, rest) = if n == 1 {
            (
                format!("A new display called {called} has checked in."),
                "The app can't tell whether it is this one, as another display was given that name before. If this \
                 display shows your pages, you can close this.",
            )
        } else {
            (
                format!("{n} new displays called {called} have checked in."),
                "The app can't tell them apart. If this display shows your pages, you can close this.",
            )
        };
        let notice = Notice::new(kit::Tone::Good, lead, rest);
        Some(notice.draw("several-joined").into_any_element())
    }

    fn waiting_step(&mut self, out: Div, how: &str) -> Div {
        let several = self.several_joined();
        if self.model.enrol.route == Route::File {
            return out.child(text::body(format!("{how}."))).children(several).child(text::muted(
                "Once the display has the file, it should join Wi-Fi and check in. Once it has, its card is under \
                 Displays. You can close this meanwhile.",
            ));
        }
        let out = self.stages(out, true);
        if several.is_some() {
            return out.children(several);
        }
        let now = Instant::now();
        if self.model.check_in_late(now) {
            let (lead, rest) = guidance::not_checked_in();
            return out.child(Notice::warning(lead, rest).draw("not-checked-in"));
        }
        if self.model.check_in_unknown(now) {
            return out.child(
                Notice::warning(
                    if self.model.online == Some(false) {
                        "The app can't reach the hub."
                    } else {
                        "The hub isn't giving the app an answer."
                    },
                    "So it can't tell whether the display has checked in. It goes on trying.",
                )
                .draw("not-checked-in"),
            );
        }
        // What to expect is part of what it says about a display left without its details.
        let told = self.model.says_whats_left();
        let again = self.model.enrol.replaces.is_some();
        out.children((!told).then(|| {
            text::muted(if again {
                // Its card from before is there already, so that would say nothing.
                "It should join Wi-Fi and check in within a minute or so, and this says so once it has. You can close \
                 this meanwhile."
            } else {
                "It should join Wi-Fi and check in within a minute or so. Once it has, its card is under Displays. \
                 You can close this meanwhile."
            })
        }))
    }

    /// After setup details that may have reached the display just installed on: that something has joined
    /// the hub since. Which display that is, only the person can tell.
    fn joined_meanwhile(&self) -> Option<AnyElement> {
        let joined = self.model.joined_meanwhile();
        let port = self.model.pending_keys()?.port.clone();
        if joined.is_empty() {
            return None;
        }
        let (lead, if_so) = guidance::joined_since(&joined, &port);
        let rest = format!("{if_so}, and you can close this.");
        let notice = Notice::new(crate::kit::Tone::Good, format!("{lead}."), rest);
        Some(notice.draw("joined-meanwhile").into_any_element())
    }

    /// After a reinstall: the card that is left from before it, and a way to remove that.
    fn old_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let (_, name) = self.model.old_card()?;
        let remove = Button::danger("remove-old", format!("Remove the old {name}"))
            .small()
            .enabled(self.model.busy.is_none())
            .on_click(|this: &mut Self, _, _| this.model.ask_remove_old())
            .draw(self, window, cx);
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    text::muted(format!(
                        "It came back as a new display, so the {name} from before still has a card of its own."
                    ))
                    .flex_1()
                    .min_w_0(),
                )
                .child(remove),
        )
    }
}

/// Whether firmware is for the hardware of the display that a list was opened from.
fn made_for(fits: Option<bool>) -> Option<Div> {
    let (words, ink) = if fits? {
        ("Made for this display's hardware.", GOOD_TEXT)
    } else {
        ("Not made for this display's hardware.", WARN_TEXT)
    };
    Some(text::small(words).text_color(c(ink)))
}

fn side_by_side(a: Div, b: Div) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(12.0))
        .child(div().flex_1().min_w_0().child(a))
        .child(div().flex_1().min_w_0().child(b))
}

/// Who signed a package, and the fingerprint to compare unless the app knows the key itself.
fn who_signed(s: &Signer) -> impl IntoElement {
    let lead = match &s.kind {
        SignerKind::Official => format!("Signed by {}", s.name()),
        SignerKind::Labelled(l) => format!("Signed by the key the hub calls \"{l}\""),
        SignerKind::Unknown => "Signed by a maker this app doesn't know".into(),
    };
    div()
        .id("install-signer")
        .role(Role::Group)
        .aria_label(format!(
            "Who signed it: {}, key fingerprint {}",
            s.name(),
            s.fingerprint
        ))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(text::body(lead))
        .child(text::small(KEY_FINGERPRINT).text_color(c(TEXT_FAINT)))
        .child(text::body(s.fingerprint.clone()).font_family(FONT_MONO))
        .when(s.kind != SignerKind::Official, |d| {
            d.child(
                Notice::warning(
                    "Compare this fingerprint with the one the maker publishes.",
                    "Look on their website or release page, and go on only if the two match.",
                )
                .draw("compare-fingerprint"),
            )
        })
}
