//! Hub: how the hub is doing, the computers that manage it, and the helpers that send to it. Wording
//! and layout only: what is said comes from the model.

use gpui::{div, prelude::*, px, AnyElement, Context, Div, Window};

use super::dialogs::column;
use super::{nz_date, nz_date_time, FieldId, Manager, Over};
use crate::guidance;
use crate::kit::icon::Icon;
use crate::kit::tokens::*;
use crate::kit::{
    self, card, card_body, fact_wide, fact_wide_mono, foot, heading, list_row, live_pill, pill, section_head,
    text, Button, Dialog, Notice, TextField, Tick, Tone, Width,
};
use crate::model::{HelperRow, ADMIN_LIST_COMMAND};

/// Says whether the Pi's clock follows a time server.
const CLOCK_COMMAND: &str = "timedatectl status";
/// The lines a helper's string is for, by program.
const USAGE_LOGIN: &str = "usage-helper login";
const USAGE_STATUS_LINE: &str = "usage-helper claude-statusline";
const USAGE_SYNC: &str = "usage-helper-sync";
const OWN_SEND: &str = "hub-send page";
pub(super) const OWN_LOGIN: &str = "hub-send login";

impl Manager {
    pub(super) fn hub(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let left = vec![self.status_card(window, cx), self.computers_card(window, cx)];
        let right = vec![self.helpers_card(window, cx)];
        let head = kit::screen_head(
            "Hub",
            "The Raspberry Pi that stores your pages and sends them to your displays",
            window,
        );
        div()
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .child(head)
            .child(self.columns("hub", left, right, window, cx))
    }

    /// Opens "How to update the Hub software".
    pub fn show_update_hub(&mut self) {
        self.over = Some(Over::UpdateHub);
    }

    fn status_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let state = match self.model.online {
            Some(true) => live_pill(Tone::Good, "Online"),
            Some(false) => live_pill(Tone::Bad, "Can't be reached"),
            None => live_pill(Tone::Quiet, "Checking"),
        };
        let mut facts = card_body()
            .pt(px(6.0))
            .child(fact_wide_mono("Hub address", self.model.address()));
        let status = self.model.last.as_ref().map(|r| r.status.clone());
        match status {
            Some(s) => {
                let clock = match s.clock_synchronised {
                    Some(true) => "Correct",
                    Some(false) => "Not synchronised",
                    None => "Not known",
                };
                facts = facts
                    .child(fact_wide(
                        "Hub software",
                        self.model.hub_software(env!("CARGO_PKG_VERSION")),
                    ))
                    .child(fact_wide(
                        "Display check-ins",
                        format!("Every {}", self.model.poll_text()),
                    ))
                    .child(fact_wide("Clock", clock))
                    .child(fact_wide("Running since", nz_date_time(s.started_at)))
                    .child(fact_wide_mono(
                        "Displays look for the hub at",
                        format!("{} (port {})", s.hosts.join(", "), s.port),
                    ));
                if s.clock_synchronised == Some(false) {
                    facts = facts.child(
                        div().pt(px(10.0)).child(
                            Notice::warning(
                                "The hub's clock isn't synchronised.",
                                "Ages and reset times come from the Pi's clock, so they may be wrong. Check that the \
                                 Pi can reach a time server.",
                            )
                            .draw("clock-wrong"),
                        ),
                    );
                    facts = facts
                        .child(
                            text::small(
                                "To see whether the Pi's clock follows a time server, run this on it:",
                            )
                            .py(px(8.0)),
                        )
                        .child(self.command("clock-command", CLOCK_COMMAND, window, cx));
                }
                if self.model.online == Some(false) {
                    facts = facts.child(
                        text::small("The hub isn't answering now. This is what it last said.").pt(px(8.0)),
                    );
                }
            }
            None => {
                let words = if self.model.online == Some(false) {
                    "The hub hasn't answered yet. The rest appears here when it does."
                } else {
                    "Checking the hub."
                };
                facts = facts.child(text::muted(words).pt(px(6.0)));
            }
        }
        let how = Button::secondary("update-hub", "How to update the Hub software")
            .small()
            .on_click(|this: &mut Self, _, _| this.show_update_hub())
            .draw(self, window, cx);
        card()
            .child(section_head("Status", Some(state.into_any_element())))
            .child(facts)
            .child(foot(
                "The Hub software is updated separately from your displays, with one command on the Pi.",
                how,
            ))
    }

    fn computers_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut body = card_body().pt(px(6.0));
        if let Some(hub) = &self.model.hub {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .py(px(4.0))
                    .child(Icon::Computer.draw(c(TEXT_MUTED)))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .flex_col()
                            .gap(px(2.0))
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(text::body(hub.label.clone()).min_w_0().truncate())
                                    .child(pill(Tone::Quiet, "This computer")),
                            )
                            .child(text::small(format!("Connected {}", nz_date(hub.paired_at)))),
                    ),
            );
        }
        // The hub says how many there are, not which.
        let all = self.model.last.as_ref().map_or(0, |r| r.status.admins);
        if all > 1 {
            body = body
                .child(
                    text::small(format!(
                        "{all} computers can manage this hub, counting this one. To list them all, run this on the Pi:"
                    ))
                    .py(px(8.0)),
                )
                .child(self.command("admin-list", ADMIN_LIST_COMMAND, window, cx));
        }
        card()
            .child(section_head("Computers that can manage this hub", None))
            .child(body)
    }

    fn helpers_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let idle = self.model.busy.is_none();
        let mut list = div().flex().flex_col().pt(px(4.0));
        let rows = self.model.helper_rows();
        if rows.is_empty() && self.model.last.is_some() {
            list = list.child(text::muted("No helpers are connected.").py(px(8.0)));
        }
        for (i, h) in rows.into_iter().enumerate() {
            let id = h.id.clone();
            let mut buttons = Vec::new();
            if !h.removed {
                buttons.push(
                    Button::secondary(format!("helper-remove-{id}"), "Remove")
                        .spoken(format!("Remove the helper {}", h.label))
                        .small()
                        .enabled(idle)
                        .on_click(move |this: &mut Self, _, _| this.model.ask_revoke_helper(&id))
                        .draw(self, window, cx)
                        .into_any_element(),
                );
            }
            let title = div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(text::body(h.label.clone()).min_w_0().truncate())
                .when(h.removed, |d| d.child(pill(Tone::Quiet, "Removed")));
            let words = format!("{} Connected {}.", what_it_fills(&h), nz_date(h.connected));
            list = list.child(list_row(
                i == 0,
                title,
                vec![text::small(words).into_any_element()],
                buttons,
            ));
        }
        let connect = Button::secondary("connect-helper", "Connect a helper")
            .icon(Icon::Plus)
            .enabled(!self.model.working())
            .on_click(|this: &mut Self, _, _| this.model.open_helper())
            .draw(self, window, cx);
        card().child(section_head("Helpers", None)).child(
            card_body()
                .pt(px(4.0))
                .child(text::small(
                    "A helper is a small program that sends live data to a page, such as the Pi's temperature. Pages \
                     you type in don't need one.",
                ))
                .child(list)
                .child(div().flex().pt(px(8.0)).child(connect)),
        )
    }

    // ---- connect a helper --------------------------------------------------------------------------

    pub(super) fn helper_dialog(&mut self) -> Dialog<Self> {
        let string = self.model.helper.string.clone();
        let made = string.is_some();
        let title = if made {
            "Paste this code into the helper"
        } else {
            "Connect a helper"
        };
        // A step of its own, so focus starts on Copy.
        let (id, start) = if made {
            ("helper-string", "helper-copy")
        } else {
            ("helper", "helper-claude")
        };
        Dialog::new(id, title)
            .width(Width::Wide)
            .start_on(start)
            .on_close(|this: &mut Self, _, _| this.model.escape())
            .body(move |this, window, cx| {
                let out = column();
                match string {
                    Some(s) => this.helper_string(out, &s, window, cx),
                    None => this.helper_form(out, window, cx),
                }
            })
            .buttons(move |this, window, cx| {
                if made {
                    return vec![this.close_button("Done", window, cx)];
                }
                let create = Button::main("helper-create", "Create helper code")
                    .enabled(this.model.busy.is_none())
                    .on_click(|this: &mut Self, _, cx| this.send_form(FieldId::HelperOther, cx))
                    .draw(this, window, cx)
                    .into_any_element();
                vec![this.close_button("Cancel", window, cx), create]
            })
    }

    fn helper_form(&mut self, out: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let claude = Tick::new(
            "helper-claude",
            "Claude Max (Claude Code)",
            self.model.helper.claude,
        )
        .on_toggle(|this: &mut Self, _, _| this.model.helper.claude = !this.model.helper.claude)
        .draw(self, window, cx);
        let chatgpt = Tick::new(
            "helper-chatgpt",
            "ChatGPT Plus (Codex)",
            self.model.helper.chatgpt,
        )
        .on_toggle(|this: &mut Self, _, _| this.model.helper.chatgpt = !this.model.helper.chatgpt)
        .draw(self, window, cx);
        let choices = self.model.helper_feed_choices();
        let none = choices.iter().all(|c| c.pages.is_empty());
        let own: Vec<AnyElement> = choices
            .into_iter()
            .map(|choice| {
                let label = if choice.pages.is_empty() {
                    choice.feed.clone()
                } else {
                    format!("{} (fills {})", choice.feed, choice.pages.join(", "))
                };
                let feed = choice.feed;
                Tick::new(format!("helper-feed-{feed}"), label, choice.ticked)
                    .on_toggle(move |this: &mut Self, _, _| this.model.toggle_helper_feed(&feed))
                    .draw(self, window, cx)
                    .into_any_element()
            })
            .collect();
        let other = TextField::new(FieldId::HelperOther, "Other feeds (optional)")
            .hint("Feeds no page shows yet, separated by spaces, such as garden-weather.")
            .error(self.wrong_with(FieldId::HelperOther))
            .mono()
            .draw(self, window, cx);
        out.child(text::muted_code(
            "A feed is the name a helper sends data to. Choose the feeds this helper may use, then make a helper code \
             for it here. Helpers on the hub's Pi are set up there, with `display-hub-helper`, and need no code.",
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .child(heading("Usage limits", None).mb(px(4.0)))
                .child(
                    text::small_code(
                        "Sent by `usage-helper`. It runs on a computer where Claude Code or Codex is signed in, and passes on the plan limits \
                         they report there. It reads nothing else: no browser data, passwords or other apps' sign-ins.",
                    )
                    .pb(px(6.0)),
                )
                .child(claude)
                .child(chatgpt),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .child(heading("Your own helper", None).mb(px(4.0)))
                .child(text::small_code("It sends with `hub-send`.").pb(px(6.0)))
                .when(none, |d| {
                    d.child(
                        text::small(
                            "No page shows a feed of your own yet. To make one, choose New page under Pages, then Make a \
                             page for it. Or type the feed below.",
                        )
                        .pb(px(6.0)),
                    )
                })
                .children(own),
        )
        .child(other)
    }

    /// The one-time string, and what to do with it.
    fn helper_string(&mut self, out: Div, string: &str, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let shown = self.one_time_string("helper-copy", "Helper code", string, window, cx);
        let (usage, own) = self.model.invite_programs();
        let mut how = column();
        if usage {
            how = how
                .child(text::muted(
                    "For the usage limits, run this on the helper's computer and paste the code:",
                ))
                .child(self.command("usage-login", USAGE_LOGIN, window, cx))
                .child(text::muted("For Claude Code, then set this as its status line:"))
                .child(self.command("usage-statusline", USAGE_STATUS_LINE, window, cx))
                .child(text::muted("For Codex, then set this to run every 15 minutes:"))
                .child(self.command("usage-sync", USAGE_SYNC, window, cx))
                .child(text::small_code(
                    "The steps for each are in this project's guide, `docs/providers.md`.",
                ));
        }
        if own {
            how = how
                .child(text::muted(format!(
                    "For your own helper (feeds: {}), run this on its computer and paste the code:",
                    self.model.invited_own_feeds().join(", ")
                )))
                .child(self.command("own-login", OWN_LOGIN, window, cx))
                .child(text::muted("Your helper then sends each page with this:"))
                .child(self.command("own-send", OWN_SEND, window, cx))
                .child(text::small_code(
                    "The steps, and what goes after it, are in this project's guide, `docs/helpers.md`.",
                ));
        }
        if usage && own {
            how = how.child(text::muted(
                "Each code works once, for one program. To set up both, make a code for each.",
            ));
        }
        out.child(text::muted(
            "It works once, within 10 minutes. It isn't shown again after you close this.",
        ))
        .child(shown)
        .child(how)
    }
}

/// "Fills Claude usage and Pi status."
fn what_it_fills(h: &HelperRow) -> String {
    if h.removed {
        return "It can't send any more.".into();
    }
    let mut out = Vec::new();
    if !h.fills.is_empty() {
        out.push(format!("Fills {}.", guidance::all_of(&h.fills)));
    }
    if !h.unused.is_empty() {
        out.push(format!("No page shows {} yet.", guidance::all_of(&h.unused)));
    }
    out.join(" ")
}
