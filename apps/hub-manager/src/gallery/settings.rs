//! The real Settings section and its dialogs, from the same made-up hub as Displays.

use std::time::Instant;

use gpui::{prelude::*, AnyView, App, Window};
use hub_client::ClientError;
use hub_core::api::{EvictedPackage, FirmwarePackageView, PublisherView, SignerView};
use zeroize::Zeroizing;

use super::displays::{
    after, another_makers, bundled, display, model, package, Hub, Shown, NEW, OLD, OTHER_KEY,
};
use super::hub::ONE_TIME;
use super::sample::{now, DAY};
use crate::app::Manager;
use crate::firmware::fingerprint;
use crate::guidance::Guidance;
use crate::model::{Failure, Model, Outcome, Section, SettingsTab};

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
            m.notice = Some(Guidance::done("Copied diagnostics", crate::app::NOTHING_SECRET));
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

/// The hub's next answer, with these packages on it.
fn holds(m: &mut Model, packages: Vec<FirmwarePackageView>) {
    let mut hub = m.last.clone().expect("the hub's answer");
    hub.firmware.as_mut().expect("a shelf").packages = packages;
    m.refresh();
    m.finish(Ok(Outcome::Refreshed(Some(hub))), Instant::now());
}

/// The package that came with the app, as the hub lists it.
fn came_with_app(m: &Model) -> FirmwarePackageView {
    let mut p = package('c', NEW, None);
    p.package_id = m.bundled().expect("a package").package_id();
    p
}

/// The app is copying its official firmware to a hub that has only an older one.
fn copying_it(m: &mut Model) {
    m.fw.bundled = Some(bundled());
    holds(m, vec![package('a', OLD, None)]);
    m.copy_official_due();
}

fn copied_it(m: &mut Model) {
    copying_it(m);
    let package = came_with_app(m);
    let mut hub = m.last.clone().expect("the hub's answer");
    hub.firmware
        .as_mut()
        .expect("a shelf")
        .packages
        .push(package.clone());
    let uploaded = Outcome::Uploaded {
        package: Box::new(package),
        new: true,
        refresh: Some(hub),
    };
    m.finish(Ok(uploaded), Instant::now());
}

pub fn official_copying(_: &mut Window, cx: &mut App) -> AnyView {
    on(SettingsTab::Advanced, |_, _| {}, copying_it, cx)
}

pub fn official_copied(_: &mut Window, cx: &mut App) -> AnyView {
    on(SettingsTab::Advanced, |_, _| {}, copied_it, cx)
}

/// The same where it is most likely seen.
pub fn official_copied_displays(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, copied_it, cx)
}

/// The owner took it off the hub.
pub fn official_removed(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::Advanced,
        |_, _| {},
        |m| {
            copied_it(m);
            m.notice = None;
            holds(m, vec![package('a', OLD, None)]);
        },
        cx,
    )
}

/// Three packages for the display are there. The hub removes the lowest that isn't on offer.
fn three(m: &mut Model, change: impl FnOnce(&mut [FirmwarePackageView])) {
    m.fw.bundled = Some(bundled());
    let mut packages = vec![
        package('a', OLD, None),
        package('d', "0.0.9", None),
        package('e', "0.0.8", None),
    ];
    change(&mut packages);
    holds(m, packages);
}

/// It took the place of an older official one.
pub fn official_replaced(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::Advanced,
        |_, _| {},
        |m| {
            three(m, |_| {});
            m.copy_official_due();
            let mut new = came_with_app(m);
            let mut hub = m.last.clone().expect("the hub's answer");
            let shelf = hub.firmware.as_mut().expect("a shelf");
            let gone = shelf.packages.pop().expect("a package");
            shelf.packages.push(new.clone());
            new.evicted = Some(EvictedPackage {
                package_id: gone.package_id,
                device_type: gone.device_type,
                firmware_version: gone.firmware_version,
            });
            let uploaded = Outcome::Uploaded {
                package: Box::new(new),
                new: true,
                refresh: Some(hub),
            };
            m.finish(Ok(uploaded), Instant::now());
        },
        cx,
    )
}

/// The lowest is another maker's, so the app leaves it to the owner.
fn full(m: &mut Model) {
    three(m, |packages| {
        packages[2].signer_key_id = OTHER_KEY.into();
        packages[2].signer_fingerprint = fingerprint(OTHER_KEY);
    });
}

pub fn official_full(_: &mut Window, cx: &mut App) -> AnyView {
    on(SettingsTab::Advanced, |_, _| {}, full, cx)
}

/// The button names what goes before anything is sent.
pub fn official_ask(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::Advanced,
        |_, _| {},
        |m| {
            full(m);
            m.ask_copy_official();
        },
        cx,
    )
}

/// The app's own copy going on, seen from Displays with an update to look at.
pub fn official_copying_displays(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, copying_with_update, cx)
}

/// The same with a dialog opened meanwhile.
pub fn official_copying_dialog(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            copying_with_update(m);
            m.open_enrol();
        },
        cx,
    )
}

/// Another official release, between the two the displays run, leaves Kitchen with an update.
fn copying_with_update(m: &mut Model) {
    m.fw.bundled = Some(bundled());
    holds(m, vec![package('a', OLD, None), package('d', "0.1.1-rc.1", None)]);
    m.copy_official_due();
}

pub fn official_all_on_offer(_: &mut Window, cx: &mut App) -> AnyView {
    // A display is on offer one at a time.
    let offer = |packages: &mut [FirmwarePackageView]| {
        for (p, display) in packages.iter_mut().zip(["kitchen", "desk", "hall"]) {
            p.offered_to = vec![display.into()];
        }
    };
    on(
        SettingsTab::Advanced,
        |_, displays| displays.push(display("hall", "Hall", NEW, 60, &[])),
        |m| three(m, offer),
        cx,
    )
}

/// The app's own tries failed: once, or twice.
fn failed(m: &mut Model, times: usize) {
    copying_it(m);
    for again in 0..times {
        if again > 0 {
            holds(m, vec![package('a', OLD, None)]);
            m.copy_official_due();
        }
        m.finish(Err(Failure::Client(ClientError::Timeout)), Instant::now());
    }
}

pub fn official_failed(_: &mut Window, cx: &mut App) -> AnyView {
    on(SettingsTab::Advanced, |_, _| {}, |m| failed(m, 1), cx)
}

pub fn official_gave_up(_: &mut Window, cx: &mut App) -> AnyView {
    on(SettingsTab::Advanced, |_, _| {}, |m| failed(m, 2), cx)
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
    offered.offered_to = vec!["kitchen".into()];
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
            publisher("2", "Kea Displays, old computer", true),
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

/// The one that came with the app, on offer to a display: the app won't copy it back by itself.
fn ask_remove_official(m: &mut Model) {
    let shelf = m.last.as_ref().and_then(|r| r.firmware.as_ref());
    let mut packages = shelf.expect("a shelf").packages.clone();
    copied_it(m);
    m.notice = None;
    let id = came_with_app(m).package_id;
    packages[0].package_id = id.clone();
    holds(m, packages);
    m.ask_remove_package(&id);
}

pub fn remove(_: &mut Window, cx: &mut App) -> AnyView {
    on(
        SettingsTab::Advanced,
        |hub, displays| plenty(hub, displays),
        ask_remove_official,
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
                e.field.set("Official Display firmware");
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_the_official_file_says_the_app_wont_copy_it_back() {
        let mut m = model(|hub, displays| plenty(hub, displays));
        ask_remove_official(&mut m);
        let (_, detail, _) = m.confirm.expect("a question").question();
        assert!(detail.contains("won't copy it back by itself"), "{detail}");
        assert!(detail.contains("Kitchen"), "{detail}");
    }
}
