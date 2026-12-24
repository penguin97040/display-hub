//! Settings: this computer's connection to the hub, what few people need (Advanced, in
//! `firmware_view`), and what the app is. Wording and layout only.

use gpui::{div, prelude::*, px, Context, Div, SharedString, Window};

use super::{nz_date, Manager};
use crate::guidance::Guidance;
use crate::kit::icon::Icon;
use crate::kit::{
    card, card_body, fact, fact_long, fact_mono, fact_under, foot, section_head, text, window_padding,
    Button, Segmented,
};
use crate::model::{SettingsTab, FINGERPRINT_COMMAND};

/// The hub's own key, for "Show key details".
pub(super) const HUB_KEY: &str = "hub";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Said of the diagnostics wherever they are offered.
pub(crate) const NOTHING_SECRET: &str = "No passwords, codes or Wi-Fi details are included.";
/// The key that goes with a letter or number in a shortcut.
const COMMAND: &str = if super::MAC { "Cmd" } else { "Ctrl" };
const ALT: &str = if super::MAC { "Option" } else { "Alt" };

impl Manager {
    pub(super) fn settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let tab = self.model.settings_tab;
        let switch = Segmented::new(
            "settings-tab",
            "What Settings shows",
            &SettingsTab::ALL.map(SettingsTab::label),
            tab as usize,
        )
        .on_choose(|this: &mut Self, i, _, _| this.model.settings_tab = SettingsTab::ALL[i])
        .draw(self, window, cx);
        let (left, right) = match tab {
            SettingsTab::General => (
                vec![self.this_computer_card(window, cx)],
                vec![
                    self.guide_again_card(window, cx),
                    self.diagnostics_card(window, cx),
                ],
            ),
            SettingsTab::Advanced => self.firmware(window, cx),
            SettingsTab::About => (vec![self.about_card()], vec![shortcuts_card()]),
        };
        div()
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .px(px(window_padding(window)))
                    .pt(px(16.0))
                    .pb(px(12.0))
                    .child(switch),
            )
            .child(self.columns("settings", left, right, window, cx))
    }

    // ---- general -----------------------------------------------------------------------------------

    fn this_computer_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut body = card_body().pt(px(6.0));
        if let Some(hub) = self.model.hub.clone() {
            let open = self.model.key_details.as_deref() == Some(HUB_KEY);
            let details = Self::details_button(HUB_KEY, open).draw(self, window, cx);
            body = body
                .child(fact("Name on the hub", hub.label.clone()))
                .child(fact("Connected", nz_date(hub.paired_at)))
                .child(fact_mono("Hub address", self.model.address()));
            if open {
                let fingerprint = hub.fingerprint();
                let copy = Button::secondary("copy-fingerprint", "Copy key fingerprint")
                    .small()
                    .icon(Icon::Copy)
                    .on_click(move |this: &mut Self, _, cx| {
                        this.copy(None, fingerprint.clone(), cx);
                        this.model.notice = Some(Guidance::done(
                            "Copied the hub's key fingerprint",
                            "Compare it with the one the hub shows on the Pi.",
                        ));
                    })
                    .draw(self, window, cx);
                body = body
                    .child(fact_mono("Hub's key fingerprint", hub.fingerprint()))
                    .child(fact_under(div().flex().py(px(4.0)).child(copy)))
                    .child(
                        text::small(
                            "A key fingerprint is a short code that identifies the hub's key. This app talks only to \
                             the hub with this one. What this computer signs in with is kept in its password store, \
                             not in a file.",
                        )
                        .pt(px(4.0)),
                    )
                    .child(text::small("To see the hub's key fingerprint on the Pi and compare the two, run this there:").py(px(8.0)))
                    .child(self.command("fingerprint-command", FINGERPRINT_COMMAND, window, cx));
            }
            body = body.child(div().flex().pt(px(4.0)).child(details));
        }
        let disconnect = Button::danger("disconnect", "Disconnect from hub")
            .enabled(self.model.busy.is_none())
            .on_click(|this: &mut Self, _, _| {
                this.model.forget();
            })
            .draw(self, window, cx);
        card()
            .child(section_head("This computer", None))
            .child(body)
            .child(foot(
                "The hub and your displays keep working. To connect again you need a new pairing code.",
                disconnect,
            ))
    }

    fn guide_again_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let show = Button::secondary("guide-again", "Show the checklist")
            .on_click(|this: &mut Self, _, cx| {
                let op = this.model.show_guide_again();
                this.run(op, cx);
            })
            .draw(self, window, cx);
        action_card(
            "Setup checklist",
            "The list under Displays that shows what's left to set up: a display, a page, and what the \
             display shows.",
            show,
        )
    }

    fn diagnostics_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let copy = Button::secondary("copy-diagnostics", "Copy diagnostics")
            .icon(Icon::Copy)
            .on_click(|this: &mut Self, _, cx| {
                let text = this.model.diagnostics(VERSION, std::env::consts::OS);
                this.copy(None, text, cx);
                this.model.notice = Some(Guidance::done("Copied diagnostics", NOTHING_SECRET));
            })
            .draw(self, window, cx);
        action_card(
            "Troubleshooting",
            format!("A summary of this app and your hub for a bug report. {NOTHING_SECRET}"),
            copy,
        )
    }

    // ---- about -------------------------------------------------------------------------------------

    fn about_card(&self) -> Div {
        card().child(section_head("Display Hub", None)).child(
            card_body()
                .pt(px(6.0))
                .child(fact("App version", VERSION))
                .child(fact("Hub software", self.model.hub_software(VERSION)))
                .child(
                    text::small(
                        "This app only talks to your hub. It makes no other connections and collects nothing.",
                    )
                    .pt(px(10.0)),
                )
                .child(
                    text::small(
                        "Display Hub is MIT licensed. Geist and Geist Mono are under the SIL Open Font License.",
                    )
                    .pt(px(8.0)),
                ),
        )
    }
}

fn shortcuts_card() -> Div {
    let keys = [
        ("Switch section", format!("{COMMAND}+1 to {COMMAND}+4")),
        ("Refresh", format!("{COMMAND}+R or F5")),
        ("Close a dialog, a menu or a message", "Esc".into()),
        ("Send the form you're typing in", "Enter".into()),
        ("Move between controls", "Tab, Shift+Tab".into()),
        ("Use a control", "Enter or Space".into()),
        ("Move the selected page", format!("{ALT}+Up, {ALT}+Down")),
    ];
    card().child(section_head("Keyboard shortcuts", None)).child(
        card_body()
            .pt(px(6.0))
            .children(keys.map(|(what, keys)| fact_long(what, keys))),
    )
}

/// A card that is a few words and one button.
fn action_card(title: &'static str, words: impl Into<SharedString>, button: impl IntoElement) -> Div {
    card().child(section_head(title, None)).child(
        card_body()
            .pt(px(4.0))
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .child(text::small(words).flex_1().min_w_0())
            .child(button),
    )
}
