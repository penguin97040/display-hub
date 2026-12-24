//! Dialogs: a scrim over the whole window, and a panel on it.
//!
//! GPUI has no focus trap. [`super::screen`] learns about the dialog before it draws the window's
//! content, so the controls behind aren't tab stops (`Kit::handle`), and the scrim's `.occlude()`
//! keeps the pointer from them.

use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, FocusHandle, SharedString, Stateful, Window};

use super::text::{self, sized};
use super::tokens::*;
use super::{ruled_scroll_area, shadow, usable, Action, View};

/// How wide a dialog gets, if the window has room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    Normal,
    /// For a wizard or a form.
    Wide,
    /// For a gallery.
    ExtraWide,
}

impl Width {
    fn most(self) -> f32 {
        match self {
            Width::Normal => SIZE_DIALOG,
            Width::Wide => SIZE_DIALOG_WIDE,
            Width::ExtraWide => SIZE_DIALOG_EXTRA_WIDE,
        }
    }

    /// The width there is for its content in this window.
    pub fn room(self, window: &Window) -> f32 {
        let panel = self
            .most()
            .min(f32::from(window.viewport_size().width) - 2.0 * SPACE_DIALOG);
        panel - 2.0 * (SPACE_DIALOG + 1.0)
    }
}

/// A window lower than this has little room between a dialog's title and its buttons.
const SHORT_WINDOW: f32 = 640.0;
/// Added to a step that has a notice at its top. No wizard has as many steps.
const WITH_NOTICE: usize = 100;

type Draw<V, T> = Box<dyn FnOnce(&mut V, &mut Window, &mut Context<V>) -> T>;

/// A dialog to hand to [`super::screen`].
pub struct Dialog<V: View> {
    id: SharedString,
    title: SharedString,
    width: Width,
    steps: Vec<SharedString>,
    /// Which of `steps` is lit.
    named: usize,
    step: usize,
    over: bool,
    start_on: Option<SharedString>,
    working: Option<SharedString>,
    above_buttons: Option<Draw<V, Option<AnyElement>>>,
    tall_notice: bool,
    on_close: Option<Action<V>>,
    body: Option<Draw<V, AnyElement>>,
    buttons: Option<Draw<V, Vec<AnyElement>>>,
}

impl<V: View> Dialog<V> {
    /// Keep the same `id` through a wizard's steps: it is one dialog.
    pub fn new(id: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            width: Width::Normal,
            steps: Vec::new(),
            named: 0,
            step: 0,
            over: false,
            start_on: None,
            working: None,
            above_buttons: None,
            tall_notice: false,
            on_close: None,
            body: None,
            buttons: None,
        }
    }

    pub fn width(mut self, width: Width) -> Self {
        self.width = width;
        self
    }

    /// A wizard's step names above the title, and the current one, counted from 0.
    pub fn steps(mut self, names: &[&str], now: usize) -> Self {
        self.steps = names.iter().map(|n| n.to_string().into()).collect();
        (self.named, self.step) = (now, now);
        self
    }

    /// The screen a dialog is on, counted from 0, where it doesn't show names for them or one name has more
    /// than one. Each opens at its top.
    pub fn at(mut self, step: usize) -> Self {
        self.step = step;
        self
    }

    /// This is a question about the dialog that is open, if one is. Focus goes back to the control that
    /// had it there once this closes and that dialog is drawn again.
    pub fn over(mut self) -> Self {
        self.over = true;
        self
    }

    /// The control that has focus when the dialog opens: a button's id, or a field's
    /// ([`super::field_key`]). Without it, or if that control is turned off, the first Tab goes
    /// to the first control.
    pub fn start_on(mut self, control: impl Into<SharedString>) -> Self {
        self.start_on = Some(control.into());
        self
    }

    /// What is being done now for the dialog, above its buttons.
    pub fn working(mut self, words: Option<impl Into<SharedString>>) -> Self {
        self.working = words.map(Into::into);
        self
    }

    /// Something that must be in view however far the body is scrolled, such as what is wrong with the
    /// form as a whole. Asked for once the body is drawn.
    pub fn above_buttons(
        mut self,
        draw: impl FnOnce(&mut V, &mut Window, &mut Context<V>) -> Option<AnyElement> + 'static,
    ) -> Self {
        self.above_buttons = Some(Box::new(draw));
        self
    }

    /// What is above the buttons takes several lines. In a short window it would leave no room for the body,
    /// so it goes at the top of that instead, and scrolls with it.
    pub fn tall_notice(mut self, tall: bool) -> Self {
        self.tall_notice = tall;
        self
    }

    fn notice_scrolls(&self, window: &Window) -> bool {
        self.tall_notice && f32::from(window.viewport_size().height) < SHORT_WINDOW
    }

    /// The step, for how far it is scrolled. It opens at its top again when a notice comes to be there.
    fn place(&self, window: &Window) -> usize {
        self.step
            + if self.notice_scrolls(window) {
                WITH_NOTICE
            } else {
                0
            }
    }

    /// What Escape does: the same as the Cancel button. Without it, Escape does nothing, for a step
    /// that mustn't be interrupted.
    pub fn on_close(mut self, on: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static) -> Self {
        self.on_close = Some(Rc::new(on));
        self
    }

    /// The content, which scrolls if the window is too short for it.
    pub fn body<E: IntoElement>(
        mut self,
        draw: impl FnOnce(&mut V, &mut Window, &mut Context<V>) -> E + 'static,
    ) -> Self {
        self.body = Some(Box::new(move |view, window, cx| {
            draw(view, window, cx).into_any_element()
        }));
        self
    }

    /// The row along the bottom, from the right. Put `div().flex_1()` after a button that belongs
    /// at the left, such as Back.
    pub fn buttons(
        mut self,
        draw: impl FnOnce(&mut V, &mut Window, &mut Context<V>) -> Vec<AnyElement> + 'static,
    ) -> Self {
        self.buttons = Some(Box::new(draw));
        self
    }

    pub(super) fn draw(self, view: &mut V, window: &mut Window, cx: &mut Context<V>) -> Stateful<Div> {
        let (notice_scrolls, place) = (self.notice_scrolls(window), self.place(window));
        let content = self.body.map(|f| f(view, window, cx));
        let mut above_buttons = self.above_buttons.and_then(|f| f(view, window, cx));
        let above_body = above_buttons.take_if(|_| notice_scrolls);
        let buttons = self.buttons.map_or(Vec::new(), |f| f(view, window, cx));
        let scroll_id = scroll_id(&self.id, place);
        let inside = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .px(px(SPACE_DIALOG))
            .pt(px(12.0))
            .pb(px(4.0))
            .children(above_body)
            .children(content);
        let scrolling = ruled_scroll_area(view, scroll_id, inside, SURFACE_CARD, cx);
        let panel = view.kit().dialog.as_ref().map(|d| d.panel.clone());
        let width = self.width.most();
        div()
            .id("scrim")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p(px(SPACE_DIALOG))
            .bg(c(SURFACE_SCRIM))
            .child(
                div()
                    .id("dialog")
                    .role(Role::Dialog)
                    .aria_label(self.title.clone())
                    .when_some(panel, |d, panel| d.track_focus(&panel))
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .w_full()
                    .max_w(px(width))
                    .rounded(px(RADIUS_DIALOG))
                    .bg(c(SURFACE_CARD))
                    .border_1()
                    .border_color(c(LINE_RAISED))
                    .shadow(shadow(24.0, 80.0))
                    .child(
                        div()
                            .flex_none()
                            .px(px(SPACE_DIALOG))
                            .pt(px(18.0))
                            .when(!self.steps.is_empty(), |d| {
                                d.child(step_names(&self.steps, self.named).mb(px(8.0)))
                            })
                            .child(text::dialog_title(self.title)),
                    )
                    .child(scrolling)
                    .children(
                        above_buttons.map(|el| div().flex_none().px(px(SPACE_DIALOG)).pt(px(12.0)).child(el)),
                    )
                    .children(self.working.map(|words| {
                        text::small(words.clone())
                            .id("dialog-working")
                            .role(Role::Status)
                            .aria_label(words)
                            .flex_none()
                            .px(px(SPACE_DIALOG))
                            .pt(px(12.0))
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .px(px(SPACE_DIALOG))
                            .when(!buttons.is_empty(), |d| d.pt(px(16.0)))
                            .pb(px(18.0))
                            .children(buttons),
                    ),
            )
    }
}

/// Where a dialog's step keeps how far it is scrolled.
fn scroll_id(dialog: &SharedString, step: usize) -> SharedString {
    format!("dialog-{dialog}-{step}").into()
}

/// A wizard's step names in a row, with the current one lit.
pub fn step_names(names: &[impl AsRef<str>], now: usize) -> Div {
    let mut row = sized(div(), META)
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_color(c(TEXT_FAINT));
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            row = row.child(div().flex_none().w(px(14.0)).h(px(1.0)).bg(c(LINE_EDGE)));
        }
        row = row.child(
            div()
                .flex_none()
                .when(i == now, |d| d.text_color(c(TEXT_BODY)))
                .child(name.as_ref().to_string()),
        );
    }
    row
}

/// The open dialog, as the kit remembers it between frames.
pub(super) struct Open<V: View> {
    id: SharedString,
    title: SharedString,
    step: usize,
    over: bool,
    under: Option<Under>,
    pub(super) panel: FocusHandle,
    pub(super) on_close: Option<Action<V>>,
    /// What had focus before.
    back: Option<FocusHandle>,
}

/// The dialog that a question was asked over, and the control that had focus there.
#[derive(Clone, Debug, PartialEq)]
struct Under {
    dialog: SharedString,
    control: Option<SharedString>,
}

/// What to remember as under a dialog that takes the place of `old`, and the control to give focus back
/// to if it is one that a question was asked over. One question can follow another: what is under the
/// first is under the second.
fn replacing(
    old: (SharedString, bool, Option<Under>),
    focused: Option<SharedString>,
    new: &SharedString,
    over: bool,
) -> (Option<Under>, Option<SharedString>) {
    match (over, old) {
        (true, (_, true, under)) => (under, None),
        (true, (dialog, false, _)) => (
            Some(Under {
                dialog,
                control: focused,
            }),
            None,
        ),
        (false, (_, _, under)) => (None, under.filter(|u| u.dialog == *new).and_then(|u| u.control)),
    }
}

/// Whether the dialog to show, by its id and title, is the one that is open. A question that takes the
/// place of another is a new one whatever its id, so that focus starts on its safe button and not wherever
/// it was. Any other dialog may change its title as it goes.
fn still_open(open: (&str, &str), new: (&str, &str), question: bool) -> bool {
    open.0 == new.0 && (!question || open.1 == new.1)
}

/// Whether a dialog's step shows from its top: it has just opened, or been moved on to. One that comes back
/// after a question about it stays where it was, with the control that has focus again in view.
/// `open` is the dialog before it, by its id and step, and the one that was asked over.
fn from_top(open: Option<(&str, usize, Option<&str>)>, id: &str, step: usize) -> bool {
    open.is_none_or(|(was, was_on, under)| under != Some(id) && (was != id || was_on != step))
}

/// What this frame's dialog means for focus, to act on once everything is drawn.
pub(super) enum Moved {
    No,
    /// The controls to give focus to: the first that can have it.
    Opened([Option<SharedString>; 2]),
    Closed(Option<FocusHandle>),
}

/// Compares this frame's dialog with the last one's.
pub(super) fn sync<V: View>(
    view: &mut V,
    dialog: Option<&Dialog<V>>,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Moved {
    let kit = view.kit();
    let same = |open: &Open<V>, new: &Dialog<V>| {
        still_open((&open.id, &open.title), (&new.id, &new.title), new.over)
    };
    let place = dialog.map_or(0, |d| d.place(window));
    if let Some(new) = dialog {
        let open = kit
            .dialog
            .as_ref()
            .filter(|open| open.id != new.id || same(open, new));
        let open = open.map(|open| {
            let under = open.under.as_ref().map(|u| u.dialog.as_ref());
            (open.id.as_ref(), open.step, under)
        });
        if from_top(open, &new.id, place) {
            kit.scrolls.remove(&scroll_id(&new.id, place));
        }
    }
    match (dialog, &mut kit.dialog) {
        (None, None) => Moved::No,
        (None, Some(_)) => Moved::Closed(kit.dialog.take().and_then(|d| d.back)),
        (Some(new), Some(open)) if same(open, new) => {
            open.title.clone_from(&new.title);
            open.on_close.clone_from(&new.on_close);
            open.step = place;
            Moved::No
        }
        (Some(new), _) => {
            // A menu would be drawn over the dialog.
            let menu_back = kit.menu.take().map(|m| m.back);
            let focused = kit
                .focus
                .iter()
                .find(|(_, (h, _))| h.is_focused(window))
                .map(|(id, _)| id.clone());
            let (mut under, mut again) = (None, None);
            let back = match (kit.dialog.take(), menu_back) {
                (Some(old), _) => {
                    (under, again) = replacing((old.id, old.over, old.under), focused, &new.id, new.over);
                    old.back
                }
                (None, Some(back)) => back,
                (None, None) => window.focused(cx),
            };
            kit.dialog = Some(Open {
                id: new.id.clone(),
                title: new.title.clone(),
                step: place,
                over: new.over,
                under,
                panel: cx.focus_handle(),
                on_close: new.on_close.clone(),
                back,
            });
            Moved::Opened([again, new.start_on.clone()])
        }
    }
}

/// Moves focus into a dialog that just opened, or back to where it was before. A control that is gone
/// or turned off can't take it: the dialog itself does, or the window.
pub(super) fn settle<V: View>(view: &mut V, moved: Moved, window: &mut Window, cx: &mut Context<V>) {
    let kit = view.kit();
    if !matches!(moved, Moved::No) {
        // Whatever was waiting to have focus again is behind the dialog, or went with it.
        kit.waiting = None;
    }
    let to = match moved {
        Moved::No => return,
        Moved::Opened(on) => on
            .into_iter()
            .flatten()
            .find_map(|id| usable(&kit.focus, |i, _| *i == id))
            .or_else(|| kit.dialog.as_ref().map(|d| d.panel.clone())),
        Moved::Closed(back) => back
            .and_then(|b| usable(&kit.focus, |_, h| *h == b))
            .or_else(|| Some(kit.root.clone())),
    };
    // Once this frame is drawn: GPUI ignores a focus change's request to redraw while it is drawing,
    // so the ring would stay on the control that lost it.
    if let Some(to) = to {
        cx.defer_in(window, move |_, window, cx| {
            window.focus(&to, cx);
            cx.notify();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dialog_opens_at_its_top_and_a_question_over_it_leaves_it_where_it_was() {
        assert!(from_top(None, "install", 0));
        assert!(
            !from_top(Some(("install", 0, None)), "install", 0),
            "it is open already"
        );
        assert!(
            from_top(Some(("install", 0, None)), "install", 1),
            "its next step"
        );
        assert!(from_top(Some(("install", 1, None)), "enrol", 0), "another dialog");
        // The question itself, and then what was under it.
        assert!(from_top(Some(("install", 1, None)), "confirm", 0));
        assert!(!from_top(Some(("confirm", 0, Some("install"))), "install", 1));
    }

    #[test]
    fn a_question_that_replaces_another_is_a_new_one() {
        let remove = ("confirm", "Remove Desk?");
        assert!(still_open(remove, remove, true));
        assert!(!still_open(remove, ("confirm", "Discard changes to Bins?"), true));
        assert!(!still_open(
            remove,
            ("confirm-close", "Close without saving?"),
            true
        ));
        // A wizard's steps have titles of their own.
        assert!(still_open(
            ("enrol", "Add a display"),
            ("enrol", "Send the setup details"),
            false
        ));
        assert!(!still_open(remove, ("enrol", "Add a display"), false));
    }

    #[test]
    fn a_question_over_a_dialog_gives_focus_back_to_the_control_that_had_it() {
        let id = |s: &'static str| SharedString::from(s);
        let send = Some(id("send"));
        let under = |control| {
            Some(Under {
                dialog: id("enrol"),
                control,
            })
        };
        // A question over the dialog, then another in its place, then the dialog again.
        let first = replacing((id("enrol"), false, None), send.clone(), &id("confirm"), true);
        assert_eq!(first, (under(send.clone()), None));
        let second = replacing(
            (id("confirm"), true, first.0),
            Some(id("cancel")),
            &id("confirm-again"),
            true,
        );
        assert_eq!(second, (under(send.clone()), None));
        let after = |new| {
            replacing(
                (id("confirm-again"), true, second.0.clone()),
                None,
                &id(new),
                false,
            )
        };
        assert_eq!(after("enrol"), (None, send));
        // A different dialog starts where it says it does.
        assert_eq!(after("install"), (None, None));
        // So does the next step of one, and a question that had no dialog under it leaves nothing.
        let step = replacing(
            (id("helper"), false, None),
            Some(id("make")),
            &id("string"),
            false,
        );
        assert_eq!(step, (None, None));
        let alone = replacing((id("confirm"), true, None), None, &id("confirm-again"), true);
        assert_eq!(alone, (None, None));
    }
}
