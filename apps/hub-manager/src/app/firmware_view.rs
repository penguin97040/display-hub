//! Settings, Advanced: the display firmware on the hub, the keys it is signed with, and publishers.
//! Wording and layout only. What it shows comes from the model (`model/updates.rs`, `firmware.rs`).

use std::path::PathBuf;

use gpui::{div, prelude::*, px, AnyElement, Context, Div, SharedString, Window};

use super::dialogs::{column, maker_note, signed_by};
use super::{nz_date, FieldId, Manager};
use crate::firmware::{self, hardware_words, Signer, SignerKind};
use crate::guidance::{self, size_text};
use crate::kit::icon::Icon;
use crate::kit::tokens::*;
use crate::kit::{
    card, card_body, field_key, heading, list_row, pill, section_head, text, Button, Dialog, TextField, Tone,
    Width,
};
use crate::model::{KeyRow, OfficialRoom, PackageRow, Picked, SHELF_KEEPS};

impl Manager {
    /// Opens the system's file picker, then hands the chosen file to the model.
    pub(super) fn prompt_open(
        &mut self,
        cx: &mut Context<Self>,
        what: impl FnOnce(PathBuf) -> Picked + 'static,
    ) {
        if self.ctx.is_none() {
            return;
        }
        let answer = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| {
                        let op = this.model.pick(what(path));
                        this.run(op, cx);
                    });
                }
            }
        })
        .detach();
    }

    /// Redraws while an install runs, so its progress line moves.
    pub(super) fn watch_install(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(300))
                .await;
            let going = this.update(cx, |this, cx| {
                cx.notify();
                matches!(this.model.busy, Some(crate::model::Busy::Installing { .. }))
            });
            if !matches!(going, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    /// The cards of Settings' Advanced part: left column, then right.
    pub(super) fn firmware(&mut self, window: &mut Window, cx: &mut Context<Self>) -> (Vec<Div>, Vec<Div>) {
        if self.model.last.is_none() {
            let words = if self.model.online == Some(false) {
                "The hub hasn't answered yet. Its Display firmware appears here when it does."
            } else {
                "Checking the hub."
            };
            return (vec![firmware_card(text::muted(words))], Vec::new());
        }
        if self.model.shelf().is_none() {
            // Installing from a file over USB needs nothing new from the hub, so it stays available.
            let words = "This hub doesn't handle Display firmware updates yet. Update the Hub software to the same \
                         version as this app to keep Display firmware on it and update displays over Wi-Fi. Installing \
                         from a file over USB already works, from a display's menu.";
            return (vec![firmware_card(text::muted(words))], Vec::new());
        }
        (
            vec![self.packages_card(window, cx)],
            vec![self.keys_card(window, cx), self.publishers_card(window, cx)],
        )
    }

    fn packages_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let idle = self.model.busy.is_none();
        let rows = self.model.package_rows();
        let mut list = div().flex().flex_col().pt(px(4.0));
        if rows.is_empty() {
            list = list.child(
                text::small(
                    "No Display firmware on the hub yet. Add a .dhfw file from your display's maker, or let them add \
                     it themselves as a publisher.",
                )
                .py(px(8.0)),
            );
        }
        for (i, p) in rows.into_iter().enumerate() {
            let id = p.id.clone();
            let remove = Button::secondary(format!("fw-remove-{id}"), "Remove")
                .spoken(format!("Remove {}", p.title_in_sentence()))
                .small()
                .enabled(idle)
                .on_click(move |this: &mut Self, _, _| this.model.ask_remove_package(&id))
                .draw(self, window, cx);
            list = list.child(list_row(
                i == 0,
                text::body(p.title()),
                package_lines(&p),
                vec![remove.into_any_element()],
            ));
        }
        let add = Button::secondary("fw-add", "Add a Display firmware file")
            .icon(Icon::Plus)
            .enabled(idle)
            .on_click(|this: &mut Self, _, cx| this.prompt_open(cx, Picked::Upload))
            .draw(self, window, cx);
        // The official firmware that came with the app, until the hub has it.
        let state = self.model.official_state();
        let room = self.model.official_room();
        let hint = guidance::official_hint(&state, &room);
        let trouble = self
            .model
            .official_trouble()
            .filter(|_| hint.is_some())
            .map(|why| guidance::official_trouble(why, &state));
        let official = hint.as_ref().and(self.model.bundled());
        let official = official.map(|b| b.version().to_string()).map(|version| {
            Button::secondary(
                "fw-add-official",
                format!("Copy {} to the hub", firmware::official_title(&version)),
            )
            .icon(Icon::Plus)
            // The hub would refuse it.
            .enabled(idle && room != OfficialRoom::AllOnOffer)
            .on_click(|this: &mut Self, _, cx| {
                let op = this.model.ask_copy_official();
                this.run(op, cx);
            })
            .draw(self, window, cx)
        });
        firmware_card(
            div()
                .flex()
                .flex_col()
                .child(text::small(format!(
                    "The hub keeps up to {SHELF_KEEPS} versions of Display firmware for each kind of display, so \
                     displays can update over Wi-Fi. The app checks a file before it goes to the hub, and each \
                     display checks again that it comes from a maker it trusts. Nothing installs until you start an \
                     update on a display."
                )))
                .child(list)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.0))
                        .pt(px(8.0))
                        .children(official)
                        .child(add),
                )
                .children(hint.map(|words| text::small(words).pt(px(8.0))))
                .children(trouble.map(|words| text::small(words).text_color(c(WARN_TEXT)).pt(px(8.0)))),
        )
    }

    fn keys_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let rows = self.model.key_rows();
        let mut list = div().flex().flex_col().pt(px(4.0));
        if rows.is_empty() {
            list = list.child(
                text::small("No keys yet. They appear once there is Display firmware or a display.")
                    .py(px(8.0)),
            );
        }
        for (i, k) in rows.into_iter().enumerate() {
            list = list.child(self.key_row(i == 0, k, window, cx));
        }
        card().child(section_head("Trusted firmware keys", None)).child(
            card_body()
                .pt(px(4.0))
                .child(text::small(
                    "A display only installs Display firmware signed with a key it trusts. A key shows who made it, \
                     and a key's fingerprint is a short code that identifies it.",
                ))
                .child(list),
        )
    }

    fn key_row(&mut self, first: bool, k: KeyRow, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let id = k.signer.key_id.clone();
        let naming = self.model.fw.label_edit.as_ref().is_some_and(|e| e.key_id == id);
        // A name is only given with the fingerprint in sight.
        let open = naming || self.model.key_details.as_deref() == Some(id.as_str());
        let official = k.signer.kind == SignerKind::Official;
        let title = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(text::body(key_name(&k.signer)).min_w_0().truncate())
            .when(official, |d| d.child(pill(Tone::Quiet, "Built into this app")))
            .when(matches!(k.signer.kind, SignerKind::Labelled(_)), |d| {
                d.child(pill(Tone::Quiet, "The hub's name for it"))
            });
        let mut lines: Vec<AnyElement> = Vec::new();
        lines.push(
            text::small(if k.trusted_by.is_empty() {
                "No display has said it trusts this key".to_string()
            } else {
                format!("Trusted by {}", guidance::all_of(&k.trusted_by))
            })
            .into_any_element(),
        );
        if open {
            lines.push(text::fingerprint(k.signer.fingerprint.clone()).into_any_element());
            if k.packages > 0 {
                let s = if k.packages == 1 { "" } else { "s" };
                lines.push(
                    text::small(format!(
                        "Signs {} Display firmware file{s} on the hub",
                        k.packages
                    ))
                    .into_any_element(),
                );
            }
        }
        let mut buttons = Vec::new();
        if !official && !naming {
            let key = id.clone();
            buttons.push(
                Button::link(
                    format!("label-{id}"),
                    if k.labelled { "Rename" } else { "Name it" },
                )
                .spoken(format!("Name the key {}", k.signer.fingerprint))
                .enabled(self.model.busy.is_none())
                .on_click(move |this: &mut Self, _, _| {
                    this.model.begin_label(&key);
                    this.kit.focus_on(field_key::<Self>(FieldId::SignerLabel));
                })
                .draw(self, window, cx)
                .into_any_element(),
            );
        }
        if !naming {
            let details = Self::details_button(&id, open).draw(self, window, cx);
            // Further from "Rename" than buttons with an outline are.
            buttons.push(details.ml(px(6.0)).into_any_element());
        }
        let row = list_row(first, title, lines, buttons);
        if !naming {
            return row;
        }
        let field = TextField::new(FieldId::SignerLabel, "Your name for this key")
            .hint(if k.labelled {
                "Such as the maker's name. Leave it empty to remove the name."
            } else {
                "Such as the maker's name."
            })
            .error(self.wrong_with(FieldId::SignerLabel))
            .draw(self, window, cx);
        let cancel = Button::secondary("label-cancel", "Cancel")
            .small()
            .on_click(move |this: &mut Self, _, _| {
                this.model.cancel_label();
                this.kit.focus_on(format!("label-{id}"));
            })
            .draw(self, window, cx);
        let save = Button::main("label-save", "Save")
            .small()
            .enabled(self.model.busy.is_none())
            .on_click(|this: &mut Self, _, cx| this.send_form(FieldId::SignerLabel, cx))
            .draw(self, window, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .pb(px(10.0))
            .child(row)
            .child(text::small(
                "Names are kept on the hub, so they are only as trustworthy as the hub: the fingerprint is what counts. \
                 Compare it with the one the maker publishes.",
            ))
            .child(field)
            .child(div().flex().justify_end().gap(px(8.0)).child(cancel).child(save))
    }

    /// Shows or hides the details of a key: `id` is the key's.
    pub(super) fn details_button(id: &str, open: bool) -> Button<Self> {
        let key = id.to_string();
        let label = if open {
            "Hide key details"
        } else {
            "Show key details"
        };
        Button::link(format!("key-details-{id}"), label)
            .on_click(move |this: &mut Self, _, _| this.model.key_details = (!open).then(|| key.clone()))
    }

    fn publishers_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let idle = self.model.busy.is_none();
        let mut list = div().flex().flex_col().pt(px(4.0));
        for (i, p) in self.model.publishers().to_vec().into_iter().enumerate() {
            let id = p.id.clone();
            let mut buttons = Vec::new();
            if !p.revoked {
                buttons.push(
                    Button::secondary(format!("publisher-remove-{id}"), "Remove")
                        .spoken(format!("Remove the publisher {}", p.label))
                        .small()
                        .enabled(idle)
                        .on_click(move |this: &mut Self, _, _| this.model.ask_revoke_publisher(&id))
                        .draw(self, window, cx)
                        .into_any_element(),
                );
            }
            let title = div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(text::body(p.label.clone()).min_w_0().truncate())
                .when(p.revoked, |d| d.child(pill(Tone::Quiet, "Removed")));
            let added = text::small(format!("Added {}", nz_date(p.created_at)));
            list = list.child(list_row(i == 0, title, vec![added.into_any_element()], buttons));
        }
        let add = Button::secondary("publisher-add", "Add a publisher")
            .enabled(!self.model.working())
            .on_click(|this: &mut Self, _, _| this.model.open_publisher())
            .draw(self, window, cx);
        card().child(section_head("Display firmware publishers", None)).child(
            card_body()
                .pt(px(4.0))
                .child(text::small(
                    "A publisher is someone who makes Display firmware and adds it to this hub themselves, using a \
                     publisher code you give them. They can add Display firmware files and list them. They can't \
                     install anything: you still choose each update, and each display still makes its own checks.",
                ))
                .child(list)
                .child(div().flex().pt(px(8.0)).child(add)),
        )
    }

    // ---- add a publisher ---------------------------------------------------------------------------

    pub(super) fn publisher_dialog(&mut self) -> Dialog<Self> {
        let string = self.model.fw.publisher_string.clone();
        let made = string.is_some();
        // As in `helper_dialog`.
        let (id, title, start) = if made {
            (
                "publisher-string",
                "Give this code to the publisher",
                SharedString::from("publisher-copy"),
            )
        } else {
            (
                "publisher",
                "Add a publisher",
                field_key::<Self>(FieldId::PublisherLabel),
            )
        };
        Dialog::new(id, title)
            .width(Width::Wide)
            .start_on(start)
            .on_close(|this: &mut Self, _, _| this.model.escape())
            .body(move |this, window, cx| {
                let out = column();
                let Some(s) = string else {
                    let name = TextField::new(FieldId::PublisherLabel, "Publisher's name")
                        .hint("Such as the maker, or the computer they build Display firmware on.")
                        .error(this.wrong_with(FieldId::PublisherLabel))
                        .draw(this, window, cx);
                    return out
                        .child(text::muted_code(
                            "A publisher is someone who makes Display firmware. With a publisher code and the \
                             `hub-firmware` tool, they can add Display firmware files to this hub and list them, and \
                             nothing else.",
                        ))
                        .child(name);
                };
                let shown = this.one_time_string("publisher-copy", "Publisher code", &s, window, cx);
                out.child(text::muted(
                    "It works once, within 10 minutes. It isn't shown again after you close this.",
                ))
                .child(shown)
                .child(heading("On the publisher's computer", None).mb_0())
                .child(text::muted("Run this and paste the code:"))
                .child(this.command("publisher-login", "hub-firmware login", window, cx))
                .child(text::muted(
                    "Then send a Display firmware file here with this, putting its name in place of <file>:",
                ))
                .child(this.command("publisher-add-command", "hub-firmware add <file>", window, cx))
            })
            .buttons(move |this, window, cx| {
                if made {
                    return vec![this.close_button("Done", window, cx)];
                }
                let create = Button::main("publisher-create", "Create publisher code")
                    .enabled(this.model.busy.is_none())
                    .on_click(|this: &mut Self, _, cx| this.send_form(FieldId::PublisherLabel, cx))
                    .draw(this, window, cx)
                    .into_any_element();
                vec![this.close_button("Cancel", window, cx), create]
            })
    }
}

/// What a key is called where keys are listed: the app's own can't be taken for the Display firmware it signs.
pub(super) fn key_name(s: &Signer) -> String {
    match s.kind {
        SignerKind::Official => "Key for official Display firmware".into(),
        _ => s.name(),
    }
}

fn firmware_card(content: Div) -> Div {
    card()
        .child(section_head("Display firmware for Wi-Fi updates", None))
        .child(card_body().pt(px(4.0)).child(content))
}

/// What Settings says about a package on the hub.
fn package_lines(p: &PackageRow) -> Vec<AnyElement> {
    let mut lines = vec![
        text::small(format!(
            "For {}.",
            hardware_words(&p.device_type, &p.hardware_revisions)
        ))
        .into_any_element(),
        text::small(format!(
            "Added {}, {}.{}",
            nz_date(p.uploaded_at),
            size_text(p.size),
            if p.for_usb_install() || p.damaged {
                ""
            } else {
                " It can't be installed over USB."
            }
        ))
        .into_any_element(),
    ];
    lines.extend(signed_by(&p.signer));
    if !p.offered_to.is_empty() {
        lines.push(
            text::small(format!("On offer to {}.", guidance::all_of(&p.offered_to)))
                .text_color(c(TEXT_BODY))
                .into_any_element(),
        );
    }
    if p.damaged {
        lines.push(
            text::small("The hub couldn't read this file's details. Add the same file again to repair it.")
                .text_color(c(WARN_TEXT))
                .into_any_element(),
        );
    }
    lines.extend(
        p.summary
            .clone()
            .map(|note| maker_note(note).pt(px(4.0)).into_any_element()),
    );
    lines
}
