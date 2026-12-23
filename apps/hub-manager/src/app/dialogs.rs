//! The dialogs over the window: questions before something is done, other firmware versions, adding
//! a display and installing firmware over USB. New page is with Pages. Wording and layout only; the steps and their
//! safeguards are the model's.

use std::time::Instant;

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, SharedString, Window};

use super::firmware_view::signer_text;
use super::{notice_tone, FieldId, Manager};
use crate::firmware::{Signer, SignerKind};
use crate::guidance::{self, Tone as Said};
use crate::kit::tokens::*;
use crate::kit::{field_key, heading, text, Button, Dialog, Notice, TextField, Tone, Width};
use crate::model::{Confirm, EnrolStage, InstallStage, PackageRow, PackageSays, PackageSource};

const PORT_HINT: &str = "Such as COM5, /dev/ttyACM0 or /dev/cu.usbmodem1101.";

impl Manager {
    /// The dialog to show now, if any. A question comes first: it may be about the form under it,
    /// which is still there if the answer is Cancel.
    pub(super) fn dialog(&mut self) -> Option<Dialog<Self>> {
        if let Some(confirm) = self.model.confirm.clone() {
            return Some(question(confirm));
        }
        if !self.model.connected() {
            return None;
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
        self.versions_dialog()
    }

    /// What went wrong with the form in the dialog, in the dialog: the window's own notice is behind
    /// it. See also `Manager::notice`.
    pub(super) fn problem_here(&self) -> Option<AnyElement> {
        let n = self.model.notice.as_ref().filter(|n| n.tone != Said::Done)?;
        Some(
            Notice::new(notice_tone(n.tone), format!("{}.", n.title), n.detail.clone())
                .draw("dialog-problem")
                .into_any_element(),
        )
    }

    // ---- other versions ----------------------------------------------------------------------------

    /// "Install another version": what else on the hub a display would accept.
    fn versions_dialog(&mut self) -> Option<Dialog<Self>> {
        let id = self.versions_for.clone()?;
        let Some(fw) = self.model.display_firmware(&id, Instant::now()) else {
            self.versions_for = None;
            return None;
        };
        let name = self.model.display_name(&id);
        let mut choices = Vec::new();
        if !fw.updating() {
            choices.extend(fw.available.iter().cloned());
            choices.extend(fw.others.iter().cloned());
        }
        let words = if fw.updating() {
            "An update is already on its way to it. Wait for that to finish, or cancel it first."
        } else if fw.hub_unaware {
            "Update the hub software to update displays over Wi-Fi."
        } else if choices.is_empty() {
            "The hub has no other firmware this display would accept. You can add a firmware file under Settings."
        } else {
            "These are on the hub, and signed with a key this display trusts."
        };
        Some(
            Dialog::new("versions", format!("Install another version on {name}"))
                .start_on("cancel")
                .on_close(|this: &mut Self, _, _| this.versions_for = None)
                .body(move |this, window, cx| {
                    let mut out = column().child(text::muted(words));
                    for choice in choices {
                        let mut facts = vec![format!("Signed by {}", signer_text(&choice.signer))];
                        if choice.older {
                            facts.insert(0, "Older".into());
                        }
                        if choice.pre_release {
                            facts.insert(0, "Pre-release".into());
                        }
                        let (display, package) = (id.clone(), choice.package_id.clone());
                        let install = Button::secondary(
                            format!("version-{package}"),
                            format!("Install {}", choice.version),
                        )
                        .small()
                        .enabled(!this.model.working())
                        .on_click(move |this: &mut Self, _, _| {
                            this.versions_for = None;
                            this.model.ask_update(&display, &package, Instant::now());
                        })
                        .draw(this, window, cx);
                        out = out.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_1()
                                        .flex_col()
                                        .min_w_0()
                                        .child(text::body(choice.version.clone()))
                                        .child(text::small(facts.join(". "))),
                                )
                                .child(install),
                        );
                    }
                    out
                })
                .buttons(|this, window, cx| {
                    vec![Button::secondary("cancel", "Cancel")
                        .on_click(|this: &mut Self, _, _| this.versions_for = None)
                        .draw(this, window, cx)
                        .into_any_element()]
                }),
        )
    }

    // ---- add a display -----------------------------------------------------------------------------

    fn enrol_dialog(&mut self) -> Dialog<Self> {
        let stage = self.model.enrol.stage.clone();
        let title = match &stage {
            EnrolStage::Form => "Add a display".to_string(),
            EnrolStage::Ready => "Send the setup details".into(),
            EnrolStage::Waiting { .. } => "Waiting for the display".into(),
            EnrolStage::Joined { name } => format!("{name} is set up"),
        };
        let buttons = stage.clone();
        Dialog::new("enrol", title)
            .width(Width::Wide)
            .start_on(field_key::<Self>(FieldId::EnrolName))
            .on_close(|this: &mut Self, _, _| this.model.escape())
            .body(move |this, window, cx| {
                let out = column().children(this.problem_here());
                match stage {
                    EnrolStage::Form => this.enrol_form(out, window, cx),
                    EnrolStage::Ready => this.enrol_ready(out, window, cx),
                    EnrolStage::Waiting { how } => out
                        .child(text::body(format!("{how}.")))
                        .child(text::muted(
                        "It joins Wi-Fi and checks in with the hub. You can close this: its card appears by \
                             itself.",
                    )),
                    EnrolStage::Joined { .. } => out.child(text::muted(
                        "It has checked in with the hub, and shows your pages from its next check-in.",
                    )),
                }
            })
            .buttons(move |this, window, cx| {
                let idle = this.model.busy.is_none();
                let mut out = Vec::new();
                match buttons {
                    EnrolStage::Form => {
                        out.push(
                            Button::quiet("enrol-install", "Install firmware first…")
                                .enabled(idle)
                                .on_click(|this: &mut Self, _, _| {
                                    this.model.close_enrol();
                                    this.model.open_install();
                                })
                                .draw(this, window, cx)
                                .into_any_element(),
                        );
                        out.push(div().flex_1().into_any_element());
                        out.push(this.close_button("Cancel", window, cx));
                        out.push(
                            Button::main("enrol-create", "Create setup details")
                                .enabled(idle)
                                .on_click(|this: &mut Self, _, cx| {
                                    let op = this.model.create_setup();
                                    this.run(op, cx);
                                })
                                .draw(this, window, cx)
                                .into_any_element(),
                        );
                    }
                    EnrolStage::Ready => {
                        out.push(
                            Button::quiet("bundle-save", "Save as a file…")
                                .enabled(idle)
                                .on_click(|this: &mut Self, _, cx| this.prompt_save(cx))
                                .draw(this, window, cx)
                                .into_any_element(),
                        );
                        out.push(div().flex_1().into_any_element());
                        out.push(this.close_button("Cancel", window, cx));
                    }
                    EnrolStage::Waiting { .. } => out.push(this.close_button("Close", window, cx)),
                    EnrolStage::Joined { .. } => out.push(this.close_button("Done", window, cx)),
                }
                out
            })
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
        let name = TextField::new(FieldId::EnrolName, "Display name").draw(self, window, cx);
        let ssid = TextField::new(FieldId::Ssid, "Wi-Fi network (2.4 GHz)")
            .hint("Leave empty if the display already has Wi-Fi.")
            .draw(self, window, cx);
        let password = TextField::new(FieldId::Password, "Wi-Fi password")
            .hint("Empty for an open network.")
            .draw(self, window, cx);
        let keys = self.pending_keys(window, cx);
        out.child(text::muted(
            "Plug the display into this computer with a USB cable. The app sends it the hub's details, a one-time \
             secret and your Wi-Fi settings, if you give them.",
        ))
        .child(name)
        .child(side_by_side(ssid, password))
        .children(keys)
        .child(
            text::small("A new board with no firmware on it needs that first: choose Install firmware first.")
                .text_color(c(TEXT_FAINT)),
        )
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
            "The setup details are ready, and work for about {} more. Choose the display's port.",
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
        let again = Button::quiet(format!("{id}-rescan"), "Look again")
            .small()
            .enabled(idle)
            .on_click(|this: &mut Self, _, cx| {
                let op = this.model.list_ports();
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
        let keys: Vec<String> = p.keys.iter().map(signer_text).collect();
        let (lead, rest, label) = if p.include {
            (
                format!("This display will trust keys from {}.", keys.join("; ")),
                format!(
                    "They come from the firmware just installed on {0}, and are sent only to {0} over USB, never in \
                     a saved file. Set up from a saved file, the display keeps the keys it already trusts, if any. \
                     With none, it accepts no updates until it gets keys over USB.",
                    p.port
                ),
                "Leave them out",
            )
        } else {
            (
                format!("The keys from the firmware just installed on {} are left out.", p.port),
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
            Notice::new(Tone::Quiet, lead, rest)
                .action(toggle)
                .draw("pending-keys-box")
                .into_any_element(),
        )
    }

    // ---- install firmware over USB -----------------------------------------------------------------

    fn install_dialog(&mut self) -> Dialog<Self> {
        let stage = self.model.fw.install.stage.clone();
        let title = match &stage {
            InstallStage::Choose => "Install firmware over USB".to_string(),
            InstallStage::Ready => self
                .model
                .fw
                .install
                .loaded
                .as_ref()
                .map_or_else(String::new, |l| format!("Install {}", l.title())),
            InstallStage::Running { port } => format!("Installing on {port}"),
            InstallStage::Done { name, .. } => format!("{name} is installed"),
        };
        let dialog = Dialog::new("install", title)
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
                            "Keep the cable plugged in, and leave the app open",
                            "until it finishes.",
                        )
                        .draw("installing"),
                    )
            });
        }
        let buttons = stage.clone();
        dialog
            .on_close(|this: &mut Self, _, _| this.model.escape())
            .body(move |this, window, cx| {
                let out = column().children(this.problem_here());
                match stage {
                    InstallStage::Ready => this.install_ready(out, window, cx),
                    InstallStage::Done { port, .. } => out.child(text::muted(format!(
                        "The display on {port} has its new firmware, its setup details and its maker's keys. It \
                         joins Wi-Fi and checks in with the hub, and then its card appears under Displays."
                    ))),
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
                        Button::quiet("install-again", "Choose another package")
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
        let mut out = out
            .child(text::muted(
                "For a new display, or one that trusts no firmware keys. Afterwards the display trusts its maker's \
                 keys, so it can update over Wi-Fi.",
            ))
            .child(
                Notice::warning(
                    "Installing erases everything on the display.",
                    "It needs its name and your Wi-Fi again.",
                )
                .draw("erase-warning"),
            );
        // The official firmware that came with the app goes first: no file to find.
        let official = self
            .model
            .bundled()
            .map(|b| (b.version().to_string(), b.board.described()));
        let has_official = official.is_some();
        if let Some((version, board)) = official {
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
            this.model.open_install();
            this.prompt_open(cx, |m, path| m.load_package(PackageSource::File(path)));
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
        for p in usable {
            let id = p.id.clone();
            let button = Button::secondary(format!("install-hub-{}", p.id), "Use this")
                .small()
                .enabled(idle)
                .on_click(move |this: &mut Self, _, cx| {
                    let op = this.model.load_package(PackageSource::Hub(id.clone()));
                    this.run(op, cx);
                })
                .draw(self, window, cx);
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .flex_col()
                            .min_w_0()
                            .child(text::body(format!("{} {}", p.device_type, p.version)))
                            .child(text::small(format!(
                                "For {}. Signed by {}",
                                p.hardware_revisions.join(", "),
                                signer_text(&p.signer)
                            ))),
                    )
                    .child(button),
            );
        }
        out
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
        let mut fits = format!("For hardware {}.", man.hardware_revisions.join(", "));
        if let Some(u) = &man.usb_install {
            fits.push_str(&format!(
                " It needs an {} board with at least {} MB of flash.",
                u.chip,
                u.min_flash_bytes / (1024 * 1024)
            ));
        }
        // An older hub can't keep names for keys.
        let maker = (signer.kind == SignerKind::Unknown && self.model.hub_has_firmware()).then(|| {
            TextField::new(FieldId::InstallMaker, "Your name for this maker (optional)")
                .hint("Saved on the hub, so displays and packages signed with this key show it.")
                .draw(self, window, cx)
        });
        let name = TextField::new(FieldId::InstallName, "Display name").draw(self, window, cx);
        let ssid = TextField::new(FieldId::InstallSsid, "Wi-Fi network (2.4 GHz)")
            .hint("Installing erases the display's Wi-Fi settings.")
            .draw(self, window, cx);
        let password = TextField::new(FieldId::InstallPassword, "Wi-Fi password")
            .hint("Empty for an open network.")
            .draw(self, window, cx);
        let ports = self.ports(
            "Erase and install on",
            "install-port",
            window,
            cx,
            |this, port, cx| {
                let op = this.model.ask_install(port);
                this.run(op, cx);
            },
        );
        let other = TextField::new(FieldId::InstallPort, "Or type a port")
            .hint(format!("{PORT_HINT} Enter goes on."))
            .mono()
            .draw(self, window, cx);
        out.child(text::small(fits))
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

/// A question before something is done: Cancel, and the button that does it.
fn question(confirm: Confirm) -> Dialog<Manager> {
    let (title, detail, action) = confirm.question();
    // The second question about the same update is a dialog of its own, so focus starts on Cancel
    // again and a second Enter can't answer it.
    let id = match confirm {
        Confirm::UpdateAgain { .. } => "confirm-again",
        _ => "confirm",
    };
    let update = matches!(confirm, Confirm::Update { .. } | Confirm::UpdateAgain { .. });
    // An update's question, in order: when it starts, the warning, what happens if it goes wrong, and
    // who signed firmware that isn't official.
    let (fallback, signed) = match &confirm {
        Confirm::Update { fallback, signed, .. } => (Some(fallback.clone()), signed.clone()),
        _ => (None, None),
    };
    let says = confirm.package_says().cloned();
    Dialog::new(id, title)
        .width(if says.is_some() {
            Width::Wide
        } else {
            Width::Normal
        })
        .start_on("cancel")
        .on_close(|this: &mut Manager, _, _| this.model.confirm_no())
        .body(move |_, _, _| {
            column()
                .child(text::muted(detail))
                .when_some(fallback, |d, fallback| {
                    d.child(
                        Notice::warning("Once it starts, don't unplug the display or turn it off.", "")
                            .draw("update-warning"),
                    )
                    .child(text::muted(fallback))
                })
                .children(signed.map(text::body))
                .children(says.as_ref().map(package_says))
        })
        .buttons(move |this, window, cx| {
            let yes = if update {
                Button::main("confirm-yes", action)
            } else {
                Button::danger_final("confirm-yes", action)
            };
            vec![
                Button::secondary("cancel", "Cancel")
                    .on_click(|this: &mut Manager, _, _| this.model.confirm_no())
                    .draw(this, window, cx)
                    .into_any_element(),
                yes.enabled(this.model.busy.is_none())
                    .on_click(|this: &mut Manager, _, cx| {
                        let op = this.model.confirm_yes();
                        this.run(op, cx);
                    })
                    .draw(this, window, cx)
                    .into_any_element(),
            ]
        })
}

fn column() -> Div {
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
fn maker_note(note: impl Into<SharedString>) -> Div {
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
                    "Compare this fingerprint with the one the maker publishes,",
                    "such as on their website or release page. Go on only if they match.",
                )
                .draw("compare-fingerprint"),
            )
        })
}
