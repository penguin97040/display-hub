//! The dialogs over the window: questions before something is done, other firmware versions, adding
//! a display and installing firmware over USB. New page is with Pages. Wording and layout only; the steps and their
//! safeguards are the model's.

use std::time::Instant;

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, SharedString, Window};

use super::{nz_date, FieldId, Manager, Over};
use crate::firmware::{hardware_words, known_board, Signer, SignerKind, Trust, OFFICIAL_NAME};
use crate::guidance::{self, Tone as Said};
use crate::kit::tokens::*;
use crate::kit::{
    fact, fact_mono, fact_under, field_key, heading, list_row, text, Button, Dialog, Notice, TextField, Width,
};
use crate::model::{
    Busy, Closing, Confirm, EnrolStage, HubUpdate, InstallStage, PackageRow, PackageSays, PackageSource,
    Picked, Section, Unfinished,
};

const PORT_HINT: &str = "Such as COM5, /dev/ttyACM0 or /dev/cu.usbmodem1101.";

impl Manager {
    /// The dialog to show now, if any. A question comes first: it may be about the form under it,
    /// which is still there if the answer is Cancel.
    // One place for all of a dialog's own problems: a button pressed at the end of a long form that is
    // refused must be seen to be.
    pub(super) fn dialog(&mut self) -> Option<Dialog<Self>> {
        let working = match &self.model.busy {
            // Its dialog shows each step as it goes.
            Some(Busy::Installing { .. }) => None,
            // Said in the list of ports, while that is empty.
            Some(Busy::Ports) if self.model.enrol.ports.is_empty() => None,
            // A question that asks nothing of the hub doesn't wait for it.
            Some(_) if matches!(&self.model.confirm, Some(asked) if local(asked)) => None,
            Some(busy) if self.model.working() => Some(format!("{}…", busy.label())),
            _ => None,
        };
        Some(
            self.dialog_now()?
                .working(working)
                .above_buttons(|this, _, _| this.dialog_problem()),
        )
    }

    fn dialog_now(&mut self) -> Option<Dialog<Self>> {
        // Asked wherever the app is.
        if let Some(confirm @ Confirm::CloseWindow(_)) = self.model.confirm.clone() {
            return Some(question(confirm));
        }
        if !self.model.connected() {
            self.over = None;
            // Every question is about something on the hub.
            return None;
        }
        if let Some(confirm) = self.model.confirm.clone() {
            return Some(question(confirm));
        }
        if self.model.fw.install.open {
            return Some(self.install_dialog());
        }
        if self.model.enrol.open {
            return Some(self.enrol_dialog());
        }
        if self.model.new_page_shown() {
            return Some(self.new_page_dialog());
        }
        if self.model.helper.open && self.model.section == Section::Hub {
            return Some(self.helper_dialog());
        }
        if self.model.fw.publisher_open && self.model.section == Section::Settings {
            return Some(self.publisher_dialog());
        }
        match self.over.clone()? {
            Over::Versions(display) => self.versions_dialog(&display),
            Over::Details(display) => self.details_dialog(&display),
            Over::UpdateHub => Some(self.update_hub_dialog()),
        }
    }

    /// What went wrong with the form in the dialog, in the dialog, as the window's own notice is behind it
    /// (see `Manager::notice`), and what is wrong with the form that no field of it says.
    fn dialog_problem(&self) -> Option<AnyElement> {
        let asking = self.model.confirm.is_some();
        let n = self
            .model
            .notice
            .as_ref()
            .filter(|n| n.tone != Said::Done && !asking && self.model.form_in_dialog());
        let said = n.map(|n| self.said(n).draw("dialog-problem").into_any_element());
        let out: Vec<AnyElement> = said.into_iter().chain(self.unplaced_error()).collect();
        (!out.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .children(out)
                .into_any_element()
        })
    }

    // ---- other versions ----------------------------------------------------------------------------

    /// "Install another version": what else on the hub a display would accept.
    fn versions_dialog(&mut self, id: &str) -> Option<Dialog<Self>> {
        let id = id.to_string();
        let Some(fw) = self.model.display_firmware(&id, Instant::now()) else {
            self.over = None;
            return None;
        };
        let name = self.model.display_name(&id);
        let mut choices = Vec::new();
        if !fw.updating() {
            choices.extend(fw.available.iter().cloned());
            choices.extend(fw.others.iter().cloned());
        }
        let words = if fw.updating() {
            match (fw.can_cancel(), fw.started()) {
                (true, false) => "An update is already on its way to it. Cancel that on its card first, or wait for it to finish.",
                (true, true) => {
                    "Its last update hasn't finished. Give it a few more minutes, or cancel that on its card first."
                }
                _ => "It is installing an update now. Wait for that to finish.",
            }
        } else if fw.hub_unaware {
            "Update the hub software to update displays over Wi-Fi."
        } else if choices.is_empty() {
            "The hub has no other firmware this display would accept. You can add a firmware file under \
             Settings, Advanced."
        } else {
            "These are on the hub, made for this display's hardware and signed with a key it trusts."
        };
        Some(
            Dialog::new("versions", format!("Install another version on {name}"))
                .start_on("cancel")
                .on_close(|this: &mut Self, _, _| this.close_over())
                .body(move |this, window, cx| {
                    let mut list = div().flex().flex_col();
                    for (i, choice) in choices.into_iter().enumerate() {
                        let mut facts = Vec::new();
                        if choice.pre_release {
                            facts.push("Pre-release.");
                        }
                        if choice.older {
                            facts.push("Older than what it runs.");
                        }
                        let mut lines = Vec::new();
                        if !facts.is_empty() {
                            lines.push(text::small(facts.join(" ")).into_any_element());
                        }
                        lines.extend(signed_by(&choice.signer));
                        let (display, package) = (id.clone(), choice.package_id.clone());
                        let install = Button::secondary(format!("version-{package}"), "Install")
                            .spoken(format!("Install {}", choice.version))
                            .small()
                            .enabled(!this.model.working())
                            .on_click(move |this: &mut Self, _, _| {
                                this.over = None;
                                this.model.ask_update(&display, &package, Instant::now());
                            })
                            .draw(this, window, cx);
                        list = list.child(list_row(
                            i == 0,
                            text::body(choice.version.clone()),
                            lines,
                            vec![install.into_any_element()],
                        ));
                    }
                    column().child(text::muted(words)).child(list)
                })
                .buttons(|this, window, cx| vec![this.over_button("Cancel", window, cx)]),
        )
    }

    /// Closes a dialog that only the window keeps, with what its Copy button said.
    fn close_over(&mut self) {
        self.over = None;
        self.model.note_copied(None);
    }

    /// The button that does that.
    fn over_button(
        &mut self,
        label: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Button::secondary("cancel", label)
            .on_click(|this: &mut Self, _, _| this.close_over())
            .draw(self, window, cx)
            .into_any_element()
    }

    /// "Display details": what someone needs to pick firmware for a display, or to report a problem.
    fn details_dialog(&mut self, id: &str) -> Option<Dialog<Self>> {
        let Some((d, fw)) = self
            .model
            .displays()
            .iter()
            .find(|d| d.id == id)
            .cloned()
            .zip(self.model.display_firmware(id, Instant::now()))
        else {
            self.over = None;
            return None;
        };
        Some(
            Dialog::new("details", format!("{}'s details", d.name))
                .width(Width::Wide)
                .start_on("cancel")
                .on_close(|this: &mut Self, _, _| this.close_over())
                .body(move |_, _, _| {
                    let mut facts = div().flex().flex_col();
                    match &d.device {
                        Some(info) => {
                            let board = known_board(&info.device_type, &info.hardware_revision);
                            facts = facts
                                .children(board.map(|b| fact("Hardware", b)))
                                .child(fact_mono("Display type", info.device_type.clone()))
                                .child(fact_mono("Hardware revision", info.hardware_revision.clone()));
                        }
                        None => {
                            facts = facts.child(fact(
                                "Hardware",
                                "Not known yet. The display says when it checks in.",
                            ));
                        }
                    }
                    facts = facts
                        .child(fact_mono("Display ID", d.id.clone()))
                        .child(fact("Added", nz_date(d.enrolled_at)));
                    let mut firmware = div().flex().flex_col().gap(px(8.0));
                    if let Some(version) = &fw.version {
                        firmware = firmware.child(fact("Installed", version.clone()));
                    }
                    firmware = match (&fw.signed_by, &fw.version) {
                        (Some(signer), _) => firmware.child(key("Signed by", signer)),
                        // Only a copy on the hub tells who signed it.
                        (None, Some(_)) => firmware.child(fact(
                            "Signed by",
                            "Not known: the hub has no copy of this version to compare with.",
                        )),
                        (None, None) => firmware,
                    };
                    firmware = match &fw.trust {
                        Trust::NotReported => {
                            firmware.child(fact("Trusts", "It hasn't said which keys it trusts."))
                        }
                        Trust::NoKeys => {
                            firmware.child(fact("Trusts", "No keys, so it refuses every update over Wi-Fi."))
                        }
                        Trust::Keys(keys) => firmware.children(
                            keys.iter()
                                .enumerate()
                                .map(|(i, k)| key(if i == 0 { "Trusts" } else { "" }, k)),
                        ),
                    };
                    column()
                        .child(facts)
                        .child(heading("Display firmware", None).mb_0())
                        .child(firmware)
                })
                .buttons(|this, window, cx| vec![this.over_button("Close", window, cx)]),
        )
    }

    /// "How to update the hub": the installer upgrades a hub it finds (`docs/install.md`, Upgrading).
    fn update_hub_dialog(&mut self) -> Dialog<Self> {
        let version = env!("CARGO_PKG_VERSION");
        let update = self.model.hub_update(version);
        let hub = self
            .model
            .last
            .as_ref()
            .map(|r| r.status.version.clone())
            .unwrap_or_default();
        let dialog = Dialog::new("update-hub", "How to update the hub")
            .width(Width::Wide)
            .on_close(|this: &mut Self, _, _| this.close_over());
        let dialog = match update {
            HubUpdate::Offered => dialog
                .start_on("update-hub-copy")
                .body(move |this, window, cx| this.update_hub_steps(version, window, cx)),
            HubUpdate::AppOlder => dialog.start_on("cancel").body(move |_, _, _| {
                column()
                    .child(
                        Notice::warning(
                            "Update this app first.",
                            format!("The hub runs {hub}, which is newer than this app ({version})."),
                        )
                        .draw("update-app-first"),
                    )
                    .child(text::muted(
                        "This app's update command would put older hub software on the Pi. That can't read the newer \
                         hub's data, so the hub would stop. Get the newest app, then come back here for its command.",
                    ))
            }),
            HubUpdate::Unreadable => dialog.start_on("cancel").body(move |_, _, _| {
                column()
                    .child(text::body(format!(
                        "The hub gives its version as \"{hub}\", which this app can't compare with its own ({version})."
                    )))
                    .child(text::muted_code(
                        "If the hub is newer, this app's update command would put older hub software on the Pi, which \
                         can't read the newer hub's data. So the app only gives that command for a hub it knows isn't \
                         newer. The steps for upgrading by hand are in `docs/deploy-raspberry-pi.md`.",
                    ))
            }),
            HubUpdate::NotKnown => dialog.start_on("cancel").body(|_, _, _| {
                column().child(text::muted(
                    "The hub hasn't answered yet, so this app can't tell which version it runs. The steps depend on \
                     that, and appear here when it answers.",
                ))
            }),
        };
        dialog.buttons(|this, window, cx| vec![this.over_button("Close", window, cx)])
    }

    /// The command for a hub that runs this app's version or an older one.
    fn update_hub_steps(&mut self, version: &str, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let how = if self.model.install_downloads() {
            format!(
                "Run this on the Pi, in a terminal there or over SSH. It downloads the hub software {version}, the \
                 same version as this app, checks the download and installs it."
            )
        } else {
            "Copy the new `display-hub-pi` folder onto the Pi, as in `docs/deploy-raspberry-pi.md`. Then run this on \
             the Pi, in the folder that holds it."
                .to_string()
        };
        let command = self.model.install_command();
        let copy = self.copy_command("update-hub-copy", command, window, cx);
        column()
            .child(text::muted_code(&how))
            .child(copy)
            .child(text::muted(
                "The installer finds the hub that is already there, backs it up, replaces its programs and restarts \
                 it. Your pages, displays, helpers and settings are kept, and this app stays connected. Displays \
                 carry on by themselves at their next check-in.",
            ))
            .child(text::small(
                "Keep the app and the hub on the same version. To move to a newer one, update this app first, then come \
                 back here for that version's command.",
            ))
    }

    // ---- add a display -----------------------------------------------------------------------------

    fn enrol_dialog(&mut self) -> Dialog<Self> {
        let stage = self.model.enrol.stage.clone();
        let installed = self.model.pending_keys().map(|p| p.name.clone());
        let title = match &stage {
            EnrolStage::Form | EnrolStage::Ready if installed.is_some() => {
                format!("Finish setting up {}", installed.unwrap_or_default())
            }
            EnrolStage::Form => "Add a display".to_string(),
            EnrolStage::Ready => "Send the setup details".into(),
            EnrolStage::Waiting { .. } => "Waiting for the display".into(),
            EnrolStage::Joined { name } => format!("{name} is set up"),
        };
        let buttons = stage.clone();
        let step = match &stage {
            EnrolStage::Form => 0,
            EnrolStage::Ready => 1,
            EnrolStage::Waiting { .. } | EnrolStage::Joined { .. } => 2,
        };
        Dialog::new("enrol", title)
            .at(step)
            .width(Width::Wide)
            .start_on(field_key::<Self>(FieldId::EnrolName))
            .on_close(|this: &mut Self, _, _| this.model.escape())
            .body(move |this, window, cx| {
                let out = column().children(this.joined_meanwhile());
                match stage {
                    EnrolStage::Form => this.enrol_form(out, window, cx),
                    EnrolStage::Ready => this.enrol_ready(out, window, cx),
                    EnrolStage::Waiting { how } => out
                        .child(text::body(format!("{how}.")))
                        .child(text::muted(
                        "It joins Wi-Fi and checks in with the hub. You can close this: its card appears by \
                             itself.",
                    )),
                    EnrolStage::Joined { .. } => out
                        .child(text::muted(
                            "It has checked in with the hub, and shows your pages from its next check-in.",
                        ))
                        .children(this.old_card(window, cx)),
                }
            })
            .buttons(move |this, window, cx| {
                let idle = this.model.busy.is_none();
                // After an install, there is that display to finish first.
                let installed = this.model.pending_keys().is_some();
                // The dialog has said it can be closed, so nothing is cancelled.
                let done = !this.model.joined_meanwhile().is_empty();
                let close = if done { "Close" } else { "Cancel" };
                let mut out = Vec::new();
                match buttons {
                    EnrolStage::Form | EnrolStage::Ready if installed => out.push(
                        Button::link("enrol-another", "Set up a different display")
                            .enabled(idle)
                            .on_click(|this: &mut Self, _, _| this.model.set_up_another())
                            .draw(this, window, cx)
                            .into_any_element(),
                    ),
                    _ => {}
                }
                match buttons {
                    EnrolStage::Form => {
                        if !installed {
                            out.push(
                                Button::link("enrol-install", "Install firmware first…")
                                    .enabled(idle)
                                    .on_click(|this: &mut Self, _, _| {
                                        this.model.close_enrol();
                                        this.model.open_install();
                                    })
                                    .draw(this, window, cx)
                                    .into_any_element(),
                            );
                        }
                        out.push(div().flex_1().into_any_element());
                        out.push(this.close_button(close, window, cx));
                        out.push(
                            Button::main("enrol-create", "Create setup details")
                                .enabled(idle)
                                .on_click(|this: &mut Self, _, cx| this.send_form(FieldId::EnrolName, cx))
                                .draw(this, window, cx)
                                .into_any_element(),
                        );
                    }
                    EnrolStage::Ready => {
                        out.push(
                            Button::link("bundle-save", "Save as a file…")
                                .enabled(idle)
                                .on_click(|this: &mut Self, _, cx| this.prompt_save(cx))
                                .draw(this, window, cx)
                                .into_any_element(),
                        );
                        out.push(div().flex_1().into_any_element());
                        out.push(this.close_button(close, window, cx));
                    }
                    EnrolStage::Waiting { .. } => out.push(this.close_button("Close", window, cx)),
                    EnrolStage::Joined { .. } => out.push(this.close_button("Done", window, cx)),
                }
                out
            })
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

    /// Does what Escape does.
    pub(super) fn close_button(
        &mut self,
        label: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Button::secondary("cancel", label)
            .enabled(!self.model.working())
            .on_click(|this: &mut Self, _, _| this.model.escape())
            .draw(self, window, cx)
            .into_any_element()
    }

    fn enrol_form(&mut self, out: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let keys = self.pending_keys(window, cx);
        let installed = keys.is_some();
        let name = TextField::new(FieldId::EnrolName, "Display name")
            .error(self.wrong_with(FieldId::EnrolName))
            .draw(self, window, cx);
        let ssid = TextField::new(FieldId::Ssid, "Wi-Fi network (2.4 GHz)")
            .hint(if installed {
                "Installing erased the display's Wi-Fi settings."
            } else {
                "Leave empty if the display already has Wi-Fi."
            })
            .error(self.wrong_with(FieldId::Ssid))
            .draw(self, window, cx);
        let password = TextField::new(FieldId::Password, "Wi-Fi password")
            .hint("Empty for an open network.")
            .error(self.wrong_with(FieldId::Password))
            .draw(self, window, cx);
        out.child(text::muted(if installed {
            "Keep the display plugged into this computer. The app sends it the hub's details, a one-time secret and \
             your Wi-Fi settings."
        } else {
            "Plug the display into this computer with a USB cable. The app sends it the hub's details, a one-time \
             secret and your Wi-Fi settings, if you give them."
        }))
        .child(name)
        .child(side_by_side(ssid, password))
        .children(keys)
        .when(!installed, |d| {
            d.child(
                text::small("If the display has no firmware yet, choose Install firmware first.")
                    .text_color(c(TEXT_FAINT)),
            )
        })
    }

    fn enrol_ready(&mut self, out: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let left = self.model.setup_expires_in(Instant::now()).unwrap_or(0);
        let keys = self.pending_keys(window, cx);
        let ports = self.ports("Send to", "send", window, cx, |this, port, cx| {
            let op = this.model.send_usb(port);
            this.run(op, cx);
        });
        let other = TextField::new(FieldId::OtherPort, "Or type a port")
            .hint(format!("{PORT_HINT} Enter sends."))
            .mono()
            .draw(self, window, cx);
        out.child(text::muted(format!(
            "The setup details are ready, and work for {} more. Choose the display's port.",
            hub_core::short_duration(left.max(0))
        )))
        .children(keys)
        .child(ports)
        .child(other)
    }

    /// The serial ports, each with a button that does `on` to it, and Look again.
    fn ports(
        &mut self,
        verb: &str,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &str, &mut Context<Self>) + Copy + 'static,
    ) -> Div {
        let idle = self.model.busy.is_none();
        let again = Button::link(format!("{id}-rescan"), "Look again")
            .enabled(idle)
            .on_click(|this: &mut Self, _, cx| {
                let op = this.model.look_again();
                this.run(op, cx);
            })
            .draw(self, window, cx)
            .ml_auto()
            .into_any_element();
        let ports = self.model.enrol.ports.clone();
        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(heading("USB ports", Some(again)).mb_0());
        if ports.is_empty() {
            let words = if self.model.busy == Some(crate::model::Busy::Ports) {
                "Looking for USB ports."
            } else {
                "No serial ports found. Check the cable carries data, not only power, then look again."
            };
            list = list.child(text::muted(words));
        }
        for (i, p) in ports.into_iter().enumerate() {
            let port = p.name.clone();
            let go = Button::secondary(format!("{id}-{i}"), format!("{verb} {}", p.name))
                .enabled(idle)
                .on_click(move |this: &mut Self, _, cx| on(this, &port, cx))
                .draw(self, window, cx);
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(go)
                    .child(text::small(p.description).flex_1().min_w_0().truncate()),
            );
        }
        list
    }

    /// In Add a display: the keys waiting from an install, and a way to leave them out.
    fn pending_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.model.pending_keys()?.clone();
        let keys: Vec<String> = p.keys.iter().map(guidance::signer_words).collect();
        // In the order they are named. The app vouches for the official ones itself.
        let prints = p
            .keys
            .iter()
            .filter(|k| p.include && k.kind != SignerKind::Official);
        let prints: Vec<Div> = prints.map(|k| text::fingerprint(k.fingerprint.clone())).collect();
        let (lead, rest, label) = if p.include {
            (
                format!("{} will trust keys from {}.", p.name, keys.join("; ")),
                format!(
                    "They come from the firmware just installed on {0}, and go only to {0} over USB. If you set it up \
                     from a saved file instead, it keeps the keys it already trusts, and with none it accepts no \
                     updates until it gets keys over USB.",
                    p.port
                ),
                "Leave them out",
            )
        } else {
            (
                format!(
                    "The keys from the firmware just installed on {} ({}) are left out.",
                    p.name, p.port
                ),
                "The display keeps the keys it already trusts, if any. With none, it accepts no updates until it \
                 gets keys over USB."
                    .into(),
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

    // ---- install firmware over USB -----------------------------------------------------------------

    fn install_dialog(&mut self) -> Dialog<Self> {
        let stage = self.model.fw.install.stage.clone();
        let title = match &stage {
            InstallStage::Choose if self.model.fw.install.display.is_some() => {
                "Reinstall firmware over USB".to_string()
            }
            InstallStage::Choose => "Install firmware over USB".into(),
            InstallStage::Ready => self
                .model
                .fw
                .install
                .loaded
                .as_ref()
                .map_or_else(String::new, |l| {
                    format!("Install {}", l.friendly_title(self.model.signer_labels()))
                }),
            InstallStage::Running { port } => format!("Installing on {port}"),
            InstallStage::Done { name, .. } => format!("{name} is installed"),
        };
        let step = match &stage {
            InstallStage::Choose => 0,
            InstallStage::Ready => 1,
            InstallStage::Running { .. } | InstallStage::Done { .. } => 2,
        };
        let dialog = Dialog::new("install", title)
            .at(step)
            .width(Width::Wide)
            .start_on("cancel");
        if let InstallStage::Running { .. } = stage {
            // Nothing closes it: stopping part way would leave the display with no firmware.
            return dialog.body(|this: &mut Self, _, _| {
                let step = guidance::install_step(&this.model.install_progress());
                column()
                    .child(
                        div()
                            .id("install-progress")
                            .role(Role::Status)
                            .aria_label(SharedString::from(step.clone()))
                            .child(text::body(step)),
                    )
                    .child(
                        Notice::warning(
                            "Keep the cable plugged in, and leave the app open until it finishes.",
                            "",
                        )
                        .draw("installing"),
                    )
            });
        }
        let buttons = stage.clone();
        dialog
            .on_close(|this: &mut Self, _, _| this.model.escape())
            .body(move |this, window, cx| {
                let out = column();
                match stage {
                    InstallStage::Ready => this.install_ready(out, window, cx),
                    InstallStage::Done { port, .. } => {
                        let next = if matches!(this.model.enrol.stage, EnrolStage::Joined { .. }) {
                            "It has joined the hub, and its card is under Displays."
                        } else {
                            "It joins Wi-Fi and checks in with the hub, and then its card appears under Displays."
                        };
                        out.child(text::muted(format!(
                            "The display on {port} has its new firmware, its setup details and its maker's keys. {next}"
                        )))
                        .children(this.old_card(window, cx))
                    }
                    _ => this.install_choose(out, window, cx),
                }
            })
            .buttons(move |this, window, cx| {
                let mut out = Vec::new();
                let close = match buttons {
                    InstallStage::Done { .. } => "Done",
                    _ => "Cancel",
                };
                if buttons == InstallStage::Ready {
                    out.push(
                        Button::link("install-again", "Choose another package")
                            .enabled(this.model.busy.is_none())
                            .on_click(|this: &mut Self, _, _| this.model.choose_again())
                            .draw(this, window, cx)
                            .into_any_element(),
                    );
                    out.push(div().flex_1().into_any_element());
                }
                out.push(this.close_button(close, window, cx));
                out
            })
    }

    fn install_choose(&mut self, out: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let idle = self.model.busy.is_none();
        let display = self.model.fw.install.display.clone();
        let words = match &display {
            Some(id) => format!(
                "This puts firmware on {0} again from the start. Afterwards it trusts its maker's keys, so it can \
                 update over Wi-Fi. {0} comes back as a new card with every page ticked, and you can then remove the \
                 old card.",
                self.model.display_name(id)
            ),
            None => "For a new display, or one that trusts no firmware keys. Afterwards the display trusts its \
                     maker's keys, so it can update over Wi-Fi."
                .into(),
        };
        let mut out = out.child(text::muted(words)).child(
            Notice::warning(
                "Installing erases everything on the display.",
                "It needs its name and your Wi-Fi again.",
            )
            .draw("erase-warning"),
        );
        // The official firmware that came with the app goes first: no file to find.
        let official = self.model.bundled().map(|b| {
            let man = &b.loaded.checked.manifest;
            let fits = display
                .as_ref()
                .and_then(|d| self.model.made_for(d, &man.device_type, &man.hardware_revisions));
            (b.version().to_string(), b.board.described(), fits)
        });
        let has_official = official.is_some();
        if let Some((version, board, fits)) = official {
            let button = Button::main("install-official", format!("Use official firmware {version}"))
                .enabled(idle)
                .on_click(|this: &mut Self, _, cx| {
                    let op = this.model.use_bundled();
                    this.run(op, cx);
                })
                .draw(self, window, cx);
            out = out
                .child(text::body(format!(
                    "Official firmware {version} came with the app. It is for {board}."
                )))
                .children(made_for(fits))
                .child(div().flex().child(button))
                .child(heading("Firmware from another maker", None).mb_0());
        }
        let file = if has_official {
            Button::secondary("install-file", "Choose a file…")
        } else {
            Button::main("install-file", "Choose a file…")
        }
        .enabled(idle)
        .on_click(|this: &mut Self, _, cx| {
            this.prompt_open(cx, Picked::Package);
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
            out = out.child(heading("Or one on the hub", None).mb_0());
        }
        let mut list = div().flex().flex_col();
        for (i, p) in usable.into_iter().enumerate() {
            let id = p.id.clone();
            let title = p.title();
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
            let fits = display
                .as_ref()
                .and_then(|d| self.model.made_for(d, &p.device_type, &p.hardware_revisions));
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

    /// A package is chosen: who signed it, the display's details, and the port.
    fn install_ready(&mut self, out: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some((loaded, signer)) = self
            .model
            .fw
            .install
            .loaded
            .clone()
            .zip(self.model.install_signer())
        else {
            return out;
        };
        let man = &loaded.checked.manifest;
        let mut fits = format!(
            "For {}.",
            hardware_words(&man.device_type, &man.hardware_revisions)
        );
        if let Some(u) = &man.usb_install {
            fits.push_str(&format!(
                " It needs an {} board with at least {} MB of flash.",
                u.chip,
                u.min_flash_bytes / (1024 * 1024)
            ));
        }
        let maker = self.model.asks_maker().then(|| {
            TextField::new(FieldId::InstallMaker, "Your name for this maker (optional)")
                .hint("Saved on the hub, so displays and packages signed with this key show it.")
                .error(self.wrong_with(FieldId::InstallMaker))
                .draw(self, window, cx)
        });
        let name = TextField::new(FieldId::InstallName, "Display name")
            .error(self.wrong_with(FieldId::InstallName))
            .draw(self, window, cx);
        let ssid = TextField::new(FieldId::InstallSsid, "Wi-Fi network (2.4 GHz)")
            .hint("Installing erases the display's Wi-Fi settings.")
            .error(self.wrong_with(FieldId::InstallSsid))
            .draw(self, window, cx);
        let password = TextField::new(FieldId::InstallPassword, "Wi-Fi password")
            .hint("Empty for an open network.")
            .error(self.wrong_with(FieldId::InstallPassword))
            .draw(self, window, cx);
        let ports = self.ports(
            "Erase and install on",
            "install-port",
            window,
            cx,
            |this, port, cx| {
                this.wrong = None;
                let op = this.model.ask_install(port);
                this.run(op, cx);
            },
        );
        let other = TextField::new(FieldId::InstallPort, "Or type a port")
            .hint(format!("{PORT_HINT} Enter goes on."))
            .mono()
            .draw(self, window, cx);
        let warning = self.model.wrong_hardware().map(|words| {
            let (lead, rest) = guidance::first_sentence(&words);
            Notice::warning(lead.to_string(), rest.to_string()).draw("wrong-hardware")
        });
        out.children(warning)
            .child(text::small(fits))
            .children(man.summary.clone().map(maker_note))
            .child(who_signed(&signer))
            .children(maker)
            .child(name)
            .child(side_by_side(ssid, password))
            .child(ports)
            .child(other)
            .child(
                text::small(
                    "If the board isn't found in download mode: unplug the cable, hold the BOOT button while you \
                     plug it back in, then let go.",
                )
                .text_color(c(TEXT_FAINT)),
            )
    }
}

/// Whether its answer asks nothing of the hub, so that it needn't wait for a save under way.
fn local(confirm: &Confirm) -> bool {
    matches!(confirm, Confirm::DiscardEdit { .. } | Confirm::CloseWindow(_))
}

/// A question before something is done: Cancel, and the button that does it.
fn question(confirm: Confirm) -> Dialog<Manager> {
    let (title, detail, action) = confirm.question();
    // The second question about the same update, and one about closing the window, are dialogs of their own,
    // so focus starts on Cancel again and a second Enter can't answer them.
    let id = match confirm {
        Confirm::UpdateAgain { .. } => "confirm-again",
        Confirm::CloseWindow(_) => "confirm-close",
        _ => "confirm",
    };
    let update = matches!(confirm, Confirm::Update { .. } | Confirm::UpdateAgain { .. });
    let local = local(&confirm);
    // What the button that changes nothing says, where Cancel could mean either answer.
    let stay = match &confirm {
        Confirm::StopSetup { .. } => "Keep setting up",
        Confirm::CloseWindow(Closing { leaves, .. }) => match leaves {
            Some(Unfinished::Installing { .. }) => "Keep installing",
            Some(Unfinished::Setup { .. }) => "Keep setting up",
            None => "Keep the app open",
        },
        _ => "Cancel",
    };
    let wrong_hardware = match &confirm {
        Confirm::Install { wrong_hardware, .. } => wrong_hardware.clone(),
        _ => None,
    };
    // An update's question, in order: when it starts, who signed firmware that isn't official, the
    // warning, and what happens if it goes wrong.
    let (fallback, signed) = match &confirm {
        Confirm::Update { fallback, signed, .. } => (Some(fallback.clone()), signed.clone()),
        _ => (None, None),
    };
    let says = confirm.package_says().cloned();
    let commands = confirm.commands();
    Dialog::new(id, title)
        .width(if says.is_some() || commands.is_some() {
            Width::Wide
        } else {
            Width::Normal
        })
        .over()
        .start_on("cancel")
        .on_close(|this: &mut Manager, _, _| this.model.confirm_no())
        .body(move |this, window, cx| {
            let mut run = Vec::new();
            if let Some((words, commands)) = commands {
                run.push(text::muted_code(words));
                for line in commands {
                    run.push(this.command(line, line, window, cx));
                }
            }
            column()
                .children(wrong_hardware.map(|words| {
                    let (lead, rest) = guidance::first_sentence(&words);
                    Notice::warning(lead.to_string(), rest.to_string()).draw("wrong-hardware")
                }))
                .children(detail.split("\n\n").map(|p| text::muted(p.to_string())))
                .children(signed.map(|words| {
                    let (lead, rest) = guidance::first_sentence(&words);
                    Notice::warning(lead.to_string(), rest.to_string()).draw("not-official")
                }))
                .children(run)
                .when_some(fallback, |d, fallback| {
                    d.child(
                        Notice::warning("Once it starts, don't unplug the display or turn it off.", "")
                            .draw("update-warning"),
                    )
                    .child(text::muted(fallback))
                })
                .children(says.as_ref().map(package_says))
        })
        .buttons(move |this, window, cx| {
            let yes = if update {
                Button::main("confirm-yes", action)
            } else {
                Button::danger_final("confirm-yes", action)
            };
            vec![
                Button::secondary("cancel", stay)
                    .on_click(|this: &mut Manager, _, _| this.model.confirm_no())
                    .draw(this, window, cx)
                    .into_any_element(),
                yes.enabled(local || this.model.busy.is_none())
                    .on_click(|this: &mut Manager, window, cx| {
                        let op = this.model.confirm_yes();
                        if this.model.closing {
                            window.remove_window();
                            return;
                        }
                        this.run(op, cx);
                    })
                    .draw(this, window, cx)
                    .into_any_element(),
            ]
        })
}

/// Who signed firmware that isn't official, with the fingerprint to compare on a line of its own. Official
/// firmware is vouched for by the app itself.
pub(super) fn signed_by(s: &Signer) -> Vec<AnyElement> {
    if s.kind == SignerKind::Official {
        return Vec::new();
    }
    vec![
        text::small(format!("Signed by {}.", guidance::signer_words(s))).into_any_element(),
        text::fingerprint(s.fingerprint.clone()).into_any_element(),
    ]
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

/// A key in Display details: whose it is, then its fingerprint.
fn key(name: &'static str, s: &Signer) -> Div {
    div()
        .flex()
        .flex_col()
        .child(fact(
            name,
            match &s.kind {
                SignerKind::Official => OFFICIAL_NAME.to_string(),
                _ => s.name(),
            },
        ))
        .child(fact_under(text::fingerprint(s.fingerprint.clone())))
}

pub(super) fn column() -> Div {
    div().flex().flex_col().gap(px(12.0))
}

fn side_by_side(a: Div, b: Div) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(12.0))
        .child(div().flex_1().min_w_0().child(a))
        .child(div().flex_1().min_w_0().child(b))
}

/// The maker's own words about a release, marked as theirs and kept apart from the app's.
pub(super) fn maker_note(note: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(text::small("The maker's note").text_color(c(TEXT_FAINT)))
        .child(text::muted(note))
}

/// What a package says about itself: each value as the maker wrote it, then the maker's note.
fn package_says(says: &PackageSays) -> impl IntoElement {
    let mut out = div()
        .id("package-says")
        .role(Role::Group)
        .aria_label("What the package says about itself")
        .flex()
        .flex_col()
        .gap(px(6.0));
    if !says.facts.is_empty() {
        out = out.child(heading("What the package says about itself", None).mb_0());
    }
    for (what, value) in &says.facts {
        out = out.child(
            div()
                .flex()
                .gap(px(8.0))
                .child(text::small(what.clone()).flex_none())
                .child(text::small(format!("\"{value}\"")).flex_1().min_w_0()),
        );
    }
    out.children(says.note.clone().map(maker_note))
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
            "Who signed it: {}, fingerprint {}",
            s.name(),
            s.fingerprint
        ))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(text::body(lead))
        .child(text::small("Key fingerprint").text_color(c(TEXT_FAINT)))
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
