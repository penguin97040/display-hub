//! The real Hub section and its dialogs, from the same made-up hub as Displays.

use std::time::Instant;

use gpui::{prelude::*, AnyView, App, Window};
use hub_client::ClientError;
use hub_core::api::HelperView;
use zeroize::Zeroizing;

use super::displays::{after, model};
use super::sample::{now, DAY};
use super::setup::INSTALL_LINE;
use crate::app::Manager;
use crate::model::{Failure, Model, Section};

fn a_helper(id: &str, label: &str, feeds: &[&str], days: i64, revoked: bool) -> HelperView {
    HelperView {
        id: id.into(),
        label: label.into(),
        created_at: now().plus_seconds(-days * DAY),
        revoked,
        feeds: feeds.iter().map(|f| f.to_string()).collect(),
    }
}

/// Hub, with its usual helpers and then whatever `then` does.
fn on(then: impl FnOnce(&mut Model), cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            usual_helpers(m);
            then(m);
        },
        cx,
    )
}

fn usual_helpers(m: &mut Model) {
    m.section = Section::Hub;
    if let Some(r) = &mut m.last {
        r.helpers = vec![
            a_helper("1", "Pi helper pi-status", &["pi-status"], 20, false),
            a_helper("2", "Study computer", &["claude-usage", "chatgpt-plus"], 4, false),
            a_helper("3", "Old laptop", &["garden-weather"], 31, true),
        ];
    }
}

fn no_reply(m: &mut Model) {
    m.refresh();
    let error = ClientError::Unreachable("made up".into());
    m.finish(Err(Failure::Client(error)), Instant::now());
}

pub fn usual(_: &mut Window, cx: &mut App) -> AnyView {
    on(|_| {}, cx)
}

/// The Pi's clock is wrong, and three computers manage the hub.
pub fn clock(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        |m| {
            if let Some(r) = &mut m.last {
                r.status.clock_synchronised = Some(false);
                r.status.admins = 3;
            }
        },
        cx,
    )
}

/// Not answered yet since the app started.
pub fn no_answer(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        |m| {
            m.last = None;
            m.online = None;
        },
        cx,
    )
}

/// The same once the hub has been tried.
pub fn unreachable(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        |m| {
            m.last = None;
            no_reply(m);
        },
        cx,
    )
}

/// It answered before, and doesn't now.
pub fn lost(_: &mut Window, cx: &mut App) -> AnyView {
    on(no_reply, cx)
}

/// Hub software older than the app.
pub fn older(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        |m| {
            if let Some(r) = &mut m.last {
                r.status.version = "0.0.9".into();
                r.status.hosts = vec!["raspberrypi.local".into(), "192.168.1.20".into()];
            }
        },
        cx,
    )
}

pub fn no_helpers(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, |m| m.section = Section::Hub, cx)
}

pub fn helper(_: &mut Window, cx: &mut App) -> AnyView {
    on(Model::open_helper, cx)
}

/// Arriving from Pages, to connect a helper for one feed.
pub fn helper_feed(_: &mut Window, cx: &mut App) -> AnyView {
    on(|m| m.invite_for_feed("pi-status"), cx)
}

pub fn helper_problem(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        |m| {
            m.open_helper();
            m.helper.other.set("Garden_Weather");
            m.create_helper();
        },
        cx,
    )
}

/// A made-up string, for a helper with feeds of both kinds.
pub fn helper_string(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        |m| {
            m.open_helper();
            m.helper.invited = vec!["claude-max".into(), "pi-status".into()];
            m.helper.string = Some(Zeroizing::new(ONE_TIME.into()));
        },
        cx,
    )
}

/// The string copied, and then the command beside it.
pub fn helper_copied(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        |m| {
            m.open_helper();
            m.helper.invited = vec!["claude-max".into(), "pi-status".into()];
            m.helper.string = Some(Zeroizing::new(ONE_TIME.into()));
            m.note_copied(Some("helper-copy"));
            m.note_copied(Some("usage-login"));
        },
        cx,
    )
}

/// The shape of a one-time string, and nothing more.
pub(super) const ONE_TIME: &str = "dh1.MADE-UP-FOR-A-PICTURE.MADE-UP-FOR-A-PICTURE.MADE-UP-FOR-A-PICTURE.\
                                   MADE-UP-FOR-A-PICTURE";

pub fn helper_remove(_: &mut Window, cx: &mut App) -> AnyView {
    on(|m| m.ask_revoke_helper("2"), cx)
}

/// How to update the hub, in a developer build.
pub fn update(_: &mut Window, cx: &mut App) -> AnyView {
    how_to_update(None, |_| {}, cx)
}

/// The same in a release build.
pub fn update_release(_: &mut Window, cx: &mut App) -> AnyView {
    how_to_update(Some(INSTALL_LINE), |_| {}, cx)
}

/// The hub is newer than the app.
pub fn update_newer(_: &mut Window, cx: &mut App) -> AnyView {
    how_to_update(Some(INSTALL_LINE), |m| hub_runs(m, "99.0.0"), cx)
}

/// The hub's version can't be compared with the app's.
pub fn update_unreadable(_: &mut Window, cx: &mut App) -> AnyView {
    how_to_update(Some(INSTALL_LINE), |m| hub_runs(m, "local build"), cx)
}

pub fn update_no_answer(_: &mut Window, cx: &mut App) -> AnyView {
    how_to_update(
        Some(INSTALL_LINE),
        |m| {
            m.last = None;
            no_reply(m);
        },
        cx,
    )
}

fn hub_runs(m: &mut Model, version: &str) {
    if let Some(r) = &mut m.last {
        r.status.version = version.into();
    }
}

fn how_to_update(line: Option<&'static str>, then: impl FnOnce(&mut Model), cx: &mut App) -> AnyView {
    let mut model = model(|_, _| {});
    usual_helpers(&mut model);
    model.install_line = line;
    then(&mut model);
    cx.new(|cx| {
        let mut view = Manager::for_gallery(model, cx);
        view.show_update_hub();
        view
    })
    .into()
}
