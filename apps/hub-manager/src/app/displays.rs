//! Displays, the app's home: a card for each display, with a preview of its screen, the pages it
//! shows and its firmware. Wording and layout only: what the cards say comes from the model.

use std::time::Instant;

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, SharedString, Window};
use hub_core::api::DisplayView;

use super::{nz_date, Manager, Over};
use crate::field::FieldId;
use crate::firmware::{shows_updating, CheckingIn, DisplayFirmware, Phase, Trust};
use crate::guidance;
use crate::kit::icon::Icon;
use crate::kit::preview::{preview, size_at, Place, Screen, Showing, Status};
use crate::kit::tokens::*;
use crate::kit::{
    self, band, card, card_body, card_head, dot, field_key, heading, narrow, pill, scroll_area, step_strip,
    text, window_padding, AddTile, Button, Dialog, Menu, Notice, TextField, Tick, Tone,
};
use crate::model::{GuideGo, Section, TickView};

const FIRMWARE: &str = "Display firmware";
/// Displays side by side, when the window has room for more than one.
const ACROSS: usize = 2;

impl Manager {
    pub(super) fn displays(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let content = if self.model.last.is_none() {
            let words = if self.model.online == Some(false) {
                "The hub hasn't answered yet. Your displays appear here when it does."
            } else {
                "Checking the hub."
            };
            div()
                .px(px(window_padding(window)))
                .pt(px(SPACE_WINDOW))
                .child(text::muted(words))
        } else {
            self.display_cards(window, cx)
        };
        let head = self.model.last.is_some().then(|| self.displays_head(window, cx));
        div()
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .children(head)
            .child(scroll_area(self, "displays", content, cx).flex_1())
    }

    fn displays_head(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let now = Instant::now();
        let count = match self.model.displays().len() {
            0 => "No displays yet".to_string(),
            1 => "1 display".into(),
            n => format!("{n} displays"),
        };
        let ids: Vec<String> = self.model.displays().iter().map(|d| d.id.clone()).collect();
        let several = |n: usize| match n {
            1 => "1 Display firmware update".to_string(),
            n => format!("{n} Display firmware updates"),
        };
        let note = match (self.model.updates_waiting(now), self.model.updates_under_way(now)) {
            _ if ids.is_empty() => String::new(),
            _ if self.model.online == Some(false) => "Status unknown while the hub can't be reached".into(),
            (n, 0) if n > 0 => format!("{} available", several(n)),
            (0, n) if n > 0 => format!("{} under way", several(n)),
            (n, going) if n > 0 => format!("{} available, {going} under way", several(n)),
            _ if ids.iter().all(|id| self.model.up_to_date(id, now)) => "All up to date".into(),
            _ => String::new(),
        };
        let add = Button::main("add-display", "Add a display")
            .icon(Icon::Plus)
            .on_click(|this: &mut Self, _, _| this.model.open_enrol())
            .draw(self, window, cx);
        kit::screen_head(count, note, window).child(add)
    }

    /// Opens "Install another version" for a display.
    pub fn show_versions(&mut self, display: &str) {
        self.over = Some(Over::Versions(display.to_string()));
    }

    /// Opens "Display details" for a display.
    pub fn show_details(&mut self, display: &str) {
        self.over = Some(Over::Details(display.to_string()));
    }

    fn display_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let stacked = narrow(window);
        let guide = self.guide_card(window, cx);
        let displays = self.model.displays().to_vec();
        let mut tiles: Vec<AnyElement> = displays
            .iter()
            .map(|d| {
                let card = self.display_card(d, window, cx);
                if stacked { card.flex_none() } else { card.flex_1() }.into_any_element()
            })
            .collect();
        if displays.len() < 2 {
            let title = if displays.is_empty() {
                "Add your first display"
            } else {
                "Add another display"
            };
            let tile = AddTile::new(
                "add-another",
                title,
                "Plug it into this computer with a USB cable.",
            )
            .on_click(|this: &mut Self, _, _| this.model.open_enrol())
            .draw(self, window, cx)
            .self_stretch();
            tiles.push(if stacked { tile.flex_none() } else { tile.flex_1() }.into_any_element());
        }
        let mut grid = div()
            .flex()
            .flex_col()
            .gap(px(SPACE_GAP))
            .px(px(window_padding(window)))
            .pb(px(SPACE_WINDOW))
            .children(guide);
        if stacked {
            return grid.children(tiles);
        }
        let short = displays.len() > ACROSS && !tiles.len().is_multiple_of(ACROSS);
        let rows = tiles.len().div_ceil(ACROSS);
        let mut tiles = tiles.into_iter();
        for row in 0..rows {
            grid = grid.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(SPACE_GAP))
                    .children(tiles.by_ref().take(ACROSS))
                    // The last of an odd number stays as wide as the others: the space beside it has a
                    // card's clear edge too, or it would be 1 px narrower.
                    .when(short && row + 1 == rows, |d| {
                        d.child(div().flex_1().border_1().border_color(gpui::transparent_black()))
                    }),
            );
        }
        grid
    }

    /// The setup checklist, while it is wanted: ticked off from what the hub really has.
    fn guide_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let items = self.model.guide_items()?;
        let next = self.model.guide_next();
        let done = items.iter().filter(|i| i.done).count();
        let all_done = done == items.len();
        let count = if all_done {
            "All done".to_string()
        } else {
            format!("{done} of {} done", items.len())
        };
        let mut rows = div().flex().flex_col().gap(px(10.0));
        for (i, item) in items.iter().enumerate() {
            let go = item.go.filter(|_| Some(i) == next).map(|go| {
                let label = match go {
                    GuideGo::AddDisplay => "Add a display",
                    GuideGo::Pages => "Go to Pages",
                };
                Button::secondary(format!("guide-go-{i}"), label)
                    .small()
                    .on_click(move |this: &mut Self, _, cx| match go {
                        GuideGo::AddDisplay => this.model.open_enrol(),
                        GuideGo::Pages => this.go(Section::Pages, cx),
                    })
                    .draw(self, window, cx)
            });
            let state = if item.done { "done" } else { "to do" };
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("guide-item-{i}")))
                    .role(Role::ListItem)
                    .aria_label(format!("{}: {state}", item.title))
                    .flex()
                    .items_start()
                    .gap(px(10.0))
                    // Level with the title, not with the two lines together.
                    .child(
                        dot(if item.done { Tone::Good } else { Tone::Quiet })
                            .mt(px((BODY.line - SIZE_DOT) / 2.0)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .flex_col()
                            .min_w_0()
                            .child(text::body(item.title))
                            .child(text::small(item.help)),
                    )
                    .children(go),
            );
        }
        let close = Button::link(
            "guide-close",
            if all_done { "Finish" } else { "Hide this checklist" },
        )
        .on_click(|this: &mut Self, _, cx| {
            let op = this.model.dismiss_guide();
            this.run(op, cx);
        })
        .draw(self, window, cx);
        // The head leaves less room at its right than the rest of the card, for a "…" menu.
        let close = div().mr(px(6.0)).child(close).into_any_element();
        Some(
            card()
                .child(card_head(
                    "Setup checklist",
                    Some(text::small(count).flex_none().into_any_element()),
                    Some(close),
                ))
                .child(card_body().pt(px(8.0)).child(rows)),
        )
    }

    fn display_card(&mut self, d: &DisplayView, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let now = Instant::now();
        let seen = self.model.check_in(d, now);
        let state = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .child(dot(if seen.online { Tone::Good } else { Tone::Quiet }))
            .child(text::small(seen.words))
            .into_any_element();
        let menu = self.display_menu(d, window, cx);
        let fw = self.model.display_firmware(&d.id, now);
        // While it is silent, or the hub can't be reached, whether it still is isn't known.
        let updating = fw
            .as_ref()
            .is_some_and(|fw| fw.started() && fw.checks_in != CheckingIn::Silent);
        let pages = match self.model.tick_view(&d.id) {
            Some(ticks) => div()
                .flex()
                .gap(px(20.0))
                .child(self.display_preview(d, updating, window, cx))
                .child(self.page_ticks(d, &ticks, window, cx)),
            // A hub that doesn't say what a display shows can't have it changed from here: sending
            // ticks it never reported could untick everything.
            None => div().child(heading("Pages", None)).child(text::muted(
                "Update the Hub software to choose this display's pages here.",
            )),
        };
        card()
            .child(card_head(d.name.clone(), Some(state), Some(menu)))
            .child(pages.pt(px(10.0)).px(px(SPACE_CARD)).pb(px(SPACE_CARD)))
            .children(fw.map(|fw| self.firmware_band(d, &fw, window, cx)))
    }

    fn display_menu(&mut self, d: &DisplayView, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (reinstall, versions) = (d.id.clone(), d.id.clone());
        let (details, remove) = (d.id.clone(), d.id.clone());
        let mut menu = Menu::new(format!("more-{}", d.id), format!("More for {}", d.name));
        if self.model.can_rename() {
            let rename = d.id.clone();
            menu = menu.item("Rename…", move |this: &mut Self, _, _| {
                this.model.open_rename(&rename)
            });
        }
        menu.item("Reinstall firmware over USB…", move |this: &mut Self, _, _| {
            this.model.open_reinstall(&reinstall)
        })
        .item("Install another version…", move |this: &mut Self, _, _| {
            this.show_versions(&versions)
        })
        .enabled(self.model.can_start_update())
        .item("Display details…", move |this: &mut Self, _, _| {
            this.show_details(&details)
        })
        .rule()
        .danger("Remove display…", move |this: &mut Self, _, _| {
            this.model.ask_revoke(&remove)
        })
        .draw(self, window, cx)
        .into_any_element()
    }

    fn display_preview(
        &mut self,
        d: &DisplayView,
        updating: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let now = Instant::now();
        let scale = if narrow(window) { 0.5 } else { 0.62 };
        let pages = self.model.display_pages(&d.id, now).unwrap_or_default();
        // By its id, so the preview stays on a page when one before it is ticked or unticked.
        let at = self
            .previewing
            .get(&d.id)
            .and_then(|id| pages.iter().position(|p| p.id == *id))
            .unwrap_or(0);
        // Its pages aren't on its screen while that says it is updating, so there are none to step through.
        let updating_screen = updating && shows_updating(d);
        let of = if updating_screen { 0 } else { pages.len() };
        let status = updating.then(Status::updating);
        let screen = match pages.get(at) {
            _ if updating_screen => Screen::Updating,
            Some(page) => Screen::Page(Showing {
                page: page.clone(),
                now: self.model.hub_now(now),
                place: Some(Place { page: at, of }),
                status,
            }),
            None => Screen::NoPages(status),
        };
        // Left out when there is no other page to step to.
        let mut turn = |id: &str, icon: Icon, label: &str, by: usize| {
            let to = (of > 1).then(|| pages[(at + by) % of].id.clone())?;
            let display = d.id.clone();
            Some(
                Button::pager(format!("{id}-{}", d.id), icon, label.to_string())
                    .on_click(move |this: &mut Self, _, _| {
                        this.previewing.insert(display.clone(), to.clone());
                    })
                    .draw(self, window, cx),
            )
        };
        let previous = turn("previous", Icon::Previous, "Previous page", of.saturating_sub(1));
        let next = turn("next", Icon::Next, "Next page", 1);
        let words = match of {
            _ if updating_screen => "Preview while it updates".to_string(),
            0 => "Preview, no pages ticked".to_string(),
            _ => format!("Preview, page {} of {of}", at + 1),
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .w(px(size_at(scale).0))
            .child(preview(format!("preview-{}", d.id), &screen, scale, window))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_h(px(SIZE_PAGER_BUTTON))
                    .children(previous)
                    .child(text::small(words).flex_none())
                    .children(next),
            )
    }

    /// A tick box for every page. Each tick saves itself: see `Model::save_due_ticks`.
    fn page_ticks(
        &mut self,
        d: &DisplayView,
        ticks: &TickView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let count = if ticks.saving {
            format!("Saving, {}", ticks.count_text())
        } else {
            ticks.count_text()
        };
        let mut list = div()
            .flex()
            .flex_1()
            .flex_col()
            .min_w_0()
            .child(heading("Pages", Some(aside(count))));
        for r in &ticks.rows {
            let same_name = ticks.rows.iter().filter(|o| o.title == r.title).count() > 1;
            let label = match (r.waiting, same_name) {
                (true, _) => format!("{} (not shown yet)", r.title),
                (_, true) => format!("{} ({})", r.title, r.kind),
                _ => r.title.clone(),
            };
            let (display, page) = (d.id.clone(), r.id.clone());
            list = list.child(
                Tick::new(format!("tick-{}-{}", d.id, r.id), label.clone(), r.ticked)
                    .spoken(format!("{label} on {}", d.name))
                    .locked((!r.can_change).then_some("Ten pages are ticked. Untick one to choose another."))
                    .on_toggle(move |this: &mut Self, _, cx| {
                        this.model.toggle_tick(&display, &page);
                        let op = this.model.save_due_ticks();
                        this.run(op, cx);
                    })
                    .draw(self, window, cx),
            );
        }
        if ticks.rows.is_empty() {
            let add = Button::secondary(format!("no-pages-{}", d.id), "Go to Pages")
                .small()
                .on_click(|this: &mut Self, _, cx| this.go(Section::Pages, cx))
                .draw(self, window, cx);
            return list
                .child(text::muted("There are no pages yet. Add one under Pages."))
                .child(div().flex().pt(px(10.0)).child(add));
        }
        if ticks.lost {
            // The notice about it may be gone before anyone reads it.
            let words = if self.model.online == Some(false) {
                "Your last change here wasn't saved. The boxes show what the hub had when it last answered."
            } else {
                "Your last change here wasn't saved. The boxes show what the hub has."
            };
            list = list.child(text::small(words).text_color(c(WARN_TEXT)).pt(px(6.0)));
        }
        let hint = ticks.note().unwrap_or_else(|| {
            // When that is can only be said of a display that is checking in as it should.
            let fw = self.model.display_firmware(&d.id, Instant::now());
            let within = if fw.is_some_and(|fw| fw.checks_in == CheckingIn::OnTime) {
                format!(", within {}", self.model.poll_text())
            } else {
                String::new()
            };
            format!("Tick the pages this display shows. Changes appear at its next check-in{within}.")
        });
        list.child(text::meta(hint).mt_auto().pt(px(8.0)))
    }

    fn firmware_band(
        &mut self,
        d: &DisplayView,
        fw: &DisplayFirmware,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if fw.updating() {
            return self.updating_band(d, fw, window, cx);
        }
        let offerable = fw.offerable();
        let state = if offerable.is_some() {
            Some(pill(Tone::Warn, "Update available"))
        } else if self.model.up_to_date(&d.id, Instant::now()) {
            Some(pill(Tone::Good, "Up to date"))
        } else {
            None
        };
        let mut out = band(FIRMWARE, state.map(IntoElement::into_any_element));
        let Some(version) = &fw.version else {
            return out.child(text::muted(
                "It hasn't reported its Display firmware yet. It does when it checks in.",
            ));
        };
        // Each on one line, so a version is never left alone on the next.
        let mut facts = vec![format!("Installed {version}.")];
        if let Some(a) = offerable {
            facts.push(format!("Available {}.", a.version));
        } else if let Some(at) = fw.updated_over_wifi() {
            facts.push(format!("Updated {} over Wi-Fi.", nz_date(at)));
        }
        let facts = facts.into_iter().map(|f| text::muted(f).whitespace_nowrap());
        let update = offerable.map(|a| {
            let (display, package) = (d.id.clone(), a.package_id.clone());
            Button::main(format!("update-{}", d.id), "Update over Wi-Fi")
                .icon(Icon::Wifi)
                // It only opens the question, so a save or a check of the hub needn't turn it off.
                .enabled(self.model.can_start_update() && !self.model.working())
                .on_click(move |this: &mut Self, _, _| {
                    this.model.ask_update(&display, &package, Instant::now())
                })
                .draw(self, window, cx)
        });
        out = out.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .flex_wrap()
                        .gap_x(px(4.0))
                        .min_w_0()
                        .children(facts),
                )
                .children(update),
        );
        if offerable.is_some() && !self.model.can_start_update() {
            out = out.child(text::small(guidance::UPDATE_NEEDS_HUB).pt(px(8.0)));
        }
        out = out.children(self.firmware_ended(d, fw));
        let plugged = guidance::leave_plugged_in(&d.name, fw, self.model.online != Some(false));
        out = out.children(plugged.map(|words| text::small(words).pt(px(8.0))));
        if fw.pause_matters() {
            out = out.child(paused(&d.name).pt(px(8.0)));
        }
        let why = if fw.hub_unaware {
            Some("Update the Hub software to update this display over Wi-Fi.")
        } else {
            match fw.trust {
                Trust::NotReported => Some(
                    "It hasn't said whose updates it trusts, so it can't update over Wi-Fi. Unplug it and plug it \
                     back in to try again. If this message is still here afterwards, its Display firmware may be \
                     older than signed updates, or it was set up without keys, which show who made an update. To give \
                     it new Display firmware and its maker's trusted firmware keys, choose Reinstall firmware over \
                     USB in its … menu.",
                ),
                Trust::NoKeys => Some(
                    "It has no keys to check who made an update, so it refuses every update over Wi-Fi. To give it its \
                     maker's trusted firmware keys, choose Reinstall firmware over USB in its … menu. You only need to \
                     do that once.",
                ),
                Trust::Keys(_) => None,
            }
        };
        out.when_some(why, |out, why| out.child(text::small(why).pt(px(8.0))))
    }

    /// How the last update ended, unless it simply worked: in an amber box if something went wrong.
    fn firmware_ended(&self, d: &DisplayView, fw: &DisplayFirmware) -> Option<Div> {
        let (offer, phase) = fw.offer.as_ref()?;
        // Cancelling it here was already said, and leaves nothing to do.
        let quiet = matches!(phase, Phase::Cancelled(why) if why == "by_admin");
        if quiet || *phase == Phase::Installed {
            return None;
        }
        let (title, detail) = guidance::offer_words(
            phase,
            offer,
            fw.version.as_deref(),
            None,
            fw.retry(&offer.package_id).as_ref(),
        );
        // The words for this one end in a version, which a date would seem to be part of.
        let on = if *phase == Phase::RolledBack { " on" } else { "," };
        let title = format!(
            "{title}{on} {}.",
            nz_date(offer.ended_at.unwrap_or(offer.updated_at))
        );
        Some(if phase.is_problem() {
            let notice = Notice::warning(title, detail).draw(format!("firmware-{}", d.id));
            div().pt(px(10.0)).child(notice)
        } else {
            said(&title, &detail).pt(px(8.0))
        })
    }

    fn updating_band(
        &mut self,
        d: &DisplayView,
        fw: &DisplayFirmware,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some((offer, phase)) = &fw.offer else {
            return div();
        };
        let waiting = *phase == Phase::Waiting;
        let downloading = matches!(phase, Phase::Downloading | Phase::Sent);
        // A step this app doesn't know is no part of its strip.
        let step = self.model.update_step(phase);
        let known = self.model.online != Some(false);
        let poll = (fw.checks_in == CheckingIn::OnTime).then(|| self.model.poll_text());
        let (title, detail) = if known {
            guidance::offer_words(phase, offer, fw.version.as_deref(), poll.as_deref(), None)
        } else {
            (guidance::last_known(phase, offer, fw.paused), String::new())
        };
        // With no attempts left it doesn't start at the next check-in, whatever the usual words say.
        let title = if known && waiting && fw.paused {
            "Waiting until this display can try again".to_string()
        } else {
            title
        };
        let at = step.map_or(String::new(), |(step, of)| format!(", step {} of {of}", step + 1));
        let out = band(
            FIRMWARE,
            Some(aside(if known {
                format!("Updating{at}")
            } else {
                format!("Was updating{at}")
            })),
        )
        .child(text::body(title).when(step.is_none(), |d| d.pb(px(8.0))))
        .children(step.map(|(step, of)| step_strip(of, step).mt(px(8.0)).mb(px(12.0))));
        let warning = Notice::warning(
            format!("Don't unplug {} or turn it off.", d.name),
            "It restarts by itself when it's done.",
        );
        let plugged = guidance::leave_plugged_in(&d.name, fw, known);
        let out = out
            .when(downloading, |out| {
                out.child(warning.draw(format!("updating-{}", d.id)))
            })
            .children(plugged.map(|words| text::small(words).pb(px(8.0))));
        if !known {
            // Nor can it be cancelled without the hub.
            return out.child(
                text::small("How it is going now isn't known until the hub answers.")
                    .when(downloading, |d| d.pt(px(10.0))),
            );
        }
        let overdue = self.model.update_overdue(fw);
        if !fw.can_cancel() && !overdue {
            return out.child(
                text::small(format!("You can close this app. {detail}"))
                    .when(downloading, |d| d.pt(px(10.0))),
            );
        }
        let display = d.id.clone();
        let cancel = Button::secondary(
            format!("offer-cancel-{}", d.id),
            if overdue { "Stop waiting" } else { "Cancel update" },
        )
        .small()
        .enabled(self.model.busy.is_none())
        .on_click(move |this: &mut Self, _, cx| {
            let op = this.model.cancel_offer(&display);
            this.run(op, cx);
        })
        .draw(self, window, cx);
        let words = if overdue {
            text::small(guidance::overdue_words(&d.name, fw.checks_in))
        } else if fw.paused {
            paused(&d.name)
        } else {
            text::small(format!(
                "{detail} You can close this app. If you cancel once it has started, it may still finish."
            ))
        };
        out.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .when(downloading, |d| d.pt(px(10.0)))
                .child(words.flex_1().min_w_0())
                .child(cancel),
        )
    }
}

impl Manager {
    /// "Rename Desk".
    pub(super) fn rename_dialog(&mut self) -> Option<Dialog<Self>> {
        let id = &self.model.rename.as_ref()?.id;
        let Some(name) = self
            .model
            .displays()
            .iter()
            .find(|d| d.id == *id)
            .map(|d| d.name.clone())
        else {
            // It was removed, here or on another computer.
            self.model.close_rename();
            return None;
        };
        Some(
            Dialog::new("rename", format!("Rename {name}"))
                .start_on(field_key::<Self>(FieldId::DisplayName))
                .on_close(|this: &mut Self, _, _| this.leave_rename())
                .body(|this, window, cx| {
                    let name = TextField::new(FieldId::DisplayName, "Display name")
                        .hint("The display itself doesn't show its name.")
                        .error(this.wrong_with(FieldId::DisplayName))
                        .draw(this, window, cx);
                    div().child(name)
                })
                .buttons(|this, window, cx| {
                    let cancel = Button::secondary("cancel", "Cancel")
                        .enabled(this.model.can_leave())
                        .on_click(|this: &mut Self, _, _| this.leave_rename())
                        .draw(this, window, cx);
                    let rename = Button::main("rename-save", "Rename")
                        .enabled(this.model.busy.is_none())
                        .on_click(|this: &mut Self, _, cx| this.send_form(FieldId::DisplayName, cx))
                        .draw(this, window, cx);
                    vec![cancel.into_any_element(), rename.into_any_element()]
                }),
        )
    }

    fn leave_rename(&mut self) {
        if self.model.can_leave() {
            self.model.close_rename();
        }
    }
}

/// Something a card has to say that isn't a warning: no box, which would read as a card in the card.
fn said(lead: &str, rest: &str) -> Div {
    text::small_lead(lead, rest)
}

/// Why a display isn't trying updates for now.
fn paused(name: &str) -> Div {
    let words = guidance::paused_words(name);
    let (lead, rest) = guidance::first_sentence(&words);
    said(lead, rest)
}

/// Words at the right-hand end of a heading.
fn aside(words: impl Into<SharedString>) -> AnyElement {
    text::small(words)
        .text_color(c(TEXT_FAINT))
        .ml_auto()
        .into_any_element()
}
