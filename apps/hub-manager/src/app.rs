//! The window, drawn from the model: the top bar, the section under it and the dialogs over it.
//! Clicks and keys become model calls, and any resulting operation runs on the worker (`run`).
//!
//! Each section has a file of its own here, and `setup` is what shows until the app is paired.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{div, prelude::*, px, AnyElement, Context, Div, KeyDownEvent, SharedString, Stateful, Window};

use crate::field::{Field, FieldId, FormSlot};
use crate::guidance::{Guidance, Next, Tone};
use crate::kit::icon::Icon;
use crate::kit::tokens::{SPACE_GAP, SPACE_WINDOW};
use crate::kit::{
    self, command_box, copy_box, field_key, narrow, scroll_area, window_padding, Button, Kit, Notice, Tab,
    TopBar, View,
};
use crate::model::{is_pairing_string, Failure, Model, Op, Picked, Section, SettingsTab, SetupStep};
use crate::worker::{self, Ctx};

mod dialogs;
mod displays;
mod firmware_view;
mod hub;
mod import_view;
mod pages;
mod settings_view;
mod setup;
mod wizard;

#[cfg(feature = "dev-gallery")]
pub(crate) use settings_view::NOTHING_SECRET;

const MAC: bool = cfg!(target_os = "macos");

/// Room for the focus ring of a control at the top of what scrolls, which cuts off what is above it.
const RING: f32 = 4.0;

/// A dialog that only the window keeps: it asks for nothing the model would do.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Over {
    /// "Install another version" on a display, by its id.
    Versions(String),
    /// "Display details", by its id.
    Details(String),
    UpdateHub,
    /// "Export as a file…" on a page, by its id.
    Export(String),
}

pub struct Manager {
    pub model: Model,
    /// What operations run with. `None` in the gallery, where they go nowhere.
    ctx: Option<Arc<Ctx>>,
    kit: Kit<Self>,
    /// The step of setup, or the section and the part of Settings, last drawn, to start a new one from its
    /// top.
    drawn: (Option<SetupStep>, Section, SettingsTab),
    /// The page each display's preview is on, by the display's id.
    previewing: HashMap<String, String>,
    over: Option<Over>,
    /// The field last scrolled to because something is wrong with it.
    wrong: Option<FieldId>,
    /// The timer that looks at the ports is running.
    watching: bool,
    smoke_test: bool,
}

impl Manager {
    pub fn new(
        model: Model,
        ctx: Arc<Ctx>,
        smoke_test: bool,
        start: Option<Op>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::with(model, Some(ctx), cx);
        this.smoke_test = smoke_test;
        this.run(start, cx);
        // Checks the hub now and then while the window is open. A timer, not an animation: nothing
        // is drawn unless an answer changes something.
        if !smoke_test {
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let alive = this.update(cx, |this, cx| {
                    if this.model.expire_setup(Instant::now()) {
                        cx.notify();
                    }
                    let op = this.model.refresh_due(Instant::now());
                    if op.is_some() {
                        this.run(op, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            })
            .detach();
        }
        this
    }

    /// A window for the gallery, drawn from a made-up model. Nothing it is asked to do is done.
    #[cfg(feature = "dev-gallery")]
    pub fn for_gallery(model: Model, cx: &mut Context<Self>) -> Self {
        Self::with(model, None, cx)
    }

    /// Shows a key's details in Settings, by the key's id, or the hub's with `None`.
    #[cfg(feature = "dev-gallery")]
    pub fn show_key_details(&mut self, key: Option<&str>) {
        self.model.key_details = Some(key.unwrap_or(settings_view::HUB_KEY).to_string());
    }

    /// Opens "Export as a file…" for a page, by its id.
    #[cfg(feature = "dev-gallery")]
    pub fn show_export(&mut self, page: &str) {
        self.over = Some(Over::Export(page.to_string()));
    }

    fn with(model: Model, ctx: Option<Arc<Ctx>>, cx: &mut Context<Self>) -> Self {
        Self {
            drawn: (model.setup_step(), model.section, model.settings_tab),
            model,
            ctx,
            kit: Kit::new(cx),
            previewing: HashMap::new(),
            over: None,
            wrong: None,
            watching: false,
            smoke_test: false,
        }
    }

    /// Asks before the window closes, if that would lose something.
    pub fn guard_closing(&self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            this.update(cx, |this, cx| {
                cx.notify();
                this.model.may_close()
            })
            .unwrap_or(true)
        });
    }

    /// Hands an operation to the worker and applies its answer when it comes.
    fn run(&mut self, op: Option<Op>, cx: &mut Context<Self>) {
        cx.notify();
        let (Some(op), Some(ctx)) = (op, self.ctx.clone()) else {
            return;
        };
        let installing = matches!(op, Op::Install(_));
        let handle = worker::spawn(worker::execute(ctx, op));
        if installing {
            self.watch_install(cx);
        }
        cx.spawn(async move |this, cx| {
            let result = handle
                .await
                .unwrap_or_else(|e| Err(Failure::File(format!("The app stopped that task part way: {e}"))));
            let _ = this.update(cx, |this, cx| {
                let choosing = this.model.enrol.stage == crate::model::EnrolStage::Choose;
                this.model.finish(result, Instant::now());
                if choosing {
                    // A package has loaded, so its details are next.
                    this.start_details();
                }
                let op = this
                    .model
                    .take_picked()
                    .or_else(|| this.model.first_send())
                    .or_else(|| this.model.save_template_due())
                    .or_else(|| this.model.save_guide_if_pending())
                    .or_else(|| this.model.save_due_ticks())
                    .or_else(|| this.model.save_official_due())
                    .or_else(|| this.model.save_chip_code_due())
                    // Nobody asked for this, so it goes after everything someone did.
                    .or_else(|| this.model.copy_official_due());
                this.run(op, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Sends the form that a field is in: Enter in the field, or the form's own button.
    fn send_form(&mut self, id: FieldId, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.wrong = None;
        let op = match id {
            FieldId::Pairing | FieldId::PcName => self.model.submit_pairing(),
            FieldId::Form(FormSlot::Add, _) => self.model.submit_add(),
            FieldId::HelperPageTitle | FieldId::HelperPageKind | FieldId::HelperPageFeed => {
                self.model.submit_helper_page()
            }
            FieldId::HelperOther => self.model.create_helper(),
            FieldId::Form(FormSlot::Edit, _)
            | FieldId::EditTitle
            | FieldId::MeterLabel(_)
            | FieldId::MeterPercent(_)
            | FieldId::MeterResets(_)
            | FieldId::BigValue
            | FieldId::BigUnit
            | FieldId::BigCaption
            | FieldId::TextBody
            | FieldId::ListText(_)
            | FieldId::ListDetail(_)
            | FieldId::EditNote => self.model.save_edit(now),
            FieldId::EnrolName | FieldId::Ssid | FieldId::Password | FieldId::InstallMaker => {
                self.model.submit_details()
            }
            FieldId::OtherPort => {
                self.model.use_typed_port();
                self.look_at_ports(cx);
                None
            }
            FieldId::SignerLabel => self.model.save_label(),
            FieldId::PublisherLabel => self.model.create_publisher(),
            FieldId::DisplayName => self.model.save_rename(),
        };
        self.run(op, cx);
    }

    fn go(&mut self, s: Section, cx: &mut Context<Self>) {
        self.model.section = s;
        self.model.confirm = None;
        cx.notify();
    }

    // ---- frame --------------------------------------------------------------------------------------

    /// The top bar's sections, with what needs looking at. None are lit, or lead anywhere, until the
    /// app is paired and set up.
    fn top_bar(&self) -> TopBar {
        let now = Instant::now();
        let updates = (self.model.updates_waiting(now), self.model.updates_under_way(now));
        // Checking the hub goes on by itself, every few seconds at times, so it isn't said.
        let working = self
            .model
            .busy
            .as_ref()
            .filter(|_| self.model.working())
            .map(|b| SharedString::from(b.label()));
        let tabs = Section::ALL.into_iter().map(|s| {
            let tab = Tab::new(s.label());
            match (s, self.model.online) {
                (Section::Settings, _) => tab.icon(Icon::Gear),
                (Section::Displays, _) => match updates {
                    (0, 0) => tab,
                    (0, 1) => tab.state(kit::Tone::Warn, "1 Display firmware update under way"),
                    (0, n) => tab.state(kit::Tone::Warn, format!("{n} Display firmware updates under way")),
                    (1, _) => tab.state(kit::Tone::Warn, "1 Display firmware update available"),
                    (n, _) => tab.state(kit::Tone::Warn, format!("{n} Display firmware updates available")),
                },
                (Section::Hub, Some(true)) => tab.state(kit::Tone::Good, "Hub online"),
                (Section::Hub, Some(false)) => tab.state(kit::Tone::Bad, "Can't reach the hub"),
                _ => tab,
            }
        });
        let sections = self.model.setup_step().is_none();
        TopBar {
            tabs: if sections { tabs.collect() } else { Vec::new() },
            current: if sections { self.model.section as usize } else { 0 },
            working,
        }
    }

    /// What the app last had to say, under the top bar. A problem with the form in a dialog is said
    /// in the dialog instead.
    fn notice(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let n = self.model.notice.clone()?;
        // It waits for the step it is about.
        if self.model.setup_only_reads() {
            return None;
        }
        // Said in the dialog instead.
        let in_dialog = self.model.connected() && self.model.form_in_dialog();
        if (n.tone != Tone::Done && in_dialog) || self.model.new_page_shown() {
            return None;
        }
        let retry = (n.next == Next::Retry && self.model.connected()).then(|| {
            Button::secondary("notice-retry", "Check the hub again")
                .small()
                .enabled(self.model.busy.is_none())
                .on_click(|this: &mut Self, _, cx| {
                    let op = this.model.refresh();
                    this.run(op, cx);
                })
                .draw(self, window, cx)
        });
        let dismiss = Button::link("notice-dismiss", "Dismiss")
            .on_click(|this: &mut Self, _, _| this.model.dismiss_notice())
            .draw(self, window, cx);
        Some(
            self.said(&n)
                .action(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(14.0))
                        .children(retry)
                        .child(dismiss),
                )
                .draw("notice"),
        )
    }

    /// What went wrong with changes to pages, each until it is dismissed or settled: behind a dialog
    /// too, as it isn't about that.
    fn edit_notices(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        if !self.model.connected() {
            return Vec::new();
        }
        let notices = self.model.edit_notices.clone();
        let mut out = Vec::new();
        for (i, n) in notices.into_iter().enumerate() {
            let page = n.page.clone();
            let dismiss = Button::link(format!("page-notice-dismiss-{page}"), "Dismiss")
                .on_click(move |this: &mut Self, _, _| this.model.edit_notices.retain(|n| n.page != page))
                .draw(self, window, cx);
            out.push(
                self.said(&n.words)
                    .action(dismiss)
                    .draw(format!("page-notice-{i}")),
            );
        }
        out
    }

    /// A message from the model, looking the same wherever it is said.
    fn said(&self, n: &Guidance) -> Notice {
        let unreachable = self.model.online == Some(false) && n.next == Next::Retry;
        let tone = if unreachable {
            kit::Tone::Bad
        } else {
            notice_tone(n.tone)
        };
        let lead = if n.title.ends_with(['.', '?', '!']) {
            n.title.clone()
        } else {
            format!("{}.", n.title)
        };
        Notice::new(tone, lead, n.detail.clone())
    }

    /// What is wrong with a field, to say under it.
    fn wrong_with(&self, id: FieldId) -> Option<String> {
        self.model.error_at(id)
    }

    /// What is wrong with the form in view that none of its fields has said. Ask for it once they are
    /// drawn. The kit's dialogs show it above their buttons (see `Manager::dialog`), and a form on a
    /// section's own page above its own, or else it goes where the window's notices do.
    fn unplaced_error(&self) -> Option<AnyElement> {
        // A question may be about the form, but isn't it.
        let e = self
            .model
            .unplaced_error()
            .filter(|_| self.model.confirm.is_none())?;
        // The first sentence is the heading.
        let end = e.words.find(". ").map_or(e.words.len(), |i| i + 1);
        let (lead, rest) = e.words.split_at(end);
        let notice = Notice::new(kit::Tone::Bad, lead.to_string(), rest.trim_start().to_string());
        Some(notice.draw("form-error").into_any_element())
    }

    // ---- shared by the sections -------------------------------------------------------------------

    /// Hub's and Settings' cards: two columns, or one after the other in a narrow window.
    fn columns(
        &mut self,
        id: &'static str,
        left: Vec<Div>,
        right: Vec<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let stacked = narrow(window);
        let column = |cards: Vec<Div>| {
            div()
                .flex()
                .flex_col()
                .gap(px(SPACE_GAP))
                .min_w_0()
                .children(cards)
        };
        let (left, right) = (column(left), column(right));
        let content = div()
            .flex()
            .gap(px(SPACE_GAP))
            .px(px(window_padding(window)))
            .pt(px(RING))
            .pb(px(SPACE_WINDOW))
            .map(|d| {
                if stacked {
                    d.flex_col().child(left).child(right)
                } else {
                    d.items_start().child(left.flex_1()).child(right.flex_1())
                }
            });
        scroll_area(self, id, content, cx).flex_1().mt(px(-RING))
    }

    /// Something to copy in its box, with a Copy button under it that then says so.
    fn copy_command(
        &mut self,
        id: &'static str,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let shown = command_box(format!("{id}-text"), command);
        self.with_copy(shown, id, "Copy command", command.to_string(), window, cx)
    }

    /// A short command to run elsewhere, with its Copy button beside it.
    fn command(
        &mut self,
        id: &'static str,
        command: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let copied = self.model.was_copied(id);
        let copy = Button::secondary(id, if copied { "Copied" } else { "Copy" })
            .spoken(format!("Copy {command}"))
            .small()
            .icon(if copied { Icon::Tick } else { Icon::Copy })
            .on_click(move |this: &mut Self, _, cx| {
                this.copy(Some(id), command.to_string(), cx);
            })
            .draw(self, window, cx);
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(command_box(format!("{id}-text"), command).flex_1())
            .child(copy.flex_none())
    }

    fn with_copy(
        &mut self,
        shown: impl IntoElement,
        id: &'static str,
        label: &'static str,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let copy = self.copy_button(id, label, text, window, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(shown)
            .child(div().flex().child(copy))
    }

    fn copy_button(
        &mut self,
        id: &'static str,
        label: &'static str,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let copied = self.model.was_copied(id);
        Button::secondary(id, if copied { "Copied" } else { label })
            .small()
            .icon(if copied { Icon::Tick } else { Icon::Copy })
            .on_click(move |this: &mut Self, _, cx| {
                this.copy(Some(id), text.clone(), cx);
            })
            .draw(self, window, cx)
    }

    /// A string that works once, shown in a dialog until it closes, with its Copy button.
    fn one_time_string(
        &mut self,
        id: &'static str,
        what: &'static str,
        string: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let shown = copy_box(format!("{id}-text"), what, string);
        self.with_copy(shown, id, "Copy", string.to_string(), window, cx)
    }

    /// Puts text on the clipboard, and notes the Copy button it came from, if it says so afterwards. The
    /// gallery leaves the clipboard alone.
    fn copy(&mut self, from: Option<&'static str>, text: String, cx: &mut Context<Self>) {
        self.model.note_copied(from);
        kit::clipboard::write(self.may_use_clipboard(), text, cx);
    }

    /// Asks where the setup file goes.
    fn prompt_save(&mut self, cx: &mut Context<Self>) {
        let details = self.model.enrol.details;
        self.prompt_save_as("display-setup.dhbundle.json", cx, move |_, path| {
            Picked::SetupFile(path, details)
        });
    }

    /// Opens the system's window for saving a file, with a name suggested, then hands the place chosen to
    /// the model.
    fn prompt_save_as(
        &mut self,
        suggested: &str,
        cx: &mut Context<Self>,
        what: impl FnOnce(&mut Self, PathBuf) -> Picked + 'static,
    ) {
        if self.ctx.is_none() {
            return;
        }
        let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
        let answer = cx.prompt_for_new_path(&dir, Some(suggested));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = answer.await {
                let _ = this.update(cx, |this, cx| {
                    let picked = what(this, path);
                    let op = this.model.pick(picked);
                    this.run(op, cx);
                });
            }
        })
        .detach();
    }
}

impl Render for Manager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.smoke_test {
            self.smoke_test = false;
            window.on_next_frame(|_, cx| {
                println!("rendered");
                cx.quit();
            });
        }
        // A gallery window keeps the title it was opened with.
        if self.ctx.is_some() {
            let title = match (self.model.setup_step(), self.model.section) {
                (Some(_), _) => "Display Hub".to_string(),
                (None, s) => format!("{} · Display Hub", s.label()),
            };
            window.set_window_title(&title);
        }
        let showing = (
            self.model.setup_step(),
            self.model.section,
            self.model.settings_tab,
        );
        if self.drawn != showing {
            self.drawn = showing;
            self.kit.reset_scroll();
        }
        // A field that has just been found wrong is where to go on typing, and may be out of view.
        let wrong = self.model.form_error().and_then(|e| e.at);
        // The first frame can come before the window has a size, when there is nowhere to scroll to yet.
        if self.wrong != wrong && window.viewport_size().height > px(0.0) {
            self.wrong = wrong;
            if let Some(id) = wrong {
                self.kit.show(field_key::<Self>(id));
                self.kit.focus_on(field_key::<Self>(id));
            }
        }
        self.model.start_drawing();
        self.watch_ports(cx);
        let dialog = self.dialog();
        kit::screen(self, dialog, window, cx, |this, window, cx| {
            let bar = this.top_bar().draw(this, window, cx);
            let mut notices = this.edit_notices(window, cx);
            notices.extend(this.notice(window, cx));
            let section = match (this.model.setup_step(), this.model.section) {
                (Some(step), _) => this.setup(step, window, cx),
                (None, Section::Displays) => this.displays(window, cx),
                (None, Section::Pages) => this.pages(window, cx),
                (None, Section::Hub) => this.hub(window, cx),
                (None, Section::Settings) => this.settings(window, cx),
            };
            let mut notices: Vec<_> = notices.into_iter().map(IntoElement::into_any_element).collect();
            if !this.model.connected() || !this.model.form_in_dialog() {
                notices.extend(this.unplaced_error());
            }
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(bar)
                .when(!notices.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_none()
                            .flex_col()
                            .gap(px(8.0))
                            .px(px(window_padding(window)))
                            .pt(px(12.0))
                            .children(notices),
                    )
                })
                .child(section)
                .into_any_element()
        })
    }
}

impl View for Manager {
    type Field = FieldId;

    fn kit(&mut self) -> &mut Kit<Self> {
        &mut self.kit
    }

    fn field_mut(&mut self, id: FieldId) -> Option<&mut Field> {
        let m = &mut self.model;
        Some(match id {
            FieldId::Pairing => &mut m.pairing,
            FieldId::PcName => &mut m.pc_name,
            FieldId::Form(FormSlot::Add, i) => m.add.form.as_mut()?.text_mut(i)?,
            FieldId::Form(FormSlot::Edit, i) => m.edit.as_mut()?.form.as_mut()?.text_mut(i)?,
            FieldId::EditTitle => &mut m.edit.as_mut()?.title,
            FieldId::HelperPageTitle => &mut m.add.helper_page.as_mut()?.title,
            FieldId::HelperPageKind => &mut m.add.helper_page.as_mut()?.custom_kind,
            FieldId::HelperPageFeed => &mut m.add.helper_page.as_mut()?.feed,
            FieldId::HelperOther => &mut m.helper.other,
            FieldId::MeterLabel(i) => {
                &mut m
                    .edit
                    .as_mut()?
                    .content
                    .as_mut()?
                    .meter_rows_mut()?
                    .get_mut(i)?
                    .label
            }
            FieldId::MeterPercent(i) => {
                &mut m
                    .edit
                    .as_mut()?
                    .content
                    .as_mut()?
                    .meter_rows_mut()?
                    .get_mut(i)?
                    .percent
            }
            FieldId::MeterResets(i) => {
                &mut m
                    .edit
                    .as_mut()?
                    .content
                    .as_mut()?
                    .meter_rows_mut()?
                    .get_mut(i)?
                    .resets_in
            }
            FieldId::BigValue => m.edit.as_mut()?.content.as_mut()?.big_number_mut()?.0,
            FieldId::BigUnit => m.edit.as_mut()?.content.as_mut()?.big_number_mut()?.1,
            FieldId::BigCaption => m.edit.as_mut()?.content.as_mut()?.big_number_mut()?.2,
            FieldId::TextBody => m.edit.as_mut()?.content.as_mut()?.text_mut()?,
            FieldId::ListText(i) => {
                &mut m
                    .edit
                    .as_mut()?
                    .content
                    .as_mut()?
                    .list_rows_mut()?
                    .get_mut(i)?
                    .text
            }
            FieldId::ListDetail(i) => {
                &mut m
                    .edit
                    .as_mut()?
                    .content
                    .as_mut()?
                    .list_rows_mut()?
                    .get_mut(i)?
                    .detail
            }
            FieldId::EditNote => &mut m.edit.as_mut()?.content.as_mut()?.note,
            FieldId::EnrolName => &mut m.enrol.name,
            FieldId::Ssid => &mut m.enrol.ssid,
            FieldId::Password => &mut m.enrol.password,
            FieldId::OtherPort => &mut m.enrol.other_port,
            FieldId::InstallMaker => &mut m.enrol.maker,
            FieldId::SignerLabel => &mut m.fw.label_edit.as_mut()?.field,
            FieldId::PublisherLabel => &mut m.fw.publisher_label,
            FieldId::DisplayName => &mut m.rename.as_mut()?.name,
        })
    }

    fn edited(&mut self, id: FieldId, pasted: Option<&str>, cx: &mut Context<Self>) {
        // A pairing string is secret: once it's in the field, clear it from the clipboard. What was
        // pasted decides, whatever else the field holds.
        if id == FieldId::Pairing && pasted.is_some_and(is_pairing_string) {
            self.copy(None, String::new(), cx);
        }
        self.model.typing();
    }

    fn may_use_clipboard(&self) -> bool {
        self.ctx.is_some()
    }

    fn copied_from_field(&mut self) {
        self.model.note_copied(None);
    }

    fn submit(&mut self, id: FieldId, _: &mut Window, cx: &mut Context<Self>) {
        self.send_form(id, cx);
    }

    fn section(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = Section::ALL
            .get(index)
            .filter(|_| self.model.setup_step().is_none())
        {
            self.go(*s, cx);
        }
    }

    fn key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let md = &e.keystroke.modifiers;
        let command = if MAC { md.platform } else { md.control };
        match e.keystroke.key.as_str() {
            "f5" => {}
            "r" if command && !md.shift => {}
            "escape" => {
                self.model.escape();
                return cx.notify();
            }
            _ => return,
        }
        let op = self.model.refresh();
        self.run(op, cx);
    }
}

/// How a notice looks, by how bad its news is.
fn notice_tone(tone: Tone) -> kit::Tone {
    match tone {
        Tone::Done => kit::Tone::Good,
        Tone::Problem => kit::Tone::Warn,
        Tone::Danger => kit::Tone::Bad,
    }
}

/// DD/MM/YYYY and a 24-hour time in the PC's time zone, or UTC when it isn't known.
fn nz_date_time(t: hub_protocol::Timestamp) -> String {
    let utc = time::OffsetDateTime::from_unix_timestamp(t.unix()).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    let local = crate::LOCAL_OFFSET.get().map_or(utc, |o| utc.to_offset(*o));
    format!("{}, {:02}:{:02}", nz_date(t), local.hour(), local.minute())
}

/// DD/MM/YYYY in the PC's time zone, or UTC when it isn't known.
fn nz_date(t: hub_protocol::Timestamp) -> String {
    let utc = time::OffsetDateTime::from_unix_timestamp(t.unix()).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    let local = crate::LOCAL_OFFSET.get().map_or(utc, |o| utc.to_offset(*o));
    format!(
        "{:02}/{:02}/{}",
        local.day(),
        u8::from(local.month()),
        local.year()
    )
}
