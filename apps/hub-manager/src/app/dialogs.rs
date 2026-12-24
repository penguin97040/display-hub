//! The dialogs over the window: questions before something is done, other firmware versions and a display's
//! details. Add a display is in `wizard.rs`, and New page is with Pages. Wording and layout only.

use std::time::Instant;

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, SharedString, Window};

use super::firmware_view::key_name;
use super::{nz_date, Manager, Over};
use crate::firmware::{known_board, Signer, SignerKind, Trust, UnderWay, LONG_UPDATE_MINUTES};
use crate::guidance::{self, Tone as Said};
use crate::kit::tokens::*;
use crate::kit::{fact, fact_mono, fact_under, heading, list_row, text, Button, Dialog, Notice, Width};
use crate::model::{
    Busy, Closing, Confirm, HubUpdate, LayoutDisplays, NeedsUpdate, PackageSays, Section, Unfinished,
};

impl Manager {
    /// The dialog to show now, if any. A question comes first: it may be about the form under it,
    /// which is still there if the answer is Cancel.
    // One place for all of a dialog's own problems: a button pressed at the end of a long form that is
    // refused must be seen to be.
    pub(super) fn dialog(&mut self) -> Option<Dialog<Self>> {
        let working = match &self.model.busy {
            // Add a display shows each step as it goes.
            Some(Busy::Installing { .. } | Busy::Sending { .. }) => None,
            // A question that asks nothing of the hub doesn't wait for it.
            Some(_) if matches!(&self.model.confirm, Some(asked) if local(asked)) => None,
            Some(busy) if self.model.working() => Some(format!("{}…", busy.label())),
            _ => None,
        };
        // Longer than about two lines.
        let long = self
            .dialog_notice()
            .is_some_and(|n| n.title.len() + n.detail.len() > 200);
        Some(
            self.dialog_now()?
                .working(working)
                .tall_notice(long)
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
        if self.model.enrol.open {
            return Some(self.wizard());
        }
        if self.model.new_page_shown() {
            return Some(self.new_page_dialog());
        }
        if self.model.replace_shown() {
            return self.replace_design_dialog();
        }
        if self.model.helper.open && self.model.section == Section::Hub {
            return Some(self.helper_dialog());
        }
        if self.model.fw.publisher_open && self.model.section == Section::Settings {
            return Some(self.publisher_dialog());
        }
        if self.model.rename.is_some() {
            return self.rename_dialog();
        }
        match self.over.clone()? {
            Over::Versions(display) => self.versions_dialog(&display),
            Over::Details(display) => self.details_dialog(&display),
            Over::UpdateHub => Some(self.update_hub_dialog()),
            Over::Export(page) => self.export_dialog(&page),
        }
    }

    /// The window's notice, where it is the dialog that has to say it.
    fn dialog_notice(&self) -> Option<&crate::guidance::Guidance> {
        let asking = self.model.confirm.is_some();
        let n = self.model.notice.as_ref();
        n.filter(|n| n.tone != Said::Done && !asking && self.model.form_in_dialog())
            // Said at the top of the wizard's step.
            .filter(|n| self.model.enrol.why.as_ref() != Some(n))
    }

    /// What went wrong with the form in the dialog, in the dialog, as the window's own notice is behind it
    /// (see `Manager::notice`), and what is wrong with the form that no field of it says.
    fn dialog_problem(&self) -> Option<AnyElement> {
        let said = self
            .dialog_notice()
            .map(|n| self.said(n).draw("dialog-problem").into_any_element());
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
        if fw.can_be_offered() {
            choices.extend(fw.available.iter().cloned());
            choices.extend(fw.others.iter().cloned());
        }
        let words = if !self.model.can_start_update() {
            guidance::UPDATE_NEEDS_HUB
        } else if fw.updating() {
            if fw.can_cancel() {
                "An update is already on its way to it. Cancel that on its card first, or wait for it to finish."
            } else if self.model.update_overdue(&fw) {
                &format!(
                    "Its last update has taken more than {LONG_UPDATE_MINUTES} minutes. Wait for it to finish, or \
                     press Stop waiting on its card first."
                )
            } else {
                &format!(
                    "It is installing an update now. Wait for that to finish. If it takes longer than \
                     {LONG_UPDATE_MINUTES} minutes, you can stop waiting for it on its card."
                )
            }
        } else if !fw.can_be_offered() {
            if fw.under_way == UnderWay::Started {
                "It had started its last update, which may still finish. Leave it plugged in, and wait until it shows \
                 its pages again."
            } else {
                "It may have started its last update, which may still finish. Leave it plugged in. You can update it \
                 again after its next check-in."
            }
        } else if fw.hub_unaware {
            "Update the Hub software to update displays over Wi-Fi."
        } else if choices.is_empty() {
            "The hub has no other Display firmware this display would accept. You can add a Display firmware file \
             under Settings, Advanced."
        } else {
            "These are on the hub, made for this display's hardware and signed by a maker it trusts."
        };
        let words = words.to_string();
        // Cancel is for a dialog with something to choose.
        let leave = if choices.is_empty() || !self.model.can_start_update() {
            "Close"
        } else {
            "Cancel"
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
                            .enabled(this.model.can_start_update() && !this.model.working())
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
                .buttons(move |this, window, cx| vec![this.over_button(leave, window, cx)]),
        )
    }

    /// A button for each display that can be updated now, beside the words saying that it needs to be. `at`
    /// tells the buttons in one place from those in another.
    pub(super) fn update_buttons(
        &mut self,
        at: &'static str,
        displays: Vec<NeedsUpdate>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let several = displays.len() > 1;
        let idle = self.model.busy.is_none();
        let buttons: Vec<AnyElement> = displays
            .into_iter()
            .filter_map(|d| Some((d.package?, d.id, d.name)))
            .map(|(package, id, name)| {
                let spoken = format!("Update {name} over Wi-Fi");
                let label = if several {
                    spoken.clone()
                } else {
                    "Update over Wi-Fi".into()
                };
                Button::secondary(format!("{at}-update-{id}"), label)
                    .spoken(spoken)
                    .small()
                    .enabled(idle)
                    .on_click(move |this: &mut Self, _, _| {
                        this.model.ask_update(&id, &package, Instant::now());
                    })
                    .draw(self, window, cx)
                    .into_any_element()
            })
            .collect();
        (!buttons.is_empty()).then(|| div().flex().flex_wrap().gap(px(8.0)).children(buttons))
    }

    /// Which displays can't show a Custom layout page, or may not be able to, and the way to put that right.
    pub(super) fn layout_notices(
        &mut self,
        at: &'static str,
        on: LayoutDisplays,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if let Some(words) = on.update_words() {
            let (lead, rest) = guidance::first_sentence(&words);
            let said = Notice::warning(lead.to_string(), rest.to_string()).draw(format!("{at}-needs-update"));
            let buttons = self.update_buttons(at, on.need_update.clone(), window, cx);
            out.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(said)
                    .children(buttons)
                    .into_any_element(),
            );
        }
        if let Some(words) = on.cant_tell_words() {
            let (lead, rest) = guidance::first_sentence(&words);
            let said = Notice::new(crate::kit::Tone::Quiet, lead.to_string(), rest.to_string());
            out.push(said.draw(format!("{at}-cant-tell")).into_any_element());
        }
        out
    }

    /// Closes a dialog that only the window keeps, with what its Copy button said.
    pub(super) fn close_over(&mut self) {
        self.over = None;
        self.model.note_copied(None);
    }

    /// The button that does that.
    pub(super) fn over_button(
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
                    let keys_shown = fw.signed_by.is_some() || matches!(fw.trust, Trust::Keys(_));
                    firmware = match &fw.trust {
                        Trust::NotReported => firmware.child(fact(
                            "Trusts",
                            "It hasn't said which keys it trusts (a key shows who made an update).",
                        )),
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
                        .when(keys_shown, |d| {
                            d.child(text::small(
                                "A key shows who made Display firmware. The code under it is its fingerprint, a short \
                                 code that identifies the key.",
                            ))
                        })
                })
                .buttons(|this, window, cx| vec![this.over_button("Close", window, cx)]),
        )
    }

    /// "How to update the Hub software": the installer upgrades a hub it finds (`docs/install.md`, Upgrading).
    fn update_hub_dialog(&mut self) -> Dialog<Self> {
        let version = env!("CARGO_PKG_VERSION");
        let update = self.model.hub_update(version);
        let hub = self
            .model
            .last
            .as_ref()
            .map(|r| r.status.version.clone())
            .unwrap_or_default();
        let dialog = Dialog::new("update-hub", "How to update the Hub software")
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
                            format!("The hub runs Hub software {hub}, which is newer than this app ({version})."),
                        )
                        .draw("update-app-first"),
                    )
                    .child(text::muted(
                        "This app's update command would put older Hub software on the Pi. That can't read the newer \
                         hub's data, so the hub would stop. Get the newest app, then come back here for its command.",
                    ))
            }),
            HubUpdate::Unreadable => dialog.start_on("cancel").body(move |_, _, _| {
                column()
                    .child(text::body(format!(
                        "The hub gives its version as \"{hub}\", which this app can't compare with its own ({version})."
                    )))
                    .child(text::muted_code(
                        "If the hub is newer, this app's update command would put older Hub software on the Pi, which \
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
                "Run this on the Pi, in a terminal there or over SSH (typing commands on the Pi from this computer). \
                 It downloads Hub software {version}, the same version as this app, checks the download and installs \
                 it."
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
                "Keep the app and the Hub software on the same version. To move to a newer one, update this app first, \
                 then come back here for that version's command.",
            ))
    }

    /// Does what Escape does.
    pub(super) fn close_button(
        &mut self,
        label: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Button::secondary("cancel", label)
            .enabled(self.model.can_leave())
            .on_click(|this: &mut Self, _, _| this.model.escape())
            .draw(self, window, cx)
            .into_any_element()
    }
}

/// Whether its answer asks nothing of the hub, so that it needn't wait for a save under way.
fn local(confirm: &Confirm) -> bool {
    matches!(
        confirm,
        Confirm::DiscardEdit { .. } | Confirm::CloseWindow(_) | Confirm::RemoveTemplate { .. }
    )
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
    // Asked by closing Add a display, so it can be answered whenever that can be closed.
    let stops = matches!(confirm, Confirm::StopSetup { .. });
    // What the button that changes nothing says, where Cancel could mean either answer.
    let stay = match &confirm {
        Confirm::StopSetup { .. } => "Keep setting up",
        Confirm::CloseWindow(Closing { leaves, .. }) => match leaves {
            Some(Unfinished::Installing { .. }) => "Keep installing",
            Some(Unfinished::Setup { .. }) => "Keep setting up",
            Some(Unfinished::Sending { .. }) => "Keep sending",
            None => "Keep the app open",
        },
        _ => "Cancel",
    };
    let wrong_hardware = match &confirm {
        Confirm::Install { wrong_hardware, .. } => wrong_hardware.clone(),
        _ => None,
    };
    // An update's question, in order: when it starts, who signed Display firmware that isn't official, the
    // warning, and what happens if it goes wrong.
    let (fallback, signed) = match &confirm {
        Confirm::Update { fallback, signed, .. } => (Some(fallback.clone()), signed.clone()),
        _ => (None, None),
    };
    // Nothing starts while the hub is away, so when it would is left out then.
    let detail_away = match &confirm {
        Confirm::Update { vouched, .. } => vouched.clone().unwrap_or_default(),
        _ => detail.clone(),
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
            // The hub isn't checked while a question is open, so it can't come back by itself here.
            let away = (update && !this.model.can_start_update()).then(|| {
                format!(
                    "{} Choose Cancel, and try again when it answers.",
                    guidance::UPDATE_NEEDS_HUB
                )
            });
            column()
                .children(wrong_hardware.map(|words| {
                    let (lead, rest) = guidance::first_sentence(&words);
                    Notice::warning(lead.to_string(), rest.to_string()).draw("wrong-hardware")
                }))
                .children(
                    if away.is_some() { &detail_away } else { &detail }
                        .split("\n\n")
                        .filter(|p| !p.is_empty())
                        .map(|p| text::muted(p.to_string())),
                )
                .children(signed.map(|words| {
                    let (lead, rest) = guidance::first_sentence(&words);
                    Notice::warning(lead.to_string(), rest.to_string()).draw("not-official")
                }))
                .children(run)
                .when_some(fallback, |d, fallback| {
                    d.child(
                        Notice::warning(
                            "Once it starts, don't unplug the display or turn it off.",
                            "Keep it within range of its Wi-Fi.",
                        )
                        .draw("update-warning"),
                    )
                    .child(text::muted(fallback))
                })
                .children(says.as_ref().map(package_says))
                .children(away.map(text::small))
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
                yes.enabled(
                    (local || this.model.busy.is_none() || stops && this.model.can_leave())
                        && (!update || this.model.can_start_update()),
                )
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

/// A key in Display details: whose it is, then its fingerprint.
fn key(name: &'static str, s: &Signer) -> Div {
    div()
        .flex()
        .flex_col()
        .child(fact(name, key_name(s)))
        .child(fact_under(text::fingerprint(s.fingerprint.clone())))
}

pub(super) fn column() -> Div {
    div().flex().flex_col().gap(px(12.0))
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
        .aria_label("What the Display firmware file says about itself")
        .flex()
        .flex_col()
        .gap(px(6.0));
    if !says.facts.is_empty() {
        out = out.child(heading("What the Display firmware file says about itself", None).mb_0());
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
