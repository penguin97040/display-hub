//! Displays, the app's home: a card for each display, with a preview of its screen, the pages it
//! shows and its firmware. Wording and layout only: what the cards say comes from the model.

use std::time::Instant;

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, SharedString, Window};
use hub_core::api::DisplayView;

use super::{nz_date, Manager};
use crate::firmware::{DisplayFirmware, Phase, Trust};
use crate::guidance;
use crate::kit::icon::Icon;
use crate::kit::preview::{preview, size_at, Place, Screen, Showing, Status};
use crate::kit::tokens::*;
use crate::kit::{
    self, band, card, card_body, card_head, dot, heading, narrow, pill, scroll_area, step_strip, text,
    window_padding, AddTile, Button, Menu, Notice, Tick, Tone,
};
use crate::model::{GuideGo, Section, TickView};

const FIRMWARE: &str = "Display firmware";
/// What an update over Wi-Fi goes through, as far as today's hub can tell: waiting for the display to
/// check in, then downloading and installing, which it doesn't tell apart.
const UPDATE_STEPS: usize = 2;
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
            .child(scroll_area(self, "displays", content).flex_1())
    }

    fn displays_head(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let now = Instant::now();
        let count = match self.model.displays().len() {
            0 => "No displays yet".to_string(),
            1 => "1 display".into(),
            n => format!("{n} displays"),
        };
        let ids: Vec<String> = self.model.displays().iter().map(|d| d.id.clone()).collect();
        let note = match (&self.model.busy, self.model.updates_waiting(now)) {
            (Some(busy), _) if self.model.working() => busy.label().to_string(),
            _ if ids.is_empty() => String::new(),
            _ if self.model.online == Some(false) => "Status unknown while the hub can't be reached".into(),
            (_, 1) => "1 firmware update available".into(),
            (_, n) if n > 1 => format!("{n} firmware updates available"),
            _ if ids.iter().all(|id| self.model.up_to_date(id, now)) => "All up to date".into(),
            _ => String::new(),
        };
        let add = Button::main("add-display", "Add a display")
            .icon(Icon::Plus)
            .on_click(|this: &mut Self, _, cx| this.add_display(cx))
            .draw(self, window, cx);
        kit::screen_head(count, note, window).child(add)
    }

    /// Opens "Install another version" for a display.
    pub fn show_versions(&mut self, display: &str) {
        self.versions_for = Some(display.to_string());
    }

    fn add_display(&mut self, cx: &mut Context<Self>) {
        let op = self.model.open_enrol();
        self.run(op, cx);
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
            .on_click(|this: &mut Self, _, cx| this.add_display(cx))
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
                        GuideGo::AddDisplay => this.add_display(cx),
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
                    .items_center()
                    .gap(px(10.0))
                    .child(dot(if item.done { Tone::Good } else { Tone::Quiet }))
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
        let close = Button::quiet(
            "guide-close",
            if all_done { "Finish" } else { "Hide this checklist" },
        )
        .small()
        .on_click(|this: &mut Self, _, cx| {
            let op = this.model.dismiss_guide();
            this.run(op, cx);
        })
        .draw(self, window, cx)
        .into_any_element();
        Some(
            card()
                .child(card_head(
                    "Finish setting up",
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
        let updating = fw.as_ref().is_some_and(DisplayFirmware::updating);
        let pages = match self.model.tick_view(&d.id) {
            Some(ticks) => div()
                .flex()
                .gap(px(20.0))
                .child(self.display_preview(d, updating, window, cx))
                .child(self.page_ticks(d, &ticks, window, cx)),
            // A hub that doesn't say what a display shows can't have it changed from here: sending
            // ticks it never reported could untick everything.
            None => div().child(heading("Pages", None)).child(text::muted(
                "Update the hub software to choose this display's pages here.",
            )),
        };
        card()
            .child(card_head(d.name.clone(), Some(state), Some(menu)))
            .child(pages.pt(px(10.0)).px(px(SPACE_CARD)).pb(px(SPACE_CARD)))
            .children(fw.map(|fw| self.firmware_band(d, &fw, window, cx)))
    }

    fn display_menu(&mut self, d: &DisplayView, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (versions, remove) = (d.id.clone(), d.id.clone());
        with_rename(Menu::new(
            format!("more-{}", d.id),
            format!("More for {}", d.name),
        ))
        .item("Reinstall firmware over USB…", |this: &mut Self, _, _| {
            this.model.open_install()
        })
        .item("Install another version…", move |this: &mut Self, _, _| {
            this.show_versions(&versions)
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
        let of = pages.len();
        let status = updating.then(Status::updating);
        let screen = match pages.get(at) {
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
        let hint = ticks.note().unwrap_or_else(|| {
            format!(
                "Tick the pages this display shows. Changes appear at its next check-in, within {}.",
                self.model.poll_text()
            )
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
        let state = if fw.available.is_some() {
            Some(pill(Tone::Warn, "Update available"))
        } else if self.model.up_to_date(&d.id, Instant::now()) {
            Some(pill(Tone::Good, "Up to date"))
        } else {
            None
        };
        let mut out = band(FIRMWARE, state.map(IntoElement::into_any_element));
        let Some(version) = &fw.version else {
            return out.child(text::muted(
                "It hasn't reported its firmware yet. It does when it checks in.",
            ));
        };
        let mut line = format!("Installed {version}.");
        if let Some(a) = &fw.available {
            line.push_str(&format!(" Available {}.", a.version));
        } else if let Some(at) = fw.updated_over_wifi() {
            line.push_str(&format!(" Updated {} over Wi-Fi.", nz_date(at)));
        }
        let update = fw.available.as_ref().map(|a| {
            let (display, package) = (d.id.clone(), a.package_id.clone());
            Button::main(format!("update-{}", d.id), "Update over Wi-Fi")
                .icon(Icon::Wifi)
                // It only opens the question, so a save or a check of the hub needn't turn it off.
                .enabled(!self.model.working())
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
                .child(text::muted(line).flex_1().min_w_0())
                .children(update),
        );
        for (i, notice) in self.firmware_notices(d, fw).into_iter().enumerate() {
            out = out.child(
                div()
                    .pt(px(10.0))
                    .child(notice.draw(format!("firmware-{}-{i}", d.id))),
            );
        }
        let why = if fw.hub_unaware {
            Some("Update the hub software to update this display over Wi-Fi.")
        } else {
            match fw.trust {
                Trust::NotReported => Some(
                    "It hasn't said which firmware keys it trusts, so it can't update over Wi-Fi. Unplug it and plug \
                     it back in to try again. If this message is still here afterwards, its firmware may be older \
                     than signed updates, or it was set up without keys: Reinstall firmware over USB, in its … menu, \
                     gives it new firmware and its maker's keys.",
                ),
                Trust::NoKeys => Some(
                    "It trusts no firmware keys, so it refuses every update over Wi-Fi. Use Reinstall firmware over \
                     USB, in its … menu, once to give it its maker's keys.",
                ),
                Trust::Keys(_) => None,
            }
        };
        out.when_some(why, |out, why| out.child(text::small(why).pt(px(8.0))))
    }

    /// How the last update ended, unless it simply worked, and why the next would have to wait.
    fn firmware_notices(&self, d: &DisplayView, fw: &DisplayFirmware) -> Vec<Notice> {
        let ended = fw.offer.as_ref().and_then(|(offer, phase)| {
            // Cancelling it here was already said, and leaves nothing to do.
            let quiet = matches!(phase, Phase::Cancelled(why) if why == "by_admin");
            if quiet || *phase == Phase::Installed {
                return None;
            }
            let (title, detail) = guidance::offer_words(
                phase,
                offer,
                fw.version.as_deref(),
                &self.model.poll_text(),
                fw.retry(&offer.package_id).as_ref(),
            );
            let tone = if phase.is_problem() {
                Tone::Warn
            } else {
                Tone::Quiet
            };
            let date = nz_date(offer.ended_at.unwrap_or(offer.updated_at));
            Some(Notice::new(tone, format!("{title}, {date}."), detail))
        });
        let paused = fw.paused.then(|| {
            let words = guidance::paused_words(&d.name);
            // The first sentence is the heading.
            let end = words.find(". ").map_or(words.len(), |i| i + 1);
            let (title, detail) = words.split_at(end);
            Notice::new(Tone::Quiet, title.to_string(), detail.trim_start().to_string())
        });
        ended.into_iter().chain(paused).collect()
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
        let step = usize::from(!waiting);
        let (title, detail) =
            guidance::offer_words(phase, offer, fw.version.as_deref(), &self.model.poll_text(), None);
        // With no attempts left it doesn't start at the next check-in, whatever the usual words say.
        let title = if waiting && fw.paused {
            "Waiting until this display can try again".to_string()
        } else {
            title
        };
        let out = band(
            FIRMWARE,
            Some(aside(format!("Updating, step {} of {UPDATE_STEPS}", step + 1))),
        )
        .child(text::body(title))
        .child(step_strip(UPDATE_STEPS, step).mt(px(8.0)).mb(px(12.0)));
        if !waiting {
            return out
                .child(
                    Notice::warning(
                        format!("Don't unplug {} or turn it off.", d.name),
                        "It restarts by itself when it's done.",
                    )
                    .draw(format!("updating-{}", d.id)),
                )
                .when(*phase == Phase::Restarting, |out| {
                    out.child(text::small(detail).pt(px(8.0)))
                });
        }
        let display = d.id.clone();
        // Offered only until the display takes the update up: after that it may finish whatever the
        // hub says.
        let cancel = Button::secondary(format!("offer-cancel-{}", d.id), "Cancel update")
            .small()
            .enabled(self.model.busy.is_none())
            .on_click(move |this: &mut Self, _, cx| {
                let op = this.model.cancel_offer(&display);
                this.run(op, cx);
            })
            .draw(self, window, cx);
        let words = if fw.paused {
            guidance::paused_words(&d.name)
        } else {
            "You can close this app. The hub carries on.".into()
        };
        out.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(text::small(words).flex_1().min_w_0())
                .child(cancel),
        )
    }
}

/// Where "Rename…" goes, first in a display's "…" menu, once the hub has a way to rename one. Today's
/// has none, so the app doesn't offer it.
fn with_rename(menu: Menu<Manager>) -> Menu<Manager> {
    menu
}

/// Words at the right-hand end of a heading.
fn aside(words: impl Into<SharedString>) -> AnyElement {
    text::small(words)
        .text_color(c(TEXT_FAINT))
        .ml_auto()
        .into_any_element()
}
