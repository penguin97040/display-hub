//! The part of Settings about firmware: packages on the hub, makers' keys and publishers. Wording and
//! layout only. What it shows comes from the model (`model/updates.rs`, `firmware.rs`).

use std::path::PathBuf;

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, ClipboardItem, Context, Div, ElementId, SharedString, Window};

use super::{nz_date, FieldId, Kind, Manager};
use crate::firmware::{Signer, SignerKind};
use crate::guidance::{self, size_text, Guidance};
use crate::model::{Model, Op, PackageSource};
use crate::theme::*;
use crate::ui::{self, c, keep_case, Metrics};

/// "the key the hub calls "Kea Displays" (3f9a-01c2-…)".
pub(super) fn signer_text(s: &Signer) -> String {
    guidance::signer_phrase(s)
}

/// "rev-a, rev-b", each in its own case in an upper-case label.
pub(super) fn hardware_text(revisions: &[String]) -> String {
    revisions
        .iter()
        .map(|r| keep_case(r))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The maker's own words about a release, marked as theirs and kept apart from the app's.
fn maker_note(note: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(ui::label("The maker's note"))
        .child(ui::p_muted(note))
}

impl Manager {
    /// Opens the system's file picker, then hands the chosen file to the model.
    pub(super) fn prompt_open(
        &mut self,
        cx: &mut Context<Self>,
        then: fn(&mut Model, PathBuf) -> Option<Op>,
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
                        let op = then(&mut this.model, path);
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

    pub(super) fn firmware(
        &mut self,
        m: Metrics,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        if self.model.last.is_none() {
            return Vec::new();
        }
        if self.model.shelf().is_none() {
            // Installing from a file over USB needs nothing new from the hub, so it stays available.
            let note = ui::with_ticks(ui::panel(Some(("Firmware on the hub", "")), m).child(ui::body(m).child(
                ui::p_muted(
                    "This hub doesn't handle firmware updates yet. Update the hub to the same release as this app \
                     to keep firmware on it and update displays over Wi-Fi. Installing from a file over USB works \
                     already.",
                ),
            )))
            .into_any_element();
            return vec![note];
        }
        let packages = self.packages_panel(m, cx);
        let keys = self.keys_panel(m, window, cx);
        let publishers = self.publishers_panel(m, window, cx);
        vec![
            packages.into_any_element(),
            keys.into_any_element(),
            publishers.into_any_element(),
        ]
    }

    fn packages_panel(&mut self, m: Metrics, cx: &mut Context<Self>) -> Div {
        let busy = self.model.busy.is_some();
        let add = self.button(
            "fw-add",
            "Add a firmware file",
            Kind::Primary,
            !busy,
            cx,
            |this, _, cx| this.prompt_open(cx, Model::upload_firmware),
        );
        // The official firmware that came with the app, until the hub has it.
        let official = self
            .model
            .bundled()
            .filter(|_| !self.model.bundled_on_hub())
            .map(|b| b.version().to_string())
            .map(|version| {
                let add = self.button(
                    "fw-add-official",
                    &format!("Add official firmware {}", keep_case(&version)),
                    Kind::Secondary,
                    !busy,
                    cx,
                    |this, _, cx| {
                        let op = this.model.upload_bundled();
                        this.run(op, cx);
                    },
                );
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.0))
                    .child(add)
                    .child(ui::label(
                        "Included with the app · So displays can update over Wi-Fi",
                    ))
            });
        let rows = self.model.package_rows();
        let mut list = div().flex().flex_col();
        if rows.is_empty() {
            list = list.child(ui::p_muted(
                "No firmware on the hub yet. Add a .dhfw file from your display's maker, or they can add it \
                 themselves as a publisher.",
            ));
        }
        for p in rows {
            let (a, b) = (p.id.clone(), p.id.clone());
            let remove = self.button(
                format!("fw-remove-{}", p.id),
                "Remove",
                Kind::Quiet,
                !busy,
                cx,
                move |this, _, _| {
                    this.model.ask_remove_package(&a);
                },
            );
            let usb = p.for_usb_install().then(|| {
                self.button(
                    format!("fw-usb-{}", p.id),
                    "Install over USB",
                    Kind::Secondary,
                    !busy,
                    cx,
                    move |this, _, cx| {
                        let op = this.model.load_package(PackageSource::Hub(b.clone()));
                        this.run(op, cx);
                    },
                )
            });
            let mut facts = vec![
                format!("For {}", hardware_text(&p.hardware_revisions)),
                size_text(p.size),
                if p.for_usb_install() {
                    "Can do a first install over USB".into()
                } else {
                    "Updates only".into()
                },
                format!("Added {}", nz_date(p.uploaded_at)),
            ];
            if !p.offered_to.is_empty() {
                facts.push(format!("On offer to {}", p.offered_to.join(", ")));
            }
            list = list.child(
                div()
                    .id(ElementId::Name(format!("fw-{}", p.id).into()))
                    .role(Role::Group)
                    .aria_label(SharedString::from(format!("{} {}", p.device_type, p.version)))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.0))
                    .py(px(12.0))
                    .border_b_1()
                    .border_color(c(LINE))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(240.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(ui::h3(format!("{} {}", p.device_type, p.version)))
                            .child(ui::label(&format!("Signed by {}", signer_text(&p.signer))))
                            .when_some(p.summary.clone(), |d, s| d.child(maker_note(s)))
                            .child(ui::label(&facts.join(" · ")))
                            .when(p.damaged, |d| {
                                d.child(ui::p(
                                    "The hub couldn't read this package's details. Add the same file again to repair it.",
                                ))
                            }),
                    )
                    .child(div().flex().gap(px(8.0)).children(usb).child(remove)),
            );
        }
        let count = self.model.firmware_packages().len().to_string();
        ui::with_ticks(
            ui::panel(Some(("Firmware on the hub", &count)), m).child(
                ui::body(m)
                    .child(ui::p_muted(
                        "The app checks a file before it goes to the hub, and each display checks it again with its \
                         own keys before installing. Nothing installs until you press Update on a display.",
                    ))
                    .child(div().flex().child(add))
                    .children(official)
                    .child(list),
            ),
        )
    }

    fn keys_panel(&mut self, m: Metrics, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let busy = self.model.busy.is_some();
        let editing = self.model.fw.label_edit.as_ref().map(|e| e.key_id.clone());
        let mut list = div().flex().flex_col();
        let rows = self.model.key_rows();
        if rows.is_empty() {
            list = list.child(ui::p_muted(
                "No keys yet. They appear with packages and displays.",
            ));
        }
        for k in rows {
            let mut uses = Vec::new();
            if k.packages > 0 {
                uses.push(format!(
                    "Signs {} package{} on the hub",
                    k.packages,
                    if k.packages == 1 { "" } else { "s" }
                ));
            }
            if !k.trusted_by.is_empty() {
                uses.push(format!("Trusted by {}", k.trusted_by.join(", ")));
            }
            let mut row = div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .py(px(12.0))
                .border_b_1()
                .border_color(c(LINE))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(ui::h3(k.signer.name()))
                        .when(k.signer.kind == SignerKind::Official, |d| {
                            d.child(ui::tag("Built into the app", MUTED))
                        })
                        .when(matches!(k.signer.kind, SignerKind::Labelled(_)), |d| {
                            d.child(ui::tag("The hub's name for it", MUTED))
                        }),
                )
                .child(ui::data(k.signer.fingerprint.clone()))
                .when(!uses.is_empty(), |d| d.child(ui::label(&uses.join(" · "))));
            if k.signer.kind != SignerKind::Official {
                if editing.as_deref() == Some(k.signer.key_id.as_str()) {
                    let field = self.field(
                        FieldId::SignerLabel,
                        "Your name for this key",
                        "Such as the maker's name. Leave it empty to remove the name. Enter saves.",
                        window,
                        cx,
                    );
                    let save = self.button("label-save", "Save", Kind::Primary, !busy, cx, |this, _, cx| {
                        let op = this.model.save_label();
                        this.run(op, cx);
                    });
                    let cancel =
                        self.button("label-cancel", "Cancel", Kind::Quiet, true, cx, |this, _, _| {
                            this.model.cancel_label()
                        });
                    row = row
                        .child(field)
                        .child(div().flex().gap(px(8.0)).child(save).child(cancel));
                } else {
                    let id = k.signer.key_id.clone();
                    let name = self.button(
                        format!("label-{}", k.signer.key_id),
                        if k.labelled { "Rename" } else { "Name it" },
                        Kind::Quiet,
                        !busy,
                        cx,
                        move |this, window, cx| {
                            this.model.begin_label(&id);
                            let fh = this.fh(format!("field-{:?}", FieldId::SignerLabel), cx);
                            window.focus(&fh, cx);
                        },
                    );
                    row = row.child(div().flex().child(name));
                }
            }
            list = list.child(row);
        }
        ui::with_ticks(
            ui::panel(Some(("Makers' keys", "Names")), m).child(
                ui::body(m)
                    .child(ui::p_muted(
                        "Each package is signed with its maker's key. The app names its own official keys; you can \
                         name the others. Names are kept on the hub, so they are only as trustworthy as the hub: \
                         the fingerprint is what counts. Compare it with the one the maker publishes.",
                    ))
                    .child(list),
            ),
        )
    }

    fn publishers_panel(&mut self, m: Metrics, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let busy = self.model.busy.is_some();
        let label = self.field(
            FieldId::PublisherLabel,
            "Publisher's name",
            "Such as the maker, or the computer they build firmware on.",
            window,
            cx,
        );
        let create = self.button(
            "publisher-create",
            "Create publisher string",
            Kind::Secondary,
            !busy,
            cx,
            |this, _, cx| {
                let op = this.model.create_publisher();
                this.run(op, cx);
            },
        );
        let mut body = ui::body(m)
            .child(ui::p_muted(
                "A publisher is a firmware maker's hub-firmware tool. It can add packages to this hub and list \
                 them, and nothing else: installing still takes your Update, and each display's own checks.",
            ))
            .child(label)
            .child(div().flex().child(create));
        if let Some(s) = self.model.fw.publisher_string.clone() {
            let shown: String = s
                .as_bytes()
                .chunks(24)
                .map(|c| String::from_utf8_lossy(c).into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            let full = s.to_string();
            let copy = self.button(
                "publisher-copy",
                "Copy publisher string",
                Kind::Primary,
                true,
                cx,
                move |this, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(full.clone()));
                    this.model.notice = Some(Guidance::done(
                        "Copied the publisher string",
                        "Paste it where hub-firmware login asks. It works once, within 10 minutes.",
                    ));
                },
            );
            body = body.child(
                div()
                    .id("publisher-string")
                    .role(Role::Group)
                    .aria_label("Publisher string")
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .p(px(14.0))
                    .border_1()
                    .border_color(c(LINE))
                    .child(ui::label("Publisher string: works once, within 10 minutes"))
                    .child(ui::data(shown))
                    .child(div().flex().child(copy))
                    .child(ui::p_muted(
                        "On the maker's computer, run hub-firmware login and paste it. Then hub-firmware add sends \
                         a package here.",
                    )),
            );
        }
        let publishers = self.model.publishers().to_vec();
        if !publishers.is_empty() {
            let mut list = div().flex().flex_col().gap(px(8.0)).child(ui::label("Set up"));
            for p in publishers {
                let id = p.id.clone();
                let row = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.0))
                    .py(px(6.0))
                    .border_t_1()
                    .border_color(c(LINE))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(ui::h3(p.label.clone()))
                            .child(ui::label(&format!("Paired {}", nz_date(p.created_at)))),
                    );
                list = list.child(if p.revoked {
                    row.child(ui::tag("Removed", MUTED))
                } else {
                    row.child(self.button(
                        format!("publisher-revoke-{id}"),
                        "Remove",
                        Kind::Quiet,
                        !busy,
                        cx,
                        move |this, _, _| {
                            this.model.ask_revoke_publisher(&id);
                        },
                    ))
                });
            }
            body = body.child(list);
        }
        ui::with_ticks(ui::panel(Some(("Publishers", "Makers")), m).child(body))
    }
}
