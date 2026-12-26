//! Firmware in the manager, without any GPUI (`docs/firmware-updates.md`, "The app's part"): who
//! signed a package, which update a display can take, what an offer's state means, and the first
//! install over USB as a plan of raw writes run through a small [`Board`] trait, so all of it is
//! tested without hardware. The view's wording for these is in `guidance.rs`.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use firmware_package::{CheckedPackage, PackageError};
use hub_client::usb::{ChipCode, UsbDisplay};
use hub_core::api::{DisplayView, FirmwareOfferView, FirmwarePackageView, SignerView};
use hub_protocol::firmware::{BundleFirmware, ReportReason};
use hub_protocol::Timestamp;

/// The key ids (SHA-256 of the public key, 64 lower-case hex digits) of the official Display Hub
/// firmware keys, which the app lists as [`OFFICIAL_NAME`]: the everyday signing key,
/// then the recovery key. They are the ids of the public keys in `firmware/official/keys.txt`,
/// which the release checks the official package against; a test keeps the two lists the same.
pub const OFFICIAL_KEYS: &[&str] = &[
    // everyday, fingerprint cb2a-6da1-3eb8-8eee-4208-e7f9-e8a6-e141
    "cb2a6da13eb88eee4208e7f9e8a6e1411d51060aa58b8643ad5a3984f01d7bff",
    // recovery, fingerprint 6159-e739-fdfe-af5d-aade-df9d-3a2b-3737
    "6159e739fdfeaf5daadedf9d3a2b37370b3ee0f9f586aa0bef572305cbc0d9d8",
];

// ----- who signed it -----

/// Where a signer's name comes from: the app, the owner's label on the hub, or nowhere. A package
/// can't name itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignerKind {
    /// One of [`OFFICIAL_KEYS`].
    Official,
    /// The owner's label for the key, kept on the hub, so only as trustworthy as the hub.
    Labelled(String),
    Unknown,
}

/// A signing key, as people see it: a name and a fingerprint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signer {
    pub key_id: String,
    pub fingerprint: String,
    pub kind: SignerKind,
}

/// What the app calls the keys built into it where keys are listed. The packages they sign are
/// [`friendly_title`]'s.
pub const OFFICIAL_NAME: &str = "Key for official Display firmware";
/// The same key inside a sentence, such as "Signed by …".
const OFFICIAL_SIGNER: &str = "the official Display firmware key";
pub const UNKNOWN_NAME: &str = "Unknown maker";

impl Signer {
    pub fn name(&self) -> String {
        match &self.kind {
            SignerKind::Official => OFFICIAL_SIGNER.into(),
            SignerKind::Labelled(l) => l.clone(),
            SignerKind::Unknown => UNKNOWN_NAME.into(),
        }
    }
}

/// The fingerprint of a key id, as the package library makes it: its first 32 hex digits in groups
/// of four. An id that isn't 64 hex digits is shown as it is, cut to that length and grouped the same
/// way.
pub fn fingerprint(key_id: &str) -> String {
    if let Some(b) = firmware_package::hex::decode_exact::<32>(key_id) {
        return firmware_package::KeyId(b).fingerprint();
    }
    let digits: Vec<char> = key_id.chars().take(32).collect();
    digits
        .chunks(4)
        .map(|g| g.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}

/// Whether the owner may not call a key this: the same rule the hub has.
pub use firmware_package::label::reserved_label;

/// Names a key: official keys first, then the owner's label, then "Unknown maker".
pub fn signer(key_id: &str, labels: &[SignerView]) -> Signer {
    signer_with(key_id, labels, OFFICIAL_KEYS)
}

fn signer_with(key_id: &str, labels: &[SignerView], official: &[&str]) -> Signer {
    let kind = if official.contains(&key_id) {
        SignerKind::Official
    } else if let Some(l) = labels.iter().find(|l| l.key_id == key_id) {
        SignerKind::Labelled(l.label.clone())
    } else {
        SignerKind::Unknown
    };
    Signer {
        key_id: key_id.to_string(),
        fingerprint: fingerprint(key_id),
        kind,
    }
}

// ----- the official firmware that comes with the app -----

/// The folder a download keeps the official package in: beside the app's program on Windows and
/// Linux, and in `Display Hub.app/Contents/Resources` on macOS. `tools/release/package-app.sh` puts
/// it there.
pub const BUNDLED_FOLDER: &str = "firmware";

/// Where the official package would be, for an app whose program is the file `exe`.
pub fn bundled_folder(exe: &Path, macos: bool) -> Option<PathBuf> {
    let beside = exe.parent()?;
    if macos {
        // Display Hub.app/Contents/MacOS/hub-manager
        Some(beside.parent()?.join("Resources").join(BUNDLED_FOLDER))
    } else {
        Some(beside.join(BUNDLED_FOLDER))
    }
}

/// A board the app has firmware for, by the names a package's manifest gives it, and the words people
/// know it by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KnownBoard {
    pub device_type: &'static str,
    pub hardware_revision: &'static str,
    /// The board's model, as its maker sells it.
    pub model: &'static str,
    /// The board's revision, as it is marked on the back.
    pub revision: &'static str,
}

impl KnownBoard {
    /// Whether a package is for this board: its device type, and this revision among its hardware.
    pub fn fits(&self, manifest: &firmware_package::Manifest) -> bool {
        manifest.device_type == self.device_type
            && manifest
                .hardware_revisions
                .iter()
                .any(|h| h == self.hardware_revision)
    }

    /// The board in a sentence: "the <model>, the <revision> board".
    pub fn described(&self) -> String {
        format!("the {}, the {} board", self.model, self.revision)
    }
}

/// The board the official firmware is for. `tools/release/check-official-firmware.py` and the
/// firmware (`USB_SETUP_DEVICE_TYPE` in `firmware/main/usb_setup.h`) name it the same way; a test
/// keeps them together.
pub const OFFICIAL_BOARD: KnownBoard = KnownBoard {
    device_type: "display-hub-waveshare-amoled-1.8",
    hardware_revision: "waveshare-amoled-1.8-v2",
    model: "Waveshare ESP32-S3-Touch-AMOLED-1.8",
    revision: "V2",
};

/// A display's hardware in the words people know it by: the board's model and revision, for one the app
/// knows.
pub fn known_board(device_type: &str, revision: &str) -> Option<String> {
    let b = &OFFICIAL_BOARD;
    (device_type == b.device_type && revision == b.hardware_revision)
        .then(|| format!("{} ({})", b.model, b.revision))
}

/// The hardware a package names: boards the app knows by their model, others by the maker's own names
/// for them, in quotes.
pub fn hardware_words(device_type: &str, revisions: &[String]) -> String {
    revisions
        .iter()
        .map(|r| match known_board(device_type, r) {
            Some(b) => format!("the {b}"),
            None => format!("\"{r}\""),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The official firmware package that came with the app, read and checked.
#[derive(Clone, Debug)]
pub struct Bundled {
    pub loaded: Loaded,
    /// The board its manifest says it is for.
    pub board: KnownBoard,
}

impl Bundled {
    pub fn version(&self) -> &str {
        &self.loaded.checked.manifest.firmware_version
    }

    pub fn package_id(&self) -> String {
        self.loaded.checked.package_id.to_hex()
    }
}

/// The official package that came with this app, if there is one. Anything else in the folder is
/// ignored, without a word: the app then looks as it does with no package at all.
pub fn bundled() -> Option<Bundled> {
    let exe = std::env::current_exe().ok()?;
    bundled_in(
        &bundled_folder(&exe, cfg!(target_os = "macos"))?,
        OFFICIAL_KEYS,
        &OFFICIAL_BOARD,
    )
}

/// The one package in `folder`, if it passes the checks a chosen file gets, is signed by one of the
/// `official` keys, is for `board` and can do a first install over USB. A folder with no package, or
/// more than one, has none: the app never guesses which is meant.
fn bundled_in(folder: &Path, official: &[&str], board: &KnownBoard) -> Option<Bundled> {
    if official.is_empty() {
        return None;
    }
    let mut found = None;
    for entry in std::fs::read_dir(folder).ok()? {
        let path = entry.ok()?.path();
        if path.extension().is_some_and(|e| e == "dhfw") {
            if found.is_some() {
                return None;
            }
            found = Some(path);
        }
    }
    let path = found?;
    // A plain file of a package's size, never a link to somewhere else.
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > hub_protocol::limits::MAX_FIRMWARE_PACKAGE_BYTES {
        return None;
    }
    let loaded = Loaded::check(std::fs::read(&path).ok()?).ok()?;
    let official = official.contains(&loaded.checked.signer_key_id().to_hex().as_str());
    let usable = official && board.fits(&loaded.checked.manifest) && Plan::of(&loaded.checked).is_ok();
    usable.then_some(Bundled {
        loaded,
        board: *board,
    })
}

// ----- versions -----

pub use firmware_package::version::{compare as compare_versions, is_pre_release, order as order_versions};

/// Whether the hub already has all the official firmware the app could add for this package: the
/// package itself, or one signed by an `official` key for the same device type at the same or a
/// newer version (say, added from a newer app on another computer). A copy the hub can't read
/// doesn't count. A version that can't be compared doesn't count either.
pub fn official_on_hub(
    package_id: &str,
    device_type: &str,
    version: &str,
    on_hub: &[FirmwarePackageView],
    official: &[&str],
) -> bool {
    on_hub.iter().any(|p| {
        !p.damaged
            && (p.package_id == package_id
                || (p.device_type == device_type
                    && signer_with(&p.signer_key_id, &[], official).kind == SignerKind::Official
                    && matches!(
                        compare_versions(&p.firmware_version, version),
                        Some(Ordering::Equal | Ordering::Greater)
                    )))
    })
}

// ----- a display's firmware -----

/// What a display trusts, by its own last report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trust {
    /// It hasn't reported its keys: firmware made before signed updates, or not checked in yet.
    NotReported,
    /// It trusts no keys, so it refuses every update until Install firmware gives it some.
    NoKeys,
    Keys(Vec<Signer>),
}

/// A package a display could be offered, as the Update button names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub package_id: String,
    pub version: String,
    pub signer: Signer,
    /// The maker's own words about the release. Never part of the app's sentences.
    pub summary: Option<String>,
    /// Older than what the display runs, or a pre-release: Update asks twice.
    pub older: bool,
    pub pre_release: bool,
    /// The display's version can't be compared with this one, so the app can't tell whether it is
    /// newer or older: Update asks twice for this too.
    pub unsure: bool,
}

impl Choice {
    fn of(p: &FirmwarePackageView, running: Option<&str>, labels: &[SignerView]) -> Self {
        let order = running.map(|r| compare_versions(&p.firmware_version, r));
        Choice {
            package_id: p.package_id.clone(),
            version: p.firmware_version.clone(),
            signer: signer(&p.signer_key_id, labels),
            summary: p.summary.clone(),
            older: order == Some(Some(Ordering::Less)),
            pre_release: is_pre_release(&p.firmware_version),
            unsure: matches!(order, Some(None)),
        }
    }

    /// Whether Update asks a second time before offering it.
    pub fn asks_twice(&self) -> bool {
        self.older || self.pre_release || self.unsure
    }
}

/// Where an offer has got to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Made; the display acts on it at its next check-in.
    Waiting,
    /// The display has said it is starting, or has asked for the download. An older hub hears nothing more
    /// until the update has ended, so from one of those this covers the install and the restart too: see
    /// `Model::update_step`.
    Downloading,
    /// The hub has handed over the last byte, and the display hasn't said how it went. Only from a hub
    /// that notes when that was.
    Sent,
    Installed,
    Refused(ReportReason),
    Failed(ReportReason),
    RolledBack,
    /// Why, as the hub says (`by_admin`, `replaced`, `package_deleted`, `display_removed`,
    /// `package_missing`).
    Cancelled(String),
    Expired,
    /// A state this app doesn't know, which hasn't ended: a later hub may have more steps than this one.
    Going(String),
    /// A state this app doesn't know that has ended, which counts as a failure.
    Unknown(String),
}

impl Phase {
    /// Whether the offer is still open, so it can be cancelled and the app keeps checking.
    pub fn is_open(&self) -> bool {
        matches!(
            self,
            Phase::Waiting | Phase::Downloading | Phase::Sent | Phase::Going(_)
        )
    }

    pub fn is_problem(&self) -> bool {
        matches!(
            self,
            Phase::Refused(_) | Phase::Failed(_) | Phase::RolledBack | Phase::Expired | Phase::Unknown(_)
        )
    }
}

fn reason(r: &Option<String>) -> ReportReason {
    r.as_deref()
        .and_then(|r| serde_json::from_value(serde_json::Value::String(r.to_string())).ok())
        .unwrap_or(ReportReason::Unrecognised)
}

/// What an offer's state means.
pub fn phase(offer: &FirmwareOfferView) -> Phase {
    match offer.state.as_str() {
        "offered" => Phase::Waiting,
        "downloading" if offer.sent_at.is_some() => Phase::Sent,
        "downloading" => Phase::Downloading,
        "installed" => Phase::Installed,
        "refused" => Phase::Refused(reason(&offer.reason)),
        "failed" => Phase::Failed(reason(&offer.reason)),
        "rolled_back" => Phase::RolledBack,
        "cancelled" => Phase::Cancelled(offer.reason.clone().unwrap_or_default()),
        "expired" => Phase::Expired,
        other if offer.ended_at.is_none() => Phase::Going(other.to_string()),
        other => Phase::Unknown(other.to_string()),
    }
}

/// Whether a display can show a Custom layout page, going by what it last reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShowsLayout {
    Yes,
    /// It is ours, with firmware older than 0.2.0. Whether an update can be offered to it now is another
    /// question: [`DisplayFirmware::offerable`].
    NeedsUpdate,
    /// Its firmware comes from another maker, or gives a version this app can't read.
    CantTell,
    /// It hasn't said yet what it runs.
    NotSeen,
}

/// The first Display firmware that shows Custom layout pages, and a full screen while it updates.
const LAYOUT_FIRMWARE: [u64; 3] = [0, 2, 0];

/// By the three numbers of the version alone: a test build can only be called something like `0.2.0-dev.1`,
/// which sorts before 0.2.0 and still can.
pub fn can_show_layout(d: &DisplayView) -> ShowsLayout {
    let Some(info) = &d.device else {
        return ShowsLayout::NotSeen;
    };
    if info.device_type != OFFICIAL_BOARD.device_type {
        return ShowsLayout::CantTell;
    }
    match firmware_package::version::parse(&info.firmware_version) {
        Some(v) if v.numbers >= LAYOUT_FIRMWARE => ShowsLayout::Yes,
        Some(_) => ShowsLayout::NeedsUpdate,
        None => ShowsLayout::CantTell,
    }
}

/// Whether a display shows a full screen while it updates, going by the firmware it updates from. Older
/// firmware keeps its page there, with a line at the foot.
pub fn shows_updating(d: &DisplayView) -> bool {
    can_show_layout(d) == ShowsLayout::Yes
}

/// How long after a display says it is starting an update someone may stop waiting for it. One that goes well
/// can take about 20 minutes: up to 15 for the download (`firmware/main/update.h`), then a restart and up to
/// 5 more (`DH_FW_TRIAL_SECONDS`) before the new firmware reports. Sooner would call a healthy one late.
pub const LONG_UPDATE_MINUTES: i64 = 20;

/// How lately a display checked in, for what the app says about its updates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckingIn {
    /// As often as it should, so when its next check-in is due can be said.
    OnTime,
    /// It has missed one, though the app still calls it online.
    Late,
    /// The app doesn't call it online: it has missed several, or the hub can't be reached.
    Silent,
}

/// Whether an update could be going on in a display, by its open or last offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnderWay {
    No,
    /// It may have started since the hub last heard from it.
    Maybe,
    /// It said that it was starting, and nothing since says it is over.
    Started,
}

/// Everything a display card says about firmware.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayFirmware {
    /// What it runs, if it has reported.
    pub version: Option<String>,
    /// Who signed what it runs, when a package on the hub matches its version and a key it trusts.
    pub signed_by: Option<Signer>,
    pub trust: Trust,
    /// The update to show first: the newest full release newer than what it runs, or a newer
    /// pre-release when it already runs one or there is no newer full release. Signed by a key it
    /// trusts.
    pub available: Option<Choice>,
    /// Other packages it would accept, newest first, for going back or trying a pre-release.
    pub others: Vec<Choice>,
    /// Its open or most recent offer.
    pub offer: Option<(FirmwareOfferView, Phase)>,
    /// The hub doesn't do signed updates (an older hub).
    pub hub_unaware: bool,
    /// Whether it could be updating now. The card's words about leaving it plugged in, and whether it is
    /// offered another update, go by this.
    pub under_way: UnderWay,
    /// It has refused a version newer than the one it runs, so it isn't up to date.
    pub refused_newer: bool,
    /// The display has used up its update attempts for now (`attempts_left` is 0). It tries again
    /// by itself after a few hours switched on. Offers are still allowed; they wait.
    pub paused: bool,
    pub checks_in: CheckingIn,
}

/// Which button on a display card would try an offer's package again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Retry {
    /// "Update over Wi-Fi".
    Update(String),
    /// One of those under "Install another version" in the card's "…" menu.
    Install(String),
}

impl DisplayFirmware {
    /// An update is on its way to it.
    pub fn updating(&self) -> bool {
        self.offer.as_ref().is_some_and(|(_, phase)| phase.is_open())
    }

    /// Whether an update may be offered to it now: none is on its way, and none could still be going on. After
    /// one is called off, that is once the display has checked in again.
    pub fn can_be_offered(&self) -> bool {
        !self.updating() && self.under_way == UnderWay::No
    }

    /// The update to offer now, if there is one.
    pub fn offerable(&self) -> Option<&Choice> {
        self.available.as_ref().filter(|_| self.can_be_offered())
    }

    /// The display itself has started on the update, and says so on its screen. An offer that only
    /// waits is something it hasn't heard of yet.
    pub fn started(&self) -> bool {
        matches!(self.offer, Some((_, Phase::Downloading | Phase::Sent)))
    }

    /// Whether it matters that updates are paused: one is waiting to start, or could be started.
    pub fn pause_matters(&self) -> bool {
        self.paused && (self.offerable().is_some() || self.updating())
    }

    /// Whether calling the update off is worth offering: only before the display says it has started. After
    /// that it finishes whatever the hub says, and `Model::update_overdue` is when waiting can be stopped.
    pub fn can_cancel(&self) -> bool {
        matches!(self.offer, Some((_, Phase::Waiting)))
    }

    /// When an update over Wi-Fi put on what it runs, if the hub's latest offer says one did.
    /// Firmware installed over USB since then leaves the offer behind, with another version.
    pub fn updated_over_wifi(&self) -> Option<Timestamp> {
        let (offer, phase) = self.offer.as_ref()?;
        (*phase == Phase::Installed && self.version.as_ref() == Some(&offer.firmware_version))
            .then(|| offer.ended_at.unwrap_or(offer.updated_at))
    }

    /// The button that offers `package_id` again, if the card shows one.
    pub fn retry(&self, package_id: &str) -> Option<Retry> {
        if let Some(a) = self.available.as_ref().filter(|a| a.package_id == package_id) {
            return Some(Retry::Update(a.version.clone()));
        }
        self.others
            .iter()
            .find(|o| o.package_id == package_id)
            .map(|o| Retry::Install(o.version.clone()))
    }
}

/// Whether a package passes the checks the app can make for a display, by its last report: the
/// same device type and hardware revision, a key it trusts, at or above its floor, not dropping a
/// key it trusts without a higher counter, and small enough for its spare space. Never a package
/// the hub calls damaged, since what the app knows of it can't be relied on and the hub won't offer
/// it. The hub and the display check again.
pub fn accepts(d: &DisplayView, p: &FirmwarePackageView) -> bool {
    let Some(info) = &d.device else { return false };
    let Some(fw) = &info.firmware else { return false };
    !p.damaged
        && p.device_type == info.device_type
        && p.hardware_revisions.contains(&info.hardware_revision)
        && fw.key_ids.contains(&p.signer_key_id)
        && p.security_counter >= fw.security_floor
        && !firmware_package::drops_key_unraised(
            p.key_set.as_deref(),
            &fw.key_ids,
            p.security_counter,
            fw.security_floor,
        )
        && p.image_size <= fw.slot_bytes
}

/// Whether a package is worth offering to a display: it passes the checks above, and this display hasn't
/// already refused that very package, which it would only do again. (A refusal is about what the package is.
/// A download that failed isn't one.) The card, its menu's list of versions and the question all get their
/// choices from here. Firmware put on over USB since then may take what the last one refused.
pub fn worth_offering(d: &DisplayView, p: &FirmwarePackageView) -> bool {
    let offer = d.firmware.as_ref().and_then(|f| f.offer.as_ref());
    let refused = offer.is_some_and(|o| o.package_id == p.package_id && refused_by_this_firmware(d, o));
    accepts(d, p) && !refused
}

/// Whether what the display runs now refused this offer, for a reason that trying again can't change.
fn refused_by_this_firmware(d: &DisplayView, offer: &FirmwareOfferView) -> bool {
    let runs = d.device.as_ref().map(|i| &i.firmware_version);
    let same = offer.reported_version.as_ref().is_none_or(|v| Some(v) == runs);
    same && matches!(phase(offer), Phase::Refused(r) if r.is_refusal())
}

/// Whether an update could be going on in a display. It doesn't check in while it downloads and installs one,
/// so once it has checked in after an offer was called off, that is over.
fn under_way(offer: &FirmwareOfferView, last_seen: Option<Timestamp>) -> UnderWay {
    match phase(offer) {
        Phase::Waiting => UnderWay::Maybe,
        Phase::Downloading | Phase::Sent | Phase::Going(_) => UnderWay::Started,
        Phase::Cancelled(_) => {
            let seen_since = offer.ended_at.zip(last_seen).is_some_and(|(end, at)| at > end);
            match (seen_since, &offer.reported_version) {
                (true, _) => UnderWay::No,
                // It gives its version with its first report, that it is starting.
                (false, Some(_)) => UnderWay::Started,
                (false, None) => UnderWay::Maybe,
            }
        }
        _ => UnderWay::No,
    }
}

/// The update a card shows first, from the packages newer than what the display runs: the newest
/// full release, unless the display already runs a pre-release or there is no newer full release,
/// when the newest of them all.
fn headline<'a>(newer: &[&'a FirmwarePackageView], running: &str) -> Option<&'a FirmwarePackageView> {
    let newest = |stable_only: bool| {
        newer
            .iter()
            .copied()
            .filter(|p| !stable_only || !is_pre_release(&p.firmware_version))
            .max_by(|a, b| order_versions(&a.firmware_version, &b.firmware_version))
    };
    if is_pre_release(running) {
        newest(false)
    } else {
        newest(true).or_else(|| newest(false))
    }
}

/// A display's firmware, from the hub's lists. `packages` is `None` when the hub didn't list them.
/// `checks_in` is whether it is checking in as often as it should.
pub fn display_firmware(
    d: &DisplayView,
    packages: Option<&[FirmwarePackageView]>,
    labels: &[SignerView],
    checks_in: CheckingIn,
) -> DisplayFirmware {
    let info = d.device.as_ref();
    let version = info.map(|i| i.firmware_version.clone());
    let reported = info.and_then(|i| i.firmware.as_ref());
    let trust = match reported {
        None => Trust::NotReported,
        Some(f) if f.key_ids.is_empty() => Trust::NoKeys,
        Some(f) => Trust::Keys(f.key_ids.iter().map(|k| signer(k, labels)).collect()),
    };
    let packages = packages.unwrap_or_default();
    let running = version.as_deref();
    let same = |p: &FirmwarePackageView| {
        running.is_some_and(|r| compare_versions(&p.firmware_version, r) == Some(Ordering::Equal))
    };
    let signed_by = packages
        .iter()
        .find(|p| accepts(d, p) && same(p))
        .map(|p| signer(&p.signer_key_id, labels));
    let usable: Vec<&FirmwarePackageView> = packages
        .iter()
        .filter(|p| worth_offering(d, p) && !same(p))
        .collect();
    // Chosen here rather than taken from the hub, so a pre-release isn't put first over a newer
    // full release.
    let available = running.and_then(|r| {
        let newer: Vec<&FirmwarePackageView> = usable
            .iter()
            .copied()
            .filter(|p| compare_versions(&p.firmware_version, r) == Some(Ordering::Greater))
            .collect();
        headline(&newer, r)
    });
    let mut others: Vec<&FirmwarePackageView> = usable
        .into_iter()
        .filter(|p| Some(&p.package_id) != available.map(|a| &a.package_id))
        .collect();
    others.sort_by(|a, b| order_versions(&b.firmware_version, &a.firmware_version));
    let fw = d.firmware.as_ref();
    let offer = fw.and_then(|f| f.offer.as_ref());
    DisplayFirmware {
        version: version.clone(),
        signed_by,
        trust,
        available: available.map(|p| Choice::of(p, running, labels)),
        others: others
            .into_iter()
            .map(|p| Choice::of(p, running, labels))
            .collect(),
        under_way: offer.map_or(UnderWay::No, |o| under_way(o, d.last_seen_at)),
        refused_newer: offer.is_some_and(|o| {
            refused_by_this_firmware(d, o)
                && running
                    .is_some_and(|r| compare_versions(&o.firmware_version, r) == Some(Ordering::Greater))
        }),
        offer: offer.map(|o| (o.clone(), phase(o))),
        hub_unaware: fw.is_none(),
        paused: reported.is_some_and(|f| f.attempts_left == Some(0)),
        checks_in,
    }
}

/// Whether any display has an offer still open, so the app checks the hub more often.
pub fn any_open_offer(displays: &[DisplayView]) -> bool {
    displays.iter().any(|d| {
        d.firmware
            .as_ref()
            .and_then(|f| f.offer.as_ref())
            .is_some_and(|o| phase(o).is_open())
    })
}

// ----- the first install over USB -----

/// A package read and checked by this app, with its bytes.
#[derive(Clone)]
pub struct Loaded {
    pub bytes: Arc<Vec<u8>>,
    pub checked: CheckedPackage,
}

impl std::fmt::Debug for Loaded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Loaded")
            .field("package_id", &self.checked.package_id.to_hex())
            .field("len", &self.bytes.len())
            .finish()
    }
}

impl Loaded {
    /// Checks the bytes as the hub and the signing tool do. Nothing here says the key is trusted.
    pub fn check(bytes: Vec<u8>) -> Result<Self, PackageError> {
        let checked = firmware_package::check(std::io::Cursor::new(&bytes), bytes.len() as u64)?;
        Ok(Loaded {
            bytes: Arc::new(bytes),
            checked,
        })
    }

    pub fn signer(&self, labels: &[SignerView]) -> Signer {
        signer(&self.checked.signer_key_id().to_hex(), labels)
    }

    /// `"llm-usage-display" 1.2.0`: the device type is the maker's text, so it is quoted
    /// wherever the app's own sentences name it.
    pub fn title(&self) -> String {
        let m = &self.checked.manifest;
        package_title(&m.device_type, &m.firmware_version)
    }

    /// What to call it in a heading: see [`friendly_title`].
    pub fn friendly_title(&self, labels: &[SignerView]) -> String {
        let m = &self.checked.manifest;
        friendly_title(&self.signer(labels), &m.device_type, &m.firmware_version)
    }

    /// The keys a display trusts after a first install from this package: its `key_set` if it has
    /// one, otherwise the key that signed it.
    pub fn trusted_keys(&self, labels: &[SignerView]) -> Vec<Signer> {
        match &self.checked.manifest.key_set {
            Some(ks) => ks.iter().map(|k| signer(&k.key_id().to_hex(), labels)).collect(),
            None => vec![self.signer(labels)],
        }
    }
}

/// How the app's sentences name a package: `"llm-usage-display" 1.2.0`. The device type is quoted
/// because it is the maker's text; the version can only be numbers, letters, `.` and `-`.
pub fn package_title(device_type: &str, version: &str) -> String {
    format!("\"{device_type}\" {version}")
}

/// "Official Display firmware 0.1.1", or for another maker's the device type it gives, quoted: a package
/// can't name itself.
pub fn friendly_title(signer: &Signer, device_type: &str, version: &str) -> String {
    if signer.kind == SignerKind::Official {
        format!("Official Display firmware {version}")
    } else {
        package_title(device_type, version)
    }
}

/// The same inside a sentence: "official Display firmware 0.1.1".
pub fn title_in_sentence(signer: &Signer, device_type: &str, version: &str) -> String {
    if signer.kind == SignerKind::Official {
        official_title(version)
    } else {
        package_title(device_type, version)
    }
}

/// What a sentence calls the project's own firmware for displays.
pub fn official_title(version: &str) -> String {
    format!("official Display firmware {version}")
}

/// The bundle's `firmware` section after a first install from this package: its `key_set` if it
/// has one, otherwise the key that signed it, and its security counter as the starting floor.
pub fn bundle_firmware(p: &CheckedPackage) -> BundleFirmware {
    let trusted_keys = match &p.manifest.key_set {
        Some(ks) => ks.iter().map(|k| k.to_hex()).collect(),
        None => vec![p.signer().to_hex()],
    };
    BundleFirmware {
        trusted_keys,
        security_counter: p.manifest.security_counter,
    }
}

/// One raw write: bytes from the package, at an offset in flash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Write {
    /// The part's name, or `app` for the app image.
    pub name: String,
    pub offset: u32,
    /// Where the bytes are in the package file.
    pub start: usize,
    pub len: usize,
}

/// What a first install writes, and the board it needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub chip: String,
    pub min_flash_bytes: u64,
    /// Each USB-install part in the manifest's order, then the app image.
    pub writes: Vec<Write>,
}

/// Why a package can't be installed over USB.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanError {
    /// It has no `usb_install`.
    NotForUsb,
    /// An offset past 4 GiB, which no ESP32 flash has.
    OutOfRange,
}

impl Plan {
    /// The writes for a checked package. The checks already proved the regions lie inside
    /// `min_flash_bytes` without overlapping, and that the file is exactly as long as its parts.
    pub fn of(p: &CheckedPackage) -> Result<Plan, PlanError> {
        let usb = p.manifest.usb_install.as_ref().ok_or(PlanError::NotForUsb)?;
        let off = |o: u64| u32::try_from(o).map_err(|_| PlanError::OutOfRange);
        let image_start = firmware_package::limits::HEADER_LEN + p.header.manifest_len as usize;
        let image_len = p.manifest.image_size as usize;
        let mut at = image_start + image_len;
        let mut writes = Vec::new();
        for part in &usb.parts {
            writes.push(Write {
                name: part.name.clone(),
                offset: off(part.offset)?,
                start: at,
                len: part.size as usize,
            });
            at += part.size as usize;
        }
        writes.push(Write {
            name: "app".into(),
            offset: off(usb.app_offset)?,
            start: image_start,
            len: image_len,
        });
        Ok(Plan {
            chip: usb.chip.clone(),
            min_flash_bytes: usb.min_flash_bytes,
            writes,
        })
    }

    /// The total bytes written, for progress.
    pub fn total(&self) -> u64 {
        self.writes.iter().map(|w| w.len as u64).sum()
    }
}

/// What the board's loader said about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardInfo {
    /// Lower case, as in `usb_install.chip`: `esp32s3`.
    pub chip: String,
    pub flash_bytes: u64,
    /// The chip only accepts its maker's signed loader commands (Secure Download Mode).
    pub secure_download: bool,
    /// Which board it is, worked out from its chip, whatever firmware is on it.
    pub chip_code: Option<ChipCode>,
}

/// What an install started from a display's own card checks the board against, before anything is erased: the
/// codes remembered on this computer, which may be none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardGuard {
    /// The name of the display it was started for.
    name: String,
    /// The code remembered for that display.
    code: Option<ChipCode>,
    /// The other displays on the hub whose codes are remembered.
    others: Vec<(KnownDisplay, ChipCode)>,
}

/// A display on the hub that a board is remembered as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownDisplay {
    pub id: String,
    pub name: String,
}

/// Which display a board is, by the remembered codes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardIs {
    /// The one the install was started for.
    Same,
    /// Another one on the hub.
    Another(KnownDisplay),
    /// Not the one the install was started for, whose code is remembered, nor any other that is.
    NotIt,
    /// Nothing remembered says.
    Unknown,
}

impl BoardGuard {
    /// For an install started from the card of the display with this id. `displays` are those on the hub now,
    /// and `codes` those remembered for that hub, by display id: one whose display has gone counts for nothing.
    /// That goes for this display's own too, which is then called `name`, but the others still count. One that
    /// `may_be_it` says may have been made of this very board is no reason to stop.
    pub fn new(
        id: &str,
        name: &str,
        displays: &[DisplayView],
        codes: Option<&BTreeMap<String, ChipCode>>,
        may_be_it: impl Fn(&DisplayView) -> bool,
    ) -> Self {
        let here = displays.iter().find(|d| d.id == id);
        let code_of = |id: &str| codes.and_then(|c| c.get(id)).cloned();
        let others = displays.iter().filter(|d| d.id != id && !may_be_it(d));
        Self {
            name: here.map_or(name, |d| &d.name).to_string(),
            code: here.and_then(|d| code_of(&d.id)),
            others: others
                .filter_map(|d| {
                    let code = code_of(&d.id)?;
                    let (id, name) = (d.id.clone(), d.name.clone());
                    Some((KnownDisplay { id, name }, code))
                })
                .collect(),
        }
    }

    /// Which display the board with this code is. The one place that decides it, for what is said before an
    /// install and for the check in [`install`].
    pub fn which(&self, code: Option<&ChipCode>) -> BoardIs {
        let Some(code) = code else {
            return BoardIs::Unknown;
        };
        if self.code.as_ref() == Some(code) {
            return BoardIs::Same;
        }
        match self.others.iter().find(|(_, c)| c == code) {
            Some((d, _)) => BoardIs::Another(d.clone()),
            None if self.code.is_some() => BoardIs::NotIt,
            None => BoardIs::Unknown,
        }
    }

    /// Why an install on the board with this code must stop, if it must.
    pub fn stops(&self, code: Option<&ChipCode>) -> Option<InstallError> {
        let is = match self.which(code) {
            BoardIs::Another(d) => Some(d),
            BoardIs::NotIt => None,
            BoardIs::Same | BoardIs::Unknown => return None,
        };
        Some(InstallError::WrongBoard {
            wanted: self.name.clone(),
            is,
        })
    }
}

/// The code to remember a display by, once `display` has answered `hello` after the install and taken its setup
/// details: the one worked out from the chip, unless the display gives another. Its firmware then works its code
/// out in a way of its own, and a later `hello` would seem to come from the wrong board.
pub fn code_to_keep(from_chip: Option<ChipCode>, display: &UsbDisplay) -> Option<ChipCode> {
    from_chip.filter(|c| display.chip_code.as_ref().is_none_or(|said| said == c))
}

/// A board went wrong, in kinds a person can act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardError {
    /// Nothing on that port, or the port doesn't exist.
    NoBoard(String),
    /// The port is open in another program.
    Busy(String),
    /// This user may not open serial ports.
    NotAllowed(String),
    /// Something answered, but not the chip's loader: the board isn't in download mode.
    NotInDownloadMode(String),
    /// The connection broke or a write failed part way.
    Lost(String),
    Other(String),
}

/// A board in its built-in loader (download mode), reached over a serial port. The real one is
/// `flasher::EspBoard`; tests use a fake.
pub trait Board: Send {
    fn connect(&mut self) -> Result<BoardInfo, BoardError>;
    /// Erases the whole flash.
    fn erase_all(&mut self) -> Result<(), BoardError>;
    /// Writes `bytes` at `offset` as they are. `progress` gets the bytes written so far.
    fn write(&mut self, offset: u32, bytes: &[u8], progress: &mut dyn FnMut(u64)) -> Result<(), BoardError>;
    /// Restarts the board into its firmware and lets go of the serial port.
    fn restart(self: Box<Self>) -> Result<(), BoardError>;
}

/// Where an install has got to, for the progress line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Connecting,
    Erasing,
    Writing {
        name: String,
        /// 1-based.
        index: usize,
        count: usize,
    },
    Restarting,
    /// Asking the hub for setup details and sending them to the display.
    SettingUp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub step: Step,
    pub written: u64,
    pub total: u64,
}

/// Shared between the worker, which updates it, and the view, which shows it.
#[derive(Clone)]
pub struct ProgressCell(Arc<Mutex<Progress>>);

impl std::fmt::Debug for ProgressCell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ProgressCell").field(&self.get()).finish()
    }
}

impl Default for ProgressCell {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Progress {
            step: Step::Connecting,
            written: 0,
            total: 0,
        })))
    }
}

impl ProgressCell {
    pub fn get(&self) -> Progress {
        self.0
            .lock()
            .map(|p| p.clone())
            .unwrap_or_else(|p| p.into_inner().clone())
    }

    pub fn set(&self, step: Step) {
        if let Ok(mut p) = self.0.lock() {
            p.step = step;
        }
    }

    pub(crate) fn written(&self, written: u64, total: u64) {
        if let Ok(mut p) = self.0.lock() {
            p.written = written;
            p.total = total;
        }
    }
}

/// Why an install stopped. `erased` says whether the flash had been erased by then: if not,
/// nothing was written and the display is as it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallError {
    Board {
        error: BoardError,
        erased: bool,
    },
    WrongChip {
        expected: String,
        found: String,
    },
    FlashTooSmall {
        needed: u64,
        found: u64,
    },
    SecureDownload,
    /// By the remembered codes, the board isn't the display the install was started for. It was restarted, and
    /// nothing was erased.
    WrongBoard {
        /// The name of the display the install was started for.
        wanted: String,
        /// The display it is remembered as. `None` if only the wanted one's code is remembered, and differs.
        is: Option<KnownDisplay>,
    },
    /// What is on the port isn't what was there when it was chosen. Nothing was opened.
    PortChanged,
}

impl InstallError {
    pub fn erased(&self) -> bool {
        matches!(self, InstallError::Board { erased: true, .. })
    }
}

/// Installs a package on a board: connect to its loader, check the chip and flash size, erase the
/// whole flash, write each part and then the app image at its offset, and restart into the new
/// firmware, which lets go of the port. Nothing is written before the checks pass, `guard`'s among them.
/// Then `after` runs (provisioning), once the port is free, with the code of the board.
pub fn install<T>(
    mut board: Box<dyn Board>,
    loaded: &Loaded,
    plan: &Plan,
    guard: Option<&BoardGuard>,
    progress: &ProgressCell,
    after: impl FnOnce(Option<ChipCode>) -> T,
) -> Result<T, InstallError> {
    let fail = |error: BoardError, erased: bool| InstallError::Board { error, erased };
    progress.set(Step::Connecting);
    let info = board.connect().map_err(|e| fail(e, false))?;
    if !info.chip.eq_ignore_ascii_case(&plan.chip) {
        return Err(InstallError::WrongChip {
            expected: plan.chip.clone(),
            found: info.chip,
        });
    }
    if info.flash_bytes < plan.min_flash_bytes {
        return Err(InstallError::FlashTooSmall {
            needed: plan.min_flash_bytes,
            found: info.flash_bytes,
        });
    }
    // The bootloader and partition table sit below 0x8000, which a locked loader won't write.
    if info.secure_download {
        return Err(InstallError::SecureDownload);
    }
    if let Some(stop) = guard.and_then(|g| g.stops(info.chip_code.as_ref())) {
        // Out of its loader, or it would stay dark. Nothing was changed on it, whether or not that works.
        let _ = board.restart();
        return Err(stop);
    }
    progress.set(Step::Erasing);
    board.erase_all().map_err(|e| fail(e, true))?;
    let erased = true;
    let total = plan.total();
    let mut before = 0u64;
    progress.written(0, total);
    for (i, w) in plan.writes.iter().enumerate() {
        progress.set(Step::Writing {
            name: w.name.clone(),
            index: i + 1,
            count: plan.writes.len(),
        });
        let bytes = loaded.bytes.get(w.start..w.start + w.len).ok_or_else(|| {
            fail(
                BoardError::Other("the Display firmware file is shorter than its list of parts says".into()),
                erased,
            )
        })?;
        board
            .write(w.offset, bytes, &mut |n| {
                progress.written(before + n.min(w.len as u64), total)
            })
            .map_err(|e| fail(e, erased))?;
        before += w.len as u64;
        progress.written(before, total);
    }
    progress.set(Step::Restarting);
    board.restart().map_err(|e| fail(e, erased))?;
    progress.set(Step::SettingUp);
    Ok(after(info.chip_code))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use firmware_package::{build_and_sign, Release, SigningKey, UsbLayout, UsbPartFile};
    use hub_core::api::DisplayFirmware as HubFirmware;
    use hub_protocol::device::DeviceInfo;
    use hub_protocol::firmware::FirmwareInfo;

    fn ts(s: &str) -> Timestamp {
        Timestamp::parse(s).unwrap()
    }

    fn label(key_id: &str, label: &str) -> SignerView {
        SignerView {
            key_id: key_id.into(),
            fingerprint: fingerprint(key_id),
            label: label.into(),
            updated_at: ts("2026-11-17T09:00:00Z"),
        }
    }

    #[test]
    fn the_bundled_package_is_offered_only_when_the_hub_lacks_an_official_one_as_new() {
        let official = ["o".repeat(64)];
        let official: Vec<&str> = official.iter().map(String::as_str).collect();
        let id = "b".repeat(64);
        let on_hub = |shelf: &[FirmwarePackageView]| official_on_hub(&id, "desk", "1.2.0", shelf, &official);

        assert!(on_hub(&[package("b", "1.2.0", "k")]), "the same package");
        assert!(on_hub(&[package("c", "1.2.0", "o")]), "same version, official");
        assert!(on_hub(&[package("c", "1.3.0", "o")]), "newer official");
        assert!(!on_hub(&[package("c", "1.1.0", "o")]), "older official");
        assert!(!on_hub(&[package("c", "1.3.0", "k")]), "newer, not official");
        let mut other = package("c", "1.3.0", "o");
        other.device_type = "wall".into();
        assert!(!on_hub(&[other]), "another device type");
        assert!(!on_hub(&[]), "empty shelf");
        let mut damaged = package("c", "1.3.0", "o");
        damaged.damaged = true;
        assert!(!on_hub(&[damaged]), "unreadable copy");
    }

    #[test]
    fn signers_are_named_by_the_app_then_the_owner_never_the_package() {
        let id = "3f9a01c2".repeat(8);
        assert_eq!(fingerprint(&id), "3f9a-01c2-3f9a-01c2-3f9a-01c2-3f9a-01c2");
        assert_eq!(signer(&id, &[]).name(), "Unknown maker");
        assert_eq!(signer(&id, &[label(&id, "Kea Displays")]).name(), "Kea Displays");
        // Built into the app wins over any label on the hub.
        let official = signer_with(&id, &[label(&id, "Kea Displays")], &[id.as_str()]);
        assert_eq!(official.kind, SignerKind::Official);
        assert_eq!(official.name(), "the official Display firmware key");
    }

    /// The public keys in a keys file: 130 hex digits each, one to a line, with `#` starting a
    /// comment. `tools/release/check-official-firmware.py` reads the file the same way.
    fn keys_in(text: &str) -> Vec<firmware_package::PublicKey> {
        text.lines()
            .map(|l| l.split('#').next().unwrap_or_default().trim())
            .filter(|l| !l.is_empty())
            .map(|l| {
                firmware_package::PublicKey::from_hex(l)
                    .filter(firmware_package::PublicKey::is_valid_point)
                    .unwrap_or_else(|| panic!("{l:?} in the keys file isn't a public key"))
            })
            .collect()
    }

    #[test]
    fn the_official_keys_are_the_ones_the_release_checks_against() {
        let keys = keys_in(include_str!("../../../firmware/official/keys.txt"));
        let ids: Vec<String> = keys.iter().map(|k| k.key_id().to_hex()).collect();
        assert_eq!(
            OFFICIAL_KEYS,
            ids.iter().map(String::as_str).collect::<Vec<_>>(),
            "OFFICIAL_KEYS must be the key ids of firmware/official/keys.txt, in its order"
        );
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), ids.len(), "a key is listed twice");

        // The reader itself: comments and blank lines aside, each line is one key.
        let key = SigningKey::generate().unwrap().0.public_key();
        let text = format!("# Everyday\n\n{}  # the everyday key\n", key.to_hex());
        assert_eq!(keys_in(&text), [key]);
    }

    #[test]
    fn the_app_and_a_macos_bundle_keep_the_official_package_in_their_own_places() {
        assert_eq!(
            bundled_folder(Path::new("/opt/display-hub/hub-manager"), false),
            Some(PathBuf::from("/opt/display-hub/firmware"))
        );
        assert_eq!(
            bundled_folder(
                Path::new("/Applications/Display Hub.app/Contents/MacOS/hub-manager"),
                true
            ),
            Some(PathBuf::from(
                "/Applications/Display Hub.app/Contents/Resources/firmware"
            ))
        );
        assert_eq!(bundled_folder(Path::new("/"), false), None);
    }

    #[test]
    fn a_bundled_package_is_official_only_when_an_official_key_signed_it() {
        let (loaded, key) = usb_package("esp32s3", true);
        let id = key.public_key().key_id().to_hex();
        let other = SigningKey::generate().unwrap().0.public_key().key_id().to_hex();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join(BUNDLED_FOLDER);

        // No folder, and an empty one.
        assert!(bundled_in(&folder, &[id.as_str()], &DESK).is_none());
        std::fs::create_dir(&folder).unwrap();
        assert!(bundled_in(&folder, &[id.as_str()], &DESK).is_none());

        let file = folder.join("display-hub-waveshare-amoled-1.8-1.0.0.dhfw");
        std::fs::write(&file, loaded.bytes.as_slice()).unwrap();
        std::fs::write(folder.join("README.txt"), "not a package").unwrap();
        let found =
            bundled_in(&folder, &[other.as_str(), id.as_str()], &DESK).expect("signed by an official key");
        assert_eq!(found.version(), "1.0.0");
        assert_eq!(found.package_id(), loaded.checked.package_id.to_hex());
        assert_eq!(found.loaded.bytes, loaded.bytes);

        // Well formed, but signed by someone else: never official. Nor is anything for an app
        // with no official keys, nor a test's throwaway key for the app as it is built.
        assert!(bundled_in(&folder, &[other.as_str()], &DESK).is_none());
        assert!(bundled_in(&folder, &[], &DESK).is_none());
        assert!(bundled_in(&folder, OFFICIAL_KEYS, &DESK).is_none());

        // A file that doesn't check out.
        let mut damaged = loaded.bytes.to_vec();
        let last = damaged.len() - 1;
        damaged[last] ^= 1;
        std::fs::write(&file, &damaged).unwrap();
        assert!(bundled_in(&folder, &[id.as_str()], &DESK).is_none());
        std::fs::write(&file, b"not a package").unwrap();
        assert!(bundled_in(&folder, &[id.as_str()], &DESK).is_none());

        // Two packages: the app doesn't guess.
        std::fs::write(&file, loaded.bytes.as_slice()).unwrap();
        assert!(bundled_in(&folder, &[id.as_str()], &DESK).is_some());
        std::fs::write(folder.join("another.dhfw"), loaded.bytes.as_slice()).unwrap();
        assert!(bundled_in(&folder, &[id.as_str()], &DESK).is_none());
    }

    #[test]
    fn a_bundled_package_that_cant_do_a_first_install_is_left_alone() {
        let key = SigningKey::generate().unwrap().0;
        let release = Release {
            device_type: "desk".into(),
            hardware_revisions: vec!["simulated".into()],
            firmware_version: "1.0.0".into(),
            security_counter: 0,
            summary: None,
            key_set: None,
            usb_install: None,
        };
        let built = build_and_sign(&key, &release, &[9; 5000]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("updates-only.dhfw"), &built.bytes).unwrap();
        let id = key.public_key().key_id().to_hex();
        assert!(bundled_in(dir.path(), &[id.as_str()], &DESK).is_none());
    }

    /// The board `usb_package` makes packages for.
    const DESK: KnownBoard = KnownBoard {
        device_type: "desk",
        hardware_revision: "simulated",
        model: "Desk display",
        revision: "A",
    };

    #[test]
    fn hardware_is_named_as_people_know_it_and_others_by_the_makers_words_in_quotes() {
        let b = &OFFICIAL_BOARD;
        let words = hardware_words(b.device_type, &[b.hardware_revision.into(), "rev-z".into()]);
        assert_eq!(words, format!("the {} ({}), \"rev-z\"", b.model, b.revision));
        assert_eq!(known_board("desk", b.hardware_revision), None, "another maker's");
    }

    #[test]
    fn a_bundled_package_for_another_board_is_left_alone() {
        let (loaded, key) = usb_package("esp32s3", true);
        let id = key.public_key().key_id().to_hex();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("desk.dhfw"), loaded.bytes.as_slice()).unwrap();
        let found = bundled_in(dir.path(), &[id.as_str()], &DESK).expect("for this board");
        assert_eq!(found.board, DESK);
        let other_type = KnownBoard {
            device_type: "wall",
            ..DESK
        };
        assert!(bundled_in(dir.path(), &[id.as_str()], &other_type).is_none());
        let other_revision = KnownBoard {
            hardware_revision: "simulated-v2",
            ..DESK
        };
        assert!(bundled_in(dir.path(), &[id.as_str()], &other_revision).is_none());
        assert!(bundled_in(dir.path(), &[id.as_str()], &OFFICIAL_BOARD).is_none());
    }

    #[test]
    fn the_bundled_board_is_described_by_its_model_and_revision() {
        assert_eq!(
            OFFICIAL_BOARD.described(),
            "the Waveshare ESP32-S3-Touch-AMOLED-1.8, the V2 board"
        );
    }

    #[test]
    fn the_official_board_is_the_one_the_release_and_the_firmware_name() {
        let script = include_str!("../../../tools/release/check-official-firmware.py");
        assert!(
            script.contains(&format!("DEVICE_TYPE = \"{}\"\n", OFFICIAL_BOARD.device_type)),
            "check-official-firmware.py's DEVICE_TYPE"
        );
        assert!(
            script.contains(&format!(
                "HARDWARE = [\"{}\"]\n",
                OFFICIAL_BOARD.hardware_revision
            )),
            "check-official-firmware.py's HARDWARE"
        );
        let usb = include_str!("../../../firmware/main/usb_setup.h");
        assert!(
            usb.contains(&format!(
                "#define USB_SETUP_DEVICE_TYPE \"{}\"",
                OFFICIAL_BOARD.device_type
            )),
            "usb_setup.h's USB_SETUP_DEVICE_TYPE"
        );
    }

    #[test]
    fn the_committed_official_package_is_found_as_a_download_would_find_it() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../firmware/official");
        let packages = std::fs::read_dir(&folder)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|x| x == "dhfw")
            })
            .count();
        if packages == 0 {
            return;
        }
        let found = bundled_in(&folder, OFFICIAL_KEYS, &OFFICIAL_BOARD).expect("the official package");
        assert_eq!(found.board, OFFICIAL_BOARD);
    }

    #[cfg(unix)]
    #[test]
    fn a_bundled_package_that_is_a_link_is_left_alone() {
        let (loaded, key) = usb_package("esp32s3", true);
        let id = key.public_key().key_id().to_hex();
        let elsewhere = tempfile::tempdir().unwrap();
        let real = elsewhere.path().join("real.dhfw.bin");
        std::fs::write(&real, loaded.bytes.as_slice()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(&real, dir.path().join("linked.dhfw")).unwrap();
        assert!(
            bundled_in(dir.path(), &[id.as_str()], &DESK).is_none(),
            "a good package, but only by a link"
        );
        std::fs::copy(&real, dir.path().join("copy.bin")).unwrap();
        std::fs::remove_file(dir.path().join("linked.dhfw")).unwrap();
        std::fs::rename(dir.path().join("copy.bin"), dir.path().join("real.dhfw")).unwrap();
        assert!(
            bundled_in(dir.path(), &[id.as_str()], &DESK).is_some(),
            "the same bytes as a file"
        );
    }

    #[test]
    fn a_bundled_file_larger_than_any_package_is_not_read() {
        let (_, key) = usb_package("esp32s3", true);
        let id = key.public_key().key_id().to_hex();
        let dir = tempfile::tempdir().unwrap();
        // Empty space on most file systems, so the test doesn't write 16 MB.
        let big = std::fs::File::create(dir.path().join("big.dhfw")).unwrap();
        big.set_len(hub_protocol::limits::MAX_FIRMWARE_PACKAGE_BYTES + 1)
            .unwrap();
        drop(big);
        assert!(bundled_in(dir.path(), &[id.as_str()], &DESK).is_none());
    }

    fn package(id: &str, version: &str, signer: &str) -> FirmwarePackageView {
        FirmwarePackageView {
            package_id: id.repeat(64),
            device_type: "desk".into(),
            hardware_revisions: vec!["rev-a".into()],
            firmware_version: version.into(),
            security_counter: 2,
            summary: Some(format!("Release {version}")),
            signer_key_id: signer.repeat(64),
            signer_fingerprint: fingerprint(&signer.repeat(64)),
            signer_label: None,
            size: 1000,
            update_size: 900,
            image_size: 700,
            usb_install: true,
            key_set: None,
            damaged: false,
            uploaded_at: ts("2026-11-17T09:00:00Z"),
            uploaded_by_role: "admin".into(),
            uploaded_by: "a".into(),
            uploaded_by_label: None,
            offered_to: vec![],
            evicted: None,
        }
    }

    fn display(keys: Option<Vec<&str>>, version: &str, available: Option<&str>) -> DisplayView {
        DisplayView {
            id: "d".into(),
            name: "Desk".into(),
            enrolled_at: ts("2026-11-17T09:00:00Z"),
            last_seen_at: None,
            device: Some(DeviceInfo {
                device_type: "desk".into(),
                firmware_version: version.into(),
                hardware_revision: "rev-a".into(),
                protocol_version: 1,
                firmware: keys.map(|k| FirmwareInfo {
                    key_ids: k.iter().map(|k| k.repeat(64)).collect(),
                    security_floor: 2,
                    slot_bytes: 1 << 20,
                    attempts_left: None,
                }),
            }),
            pages: None,
            firmware: Some(HubFirmware {
                reported: None,
                offer: None,
                available_package_id: available.map(|a| a.repeat(64)),
                auto_update: false,
            }),
        }
    }

    #[test]
    fn an_update_is_available_only_when_signed_by_a_key_the_display_trusts() {
        let packages = vec![
            package("a", "1.1.0", "k"),
            package("b", "1.2.0", "k"),
            package("c", "1.3.0-beta.1", "k"),
            package("e", "1.4.0", "x"),
        ];
        let d = display(Some(vec!["k"]), "1.2.0", Some("c"));
        let fw = display_firmware(&d, Some(&packages), &[], CheckingIn::Silent);
        let up = fw.available.unwrap();
        assert_eq!(
            (up.version.as_str(), up.pre_release, up.older),
            ("1.3.0-beta.1", true, false)
        );
        assert_eq!(
            fw.signed_by.unwrap().key_id,
            "k".repeat(64),
            "1.2.0 on the hub matches"
        );
        // 1.1.0 is older; 1.4.0 is signed by a key it doesn't trust; 1.2.0 is what it runs.
        let others: Vec<(&str, bool)> = fw.others.iter().map(|c| (c.version.as_str(), c.older)).collect();
        assert_eq!(others, [("1.1.0", true)]);

        // The hub's choice signed by an untrusted key is not shown (the hub would never choose it,
        // but the app chooses for itself).
        let d = display(Some(vec!["k"]), "1.2.0", Some("e"));
        let fw = display_firmware(&d, Some(&packages), &[], CheckingIn::Silent);
        assert_ne!(fw.available.unwrap().package_id, "e".repeat(64));
        assert!(fw.others.iter().all(|o| o.package_id != "e".repeat(64)));
        // Below the floor isn't offered either.
        let mut low = package("f", "9.0.0", "k");
        low.security_counter = 1;
        let fw = display_firmware(
            &display(Some(vec!["k"]), "1.2.0", None),
            Some(&[low]),
            &[],
            CheckingIn::Silent,
        );
        assert!(fw.others.is_empty());
    }

    fn versions(choices: &[Choice]) -> Vec<&str> {
        choices.iter().map(|c| c.version.as_str()).collect()
    }

    #[test]
    fn the_headline_is_the_newest_full_release_unless_the_display_runs_a_pre_release() {
        let packages = vec![
            package("a", "1.3.0", "k"),
            package("b", "1.4.0-beta.1", "k"),
            package("c", "1.2.5", "k"),
            package("d", "1.0.0", "k"),
        ];
        let fw = |running: &str| {
            display_firmware(
                &display(Some(vec!["k"]), running, None),
                Some(&packages),
                &[],
                CheckingIn::Silent,
            )
        };
        // A full release first, the pre-release under the others.
        let f = fw("1.2.0");
        assert_eq!(f.available.as_ref().unwrap().version, "1.3.0");
        assert_eq!(versions(&f.others), ["1.4.0-beta.1", "1.2.5", "1.0.0"]);
        // Already on a pre-release: the newest of them all.
        let f = fw("1.3.0-beta.2");
        assert_eq!(f.available.as_ref().unwrap().version, "1.4.0-beta.1");
        // No newer full release: the pre-release.
        let f = fw("1.3.0");
        assert_eq!(f.available.as_ref().unwrap().version, "1.4.0-beta.1");
        assert!(f.available.as_ref().unwrap().asks_twice());
        // Nothing newer at all.
        let f = fw("2.0.0");
        assert!(f.available.is_none());
        assert!(f.others.iter().all(|o| o.older));
    }

    #[test]
    fn a_version_that_cant_be_read_makes_every_choice_unsure() {
        let packages = vec![package("a", "1.3.0", "k")];
        let f = display_firmware(
            &display(Some(vec!["k"]), "dev build", None),
            Some(&packages),
            &[],
            CheckingIn::Silent,
        );
        assert!(f.available.is_none());
        let o = &f.others[0];
        assert!(o.unsure && !o.older && o.asks_twice(), "{o:?}");
    }

    #[test]
    fn a_package_too_big_for_the_spare_space_isnt_offered() {
        // The display has 1 MiB spare, which is what the image alone is compared with.
        let mut fits = package("a", "1.3.0", "k");
        fits.image_size = 1 << 20;
        let mut too_big = package("b", "1.4.0", "k");
        too_big.image_size = (1 << 20) + 1;
        let d = display(Some(vec!["k"]), "1.2.0", None);
        assert!(accepts(&d, &fits));
        assert!(!accepts(&d, &too_big));
        let f = display_firmware(&d, Some(&[fits, too_big]), &[], CheckingIn::Silent);
        assert_eq!(f.available.unwrap().version, "1.3.0");
        assert!(f.others.is_empty());
    }

    #[test]
    fn a_damaged_package_is_never_an_update_or_a_choice() {
        // The newest package is damaged on the hub: it shows no key_set, so it would otherwise pass.
        let d = display(Some(vec!["k"]), "1.2.0", None);
        let fine = package("a", "1.3.0", "k");
        let mut damaged = package("b", "1.4.0", "k");
        damaged.damaged = true;
        assert!(accepts(&d, &fine));
        assert!(!accepts(&d, &damaged));
        let f = display_firmware(&d, Some(&[fine, damaged.clone()]), &[], CheckingIn::Silent);
        assert_eq!(f.available.unwrap().version, "1.3.0");
        assert!(f.others.is_empty());
        // Nor the only choice.
        let f = display_firmware(&d, Some(&[damaged]), &[], CheckingIn::Silent);
        assert!(f.available.is_none() && f.others.is_empty());
    }

    #[test]
    fn a_package_that_drops_a_trusted_key_needs_a_higher_counter() {
        // The display trusts k and j at floor 2.
        let d = display(Some(vec!["k", "j"]), "1.4.0", None);
        let mut keeps = package("a", "1.3.0", "k");
        keeps.key_set = Some(vec!["k".repeat(64), "j".repeat(64)]);
        let mut drops = package("b", "1.2.0", "k");
        drops.key_set = Some(vec!["k".repeat(64)]);
        let mut raised = package("c", "1.5.0", "k");
        raised.key_set = Some(vec!["k".repeat(64)]);
        raised.security_counter = 3;
        assert!(accepts(&d, &keeps));
        assert!(
            !accepts(&d, &drops),
            "an older release at the same counter that drops j"
        );
        assert!(accepts(&d, &raised));
        let f = display_firmware(&d, Some(&[keeps, drops, raised]), &[], CheckingIn::Silent);
        assert_eq!(f.available.unwrap().version, "1.5.0");
        let others: Vec<_> = f.others.iter().map(|o| o.version.as_str()).collect();
        assert_eq!(others, ["1.3.0"]);
    }

    #[test]
    fn fingerprints_match_the_package_library() {
        let key = SigningKey::generate().unwrap().0;
        let id = key.public_key().key_id();
        assert_eq!(fingerprint(&id.to_hex()), id.fingerprint());
    }

    #[test]
    fn a_display_out_of_attempts_is_paused() {
        let mut d = display(Some(vec!["k"]), "1.2.0", None);
        let f = display_firmware(&d, Some(&[]), &[], CheckingIn::Silent);
        assert!(!f.paused, "not reported means not paused");
        d.device
            .as_mut()
            .unwrap()
            .firmware
            .as_mut()
            .unwrap()
            .attempts_left = Some(0);
        assert!(display_firmware(&d, Some(&[]), &[], CheckingIn::Silent).paused);
    }

    #[test]
    fn a_package_names_itself_only_in_quotes() {
        let (loaded, _) = usb_package("esp32s3", true);
        assert_eq!(loaded.title(), "\"desk\" 1.0.0");
        assert_eq!(loaded.trusted_keys(&[]).len(), 2);
    }

    #[test]
    fn a_display_with_no_keys_or_old_firmware_says_so() {
        let fw = display_firmware(
            &display(Some(vec![]), "1.0.0", None),
            Some(&[]),
            &[],
            CheckingIn::Silent,
        );
        assert_eq!(fw.trust, Trust::NoKeys);
        let fw = display_firmware(&display(None, "1.0.0", None), Some(&[]), &[], CheckingIn::Silent);
        assert_eq!(fw.trust, Trust::NotReported);
        let mut d = display(Some(vec!["k"]), "1.0.0", None);
        d.firmware = None;
        assert!(display_firmware(&d, None, &[], CheckingIn::Silent).hub_unaware);
    }

    fn offer(state: &str, reason: Option<&str>, updated: &str) -> FirmwareOfferView {
        FirmwareOfferView {
            offer_id: "0".repeat(32),
            package_id: "b".repeat(64),
            firmware_version: "1.3.0".into(),
            state: state.into(),
            reason: reason.map(Into::into),
            reported_version: None,
            made_at: ts("2026-11-17T09:00:00Z"),
            expires_at: ts("2026-11-18T09:00:00Z"),
            updated_at: ts(updated),
            ended_at: None,
            sent_at: None,
        }
    }

    #[test]
    fn offer_states_map_to_phases() {
        let p = |s, r, u| phase(&offer(s, r, u));
        assert_eq!(p("offered", None, "2026-11-17T09:00:00Z"), Phase::Waiting);
        assert_eq!(p("downloading", None, "2026-11-17T09:09:30Z"), Phase::Downloading);
        assert_eq!(p("downloading", None, "2026-11-17T01:05:00Z"), Phase::Downloading);
        assert_eq!(
            p("installed", Some("seen_in_heartbeat"), "2026-11-17T09:05:00Z"),
            Phase::Installed
        );
        assert_eq!(
            p("refused", Some("downgrade"), "2026-11-17T09:05:00Z"),
            Phase::Refused(ReportReason::Downgrade)
        );
        assert_eq!(
            p("failed", Some("gremlins"), "2026-11-17T09:05:00Z"),
            Phase::Failed(ReportReason::Unrecognised)
        );
        assert_eq!(p("rolled_back", None, "2026-11-17T09:05:00Z"), Phase::RolledBack);
        assert_eq!(
            p("cancelled", Some("by_admin"), "2026-11-17T09:05:00Z"),
            Phase::Cancelled("by_admin".into())
        );
        assert_eq!(p("expired", None, "2026-11-17T09:05:00Z"), Phase::Expired);
        // A state from a later hub is still going on until the hub says that it has ended.
        let mut later = offer("exploded", None, "2026-11-17T09:05:00Z");
        assert_eq!(phase(&later), Phase::Going("exploded".into()));
        assert!(phase(&later).is_open() && !phase(&later).is_problem());
        later.ended_at = Some(ts("2026-11-17T09:06:00Z"));
        assert_eq!(phase(&later), Phase::Unknown("exploded".into()));
        assert!(Phase::Downloading.is_open() && !Phase::Installed.is_open());
        assert!(Phase::Unknown("x".into()).is_problem() && !Phase::Cancelled(String::new()).is_problem());

        let mut d = display(Some(vec!["k"]), "1.2.0", None);
        assert!(!any_open_offer(std::slice::from_ref(&d)));
        d.firmware.as_mut().unwrap().offer = Some(offer("offered", None, "2026-11-17T09:00:00Z"));
        assert!(any_open_offer(&[d]));
    }

    #[test]
    fn an_offer_is_sent_once_the_hub_says_when_and_only_while_it_goes_on() {
        let mut o = offer("downloading", None, "2026-11-17T09:00:00Z");
        o.sent_at = Some(ts("2026-11-17T09:03:00Z"));
        assert_eq!(phase(&o), Phase::Sent);
        assert!(Phase::Sent.is_open() && !Phase::Sent.is_problem());
        let mut d = display(Some(vec!["k"]), "1.2.0", None);
        d.firmware.as_mut().unwrap().offer = Some(o.clone());
        let fw = display_firmware(&d, Some(&[]), &[], CheckingIn::OnTime);
        assert!(fw.started() && !fw.can_cancel() && fw.under_way == UnderWay::Started);
        for (state, phase_then) in [
            ("installed", Phase::Installed),
            ("rolled_back", Phase::RolledBack),
            ("expired", Phase::Expired),
        ] {
            o.state = state.into();
            assert_eq!(phase(&o), phase_then);
        }
    }

    #[test]
    fn a_display_shows_layouts_by_the_three_numbers_of_its_version() {
        let mut d = display(Some(vec![]), "0.2.0", None);
        let mut says = |device_type: &str, version: &str| {
            let info = d.device.as_mut().unwrap();
            info.device_type = device_type.into();
            info.firmware_version = version.into();
            assert_eq!(shows_updating(&d), can_show_layout(&d) == ShowsLayout::Yes);
            can_show_layout(&d)
        };
        let ours = OFFICIAL_BOARD.device_type;
        for able in ["0.2.0", "0.2.0-dev.1", "0.2.1", "0.10.0", "1.0.0"] {
            assert_eq!(says(ours, able), ShowsLayout::Yes, "{able}");
        }
        for old in ["0.1.1", "0.1.99", "0.1.9-dev.1"] {
            assert_eq!(says(ours, old), ShowsLayout::NeedsUpdate, "{old}");
        }
        assert_eq!(says(ours, "home-made"), ShowsLayout::CantTell);
        assert_eq!(says("another-makers", "0.1.0"), ShowsLayout::CantTell);
        assert_eq!(says("another-makers", "3.0.0"), ShowsLayout::CantTell);
        d.device = None;
        assert_eq!(can_show_layout(&d), ShowsLayout::NotSeen);
        assert!(!shows_updating(&d));
    }

    /// A package with a bootloader at 0, a partition table at 0x8000 and the app at 0x10000.
    pub(crate) fn usb_package(chip: &str, key_set: bool) -> (Loaded, SigningKey) {
        let key = SigningKey::generate().unwrap().0;
        let spare = SigningKey::generate().unwrap().0;
        let release = Release {
            device_type: "desk".into(),
            hardware_revisions: vec!["simulated".into()],
            firmware_version: "1.0.0".into(),
            security_counter: 4,
            summary: Some("First release.".into()),
            key_set: key_set.then(|| vec![key.public_key(), spare.public_key()]),
            usb_install: Some(UsbLayout {
                chip: chip.into(),
                min_flash_bytes: 4 * 1024 * 1024,
                app_offset: 0x10000,
                parts: vec![
                    UsbPartFile {
                        name: "bootloader".into(),
                        offset: 0,
                        bytes: vec![1; 300],
                    },
                    UsbPartFile {
                        name: "partition-table".into(),
                        offset: 0x8000,
                        bytes: vec![2; 200],
                    },
                ],
            }),
        };
        let built = build_and_sign(&key, &release, &[9; 5000]).unwrap();
        (Loaded::check(built.bytes).unwrap(), key)
    }

    #[test]
    fn the_plan_writes_each_part_then_the_app_as_raw_bytes_at_its_offset() {
        let (loaded, _) = usb_package("esp32s3", false);
        let plan = Plan::of(&loaded.checked).unwrap();
        assert_eq!(plan.chip, "esp32s3");
        assert_eq!(plan.min_flash_bytes, 4 * 1024 * 1024);
        let at: Vec<(&str, u32, usize)> = plan
            .writes
            .iter()
            .map(|w| (w.name.as_str(), w.offset, w.len))
            .collect();
        assert_eq!(
            at,
            [
                ("bootloader", 0, 300),
                ("partition-table", 0x8000, 200),
                ("app", 0x10000, 5000)
            ]
        );
        let bytes = |w: &Write| &loaded.bytes[w.start..w.start + w.len];
        assert!(bytes(&plan.writes[0]).iter().all(|b| *b == 1));
        assert!(bytes(&plan.writes[1]).iter().all(|b| *b == 2));
        assert!(bytes(&plan.writes[2]).iter().all(|b| *b == 9));
        assert_eq!(plan.total(), 5500);

        // A package without USB-install parts can't be planned.
        let key = SigningKey::generate().unwrap().0;
        let built = build_and_sign(
            &key,
            &Release {
                device_type: "desk".into(),
                hardware_revisions: vec!["r".into()],
                firmware_version: "1.0.0".into(),
                ..Release::default()
            },
            &[1; 10],
        )
        .unwrap();
        assert_eq!(Plan::of(&built.checked), Err(PlanError::NotForUsb));
    }

    #[test]
    fn the_bundle_trusts_the_key_set_or_else_the_signer_and_starts_at_its_counter() {
        let (with, key) = usb_package("esp32s3", true);
        let fw = bundle_firmware(&with.checked);
        assert_eq!(fw.trusted_keys.len(), 2);
        assert_eq!(fw.trusted_keys[0], key.public_key().to_hex());
        assert_eq!(fw.security_counter, 4);
        assert!(fw.problems().is_empty());
        let (without, key) = usb_package("esp32s3", false);
        let fw = bundle_firmware(&without.checked);
        assert_eq!(fw.trusted_keys, [key.public_key().to_hex()]);
        // The simulator, the reference display, builds the same section.
        assert_eq!(
            fw,
            display_simulator::firmware::store::bundle_for(&without.checked)
        );
    }

    /// A board that records what was done to it.
    pub(crate) struct FakeBoard {
        pub info: Result<BoardInfo, BoardError>,
        pub fail_write: Option<BoardError>,
        pub fail_restart: bool,
        pub log: Arc<Mutex<Vec<String>>>,
    }

    impl FakeBoard {
        pub(crate) fn new(chip: &str, flash: u64) -> (Self, Arc<Mutex<Vec<String>>>) {
            let log = Arc::new(Mutex::new(Vec::new()));
            (
                FakeBoard {
                    info: Ok(BoardInfo {
                        chip: chip.into(),
                        flash_bytes: flash,
                        secure_download: false,
                        chip_code: None,
                    }),
                    fail_write: None,
                    fail_restart: false,
                    log: log.clone(),
                },
                log,
            )
        }
    }

    impl Board for FakeBoard {
        fn connect(&mut self) -> Result<BoardInfo, BoardError> {
            self.log.lock().unwrap().push("connect".into());
            self.info.clone()
        }
        fn erase_all(&mut self) -> Result<(), BoardError> {
            self.log.lock().unwrap().push("erase".into());
            Ok(())
        }
        fn write(
            &mut self,
            offset: u32,
            bytes: &[u8],
            progress: &mut dyn FnMut(u64),
        ) -> Result<(), BoardError> {
            self.log
                .lock()
                .unwrap()
                .push(format!("write {offset:#x} {} {}", bytes.len(), bytes[0]));
            if let Some(e) = self.fail_write.take() {
                return Err(e);
            }
            progress(bytes.len() as u64);
            Ok(())
        }
        fn restart(self: Box<Self>) -> Result<(), BoardError> {
            self.log.lock().unwrap().push("restart".into());
            match self.fail_restart {
                true => Err(BoardError::Lost("cable".into())),
                false => Ok(()),
            }
        }
    }

    impl Drop for FakeBoard {
        fn drop(&mut self) {
            self.log.lock().unwrap().push("port closed".into());
        }
    }

    #[test]
    fn installing_erases_writes_parts_then_the_app_restarts_and_lets_go_before_provisioning() {
        let (loaded, _) = usb_package("esp32s3", false);
        let plan = Plan::of(&loaded.checked).unwrap();
        let (board, log) = FakeBoard::new("esp32s3", 16 * 1024 * 1024);
        let progress = ProgressCell::default();
        let l = log.clone();
        let r = install(Box::new(board), &loaded, &plan, None, &progress, |_| {
            l.lock().unwrap().push("provision".into());
            7
        });
        assert_eq!(r, Ok(7));
        assert_eq!(
            *log.lock().unwrap(),
            [
                "connect",
                "erase",
                "write 0x0 300 1",
                "write 0x8000 200 2",
                "write 0x10000 5000 9",
                "restart",
                "port closed",
                "provision"
            ]
        );
        let p = progress.get();
        assert_eq!((p.step, p.written, p.total), (Step::SettingUp, 5500, 5500));
    }

    #[test]
    fn the_wrong_chip_or_too_little_flash_stops_before_anything_is_written() {
        let (loaded, _) = usb_package("esp32s3", false);
        let plan = Plan::of(&loaded.checked).unwrap();
        let run = |board: FakeBoard| {
            install(
                Box::new(board),
                &loaded,
                &plan,
                None,
                &ProgressCell::default(),
                |_| (),
            )
        };

        let (board, log) = FakeBoard::new("esp32c3", 16 << 20);
        assert_eq!(
            run(board),
            Err(InstallError::WrongChip {
                expected: "esp32s3".into(),
                found: "esp32c3".into()
            })
        );
        assert_eq!(*log.lock().unwrap(), ["connect", "port closed"]);

        let (board, log) = FakeBoard::new("ESP32S3", 2 << 20);
        assert_eq!(
            run(board),
            Err(InstallError::FlashTooSmall {
                needed: 4 << 20,
                found: 2 << 20
            })
        );
        assert_eq!(*log.lock().unwrap(), ["connect", "port closed"]);

        let (mut board, log) = FakeBoard::new("esp32s3", 16 << 20);
        board.info = Ok(BoardInfo {
            secure_download: true,
            chip_code: None,
            ..board.info.clone().unwrap()
        });
        assert_eq!(run(board), Err(InstallError::SecureDownload));
        assert_eq!(*log.lock().unwrap(), ["connect", "port closed"]);

        let (mut board, _) = FakeBoard::new("esp32s3", 16 << 20);
        board.info = Err(BoardError::NotInDownloadMode("no sync".into()));
        let e = run(board).unwrap_err();
        assert!(!e.erased());
        assert_eq!(
            e,
            InstallError::Board {
                error: BoardError::NotInDownloadMode("no sync".into()),
                erased: false
            }
        );
    }

    #[test]
    fn a_write_that_fails_after_the_erase_says_the_display_was_erased_and_never_provisions() {
        let (loaded, _) = usb_package("esp32s3", false);
        let plan = Plan::of(&loaded.checked).unwrap();
        let (mut board, log) = FakeBoard::new("esp32s3", 16 << 20);
        board.fail_write = Some(BoardError::Lost("cable".into()));
        let e = install(
            Box::new(board),
            &loaded,
            &plan,
            None,
            &ProgressCell::default(),
            |_| panic!("no provisioning after a failed write"),
        )
        .unwrap_err();
        assert!(e.erased());
        assert_eq!(
            *log.lock().unwrap(),
            ["connect", "erase", "write 0x0 300 1", "port closed"]
        );
    }

    fn code(last: u8) -> ChipCode {
        ChipCode::of_mac(&[2, 0, 0, 0, 0, last])
    }

    /// A reinstall started from Desk's card, with Kitchen on the hub too, and these codes remembered.
    fn from_desks_card(codes: &[(&str, u8)]) -> BoardGuard {
        let mut kitchen = display(None, "1.0.0", None);
        (kitchen.id, kitchen.name) = ("k".into(), "Kitchen".into());
        let displays = [display(None, "1.0.0", None), kitchen];
        let codes = codes.iter().map(|(id, c)| (id.to_string(), code(*c))).collect();
        BoardGuard::new("d", "Desk", &displays, Some(&codes), |_| false)
    }

    fn kitchen() -> KnownDisplay {
        KnownDisplay {
            id: "k".into(),
            name: "Kitchen".into(),
        }
    }

    #[test]
    fn a_board_is_told_by_the_codes_of_displays_still_on_the_hub() {
        let which = |codes: &[(&str, u8)], board: Option<u8>| {
            let board = board.map(code);
            from_desks_card(codes).which(board.as_ref())
        };
        assert_eq!(which(&[("d", 1), ("k", 2)], Some(1)), BoardIs::Same);
        assert_eq!(which(&[("d", 1), ("k", 2)], Some(2)), BoardIs::Another(kitchen()));
        assert_eq!(which(&[("k", 2)], Some(2)), BoardIs::Another(kitchen()));
        assert_eq!(which(&[("d", 1), ("k", 2)], Some(3)), BoardIs::NotIt);
        assert_eq!(
            which(&[("k", 2)], Some(3)),
            BoardIs::Unknown,
            "Desk's isn't known"
        );
        assert_eq!(which(&[], Some(1)), BoardIs::Unknown);
        assert_eq!(which(&[("d", 1), ("k", 2)], None), BoardIs::Unknown);
        // One whose display has gone from the hub counts for nothing.
        assert_eq!(which(&[("gone", 3)], Some(3)), BoardIs::Unknown);
        assert_eq!(which(&[("d", 1), ("gone", 3)], Some(3)), BoardIs::NotIt);
    }

    #[test]
    fn a_board_known_as_another_is_told_though_the_cards_own_display_has_gone() {
        let mut others = [display(None, "1.0.0", None), display(None, "1.0.0", None)];
        (others[0].id, others[0].name) = ("k".into(), "Kitchen".into());
        (others[1].id, others[1].name) = ("new".into(), "Desk".into());
        let codes = [("d", 1), ("k", 2), ("new", 3)].map(|(id, c)| (id.to_string(), code(c)));
        let guard = BoardGuard::new("d", "Desk", &others, Some(&codes.into()), |d| d.id == "new");
        assert_eq!(
            guard.stops(Some(&code(2))),
            Some(InstallError::WrongBoard {
                wanted: "Desk".into(),
                is: Some(kitchen())
            })
        );
        // Desk's own code went with it, so no board is known not to be Desk.
        assert_eq!(guard.which(Some(&code(1))), BoardIs::Unknown);
        assert_eq!(guard.which(Some(&code(4))), BoardIs::Unknown);
        // The one the hub made of this board at the first try.
        assert_eq!(guard.which(Some(&code(3))), BoardIs::Unknown);
    }

    #[test]
    fn the_wrong_board_is_restarted_and_nothing_on_it_is_erased() {
        let (loaded, _) = usb_package("esp32s3", false);
        let plan = Plan::of(&loaded.checked).unwrap();
        // Known as Kitchen, or only known not to be Desk.
        for (board_code, is) in [(2, Some(kitchen())), (3, None)] {
            for fail_restart in [false, true] {
                let guard = from_desks_card(&[("d", 1), ("k", 2)]);
                let (mut board, log) = FakeBoard::new("esp32s3", 16 << 20);
                board.info.as_mut().unwrap().chip_code = Some(code(board_code));
                board.fail_restart = fail_restart;
                let progress = ProgressCell::default();
                let e = install(Box::new(board), &loaded, &plan, Some(&guard), &progress, |_| {
                    panic!("nothing is set up on the wrong board")
                })
                .unwrap_err();
                assert_eq!(
                    e,
                    InstallError::WrongBoard {
                        wanted: "Desk".into(),
                        is: is.clone()
                    }
                );
                assert!(!e.erased());
                assert_eq!(*log.lock().unwrap(), ["connect", "restart", "port closed"]);
                assert_eq!(
                    progress.get().step,
                    Step::Connecting,
                    "it never said it was erasing"
                );
            }
        }
    }

    #[test]
    fn the_right_board_and_one_nothing_is_known_of_are_installed_on() {
        let (loaded, _) = usb_package("esp32s3", false);
        let plan = Plan::of(&loaded.checked).unwrap();
        let known = || Some(from_desks_card(&[("d", 1), ("k", 2)]));
        for (guard, board_code) in [
            (known(), Some(1)),
            // The chip gave no address.
            (known(), None),
            (Some(from_desks_card(&[("k", 2)])), Some(3)),
            (Some(from_desks_card(&[])), Some(1)),
            // Add a display: Kitchen's own board is no reason to stop.
            (None, Some(2)),
        ] {
            let (mut board, log) = FakeBoard::new("esp32s3", 16 << 20);
            let board_code = board_code.map(code);
            board.info.as_mut().unwrap().chip_code = board_code.clone();
            let progress = ProgressCell::default();
            let after = install(Box::new(board), &loaded, &plan, guard.as_ref(), &progress, |c| c);
            assert_eq!(after, Ok(board_code), "the code of the board goes on: {guard:?}");
            assert!(log.lock().unwrap().contains(&"erase".to_string()));
        }
    }

    #[test]
    fn a_code_is_kept_only_if_the_display_gives_no_other() {
        let says = |chip_code: Option<u8>| UsbDisplay {
            device: display(None, "1.0.0", None).device.unwrap(),
            provisioned: false,
            chip_code: chip_code.map(code),
        };
        assert_eq!(code_to_keep(Some(code(1)), &says(Some(1))), Some(code(1)));
        assert_eq!(code_to_keep(Some(code(1)), &says(None)), Some(code(1)));
        assert_eq!(code_to_keep(Some(code(1)), &says(Some(2))), None);
        // Nothing says that a display's own is made the same way.
        assert_eq!(code_to_keep(None, &says(Some(1))), None);
    }
}
