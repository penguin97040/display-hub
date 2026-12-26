//! A development tool: draws one screen from made-up state, so any state can be looked at without
//! causing it for real.
//!
//! ```text
//! hub-manager --gallery <name> [--size WxH] [--parked]
//! ```
//!
//! It is behind the `dev-gallery` feature, which is off by default and never in a release. Nothing
//! here may build a `worker::Ctx`, read or save settings, or touch the credential store, a serial
//! port or the network: a scene is only a view and the values it was given.
//!
//! The app's own screens are drawn by the app's own view, fed a `Model` that made-up events have
//! brought to the state to look at: `displays`, `pages`, `hub`, `settings` and `setup`. `sheet` has
//! every part of the kit and every kind of page side by side, and `sample` the made-up pages they
//! all share and a dialog to try the keyboard in.
//!
//! To add a scene, write a function that makes its view and name it in [`SCENES`].
//! `tools/winshot.ps1` takes the pictures.

mod displays;
mod hub;
mod pages;
mod sample;
mod settings;
mod setup;
mod sheet;

use gpui::{
    div, prelude::*, px, size, AnyView, App, Bounds, Context, Pixels, SharedString, Size, TitlebarOptions,
    Window, WindowBounds, WindowOptions,
};
use gpui_platform::application;

use crate::assets;

/// Makes a scene's view.
type Scene = fn(&mut Window, &mut App) -> AnyView;

const SCENES: &[(&str, Scene)] = &[
    ("components", |_, cx| sheet::view(sheet::Shown::Components, cx)),
    ("previews", |_, cx| sheet::view(sheet::Shown::Kinds, cx)),
    ("previews-full", |_, cx| sheet::view(sheet::Shown::Full, cx)),
    ("previews-states", |_, cx| sheet::view(sheet::Shown::States, cx)),
    ("previews-sizes", |_, cx| sheet::view(sheet::Shown::Sizes, cx)),
    ("previews-layout", |_, cx| sheet::view(sheet::Shown::Layout, cx)),
    ("previews-layout-states", |_, cx| {
        sheet::view(sheet::Shown::LayoutStates, cx)
    }),
    ("previews-updating", |_, cx| {
        sheet::view(sheet::Shown::Updating, cx)
    }),
    ("displays-update-sent", displays::update_sent),
    ("displays-updating-new", displays::updating_new),
    ("displays-updating-old", displays::updating_old),
    ("displays-rename", displays::rename),
    ("displays-rename-problem", displays::rename_problem),
    ("displays-install-same", displays::install_done_same),
    ("displays-reinstall", displays::reinstall),
    ("displays-reinstall-old-hub", displays::reinstall_old_hub),
    ("displays-reinstall-match", displays::reinstall_match),
    (
        "displays-reinstall-match-asking",
        displays::reinstall_match_asking,
    ),
    ("displays-reinstall-other", displays::reinstall_other),
    ("displays-reinstall-not-it", displays::reinstall_not_it),
    (
        "displays-reinstall-stopped-other",
        displays::reinstall_stopped_other,
    ),
    (
        "displays-reinstall-stopped-not-it",
        displays::reinstall_stopped_not_it,
    ),
    ("displays-reinstall-name-kept", displays::reinstall_name_kept),
    (
        "displays-reinstall-still-in-use",
        displays::reinstall_still_in_use,
    ),
    ("displays-install-ready", displays::install_ready),
    ("displays-install-typed-port", displays::install_typed_port),
    ("displays-install-official", displays::install_official),
    ("displays-install-no-details", displays::install_no_details),
    ("displays-add-late-unknown", displays::add_late_unknown),
    ("displays-add-may-be-other", displays::add_may_be_other),
    ("displays-add-unsteady", displays::add_unsteady),
    ("displays-add-changed", displays::add_changed),
    ("displays-install-problem", displays::install_problem),
    ("displays-install-offline", displays::install_offline),
    ("displays-not-sent", displays::not_sent),
    ("displays-not-sent-again", displays::not_sent_again),
    ("displays-not-sent-closing", displays::not_sent_closing),
    ("displays-not-sent-closed", displays::not_sent_closed),
    ("displays-maybe-sent", displays::maybe_sent),
    ("displays-maybe-sent-joined", displays::maybe_sent_joined),
    ("displays-maybe-sent-closing", displays::maybe_sent_closing),
    ("displays-maybe-sent-closed", displays::maybe_sent_closed),
    ("displays-details", displays::details),
    ("displays-details-unknown", displays::details_unknown),
    ("displays-lost", displays::lost),
    ("displays-two-updates", displays::two_updates),
    ("displays-working", displays::working),
    ("displays-add-working", displays::add_working),
    ("displays-update-offline", displays::update_offline),
    ("displays-reinstalled", displays::install_done_again),
    ("displays-reinstalled-remove", displays::remove_old),
    (
        "displays-install-other-hardware",
        displays::install_wrong_hardware,
    ),
    (
        "displays-install-other-hardware-asking",
        displays::install_wrong_hardware_asking,
    ),
    ("displays-sent-elsewhere", displays::sent_elsewhere),
    ("displays-keys-withheld", displays::keys_withheld),
    (
        "displays-keys-withheld-typed-port",
        displays::keys_withheld_typed_port,
    ),
    ("displays-sent-without-keys", displays::sent_without_keys),
    ("displays-installing-closing", displays::installing_closing),
    ("hub", hub::usual),
    ("hub-clock", hub::clock),
    ("hub-no-answer", hub::no_answer),
    ("hub-unreachable", hub::unreachable),
    ("hub-lost", hub::lost),
    ("hub-older", hub::older),
    ("hub-no-helpers", hub::no_helpers),
    ("hub-helper", hub::helper),
    ("hub-helper-feed", hub::helper_feed),
    ("hub-helper-problem", hub::helper_problem),
    ("hub-helper-string", hub::helper_string),
    ("hub-helper-copied", hub::helper_copied),
    ("hub-helper-remove", hub::helper_remove),
    ("hub-update", hub::update),
    ("hub-update-release", hub::update_release),
    ("hub-update-newer", hub::update_newer),
    ("hub-update-unreadable", hub::update_unreadable),
    ("hub-update-no-answer", hub::update_no_answer),
    ("settings", settings::general),
    ("settings-key", settings::general_key),
    ("settings-disconnect", settings::disconnect),
    ("settings-copied", settings::copied),
    ("settings-advanced", settings::advanced),
    ("settings-advanced-none", settings::none),
    ("settings-advanced-official", settings::official),
    ("settings-official-copying", settings::official_copying),
    ("settings-official-copied", settings::official_copied),
    ("displays-official-copied", settings::official_copied_displays),
    ("settings-official-removed", settings::official_removed),
    ("settings-official-replaced", settings::official_replaced),
    ("settings-official-full", settings::official_full),
    ("settings-official-ask", settings::official_ask),
    ("displays-official-copying", settings::official_copying_displays),
    (
        "displays-official-copying-dialog",
        settings::official_copying_dialog,
    ),
    ("settings-official-on-offer", settings::official_all_on_offer),
    ("settings-official-failed", settings::official_failed),
    ("settings-official-gave-up", settings::official_gave_up),
    ("displays-install-only-official", displays::install_only_official),
    ("settings-advanced-many", settings::many),
    ("settings-advanced-remove", settings::remove),
    ("settings-advanced-old-hub", settings::old_hub),
    ("settings-naming", settings::naming),
    ("settings-naming-problem", settings::naming_problem),
    ("settings-publisher", settings::publisher_form),
    ("settings-publisher-problem", settings::publisher_problem),
    ("settings-publisher-string", settings::publisher_string),
    ("settings-publisher-remove", settings::publisher_remove),
    ("settings-about", settings::about),
    ("setup-need", setup::need),
    ("setup-need-pi-help", setup::pi_help),
    ("setup-install", setup::install),
    ("setup-install-at-the-pi", setup::install_at_the_pi),
    ("setup-install-developer", setup::install_developer),
    ("setup-connect", setup::connect),
    ("setup-connect-at-the-pi", setup::connect_at_the_pi),
    ("setup-connect-wrong", setup::connect_wrong),
    ("setup-connect-used", setup::connect_used),
    ("setup-connect-by-address", setup::connect_by_address),
    ("setup-connect-other-key", setup::connect_other_key),
    ("setup-connect-no-store", setup::connect_no_store),
    ("setup-connect-not-kept", setup::connect_not_kept),
    ("setup-connecting", setup::connecting),
    ("setup-disconnected", setup::disconnected),
    ("setup-first-display", setup::first_display),
    ("setup-first-display-unknown", setup::first_display_unknown),
    (
        "setup-first-display-unreachable",
        setup::first_display_unreachable,
    ),
    (
        "setup-first-display-not-found-out",
        setup::first_display_not_found_out,
    ),
    ("setup-again", setup::again),
    ("setup-bad-string", setup::bad_string),
    ("setup-mistyped", setup::mistyped),
    ("setup-no-name", setup::no_name),
    ("setup-expired", setup::expired),
    ("setup-used", setup::used),
    ("setup-by-address", setup::by_address),
    ("setup-pairing", setup::pairing),
    ("displays", displays::two),
    ("displays-one", displays::one),
    ("displays-three", displays::three),
    ("displays-none", displays::none),
    ("displays-checklist", displays::checklist),
    ("displays-no-pages", displays::no_pages),
    ("displays-offline", displays::offline),
    ("displays-never-answered", displays::never_answered),
    ("displays-waiting", displays::waiting),
    ("displays-paused", displays::paused),
    ("displays-downloading", displays::downloading),
    ("displays-waiting-silent", displays::waiting_silent),
    ("displays-waiting-offline", displays::waiting_offline),
    ("displays-downloading-long", displays::downloading_long),
    (
        "displays-downloading-long-heard",
        displays::downloading_long_heard,
    ),
    ("displays-update-stopped", displays::stopped),
    ("displays-update-later-hub", displays::going),
    ("displays-update-not-started", displays::not_started),
    ("displays-refused", displays::refused),
    ("displays-expired", displays::expired),
    ("displays-update-called-off", displays::called_off),
    ("displays-updated-usb", displays::updated_usb),
    ("displays-menu-offline", displays::menu_offline),
    ("displays-versions-updating", displays::versions_updating),
    ("displays-versions-long", displays::versions_long),
    ("displays-versions-offline", displays::versions_offline),
    ("displays-update-paused", displays::update_paused),
    ("displays-update-silent", displays::update_silent),
    ("displays-update-no-hub", displays::update_no_hub),
    ("displays-rolled-back", displays::rolled_back),
    ("displays-failed", displays::failed),
    ("displays-no-keys", displays::no_keys),
    ("displays-old-hub", displays::old_hub),
    ("displays-full", displays::full),
    ("displays-long", displays::long),
    ("displays-saving", displays::saving),
    ("displays-not-saved", displays::not_saved),
    ("displays-menu", displays::menu),
    ("displays-remove", displays::remove),
    ("displays-update", displays::update),
    ("displays-update-other-maker", displays::update_other_maker),
    ("displays-update-unknown-maker", displays::update_unknown_maker),
    ("displays-older", displays::older),
    ("displays-versions", displays::versions),
    ("displays-add", displays::add),
    ("displays-add-problem", displays::add_problem),
    ("displays-add-nothing", displays::add_nothing),
    ("displays-add-checking", displays::add_checking),
    ("displays-add-silent", displays::add_silent),
    ("displays-add-set-up", displays::add_set_up),
    ("displays-add-port-busy", displays::add_port_busy),
    ("displays-add-port-not-allowed", displays::add_port_not_allowed),
    ("displays-add-several", displays::add_several),
    ("displays-add-details", displays::add_details),
    ("displays-add-sending", displays::add_sending),
    ("displays-add-again", displays::add_again),
    ("displays-add-unplugged", displays::add_unplugged),
    ("displays-add-file", displays::add_file),
    ("displays-add-file-ready", displays::add_file_ready),
    ("displays-add-late", displays::add_late),
    ("displays-add-late-offline", displays::add_late_offline),
    ("displays-add-two-joined", displays::add_two_joined),
    ("displays-add-done", displays::add_done),
    ("displays-installing-erasing", displays::installing_erasing),
    ("displays-installed-waiting", displays::installed_waiting),
    ("displays-add-waiting", displays::add_waiting),
    ("displays-install", displays::install),
    ("displays-installing", displays::installing),
    ("pages", pages::number),
    ("pages-meter", pages::bars),
    ("pages-usage", pages::usage),
    ("pages-usage-long", pages::usage_typed_in),
    ("pages-text", pages::note),
    ("pages-list", pages::jobs),
    ("pages-custom", pages::custom),
    ("pages-live", pages::live),
    ("pages-out-of-date", pages::out_of_date),
    ("pages-waiting", pages::waiting),
    ("pages-sample", pages::sample),
    ("pages-none", pages::none),
    ("pages-one", pages::one),
    ("pages-limit", pages::limit),
    ("pages-long", pages::long),
    ("pages-changed", pages::changed),
    ("pages-form-error", pages::form_error),
    ("pages-saving", pages::saving),
    ("pages-not-saved", pages::not_saved),
    ("pages-elsewhere", pages::elsewhere),
    ("pages-deletes", pages::deletes),
    ("pages-source-away", pages::source_away),
    ("pages-kept-aside", pages::aside),
    ("pages-gone", pages::gone),
    ("pages-kind-change", pages::kind_change),
    ("pages-discard", pages::discard),
    ("pages-discard-unsure", pages::discard_unsure),
    ("pages-discard-saving", pages::discard_saving),
    ("pages-discarded", pages::discarded),
    ("pages-not-shown", pages::not_shown),
    ("pages-half-saved", pages::half_saved),
    ("pages-closing", pages::closing),
    ("settings-disconnect-changes", pages::disconnecting),
    ("pages-menu", pages::menu),
    ("pages-menu-busy", pages::menu_busy),
    ("pages-remove", pages::remove),
    ("pages-new", pages::new),
    ("pages-new-form", pages::new_form),
    ("pages-new-usage", pages::new_usage),
    ("pages-new-error", pages::new_error),
    ("pages-new-helper", pages::new_helper),
    ("pages-new-helper-own-kind", pages::new_helper_own_kind),
    ("pages-new-failed", pages::new_failed),
    ("pages-new-setup", pages::new_setup),
    ("pages-new-feed", pages::new_feed),
    ("pages-new-imported", pages::new_imported),
    ("pages-new-left-out", pages::new_left_out),
    ("pages-import-reading", pages::import_reading),
    ("pages-import", pages::import_typed),
    ("pages-import-form", pages::import_form),
    ("pages-import-form-error", pages::import_form_error),
    ("pages-import-helper", pages::import_helper),
    ("pages-import-feed-in-use", pages::import_feed_in_use),
    ("pages-import-setup", pages::import_setup),
    ("pages-import-own-kind", pages::import_own_kind),
    ("pages-import-several", pages::import_several),
    ("pages-import-long", pages::import_long),
    ("pages-import-adding", pages::import_adding),
    ("pages-import-feed", pages::import_feed),
    ("pages-import-replace", pages::import_replace),
    ("pages-import-remove", pages::import_remove),
    ("pages-import-cant-open", pages::import_cant_open),
    ("pages-import-too-big", pages::import_too_big),
    ("pages-import-not-a-template", pages::import_not_a_template),
    ("pages-import-newer", pages::import_newer),
    ("pages-import-hidden", pages::import_hidden),
    ("pages-import-built-in", pages::import_built_in),
    ("pages-import-too-many", pages::import_too_many),
    ("pages-import-unknown-kind", pages::import_unknown_kind),
    ("pages-import-mistake", pages::import_mistake),
    ("pages-import-layout", pages::import_layout),
    ("pages-import-layout-scrolls", pages::import_layout_scrolls),
    ("pages-import-layout-old-hub", pages::import_layout_old_hub),
    ("pages-import-layout-displays", pages::import_layout_displays),
    ("pages-layout", pages::layout),
    ("pages-layout-waiting", pages::layout_waiting),
    ("pages-replace", pages::replace),
    ("pages-replace-new-keys", pages::replace_new_keys),
    ("pages-replace-choose", pages::replace_choose),
    ("pages-replace-none", pages::replace_none),
    ("pages-replace-working", pages::replace_working),
    ("pages-export", pages::export),
    ("pages-export-form", pages::export_form),
    // For trying the keyboard: Send turns itself off, and "…" is a menu in a dialog.
    ("dialog-work", |_, cx| sample::view(false, cx)),
    // The same with Send off from the start, though focus is meant to start on it.
    ("dialog-working", |_, cx| sample::view(true, cx)),
];

/// What to draw, from the command line.
#[derive(Debug, PartialEq)]
pub struct Request {
    name: String,
    size: (f32, f32),
    /// Open the window hidden, for `tools/winshot.ps1` to put beyond the screens before it shows.
    parked: bool,
}

impl Request {
    pub fn new(name: String) -> Self {
        Self {
            name,
            size: (1120.0, 740.0),
            parked: false,
        }
    }

    pub fn park(&mut self) {
        self.parked = true;
    }

    /// Sets the window's size from `1120x740`.
    pub fn set_size(&mut self, text: &str) -> Result<(), String> {
        let wrong = || format!("--size needs a width and height such as 1120x740, not {text:?}");
        let (w, h) = text.split_once('x').ok_or_else(wrong)?;
        let side = |s: &str| {
            s.parse::<u16>()
                .ok()
                .filter(|n| (200..=8000).contains(n))
                .map(f32::from)
        };
        self.size = side(w).zip(side(h)).ok_or_else(wrong)?;
        Ok(())
    }
}

fn find(name: &str) -> Result<Scene, String> {
    SCENES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, scene)| *scene)
        .ok_or_else(|| {
            let names: Vec<&str> = SCENES.iter().map(|(n, _)| *n).collect();
            format!(
                "no gallery screen called {name:?}. There is: {}",
                names.join(", ")
            )
        })
}

/// The window holds the scene, whatever kind of view it is.
struct Frame(AnyView);

impl Frame {
    /// Asks `winshot.ps1` to park the window, once it is laid out at the size asked for. Moving and
    /// showing it while it is still opening can leave it laid out at the size it was made with, so
    /// that a picture shows only part of it.
    fn park_when_sized(name: String, wanted: Size<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let ask = move |window: &mut Window| {
            let now = window.viewport_size();
            let off = |a: Pixels, b: Pixels| f32::from(a - b).abs();
            if off(now.width, wanted.width) < 1.0 && off(now.height, wanted.height) < 1.0 {
                window.set_window_title(&format!("Gallery {name} (parked)"));
            }
        };
        ask(window);
        cx.observe_window_bounds(window, move |_, window, _| ask(window))
            .detach();
    }
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

/// Opens the scene's window and runs until it is closed.
pub fn run(request: Request) -> Result<(), String> {
    let scene = find(&request.name)?;
    application()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            assets::set_up_text(cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let (w, h) = request.size;
            let title: SharedString = format!("Gallery {}", request.name).into();
            let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(title),
                    ..Default::default()
                }),
                show: !request.parked,
                focus: !request.parked,
                ..Default::default()
            };
            let opened = cx.open_window(options, move |window, cx| {
                if request.parked {
                    // A hidden window doesn't get its size until it is shown by GPUI, which it never is.
                    window.resize(size(px(w), px(h)));
                }
                let view = scene(window, cx);
                cx.new(|cx| {
                    if request.parked {
                        Frame::park_when_sized(request.name, size(px(w), px(h)), window, cx);
                    }
                    Frame(view)
                })
            });
            if let Err(e) = opened {
                eprintln!("hub-manager: couldn't open a window: {e}");
                cx.quit();
            }
        });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_read_and_nonsense_is_refused() {
        let mut r = Request::new("displays".into());
        r.set_size("720x520").unwrap();
        assert_eq!(r.size, (720.0, 520.0));
        for bad in ["", "720", "x", "0x0", "720x", "-1x5", "99999x99999", "NaNxNaN"] {
            assert!(r.set_size(bad).is_err(), "{bad:?}");
        }
        assert_eq!(r.size, (720.0, 520.0), "a refused size changes nothing");
    }

    #[test]
    fn an_unknown_name_lists_the_known_ones() {
        assert!(find("components").is_ok());
        assert!(find("nope").unwrap_err().contains("displays-menu"));
    }
}
