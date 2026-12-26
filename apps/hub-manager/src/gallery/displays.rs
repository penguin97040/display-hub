//! The real Displays section and its dialogs, from made-up answers of a made-up hub.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{prelude::*, AnyView, App, Window};
use hub_client::usb::{ChipCode, UsbDisplay, UsbError};
use hub_client::ClientError;
use hub_core::api::{
    DisplayFirmware, DisplayView, EnrolmentGrant, FirmwareOfferView, FirmwarePackageView, HubIdentity,
    HubStatus, PageView, SignerView,
};
use hub_core::{Source, StoredContent};
use hub_protocol::device::DeviceInfo;
use hub_protocol::firmware::FirmwareInfo;
use hub_protocol::provisioning::{Bundle, Enrolment, HubLocation};
use hub_protocol::{DataQuality, Page, Snapshot};

use super::sample::{now, number, page, pages, words, DAY, HOUR, MINUTE};
use crate::app::Manager;
use crate::firmware::{
    bundle_firmware, fingerprint, BoardError, Bundled, InstallError, KnownDisplay, Loaded, ProgressCell,
    Step, OFFICIAL_BOARD, OFFICIAL_KEYS,
};
use crate::kit;
use crate::model::{
    AfterFlash, Busy, EnrolStage, Failure, MakerName, Model, Moment, Outcome, PendingKeys, PortInfo,
    PortNews, PortOp, Refresh, Replaced, Route, Shelf, Watch,
};
use crate::settings::{note_chip_code, ChipCodes, SavedHub};

pub(super) const OLD: &str = "0.1.0";
pub(super) const NEW: &str = "0.1.1";

/// Makes a scene's model from the two usual displays: Desk, up to date, and Kitchen, with an update
/// waiting.
fn scene(change: impl FnOnce(&mut Hub, &mut Vec<Shown>), cx: &mut App) -> AnyView {
    after(change, |_| {}, cx)
}

/// The same, with what happened after the hub answered.
pub(super) fn after(
    change: impl FnOnce(&mut Hub, &mut Vec<Shown>),
    then: impl FnOnce(&mut Model),
    cx: &mut App,
) -> AnyView {
    let mut model = model(change);
    then(&mut model);
    cx.new(|cx| Manager::for_gallery(model, cx)).into()
}

/// The scene, asking before its window closes as the app's own window does.
pub(super) fn guarded(scene: AnyView, window: &mut Window, cx: &mut App) -> AnyView {
    if let Ok(view) = scene.clone().downcast::<Manager>() {
        view.update(cx, |view, cx| view.guard_closing(window, cx));
    }
    scene
}

/// What the hub holds besides displays.
pub(super) struct Hub {
    pub pages: Vec<PageView>,
    pub packages: Vec<FirmwarePackageView>,
    /// The keys the owner has named.
    pub signers: Vec<SignerView>,
    /// The setup checklist still shows.
    pub checklist: bool,
    /// A hub from before signed updates and page ticks.
    pub old: bool,
}

/// One display, and the pages ticked on it.
pub(super) struct Shown {
    pub view: DisplayView,
    pub ticked: Vec<String>,
}

pub(super) fn model(change: impl FnOnce(&mut Hub, &mut Vec<Shown>)) -> Model {
    let mut hub = Hub {
        pages: pages().into_iter().map(stored).collect(),
        packages: vec![package('b', NEW, None), package('a', OLD, None)],
        signers: Vec::new(),
        checklist: false,
        old: false,
    };
    let mut desk = display(
        "desk",
        "Desk",
        NEW,
        MINUTE,
        &["claude-usage", "pi-status", "queenstown-trip"],
    );
    give(&mut desk, offer(NEW, "installed", DAY));
    let kitchen = display(
        "kitchen",
        "Kitchen",
        OLD,
        3 * MINUTE,
        &["claude-usage", "pi-status", "note"],
    );
    let mut displays = vec![desk, kitchen];
    change(&mut hub, &mut displays);

    let mut ticks = HashMap::new();
    for d in &mut displays {
        if hub.old {
            d.view.firmware = None;
        } else {
            ticks.insert(d.view.id.clone(), d.ticked.clone());
        }
    }
    let refresh = Refresh {
        status: HubStatus {
            version: env!("CARGO_PKG_VERSION").into(),
            started_at: now().plus_seconds(-9 * DAY),
            now: now(),
            clock_synchronised: Some(true),
            identity: HubIdentity {
                certificate_pem: String::new(),
                spki_sha256: "ab".repeat(32),
                server_name: String::new(),
            },
            hosts: vec!["raspberrypi.local".into()],
            port: 8443,
            pages: hub.pages.len(),
            displays: displays.len(),
            admins: 1,
        },
        pages: hub.pages,
        displays: displays.into_iter().map(|d| d.view).collect(),
        preview: Snapshot {
            protocol_version: 1,
            message_type: "dashboard.snapshot".into(),
            generated_at: now(),
            refresh_after_seconds: 300,
            pages: Vec::new(),
            firmware_update: None,
        },
        helpers: Vec::new(),
        ticks,
        firmware: (!hub.old).then(|| Shelf {
            packages: hub.packages,
            signers: hub.signers,
            ..Shelf::default()
        }),
        firmware_error: None,
        used: HashMap::new(),
    };
    let saved = SavedHub::new("raspberrypi.local", 8443, &[0xab; 32], "Study computer", now());
    let mut model = Model::new(Some(saved), "Study computer").with_guide_dismissed(!hub.checklist);
    model.finish(Ok(Outcome::Refreshed(Some(refresh))), Instant::now());
    model
}

/// A page as the hub keeps it: typed in, or from a feed.
pub(super) fn stored(p: Page) -> PageView {
    let typed = p.data_quality == DataQuality::Manual;
    PageView {
        feed: (!typed).then(|| p.id.clone()),
        id: p.id,
        title: p.title,
        kind: p.kind,
        source: if typed { Source::Manual } else { Source::Helper },
        stale_after_seconds: p.stale_after_seconds,
        content: Some(StoredContent {
            quality: p.data_quality,
            updated_at: p.updated_at,
            data: p.data,
            note: p.note,
        }),
        template: None,
        settings: None,
        design: None,
    }
}

pub(super) fn display(id: &str, name: &str, version: &str, seen: i64, ticked: &[&str]) -> Shown {
    Shown {
        view: DisplayView {
            id: id.into(),
            name: name.into(),
            enrolled_at: now().plus_seconds(-30 * DAY),
            last_seen_at: Some(now().plus_seconds(-seen)),
            device: Some(DeviceInfo {
                device_type: OFFICIAL_BOARD.device_type.into(),
                firmware_version: version.into(),
                hardware_revision: OFFICIAL_BOARD.hardware_revision.into(),
                protocol_version: 1,
                firmware: Some(FirmwareInfo {
                    key_ids: vec![OFFICIAL_KEYS[0].into()],
                    security_floor: 1,
                    slot_bytes: 4 << 20,
                    attempts_left: Some(5),
                }),
            }),
            pages: None,
            firmware: Some(DisplayFirmware {
                reported: None,
                offer: None,
                available_package_id: None,
                auto_update: false,
            }),
        },
        ticked: ticked.iter().map(|t| t.to_string()).collect(),
    }
}

pub(super) fn package(id: char, version: &str, note: Option<&str>) -> FirmwarePackageView {
    let key = OFFICIAL_KEYS[0].to_string();
    FirmwarePackageView {
        package_id: id.to_string().repeat(64),
        device_type: OFFICIAL_BOARD.device_type.into(),
        hardware_revisions: vec![OFFICIAL_BOARD.hardware_revision.into()],
        firmware_version: version.into(),
        security_counter: 1,
        summary: note.map(Into::into),
        signer_fingerprint: fingerprint(&key),
        signer_key_id: key,
        signer_label: None,
        size: 1_600_000,
        update_size: 1_500_000,
        image_size: 1_495_000,
        usb_install: true,
        key_set: None,
        damaged: false,
        uploaded_at: now().plus_seconds(-DAY),
        uploaded_by_role: "admin".into(),
        uploaded_by: "a".into(),
        uploaded_by_label: None,
        offered_to: Vec::new(),
        evicted: None,
    }
}

/// An offer that got to `state` this many seconds ago.
fn offer(version: &str, state: &str, ago: i64) -> FirmwareOfferView {
    let at = now().plus_seconds(-ago);
    let open = matches!(state, "offered" | "downloading");
    FirmwareOfferView {
        offer_id: "offer".into(),
        package_id: if version == NEW { "b" } else { "a" }.repeat(64),
        firmware_version: version.into(),
        state: state.into(),
        reason: None,
        reported_version: None,
        made_at: at.plus_seconds(-4 * MINUTE),
        expires_at: at.plus_seconds(DAY),
        updated_at: at,
        ended_at: (!open).then_some(at),
        sent_at: None,
    }
}

/// The hub stops answering.
fn lose_hub(m: &mut Model) {
    m.refresh();
    let error = ClientError::Unreachable("made up".into());
    m.finish(Err(Failure::Client(error)), Instant::now());
}

fn give(d: &mut Shown, offer: FirmwareOfferView) {
    if let Some(f) = &mut d.view.firmware {
        f.offer = Some(offer);
    }
}

/// Desk has the older firmware and Kitchen the newer, the other way round from usual.
fn behind(displays: &mut [Shown]) {
    let firmware = |d: &Shown| d.view.device.clone().zip(d.view.firmware.clone());
    let (desk, kitchen) = (firmware(&displays[0]), firmware(&displays[1]));
    for (d, now) in displays.iter_mut().zip([kitchen, desk]) {
        (d.view.device, d.view.firmware) = now.unzip();
    }
}

/// An update of Desk's, at `state`: a narrow window shows the first display.
fn updating(state: &'static str, ago: i64, reason: Option<&'static str>, cx: &mut App) -> AnyView {
    scene(
        |_, displays| {
            behind(displays);
            let mut o = offer(NEW, state, ago);
            o.reason = reason.map(Into::into);
            give(&mut displays[0], o);
        },
        cx,
    )
}

pub fn two(_: &mut Window, cx: &mut App) -> AnyView {
    scene(|_, _| {}, cx)
}

pub fn one(_: &mut Window, cx: &mut App) -> AnyView {
    scene(|_, displays| displays.truncate(1), cx)
}

pub fn three(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |_, displays| displays.push(display("hall", "Hall", NEW, 40 * MINUTE, &["queenstown-trip"])),
        cx,
    )
}

/// Just paired: nothing on the hub yet, and the checklist showing.
pub fn none(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |hub, displays| {
            displays.clear();
            hub.pages.clear();
            hub.packages.clear();
            hub.checklist = true;
        },
        cx,
    )
}

/// The checklist's last step, with a display and pages but nothing ticked.
pub fn checklist(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |hub, displays| {
            displays.truncate(1);
            displays[0].ticked.clear();
            hub.checklist = true;
        },
        cx,
    )
}

pub fn no_pages(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |hub, displays| {
            hub.pages.clear();
            displays.truncate(1);
            displays[0].ticked.clear();
        },
        cx,
    )
}

pub fn offline(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.refresh();
            let error = ClientError::Unreachable("made up".into());
            m.finish(Err(Failure::Client(error)), Instant::now());
        },
        cx,
    )
}

/// A hub that hasn't answered since the app started.
pub fn never_answered(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.last = None;
            m.refresh();
            let error = ClientError::Unreachable("made up".into());
            m.finish(Err(Failure::Client(error)), Instant::now());
        },
        cx,
    )
}

pub fn waiting(_: &mut Window, cx: &mut App) -> AnyView {
    updating("offered", MINUTE, None, cx)
}

/// Waiting, with no attempts left for a few hours.
pub fn paused(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |_, displays| {
            behind(displays);
            give(&mut displays[0], offer(NEW, "offered", MINUTE));
            for d in displays.iter_mut() {
                let device = d.view.device.as_mut();
                if let Some(f) = device.and_then(|i| i.firmware.as_mut()) {
                    f.attempts_left = Some(0);
                }
            }
        },
        cx,
    )
}

pub fn downloading(_: &mut Window, cx: &mut App) -> AnyView {
    updating("downloading", MINUTE, None, cx)
}

/// Two hours after it said it started, and silent since: longer than an update takes, so waiting can be
/// stopped.
pub fn downloading_long(_: &mut Window, cx: &mut App) -> AnyView {
    long_update(2 * HOUR, cx)
}

/// The same for one that is checking in again, but never said how it ended.
pub fn downloading_long_heard(_: &mut Window, cx: &mut App) -> AnyView {
    long_update(MINUTE, cx)
}

/// The hub has handed all of it over, and Desk is to restart.
pub fn update_sent(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |_, displays| {
            behind(displays);
            give(&mut displays[0], sent(NEW));
        },
        cx,
    )
}

/// Desk's firmware shows a full screen while it updates.
pub fn updating_new(_: &mut Window, cx: &mut App) -> AnyView {
    updating_from("0.2.0", "0.2.1", cx)
}

/// Desk's is from before that: its page stays, with a line at the foot.
pub fn updating_old(_: &mut Window, cx: &mut App) -> AnyView {
    updating_from("0.1.1", "0.2.0", cx)
}

fn updating_from(runs: &str, to: &'static str, cx: &mut App) -> AnyView {
    scene(
        |hub, displays| {
            hub.packages.insert(0, package('c', to, None));
            if let Some(info) = &mut displays[0].view.device {
                info.firmware_version = runs.into();
            }
            let mut o = offer(to, "downloading", 2 * MINUTE);
            o.package_id = "c".repeat(64);
            give(&mut displays[0], o);
        },
        cx,
    )
}

fn sent(version: &str) -> FirmwareOfferView {
    let mut o = offer(version, "downloading", 3 * MINUTE);
    o.sent_at = Some(now().plus_seconds(-30));
    o
}

fn long_update(seen: i64, cx: &mut App) -> AnyView {
    scene(
        |_, displays| {
            behind(displays);
            give(&mut displays[0], offer(NEW, "downloading", 2 * HOUR));
            displays[0].view.last_seen_at = Some(now().plus_seconds(-seen));
        },
        cx,
    )
}

/// "Stop waiting" was just pressed on an update the display had started.
pub fn stopped(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, displays| {
            behind(displays);
            let mut o = offer(NEW, "downloading", 25 * MINUTE);
            o.reported_version = Some(OLD.into());
            give(&mut displays[0], o);
            displays[0].view.last_seen_at = Some(now().plus_seconds(-25 * MINUTE));
        },
        cancelled,
        cx,
    )
}

/// A later hub gives a step this app doesn't know.
pub fn going(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |_, displays| {
            behind(displays);
            let mut o = offer(NEW, "verifying", MINUTE);
            o.ended_at = None;
            give(&mut displays[0], o);
        },
        cx,
    )
}

/// The hub went away just before the answer to the question.
pub fn not_started(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.ask_update("kitchen", &"b".repeat(64), Instant::now());
            m.online = Some(false);
            m.confirm_yes();
        },
        cx,
    )
}

/// Waiting for a display that hasn't checked in for hours.
pub fn waiting_silent(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |_, displays| {
            behind(displays);
            give(&mut displays[0], offer(NEW, "offered", MINUTE));
            displays[0].view.last_seen_at = Some(now().plus_seconds(-3 * HOUR));
        },
        cx,
    )
}

/// The hub can't be reached while Desk's update waits.
pub fn waiting_offline(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, displays| {
            behind(displays);
            give(&mut displays[0], offer(NEW, "offered", MINUTE));
        },
        lose_hub,
        cx,
    )
}

pub fn refused(_: &mut Window, cx: &mut App) -> AnyView {
    updating("refused", HOUR, Some("bad_signature"), cx)
}

pub fn expired(_: &mut Window, cx: &mut App) -> AnyView {
    updating("expired", HOUR, None, cx)
}

/// The update was just cancelled.
pub fn called_off(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, displays| {
            behind(displays);
            give(&mut displays[0], offer(NEW, "offered", MINUTE));
        },
        cancelled,
        cx,
    )
}

/// The owner calls Desk's update off, and the hub answers.
fn cancelled(m: &mut Model) {
    m.cancel_offer("desk");
    let mut answer = m.last.clone().expect("the hub's answer");
    let desk = answer.displays[0].firmware.as_mut();
    if let Some(o) = desk.and_then(|f| f.offer.as_mut()) {
        o.state = "cancelled".into();
        o.reason = Some("by_admin".into());
        o.ended_at = Some(now());
    }
    m.finish(Ok(Outcome::Refreshed(Some(answer))), Instant::now());
}

/// Desk runs the newest firmware, but its last offer was for another version: it wasn't put on over Wi-Fi.
pub fn updated_usb(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |_, displays| give(&mut displays[0], offer(OLD, "installed", DAY)),
        cx,
    )
}

pub fn rolled_back(_: &mut Window, cx: &mut App) -> AnyView {
    updating("rolled_back", HOUR, None, cx)
}

pub fn failed(_: &mut Window, cx: &mut App) -> AnyView {
    updating("failed", HOUR, Some("download"), cx)
}

/// Displays that can't update over Wi-Fi: one trusts no keys, the other hasn't said.
pub fn no_keys(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |_, displays| {
            if let Some(i) = &mut displays[0].view.device {
                i.firmware = None;
            }
            if let Some(f) = displays[1].view.device.as_mut().and_then(|i| i.firmware.as_mut()) {
                f.key_ids.clear();
            }
        },
        cx,
    )
}

/// A hub that says neither what displays show nor anything about firmware, and a display that has
/// never checked in.
pub fn old_hub(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |hub, displays| {
            hub.old = true;
            displays[1].view.device = None;
            displays[1].view.last_seen_at = None;
        },
        cx,
    )
}

/// Twelve pages: ten ticked on Desk, eleven on Kitchen.
pub fn full(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |hub, displays| {
            for i in 6..=12 {
                let title = format!("Count {i}");
                hub.pages.push(stored(page(
                    &title,
                    DataQuality::Manual,
                    HOUR,
                    number(Some(f64::from(i)), 0, "", "things"),
                )));
            }
            let ids: Vec<String> = hub.pages.iter().map(|p| p.id.clone()).collect();
            displays[0].ticked = ids[..10].to_vec();
            displays[1].ticked = ids[..11].to_vec();
        },
        cx,
    )
}

pub fn long(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |hub, displays| {
            let long = "The very long name of a page, as long as they can be";
            let twin = "Whakatauki of the week";
            for (title, text) in [(long, "Short."), (twin, "One."), (twin, "Two.")] {
                let mut p = stored(page(title, DataQuality::Manual, HOUR, words(text)));
                p.id = format!("long-{}", hub.pages.len());
                hub.pages.insert(0, p);
            }
            hub.pages[0].kind = "list".into();
            hub.pages[0].content = None;
            let ids: Vec<String> = hub.pages.iter().map(|p| p.id.clone()).collect();
            for d in displays.iter_mut() {
                d.ticked = ids[1..4].to_vec();
            }
            displays[0].view.name = "The display on the shelf above the desk upstairs".into();
            displays[1].view.name = "Kitchen, next to the fridge, facing the table".into();
            displays[1].view.last_seen_at = Some(now().plus_seconds(-3 * DAY - 4 * HOUR));
            if let Some(i) = &mut displays[1].view.device {
                i.firmware_version = "0.1.0-beta.12+build.20261222".into();
            }
        },
        cx,
    )
}

pub fn menu(window: &mut Window, cx: &mut App) -> AnyView {
    let model = model(|_, _| {});
    let view = cx.new(|cx| Manager::for_gallery(model, cx));
    view.update(cx, |view, cx| {
        kit::open_menu(view, "more-desk".into(), window, cx);
    });
    view.into()
}

/// Desk's menu while the hub can't be reached.
pub fn menu_offline(window: &mut Window, cx: &mut App) -> AnyView {
    let mut model = model(|_, displays| behind(displays));
    lose_hub(&mut model);
    let view = cx.new(|cx| Manager::for_gallery(model, cx));
    view.update(cx, |view, cx| {
        kit::open_menu(view, "more-desk".into(), window, cx);
    });
    view.into()
}

pub fn remove(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, |m| m.ask_revoke("kitchen"), cx)
}

pub fn update(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |hub, _| {
            hub.packages[0] = package(
                'b',
                NEW,
                Some("Clearer text on small meters, and a steadier clock."),
            );
        },
        |m| m.ask_update("kitchen", &"b".repeat(64), Instant::now()),
        cx,
    )
}

/// The question about a display with no attempts left for a few hours.
pub fn update_paused(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, displays| {
            let device = displays[1].view.device.as_mut();
            if let Some(f) = device.and_then(|i| i.firmware.as_mut()) {
                f.attempts_left = Some(0);
            }
        },
        |m| m.ask_update("kitchen", &"b".repeat(64), Instant::now()),
        cx,
    )
}

/// The question about a display that hasn't checked in for hours.
pub fn update_silent(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, displays| displays[1].view.last_seen_at = Some(now().plus_seconds(-3 * HOUR)),
        |m| m.ask_update("kitchen", &"b".repeat(64), Instant::now()),
        cx,
    )
}

/// The hub stopped answering while the question was open.
pub fn update_no_hub(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.ask_update("kitchen", &"b".repeat(64), Instant::now());
            lose_hub(m);
        },
        cx,
    )
}

/// An update signed by someone else: a key the hub has a name for.
pub fn update_other_maker(_: &mut Window, cx: &mut App) -> AnyView {
    not_official(Some("Kea Displays"), cx)
}

/// The same with a key nobody has named.
pub fn update_unknown_maker(_: &mut Window, cx: &mut App) -> AnyView {
    not_official(None, cx)
}

fn not_official(maker: Option<&str>, cx: &mut App) -> AnyView {
    const KEY: &str = OTHER_KEY;
    after(
        |hub, displays| {
            let mut p = package('b', NEW, Some("Adds a bus timetable page."));
            p.signer_key_id = KEY.into();
            p.signer_fingerprint = fingerprint(KEY);
            p.signer_label = maker.map(Into::into);
            hub.packages[0] = p;
            hub.signers = maker
                .map(|label| SignerView {
                    key_id: KEY.into(),
                    fingerprint: fingerprint(KEY),
                    label: label.into(),
                    updated_at: now(),
                })
                .into_iter()
                .collect();
            if let Some(f) = displays[1].view.device.as_mut().and_then(|i| i.firmware.as_mut()) {
                f.key_ids.push(KEY.into());
            }
        },
        |m| m.ask_update("kitchen", &"b".repeat(64), Instant::now()),
        cx,
    )
}

/// The second question, for going back to an older version.
pub fn older(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.ask_update("desk", &"a".repeat(64), Instant::now());
            m.confirm_yes();
        },
        cx,
    )
}

pub fn versions(_: &mut Window, cx: &mut App) -> AnyView {
    let model = model(|hub, _| hub.packages.insert(0, package('c', "0.2.0-beta.1", None)));
    cx.new(|cx| {
        let mut view = Manager::for_gallery(model, cx);
        view.show_versions("kitchen");
        view
    })
    .into()
}

/// "Install another version" while an update is being installed, and while the hub can't be reached.
pub fn versions_updating(_: &mut Window, cx: &mut App) -> AnyView {
    let model = model(|_, displays| give(&mut displays[1], offer(NEW, "downloading", MINUTE)));
    versions_of(model, cx)
}

/// The same once that has taken too long.
pub fn versions_long(_: &mut Window, cx: &mut App) -> AnyView {
    let model = model(|_, displays| {
        give(&mut displays[1], offer(NEW, "downloading", 2 * HOUR));
        displays[1].view.last_seen_at = Some(now().plus_seconds(-2 * HOUR));
    });
    versions_of(model, cx)
}

pub fn versions_offline(_: &mut Window, cx: &mut App) -> AnyView {
    let mut model = model(|_, _| {});
    lose_hub(&mut model);
    versions_of(model, cx)
}

fn versions_of(model: Model, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let mut view = Manager::for_gallery(model, cx);
        view.show_versions("kitchen");
        view
    })
    .into()
}

/// A tick that didn't reach the hub.
pub fn not_saved(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.toggle_tick("desk", "note");
            m.save_due_ticks();
            m.finish(Err(Failure::Client(ClientError::Timeout)), Instant::now());
        },
        cx,
    )
}

pub fn saving(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.toggle_tick("desk", "note");
            m.save_due_ticks();
        },
        cx,
    )
}

/// What a display with this firmware says of itself over USB.
fn on_usb(provisioned: bool) -> Result<UsbDisplay, UsbError> {
    let device = display("new", "New", NEW, 0, &[]).view.device;
    Ok(UsbDisplay {
        device: device.expect("what it says of itself"),
        provisioned,
        chip_code: None,
    })
}

type Answered = Result<UsbDisplay, UsbError>;

/// Plugs these in: a port's name, whether it is USB, and what answers there, if it has yet.
fn plug(m: &mut Model, ports: Vec<(&str, bool, Option<Answered>)>) {
    plug_at(m, ports, Instant::now());
}

fn plug_at(m: &mut Model, ports: Vec<(&str, bool, Option<Answered>)>, now: Instant) {
    let list = ports.iter().map(|(name, usb, _)| PortInfo {
        name: (*name).into(),
        // As long as some systems make it.
        description: if *usb {
            "USB, Espressif USB JTAG/serial debug unit"
        } else {
            "Serial port"
        }
        .into(),
        usb: *usb,
        device: None,
    });
    let list: Vec<PortInfo> = list.collect();
    let mut said: HashMap<&str, Option<Answered>> = ports.into_iter().map(|(p, _, a)| (p, a)).collect();
    while let Some(op) = m.port_work(now) {
        let news = match op {
            PortOp::List => PortNews::List(list.clone()),
            PortOp::Probe(port) => match said.remove(port.as_str()).flatten() {
                Some(said) => PortNews::Probe { port, said },
                None => return,
            },
        };
        m.port_news(news, now);
    }
}

/// Add a display, with this on COM5.
fn finding(answer: Option<Answered>, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.open_enrol();
            plug(m, vec![("COM5", true, answer)]);
        },
        cx,
    )
}

/// Add a display: one is found.
pub fn add(_: &mut Window, cx: &mut App) -> AnyView {
    finding(Some(on_usb(false)), cx)
}

/// Nothing is plugged in but a port that isn't USB.
pub fn add_nothing(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.open_enrol();
            plug(m, vec![("COM1", false, None)]);
        },
        cx,
    )
}

pub fn add_checking(_: &mut Window, cx: &mut App) -> AnyView {
    finding(None, cx)
}

pub fn add_silent(_: &mut Window, cx: &mut App) -> AnyView {
    finding(Some(Err(UsbError::NoAnswer)), cx)
}

pub fn add_set_up(_: &mut Window, cx: &mut App) -> AnyView {
    finding(Some(on_usb(true)), cx)
}

pub fn add_port_busy(_: &mut Window, cx: &mut App) -> AnyView {
    wont_open(BoardError::Busy(String::new()), cx)
}

/// This user may not open it, as on Linux until they are in the right group.
pub fn add_port_not_allowed(_: &mut Window, cx: &mut App) -> AnyView {
    wont_open(BoardError::NotAllowed(String::new()), cx)
}

fn wont_open(e: BoardError, cx: &mut App) -> AnyView {
    finding(Some(Err(UsbError::Port(crate::guidance::not_opened(&e)))), cx)
}

/// A board that goes away each time it is asked.
pub fn add_unsteady(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.open_enrol();
            let start = Instant::now();
            for i in 0..4u64 {
                // Away for longer than it takes to restart, until the last time.
                let at = |seconds: u64| start + Duration::from_secs(30 * i + seconds);
                plug_at(m, vec![("COM5", true, Some(Err(UsbError::NoAnswer)))], at(0));
                if i < 3 {
                    plug_at(m, Vec::new(), at(15));
                }
            }
        },
        cx,
    )
}

/// What was on the port chosen has changed, so nothing is erased.
pub fn add_changed(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            choose_package(m);
            fill_in(m);
            let mut ports = m.enrol.ports.clone();
            ports[0].device = Some("another".into());
            m.port_news(PortNews::List(ports), Instant::now());
            m.submit_details();
            plug(m, vec![("COM5", true, Some(Err(UsbError::NoAnswer)))]);
        },
        cx,
    )
}

/// Several things, none of which the app can say is a display.
pub fn add_several(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.open_enrol();
            plug(
                m,
                vec![
                    ("COM5", true, Some(Err(UsbError::NoAnswer))),
                    ("COM6", true, Some(Err(UsbError::Unexpected))),
                    ("COM7", true, None),
                ],
            );
        },
        cx,
    )
}

/// One that is found, on the step after.
fn found(m: &mut Model) {
    m.open_enrol();
    plug(m, vec![("COM5", true, Some(on_usb(false)))]);
    m.find_go_on();
}

pub fn add_details(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, found, cx)
}

/// The form with a mistake in it.
pub fn add_problem(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            found(m);
            m.enrol.name.clear();
            m.submit_details();
        },
        cx,
    )
}

/// The setup details for one that was found, on their way to it.
fn sending(m: &mut Model) {
    found(m);
    fill_in(m);
    make_details(m);
    m.first_send();
}

/// The hub makes the setup details that were asked for.
fn make_details(m: &mut Model) {
    m.submit_details();
    let grant = EnrolmentGrant {
        secret: "s".repeat(22),
        expires_at: now().plus_seconds(10 * MINUTE),
        identity: HubIdentity {
            certificate_pem: "-----BEGIN CERTIFICATE-----\nx\n-----END CERTIFICATE-----\n".into(),
            spki_sha256: "ab".repeat(32),
            server_name: hub_protocol::provisioning::HUB_SERVER_NAME.into(),
        },
        id: None,
    };
    let made = Outcome::Enrolment { grant, refresh: None };
    m.finish(Ok(made), Instant::now());
}

pub fn add_sending(window: &mut Window, cx: &mut App) -> AnyView {
    let scene = after(|_, _| {}, sending, cx);
    guarded(scene, window, cx)
}

/// They got no answer, so they can be sent again.
pub fn add_again(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            sending(m);
            m.finish(Err(Failure::Usb(UsbError::Stopped)), Instant::now());
        },
        cx,
    )
}

/// The same, with the display unplugged since.
pub fn add_unplugged(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            sending(m);
            m.finish(Err(Failure::Usb(UsbError::Stopped)), Instant::now());
            m.notice = None;
            m.port_news(PortNews::List(Vec::new()), Instant::now());
        },
        cx,
    )
}

/// The setup details as a file: no longer the wizard.
pub fn add_file(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.open_enrol();
            m.save_as_file();
        },
        cx,
    )
}

pub fn add_file_ready(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.open_enrol();
            m.save_as_file();
            m.enrol.stage = EnrolStage::Ready;
            m.enrol.bundle = Some(bundle());
        },
        cx,
    )
}

/// It took its setup details this many seconds ago.
fn waiting_for(m: &mut Model, seconds: u64) {
    sending(m);
    let now = Instant::now();
    let then = now.checked_sub(Duration::from_secs(seconds)).unwrap_or(now);
    m.finish(Ok(Outcome::Sent(on_usb(false).expect("a display"))), then);
    m.notice = None;
}

pub fn add_waiting(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, |m| waiting_for(m, 5), cx)
}

/// It hasn't checked in after a few minutes.
pub fn add_late(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            waiting_for(m, 240);
            joined(m, "Shed", &[]);
        },
        cx,
    )
}

/// The same while the hub answers something else, so the app can't tell either.
pub fn add_late_unknown(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            waiting_for(m, 240);
            // It last answered as the wait began.
            let hub = m.last.clone();
            m.refresh();
            let then = Instant::now().checked_sub(Duration::from_secs(240));
            m.finish(Ok(Outcome::Refreshed(hub)), then.unwrap_or_else(Instant::now));
            m.refresh();
            let error = ClientError::Status {
                status: 500,
                body: None,
            };
            m.finish(Err(Failure::Client(error)), Instant::now());
            m.notice = None;
        },
        cx,
    )
}

/// The same while the app can't reach the hub, so it can't tell.
pub fn add_late_offline(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            waiting_for(m, 240);
            m.online = Some(false);
        },
        cx,
    )
}

/// The hub's answer with new displays of this name, by id.
fn joined(m: &mut Model, name: &str, ids: &[&str]) {
    let mut hub = m.last.clone().expect("the hub's answer");
    for id in ids {
        // The hub ticks every page on a new display.
        let every = hub.pages.iter().map(|p| p.id.clone()).collect();
        hub.ticks.insert((*id).into(), every);
        hub.displays.push(display(id, name, NEW, 5, &[]).view);
    }
    m.refresh();
    m.finish(Ok(Outcome::Refreshed(Some(hub))), Instant::now());
}

/// Shed took its setup details, and then these joined.
fn shed(m: &mut Model, ids: &[&str]) {
    found(m);
    m.enrol.name.set("Shed");
    fill_in(m);
    make_details(m);
    m.first_send();
    m.finish(
        Ok(Outcome::Sent(on_usb(false).expect("a display"))),
        Instant::now(),
    );
    m.notice = None;
    joined(m, "Shed", ids);
}

/// Two joined that could be it.
pub fn add_two_joined(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, |m| shed(m, &["shed", "other"]), cx)
}

/// One joined, but another display was given that name earlier and is still to join.
pub fn add_may_be_other(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            shed(m, &[]);
            m.escape();
            shed(m, &["shed"]);
        },
        cx,
    )
}

pub fn add_done(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, |m| shed(m, &["shed"]), cx)
}

/// Firmware went on, but the hub couldn't make the setup details.
pub fn install_no_details(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            choose_package(m);
            m.enrol.name.set("Hall");
            m.enrol.stage = EnrolStage::Installing { port: "COM5".into() };
            m.busy = Some(Busy::Installing { port: "COM5".into() });
            let installed = Outcome::Installed {
                after: AfterFlash::Hub(ClientError::Timeout),
                refresh: None,
                label: MakerName::Done,
                grant: None,
                still_in_use: None,
                chip_code: None,
            };
            m.finish(Ok(installed), Instant::now());
        },
        cx,
    )
}

/// Setup details that hold nothing.
fn bundle() -> Bundle {
    Bundle {
        format: String::new(),
        version: 1,
        hub: HubLocation {
            hosts: Vec::new(),
            port: 8443,
            server_name: String::new(),
            trust_anchors: Vec::new(),
        },
        enrolment: Enrolment {
            secret: String::new(),
            expires_at: now().plus_seconds(10 * MINUTE),
        },
        wifi: None,
        firmware: None,
    }
}

/// Another maker's package, for hardware the app doesn't know, with a key it doesn't either.
pub(super) fn another_makers(id: char, version: &str, note: Option<&str>) -> FirmwarePackageView {
    let mut p = package(id, version, note);
    p.device_type = "kea-timetable".into();
    p.hardware_revisions = vec!["rev-a".into(), "rev-b".into()];
    p.signer_key_id = OTHER_KEY.into();
    p.signer_fingerprint = fingerprint(OTHER_KEY);
    p
}

pub(super) const OTHER_KEY: &str = "0123456789abcdef0123456789abcdef";

/// Choosing firmware to install.
pub fn install(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |hub, _| hub.packages.push(another_makers('d', "2.4.0", None)),
        |m| {
            choose_package(m);
            m.choose_again();
            on_the_hub(m);
        },
        cx,
    )
}

/// The same with nothing on the hub but the firmware that came with the app.
pub fn install_only_official(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |hub, _| hub.packages.truncate(1),
        |m| {
            choose_package(m);
            m.choose_again();
            on_the_hub(m);
        },
        cx,
    )
}

/// The hub's newest package is the very one that came with the app.
fn on_the_hub(m: &mut Model) {
    let id = m.bundled().expect("a package").package_id();
    if let Some(shelf) = m.last.as_mut().and_then(|r| r.firmware.as_mut()) {
        shelf.packages[0].package_id = id;
    }
}

/// The same from a display's own menu, with the official firmware that came with the app.
pub fn reinstall(_: &mut Window, cx: &mut App) -> AnyView {
    reinstall_on(env!("CARGO_PKG_VERSION"), cx)
}

/// The same on a hub that can't give the display its old place, so it comes back as a new card.
pub fn reinstall_old_hub(_: &mut Window, cx: &mut App) -> AnyView {
    reinstall_on("0.1.1", cx)
}

fn reinstall_on(version: &'static str, cx: &mut App) -> AnyView {
    after(
        |hub, _| hub.packages.push(another_makers('d', "2.4.0", None)),
        |m| {
            m.fw.bundled = Some(bundled());
            on_the_hub(m);
            m.last.as_mut().expect("the hub's answer").status.version = version.into();
            m.open_reinstall("kitchen");
            // Kitchen itself, so with what its card says it runs.
            let mut kitchen = on_usb(true);
            if let Ok(said) = &mut kitchen {
                said.device.firmware_version = OLD.into();
            }
            plug(m, vec![("COM5", true, Some(kitchen))]);
        },
        cx,
    )
}

/// Made-up codes for the boards that Desk and Kitchen are on, and for one the app knows nothing of.
const BOARDS: [&str; 3] = ["00000000000000d1", "00000000000000c2", "00000000000000a3"];

/// Desk's firmware is being installed again, with the boards of both displays remembered: the one on COM5 gives
/// this code, if any.
fn on_board(m: &mut Model, code: Option<&str>) {
    m.fw.bundled = Some(bundled());
    let mut known = ChipCodes::new();
    let hub = m.hub.as_ref().expect("a hub").spki_sha256.clone();
    for (id, code) in ["desk", "kitchen"].into_iter().zip(BOARDS) {
        note_chip_code(&mut known, &hub, id, &ChipCode::parse(code).expect("a code"));
    }
    *m = std::mem::replace(m, Model::new(None, "")).with_chip_codes(known);
    m.open_reinstall("desk");
    let mut found = on_usb(true);
    if let Ok(said) = &mut found {
        said.chip_code = code.and_then(ChipCode::parse);
    }
    plug(m, vec![("COM5", true, Some(found))]);
}

/// Up to the details, on that board.
fn on_board_details(m: &mut Model, code: Option<&str>) {
    on_board(m, code);
    m.find_go_on();
    m.use_bundled();
}

fn board(code: &'static str, cx: &mut App) -> AnyView {
    after(|_, _| {}, move |m| on_board(m, Some(code)), cx)
}

/// Desk's own board is on the port.
pub fn reinstall_match(_: &mut Window, cx: &mut App) -> AnyView {
    board(BOARDS[0], cx)
}

/// Kitchen's is.
pub fn reinstall_other(_: &mut Window, cx: &mut App) -> AnyView {
    board(BOARDS[1], cx)
}

/// Neither's.
pub fn reinstall_not_it(_: &mut Window, cx: &mut App) -> AnyView {
    board(BOARDS[2], cx)
}

/// The question before Desk's own board is erased.
pub fn reinstall_match_asking(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            on_board_details(m, Some(BOARDS[0]));
            fill_in(m);
            m.enrol.name.set("Desk");
            m.submit_details();
        },
        cx,
    )
}

/// The name can't be changed while Desk takes its old place.
pub fn reinstall_name_kept(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, |m| on_board_details(m, Some(BOARDS[0])), cx)
}

/// The board gave no code before the install, which then found that it isn't Desk's.
fn stopped_by(is: Option<KnownDisplay>, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        move |m| {
            on_board_details(m, None);
            fill_in(m);
            m.submit_details();
            m.confirm_yes();
            let wrong = InstallError::WrongBoard {
                wanted: "Desk".into(),
                is,
            };
            m.finish(Err(Failure::Install(wrong)), Instant::now());
            // Once COM5 can be asked again.
            let later = Instant::now() + Duration::from_secs(10);
            plug_at(m, vec![("COM5", true, Some(on_usb(true)))], later);
        },
        cx,
    )
}

pub fn reinstall_stopped_other(_: &mut Window, cx: &mut App) -> AnyView {
    let kitchen = KnownDisplay {
        id: "kitchen".into(),
        name: "Kitchen".into(),
    };
    stopped_by(Some(kitchen), cx)
}

pub fn reinstall_stopped_not_it(_: &mut Window, cx: &mut App) -> AnyView {
    stopped_by(None, cx)
}

/// Desk checked in while another board was being installed on as Desk.
pub fn reinstall_still_in_use(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            reinstalled(m);
            m.enrol.replaces = None;
            m.enrol.beside = Some("Desk".into());
            let hub = m.last.as_mut().expect("the hub's answer");
            hub.displays[0].last_seen_at = Some(now().plus_seconds(-MINUTE));
        },
        cx,
    )
}

/// A package made and signed here, in memory, with a new key that nothing trusts.
fn made_up() -> Loaded {
    use firmware_package::{build_and_sign, Release, SigningKey, UsbLayout, UsbPartFile};
    let part = |name: &str, offset, bytes| UsbPartFile {
        name: name.into(),
        offset,
        bytes,
    };
    let release = Release {
        device_type: OFFICIAL_BOARD.device_type.into(),
        hardware_revisions: vec![OFFICIAL_BOARD.hardware_revision.into()],
        firmware_version: NEW.into(),
        security_counter: 1,
        summary: Some("A made-up release, for this picture.".into()),
        key_set: None,
        usb_install: Some(UsbLayout {
            chip: "esp32s3".into(),
            min_flash_bytes: 16 * 1024 * 1024,
            app_offset: 0x10000,
            parts: vec![
                part("bootloader", 0, vec![1; 300]),
                part("partition-table", 0x8000, vec![2; 200]),
            ],
        }),
    };
    let key = SigningKey::generate().expect("a key").0;
    let built = build_and_sign(&key, &release, &[9; 5000]).expect("a package");
    Loaded::check(built.bytes).expect("a good package")
}

pub(super) fn bundled() -> Bundled {
    Bundled {
        loaded: made_up(),
        board: OFFICIAL_BOARD,
    }
}

/// The same, asked for while the hub can't be reached.
pub fn install_offline(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            choose_package(m);
            fill_in(m);
            m.online = Some(false);
            m.ask_install("COM5");
        },
        cx,
    )
}

/// The same with a password that is too short, which the port's button finds.
pub fn install_problem(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            choose_package(m);
            m.enrol.ssid.set("Home");
            m.enrol.password.set("short");
            m.ask_install("COM5");
        },
        cx,
    )
}

/// A package chosen for an install, and the display's details to fill in.
pub fn install_ready(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            choose_package(m);
            fill_in(m);
        },
        cx,
    )
}

/// The same on a port that was typed in, which the computer doesn't list.
pub fn install_typed_port(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            choose_package(m);
            m.go_back();
            m.enrol.other_port.set("COM12");
            m.use_typed_port();
            while let Some(op) = m.port_work(Instant::now()) {
                let PortOp::Probe(port) = op else { continue };
                let said = Err(UsbError::NoAnswer);
                m.port_news(PortNews::Probe { port, said }, Instant::now());
            }
            m.find_go_on();
            fill_in(m);
        },
        cx,
    )
}

/// The same with firmware the app vouches for, as nearly always.
pub fn install_official(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            choose_package(m);
            let keys = include_str!("../../../../firmware/official/keys.txt");
            let mut words = keys
                .lines()
                .filter(|l| !l.starts_with('#'))
                .flat_map(str::split_whitespace);
            let key = words.find_map(firmware_package::PublicKey::from_hex);
            let loaded = m.enrol.loaded.as_mut().expect("a package");
            loaded.checked.header.public_key = key.expect("an official key");
            loaded.checked.manifest.summary = None;
            fill_in(m);
        },
        cx,
    )
}

fn fill_in(m: &mut Model) {
    m.enrol.ssid.set("Home");
    m.enrol.password.set("made up words");
}

fn choose_package(m: &mut Model) {
    m.fw.bundled = Some(bundled());
    m.open_enrol();
    plug(m, vec![("COM5", true, Some(Err(UsbError::NoAnswer)))]);
    m.find_go_on();
}

/// Add a display after an install whose setup details weren't sent.
pub fn not_sent(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, installed_only, cx)
}

/// The same once those have run out, and new ones are asked for without a network.
pub fn not_sent_again(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            installed_only(m);
            let bundle = m.enrol.bundle.as_mut().expect("setup details");
            bundle.enrolment.expires_at = now().plus_seconds(-MINUTE);
            m.expire_setup(Instant::now());
        },
        cx,
    )
}

/// Asking before it is closed.
pub fn not_sent_closing(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            installed_only(m);
            m.escape();
        },
        cx,
    )
}

/// What closing it leaves.
pub fn not_sent_closed(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            installed_only(m);
            m.escape();
            m.confirm_yes();
        },
        cx,
    )
}

/// The same install after its details were sent again and nothing answered, so they may have arrived.
fn unanswered(m: &mut Model) {
    installed_only(m);
    m.send_chosen();
    m.finish(Err(Failure::Usb(UsbError::NoAnswer)), Instant::now());
}

pub fn maybe_sent(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, unanswered, cx)
}

/// A display has joined the hub since.
pub fn maybe_sent_joined(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            unanswered(m);
            joined(m, "Hall", &["hall"]);
        },
        cx,
    )
}

pub fn maybe_sent_closing(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            unanswered(m);
            m.escape();
        },
        cx,
    )
}

pub fn maybe_sent_closed(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            unanswered(m);
            m.escape();
            m.confirm_yes();
        },
        cx,
    )
}

fn installed_only(m: &mut Model) {
    let loaded = made_up();
    m.open_enrol();
    m.enrol.name.set("Hall");
    m.enrol.route = Route::Install;
    m.enrol.stage = EnrolStage::Ready;
    m.port_news(
        PortNews::List(vec![PortInfo {
            name: "COM5".into(),
            description: "USB, Espressif USB JTAG/serial debug unit".into(),
            usb: true,
            device: None,
        }]),
        Instant::now(),
    );
    m.choose_port("COM5");
    m.enrol.bundle = Some(bundle());
    m.pending_firmware = Some(PendingKeys {
        name: "Hall".into(),
        firmware: bundle_firmware(&loaded.checked),
        port: "COM5".into(),
        keys: loaded.trusted_keys(&[]),
        include: true,
    });
    m.enrol.watch = Watch::on("COM5");
    m.enrol.watch.begin(Moment::of(Instant::now()));
    m.enrol.watch.see(&m.enrol.ports, Moment::of(Instant::now()));
}

/// A display's details, trusting two keys.
pub fn details(_: &mut Window, cx: &mut App) -> AnyView {
    let model = model(|_, displays| {
        if let Some(f) = displays[1].view.device.as_mut().and_then(|i| i.firmware.as_mut()) {
            f.key_ids.push(OTHER_KEY.into());
        }
    });
    with_details(model, cx)
}

/// The same for a display that has never checked in.
pub fn details_unknown(_: &mut Window, cx: &mut App) -> AnyView {
    let model = model(|_, displays| {
        displays[1].view.device = None;
        displays[1].view.last_seen_at = None;
    });
    with_details(model, cx)
}

fn with_details(model: Model, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let mut view = Manager::for_gallery(model, cx);
        view.show_details("kitchen");
        view
    })
    .into()
}

/// A change that didn't reach the hub, after the check that followed failed too.
pub fn lost(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.toggle_tick("desk", "note");
            m.save_due_ticks();
            let error = || Failure::Client(ClientError::Unreachable("made up".into()));
            m.finish(Err(error()), Instant::now());
            m.refresh();
            m.finish(Err(error()), Instant::now());
        },
        cx,
    )
}

/// An update under way on one display and waiting for the other.
pub fn two_updates(_: &mut Window, cx: &mut App) -> AnyView {
    scene(
        |_, displays| {
            let mut hall = display("hall", "Hall", OLD, MINUTE, &["note"]);
            give(&mut hall, offer(NEW, "downloading", MINUTE));
            displays[0] = hall;
        },
        cx,
    )
}

/// Something being done, with no dialog open and with one.
pub fn working(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.busy = Some(Busy::Offering { done: String::new() });
        },
        cx,
    )
}

pub fn add_working(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            found(m);
            m.enrol.ssid.set("Home");
            m.submit_details();
        },
        cx,
    )
}

/// Firmware going on COM5, at this step, with this many bytes written.
fn installing_at(step: Step, written: u64, window: &mut Window, cx: &mut App) -> AnyView {
    let scene = after(
        |_, _| {},
        |m| {
            choose_package(m);
            let progress = ProgressCell::default();
            progress.written(written, 1_843_200);
            progress.set(step);
            m.enrol.progress = progress;
            m.enrol.stage = EnrolStage::Installing { port: "COM5".into() };
            m.busy = Some(Busy::Installing { port: "COM5".into() });
        },
        cx,
    );
    guarded(scene, window, cx)
}

pub fn installing(window: &mut Window, cx: &mut App) -> AnyView {
    let step = Step::Writing {
        name: "app".into(),
        index: 3,
        count: 4,
    };
    installing_at(step, 737_280, window, cx)
}

pub fn installing_erasing(window: &mut Window, cx: &mut App) -> AnyView {
    installing_at(Step::Erasing, 0, window, cx)
}

/// It is installed, and hasn't checked in yet.
pub fn installed_waiting(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            waiting_for(m, 5);
            m.enrol.route = Route::Install;
        },
        cx,
    )
}

/// The hub can't be reached while Desk is updating.
pub fn update_offline(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, displays| {
            behind(displays);
            give(&mut displays[0], offer(NEW, "downloading", MINUTE));
        },
        |m| {
            m.refresh();
            let error = ClientError::Unreachable("made up".into());
            m.finish(Err(Failure::Client(error)), Instant::now());
        },
        cx,
    )
}

/// Desk is being given another name.
pub fn rename(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, |m| m.open_rename("desk"), cx)
}

/// With a name that can't be used.
pub fn rename_problem(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            m.open_rename("desk");
            if let Some(rename) = &mut m.rename {
                rename.name.set("");
            }
            m.save_rename();
        },
        cx,
    )
}

/// Desk's firmware was installed again, and the hub gave it its own place back.
pub fn install_done_same(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, |m| m.back_in_its_place("desk", "desk-again"), cx)
}

/// Desk is back after its firmware was installed again.
fn reinstalled(m: &mut Model) {
    m.open_reinstall("desk");
    m.enrol.replaces = Some(Replaced {
        id: "desk".into(),
        since: Some(now().plus_seconds(-10 * MINUTE)),
    });
    m.enrol.stage = EnrolStage::Joined { name: "Desk".into() };
    let hub = m.last.as_mut().expect("the hub's answer");
    let every = hub.pages.iter().map(|p| p.id.clone()).collect();
    hub.ticks.insert("desk-again".into(), every);
    // Nothing uses the old card any more.
    hub.displays[0].last_seen_at = Some(now().plus_seconds(-60 * MINUTE));
    hub.displays.push(display("desk-again", "Desk", NEW, 5, &[]).view);
}

pub fn install_done_again(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, _| {}, reinstalled, cx)
}

pub fn remove_old(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            reinstalled(m);
            m.ask_remove_old();
        },
        cx,
    )
}

/// A package for other hardware than Kitchen's, chosen to install on it.
fn other_hardware(displays: &mut [Shown]) {
    if let Some(i) = &mut displays[1].view.device {
        i.hardware_revision = "some-other-board".into();
    }
}

fn choose_for_kitchen(m: &mut Model) {
    choose_package(m);
    m.enrol.display = Some("kitchen".into());
    m.enrol.name.set("Kitchen");
}

pub fn install_wrong_hardware(_: &mut Window, cx: &mut App) -> AnyView {
    after(|_, displays| other_hardware(displays), choose_for_kitchen, cx)
}

pub fn install_wrong_hardware_asking(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, displays| other_hardware(displays),
        |m| {
            choose_for_kitchen(m);
            m.enrol.ssid.set("Home");
            m.ask_install("COM5");
        },
        cx,
    )
}

/// The setup details after an install went to another port than it was on.
pub fn sent_elsewhere(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            installed_only(m);
            let info = m.displays()[0].device.clone();
            let on_usb = UsbDisplay {
                device: info.expect("what Desk says of itself"),
                provisioned: false,
                chip_code: None,
            };
            m.send_usb("COM9");
            m.finish(Ok(Outcome::Sent(on_usb)), Instant::now());
        },
        cx,
    )
}

/// The display just installed on was away for too long, so its maker's keys don't go with its details.
pub fn keys_withheld(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            installed_only(m);
            let ports = m.enrol.ports.clone();
            m.port_news(PortNews::List(ports), Instant::now() + Duration::from_secs(60));
        },
        cx,
    )
}

/// The same on a port that was typed in, which the app can't watch.
pub fn keys_withheld_typed_port(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            installed_only(m);
            m.enrol.other_port.set("COM12");
            m.use_typed_port();
            m.pending_firmware.as_mut().expect("keys").port = "COM12".into();
            m.enrol.watch = Watch::on("COM12");
            m.enrol.watch.begin(Moment::of(Instant::now()));
            let ports = m.enrol.ports.clone();
            m.port_news(PortNews::List(ports), Instant::now() + Duration::from_secs(60));
        },
        cx,
    )
}

/// They have gone without the keys.
pub fn sent_without_keys(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            installed_only(m);
            let ports = m.enrol.ports.clone();
            m.port_news(PortNews::List(ports), Instant::now() + Duration::from_secs(60));
            m.send_usb("COM5");
            m.finish(
                Ok(Outcome::Sent(on_usb(false).expect("a display"))),
                Instant::now(),
            );
        },
        cx,
    )
}

/// Closing the window while firmware is installing.
pub fn installing_closing(_: &mut Window, cx: &mut App) -> AnyView {
    after(
        |_, _| {},
        |m| {
            choose_package(m);
            m.enrol.stage = EnrolStage::Installing { port: "COM5".into() };
            m.busy = Some(Busy::Installing { port: "COM5".into() });
            m.may_close();
        },
        cx,
    )
}
