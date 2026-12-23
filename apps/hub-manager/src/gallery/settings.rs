//! The real Settings section and its dialogs, from the same made-up hub as Displays.

use gpui::{prelude::*, AnyView, App, Window};
use hub_core::api::{PublisherView, SignerView};
use zeroize::Zeroizing;

use super::displays::{after, another_makers, bundled, model, package, Hub, Shown, NEW, OLD, OTHER_KEY};
use super::hub::ONE_TIME;
use super::sample::{now, DAY};
use crate::app::Manager;
use crate::firmware::fingerprint;
use crate::guidance::Guidance;
use crate::model::{Model, Section, SettingsTab};

/// Settings, on this part of it.
fn on(
    tab: SettingsTab,
    change: impl FnOnce(&mut Hub, &mut Vec<Shown>),
    then: impl FnOnce(&mut Model),
    cx: &mut App,
) -> AnyView {
    after(
        change,
        |m| {
            m.section = Section::Settings;
            m.settings_tab = tab;
            then(m);
        },
        cx,
    )
}

/// A key's details, or the hub's, showing on this part of Settings.
fn with_key(
    tab: SettingsTab,
    key: Option<&str>,
    change: impl FnOnce(&mut Hub, &mut Vec<Shown>),
    then: impl FnOnce(&mut Model),
    cx: &mut App,
) -> AnyView {
    let mut model = model(change);
    model.section = Section::Settings;
    model.settings_tab = tab;
    then(&mut model);
    cx.new(|cx| {
        let mut view = Manager::for_gallery(model, cx);
        view.show_key_details(key);
        view
    })
    .into()
}

pub fn general(_: &mut Window, cx: &mut App) -> AnyView {
    on(SettingsTab::General, |_, _| {}, |_| {}, cx)
}

pub fn general_key(_: &mut Window, cx: &mut App) -> AnyView {
    with_key(SettingsTab::General, None, |_, _| {}, |_| {}, cx)
}

pub fn disconnect(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::General,
        |_, _| {},
        |m| {
            m.forget();
        },
        cx,
    )
}

pub fn copied(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::General,
        |_, _| {},
        |m| {
            m.notice = Some(Guidance::done(
                "Copied diagnostics",
                "They hold no credentials, secrets or Wi-Fi details.",
            ));
        },
        cx,
    )
}

pub fn advanced(_: &mut Window, cx: &mut App) -> AnyView {
    on(SettingsTab::Advanced, |_, _| {}, |_| {}, cx)
}

pub fn none(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::Advanced,
        |hub, displays| {
            hub.packages.clear();
            displays.clear();
        },
        |_| {},
        cx,
    )
}

/// The hub lacks the official firmware that came with the app.
pub fn official(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::Advanced,
        |hub, _| hub.packages = vec![package('a', OLD, None)],
        |m| m.fw.bundled = Some(bundled()),
        cx,
    )
}

fn publisher(id: &str, label: &str, revoked: bool) -> PublisherView {
    PublisherView {
        id: id.into(),
        label: label.into(),
        created_at: now().plus_seconds(-12 * DAY),
        revoked,
    }
}

/// Packages of every kind: on offer, another maker's, and damaged. A key the hub has a name for, one
/// nobody has named, and publishers.
fn plenty(hub: &mut Hub, displays: &mut [Shown]) {
    let mut offered = package(
        'b',
        NEW,
        Some("Clearer text on small meters, and a steadier clock."),
    );
    offered.offered_to = vec!["desk".into(), "kitchen".into()];
    let mut updates_only = another_makers('e', "2.3.1", None);
    updates_only.usb_install = false;
    let mut damaged = another_makers('f', "2.3.0", None);
    damaged.damaged = true;
    hub.packages = vec![
        offered,
        package('a', OLD, None),
        another_makers('d', "2.4.0", Some("Shows the next three buses.")),
        updates_only,
        damaged,
    ];
    hub.signers = vec![SignerView {
        key_id: OTHER_KEY.into(),
        fingerprint: fingerprint(OTHER_KEY),
        label: "Kea Displays".into(),
        updated_at: now(),
    }];
    if let Some(f) = displays[1].view.device.as_mut().and_then(|i| i.firmware.as_mut()) {
        f.key_ids.push(OTHER_KEY.into());
        f.key_ids.push(UNNAMED_KEY.into());
    }
}

const UNNAMED_KEY: &str = "fedcba9876543210fedcba9876543210";

fn publishers(m: &mut Model) {
    if let Some(shelf) = m.last.as_mut().and_then(|r| r.firmware.as_mut()) {
        shelf.publishers = vec![
            publisher("1", "Kea Displays", false),
            publisher("2", "Old build computer", true),
        ];
    }
}

pub fn many(_: &mut Window, cx: &mut App) -> AnyView {
    with_key(
        SettingsTab::Advanced,
        Some(OTHER_KEY),
        |hub, displays| plenty(hub, displays),
        publishers,
        cx,
    )
}

pub fn remove(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::Advanced,
        |hub, displays| plenty(hub, displays),
        |m| m.ask_remove_package(&"b".repeat(64)),
        cx,
    )
}

pub fn old_hub(_: &mut Window, cx: &mut App) -> AnyView {
    on(SettingsTab::Advanced, |hub, _| hub.old = true, |_| {}, cx)
}

pub fn naming(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::Advanced,
        |hub, displays| plenty(hub, displays),
        |m| m.begin_label(UNNAMED_KEY),
        cx,
    )
}

/// A name the app keeps for itself.
pub fn naming_problem(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::Advanced,
        |hub, displays| plenty(hub, displays),
        |m| {
            m.begin_label(UNNAMED_KEY);
            if let Some(e) = &mut m.fw.label_edit {
                e.field.set("Official Display Hub firmware");
            }
            m.save_label();
        },
        cx,
    )
}

pub fn publisher_form(_: &mut Window, cx: &mut App) -> AnyView {
    on(SettingsTab::Advanced, |_, _| {}, Model::open_publisher, cx)
}

pub fn publisher_problem(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::Advanced,
        |_, _| {},
        |m| {
            m.open_publisher();
            m.create_publisher();
        },
        cx,
    )
}

pub fn publisher_string(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::Advanced,
        |_, _| {},
        |m| {
            m.open_publisher();
            m.fw.publisher_string = Some(Zeroizing::new(ONE_TIME.into()));
        },
        cx,
    )
}

pub fn publisher_remove(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::Advanced,
        |hub, displays| plenty(hub, displays),
        |m| {
            publishers(m);
            m.ask_revoke_publisher("1");
        },
        cx,
    )
}

pub fn about(_: &mut Window, cx: &mut App) -> AnyView {
    on(SettingsTab::About, |_, _| {}, |_| {}, cx)
}
