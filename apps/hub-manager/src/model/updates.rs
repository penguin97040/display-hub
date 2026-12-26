//! The model's firmware parts (`docs/firmware-updates.md`, "The app's part"): the packages on the
//! hub, signer names, publishers, Update on a display card, and Install firmware over USB. The rules
//! themselves are in `crate::firmware`; this keeps the state and turns presses into operations.

use std::path::PathBuf;
use std::time::Instant;

use hub_client::usb::{UsbDisplay, UsbError};
use hub_client::ClientError;
use hub_core::api::{DisplayView, FirmwarePackageView, PublisherInvite, PublisherView, SignerView};
use hub_core::model::clean_title;
use hub_protocol::firmware::BundleFirmware;
use hub_protocol::provisioning::{Bundle, Wifi};
use hub_protocol::Timestamp;
use zeroize::Zeroizing;

use super::{minutes, Busy, Confirm, EnrolStage, Model, Op, PackageSays, Refresh, Replaced, Route, Watch};
use crate::field::{Field, FieldId};
use crate::firmware::{
    self, bundle_firmware, display_firmware, friendly_title, title_in_sentence, BoardGuard, Bundled,
    CheckingIn, DisplayFirmware, Loaded, Phase, Plan, Progress, ProgressCell, Signer, SignerKind,
};
use crate::forms::FormError;
use crate::guidance::{self, signer_phrase, Guidance, Next, Tone};

/// How often the open app checks the hub while a display has an update on offer.
pub const FIRMWARE_WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(15);

/// The first Hub software that renames a display, says which one used a setup code, gives a display installed on
/// again its old one's place, and notes when it has handed an update over.
pub const DISPLAYS_HUB: &str = "0.2.0";

/// How late a check-in may be before the app stops saying when the next is due: the hub is asked only now and
/// then, and a check-in takes a moment itself.
const CHECK_IN_SLACK_SECONDS: i64 = 60;

/// The firmware lists from the hub. `None` in [`Refresh`] when the hub doesn't have them (an older
/// hub, without signed updates).
#[derive(Clone, Debug, Default)]
pub struct Shelf {
    pub packages: Vec<FirmwarePackageView>,
    pub signers: Vec<SignerView>,
    pub publishers: Vec<PublisherView>,
}

/// Where a package for a USB install comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageSource {
    File(PathBuf),
    /// One the hub holds, by package id.
    Hub(String),
}

/// Everything a first install needs, for the worker. `Debug` never shows the Wi-Fi password.
pub struct InstallJob {
    pub port: String,
    /// How that port was listed when it was chosen. Nothing is erased if that has changed.
    pub listed: Option<super::PortInfo>,
    pub loaded: Loaded,
    pub plan: Plan,
    /// The display's name on the hub.
    pub name: String,
    pub hosts: Vec<String>,
    pub hub_port: u16,
    pub wifi: Option<Wifi>,
    pub firmware: BundleFirmware,
    /// The owner's name for the signing key, saved on the hub once the install worked.
    pub label: Option<(String, String)>,
    pub progress: ProgressCell,
    /// The board, from when it restarts: its maker's keys go only while it is in sight.
    pub watch: Watch,
    /// The id of the display on the hub that this one takes the place of.
    pub replaces: Option<String>,
    /// What the board is checked against before it is erased, for an install started from a display's card.
    /// `None` for Add a display, which nothing remembered ever stops.
    pub guard: Option<BoardGuard>,
}

impl std::fmt::Debug for InstallJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstallJob")
            .field("port", &self.port)
            .field("loaded", &self.loaded)
            .field("name", &self.name)
            .field("wifi", &self.wifi.as_ref().map(|w| &w.ssid))
            .finish_non_exhaustive()
    }
}

/// What happened after the flash was written and the board restarted.
#[derive(Debug)]
pub enum AfterFlash {
    /// The display took the setup details, with the package's keys.
    Sent(UsbDisplay),
    /// The hub couldn't make setup details.
    Hub(ClientError),
    /// The display didn't take them. The bundle is kept, so they can be sent again.
    /// Without an error nothing was sent, as the board was away for too long after it restarted, or something
    /// else came to its port.
    Usb {
        error: Option<UsbError>,
        bundle: Box<Bundle>,
    },
}

impl AfterFlash {
    /// Whether the hub could be reached after the flash: only a failure to reach it at all says it
    /// couldn't.
    pub fn hub_reachable(&self) -> bool {
        !matches!(self, AfterFlash::Hub(e) if e.is_connection())
    }
}

/// What became of the owner's name for the maker's key, after an install.
#[derive(Debug, Default)]
pub enum MakerName {
    /// There was no name to save, or it was saved.
    #[default]
    Done,
    /// The hub refused it, or the request failed.
    Failed(ClientError),
    /// Not tried: the hub couldn't be reached after the install.
    Unreachable,
}

/// Keys from an install whose setup details weren't sent, waiting for them in the wizard. They go only to the
/// board the firmware went on, as [`Model::keys_may_go`] says, and only while the owner leaves them in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingKeys {
    /// What the display was to be called when it was installed: whose keys these are, whatever is typed
    /// in the form since.
    pub name: String,
    pub firmware: BundleFirmware,
    /// The port the firmware was installed through.
    pub port: String,
    /// The keys, as people see them.
    pub keys: Vec<Signer>,
    /// The owner hasn't chosen to leave them out.
    pub include: bool,
}

/// Whether setup details may have reached the display although sending them ended like this. The other
/// ways are its own refusals, or come before anything is sent.
fn may_have_arrived(e: &UsbError) -> bool {
    match e {
        UsbError::Port(_)
        | UsbError::NoAnswer
        | UsbError::Stopped
        | UsbError::Unexpected
        | UsbError::AlreadyProvisioned => true,
        UsbError::Incompatible(_)
        | UsbError::InvalidBundle(_)
        | UsbError::StorageFailed(_)
        | UsbError::FirmwareKeysLocked
        | UsbError::Refused(_) => false,
    }
}

/// The owner's name for a key, being edited.
pub struct LabelEdit {
    pub key_id: String,
    pub field: Field,
}

/// The firmware screen's own state.
pub struct FirmwareUi {
    /// The official firmware package that came with the app, if one did and it checked out.
    pub bundled: Option<Bundled>,
    pub label_edit: Option<LabelEdit>,
    /// The "Add a publisher" dialog is showing.
    pub publisher_open: bool,
    pub publisher_label: Field,
    /// The `dh1.` string for `hub-firmware login`. A secret until used or expired.
    pub publisher_string: Option<Zeroizing<String>>,
    pub publisher_expires: Option<Timestamp>,
    /// Copying the official firmware to the hub by itself.
    pub official: super::official::Official,
}

impl Default for FirmwareUi {
    fn default() -> Self {
        Self {
            bundled: None,
            label_edit: None,
            publisher_open: false,
            publisher_label: Field::new(48),
            publisher_string: None,
            publisher_expires: None,
            official: Default::default(),
        }
    }
}

/// One package, as Settings lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageRow {
    pub id: String,
    pub device_type: String,
    pub version: String,
    /// The hardware it is built for, as the maker names it.
    pub hardware_revisions: Vec<String>,
    pub signer: Signer,
    pub summary: Option<String>,
    pub size: u64,
    pub usb_install: bool,
    /// The hub couldn't read what it holds about it: it is offered to no display and not used for
    /// an install over USB, until it is removed and added again.
    pub damaged: bool,
    /// It is the very package that came with the app.
    pub came_with_app: bool,
    /// The names of the displays it is on offer to.
    pub offered_to: Vec<String>,
    pub uploaded_at: Timestamp,
}

impl PackageRow {
    /// "Official Display firmware 0.1.1", or for another maker's the device type it gives, quoted
    /// as everywhere: a package can't name itself.
    pub fn title(&self) -> String {
        friendly_title(&self.signer, &self.device_type, &self.version)
    }

    /// The same inside a sentence.
    pub fn title_in_sentence(&self) -> String {
        title_in_sentence(&self.signer, &self.device_type, &self.version)
    }

    /// Whether the app offers it for an install over USB.
    pub fn for_usb_install(&self) -> bool {
        self.usb_install && !self.damaged
    }
}

/// One signing key the app knows of, for naming.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyRow {
    pub signer: Signer,
    pub packages: usize,
    /// The displays that trust it.
    pub trusted_by: Vec<String>,
    /// The owner has named it.
    pub labelled: bool,
}

impl Model {
    pub fn shelf(&self) -> Option<&Shelf> {
        self.last.as_ref()?.firmware.as_ref()
    }

    pub fn firmware_packages(&self) -> &[FirmwarePackageView] {
        self.shelf().map(|s| s.packages.as_slice()).unwrap_or_default()
    }

    pub fn signer_labels(&self) -> &[SignerView] {
        self.shelf().map(|s| s.signers.as_slice()).unwrap_or_default()
    }

    pub fn publishers(&self) -> &[PublisherView] {
        self.shelf().map(|s| s.publishers.as_slice()).unwrap_or_default()
    }

    pub fn signer(&self, key_id: &str) -> Signer {
        firmware::signer(key_id, self.signer_labels())
    }

    /// A display's name on the hub, by id.
    pub fn display_name(&self, id: &str) -> String {
        self.displays()
            .iter()
            .find(|d| d.id == id)
            .map_or_else(|| "a removed display".into(), |d| d.name.clone())
    }

    pub fn package_rows(&self) -> Vec<PackageRow> {
        let mut rows: Vec<PackageRow> = self
            .firmware_packages()
            .iter()
            .map(|p| PackageRow {
                id: p.package_id.clone(),
                device_type: p.device_type.clone(),
                version: p.firmware_version.clone(),
                hardware_revisions: p.hardware_revisions.clone(),
                signer: self.signer(&p.signer_key_id),
                summary: p.summary.clone(),
                size: p.size,
                usb_install: p.usb_install,
                damaged: p.damaged,
                came_with_app: self.bundled().is_some_and(|b| b.package_id() == p.package_id),
                offered_to: p.offered_to.iter().map(|d| self.display_name(d)).collect(),
                uploaded_at: p.uploaded_at,
            })
            .collect();
        // By device type, newest first.
        rows.sort_by(|a, b| {
            a.device_type
                .cmp(&b.device_type)
                .then_with(|| firmware::order_versions(&b.version, &a.version))
        });
        rows
    }

    /// Every key the app knows of: from packages, from what displays trust, and from labels.
    pub fn key_rows(&self) -> Vec<KeyRow> {
        let mut ids: Vec<String> = Vec::new();
        let mut add = |id: &str| {
            if !ids.iter().any(|x| x == id) {
                ids.push(id.to_string());
            }
        };
        for p in self.firmware_packages() {
            add(&p.signer_key_id);
        }
        for d in self.displays() {
            for k in d
                .device
                .as_ref()
                .and_then(|i| i.firmware.as_ref())
                .map(|f| f.key_ids.as_slice())
                .unwrap_or_default()
            {
                add(k);
            }
        }
        for l in self.signer_labels() {
            add(&l.key_id);
        }
        ids.into_iter()
            .map(|id| KeyRow {
                packages: self
                    .firmware_packages()
                    .iter()
                    .filter(|p| p.signer_key_id == id)
                    .count(),
                trusted_by: self
                    .displays()
                    .iter()
                    .filter(|d| {
                        d.device
                            .as_ref()
                            .and_then(|i| i.firmware.as_ref())
                            .is_some_and(|f| f.key_ids.contains(&id))
                    })
                    .map(|d| d.name.clone())
                    .collect(),
                labelled: self.signer_labels().iter().any(|l| l.key_id == id),
                signer: self.signer(&id),
            })
            .collect()
    }

    /// A display card's firmware section.
    pub fn display_firmware(&self, id: &str, now: Instant) -> Option<DisplayFirmware> {
        let d = self.displays().iter().find(|d| d.id == id)?;
        Some(display_firmware(
            d,
            self.shelf().map(|s| s.packages.as_slice()),
            self.signer_labels(),
            self.checking_in(d, now),
        ))
    }

    /// The one place that works out how lately a display checked in, for its updates. "Online" allows for
    /// several missed check-ins; saying when the next is due allows for none.
    fn checking_in(&self, d: &DisplayView, now: Instant) -> CheckingIn {
        if !self.check_in(d, now).online {
            return CheckingIn::Silent;
        }
        let due = i64::from(self.poll_seconds()) + CHECK_IN_SLACK_SECONDS;
        match d.last_seen_at.zip(self.hub_now(now)) {
            Some((at, now)) if at.seconds_until(now) <= due => CheckingIn::OnTime,
            _ => CheckingIn::Late,
        }
    }

    /// Whether every display is checking in as often as it should, going by the hub's last answer.
    pub(super) fn all_on_time(&self) -> bool {
        self.answered_at.is_some_and(|at| {
            let on_time = |d| self.checking_in(d, at) == CheckingIn::OnTime;
            !self.displays().is_empty() && self.displays().iter().all(on_time)
        })
    }

    /// How many displays have an update waiting for someone to start it.
    pub fn updates_waiting(&self, now: Instant) -> usize {
        self.displays()
            .iter()
            .filter_map(|d| self.display_firmware(&d.id, now))
            .filter(|fw| fw.offerable().is_some())
            .count()
    }

    /// How many displays have an update on its way: offered, or being installed.
    pub fn updates_under_way(&self, now: Instant) -> usize {
        self.displays()
            .iter()
            .filter_map(|d| self.display_firmware(&d.id, now))
            .filter(DisplayFirmware::updating)
            .count()
    }

    /// Whether a display is known to run the newest firmware there is for it. With nothing to
    /// compare its version with, that isn't known, so the app doesn't say it.
    pub fn up_to_date(&self, id: &str, now: Instant) -> bool {
        let Some((d, fw)) = self
            .displays()
            .iter()
            .find(|d| d.id == id)
            .zip(self.display_firmware(id, now))
        else {
            return false;
        };
        let (Some(info), Some(running)) = (&d.device, &fw.version) else {
            return false;
        };
        // The firmware that came with the app may be newer than anything the hub has.
        let newer_here = self.bundled().is_some_and(|b| {
            b.loaded.checked.manifest.device_type == info.device_type
                && firmware::compare_versions(b.version(), running) == Some(std::cmp::Ordering::Greater)
        });
        let newer_there = fw.available.is_some() || fw.refused_newer;
        fw.signed_by.is_some() && !newer_there && fw.can_be_offered() && !newer_here
    }

    /// Whether the app should check the hub more often: an update is on offer.
    pub(super) fn watching_offers(&self) -> bool {
        firmware::any_open_offer(self.displays())
    }

    /// "5 minutes", as in "within 5 minutes", from how often displays check.
    pub fn poll_text(&self) -> String {
        minutes(
            self.last
                .as_ref()
                .map_or(300, |r| r.preview.refresh_after_seconds),
        )
    }

    // ---- packages ---------------------------------------------------------------------------------

    /// Add a firmware file: checked here, then sent to the hub.
    pub fn upload_firmware(&mut self, path: PathBuf) -> Option<Op> {
        let op = self.start(Busy::Uploading, Op::UploadFirmware { path });
        self.clear_notice_if(op.is_some());
        op
    }

    /// The official firmware that came with the app.
    pub fn bundled(&self) -> Option<&Bundled> {
        self.fw.bundled.as_ref()
    }

    /// Whether the hub already holds the official firmware that came with the app, or newer official
    /// firmware for the same kind of display, as good as new.
    pub fn bundled_on_hub(&self) -> bool {
        self.bundled().is_some_and(|b| {
            firmware::official_on_hub(
                &b.package_id(),
                &b.loaded.checked.manifest.device_type,
                b.version(),
                self.firmware_packages(),
                firmware::OFFICIAL_KEYS,
            )
        })
    }

    /// Add the official firmware that came with the app to the hub. It was checked when the app
    /// started.
    pub fn upload_bundled(&mut self) -> Option<Op> {
        let loaded = Box::new(self.bundled()?.loaded.clone());
        let op = self.start(Busy::Uploading, Op::UploadLoaded { loaded });
        self.clear_notice_if(op.is_some());
        if op.is_some() {
            self.adding_official();
        }
        op
    }

    /// An upload clears what was said before only once it starts: one refused while something else
    /// runs leaves the notice up.
    fn clear_notice_if(&mut self, started: bool) {
        if started {
            self.notice = None;
        }
    }

    pub fn ask_remove_package(&mut self, id: &str) {
        let Some(p) = self.package_rows().into_iter().find(|p| p.id == id) else {
            return;
        };
        let mut detail = format!(
            "The hub deletes its copy of this Display firmware, which is for {}. A display already running {} \
             keeps it.",
            firmware::hardware_words(&p.device_type, &p.hardware_revisions),
            p.version
        );
        if !p.offered_to.is_empty() {
            detail.push_str(&format!(
                " The update to it on {} is cancelled.",
                guidance::all_of(&p.offered_to)
            ));
        }
        if p.came_with_app && self.official_copied_before() {
            detail.push_str(" It came with this app, which won't copy it back by itself.");
        }
        self.confirm = Some(Confirm::RemovePackage {
            id: id.to_string(),
            title: p.title_in_sentence(),
            detail,
        });
    }

    /// Whether the hub keeps firmware (packages, key names and publishers). An older hub doesn't.
    pub fn hub_has_firmware(&self) -> bool {
        self.shelf().is_some()
    }

    // ---- updates ---------------------------------------------------------------------------------

    /// Whether an update over Wi-Fi can be started at all: the hub hands it over, so not while the hub can't
    /// be reached. Everywhere that offers one asks this.
    pub fn can_start_update(&self) -> bool {
        self.online != Some(false)
    }

    /// Which step an update is on, counted from 0, and how many there are: waiting for a check-in, then
    /// downloading and installing. A hub that notes when it has handed the update over has a third, waiting for
    /// the restart; one that doesn't can't tell it from the second. `None` for a step this app doesn't know.
    pub fn update_step(&self, phase: &Phase) -> Option<(usize, usize)> {
        let at = match phase {
            Phase::Waiting => 0,
            Phase::Downloading => 1,
            Phase::Sent => 2,
            _ => return None,
        };
        let three = *phase == Phase::Sent || self.hub_at_least(DISPLAYS_HUB);
        Some((at, if three { 3 } else { 2 }))
    }

    /// Whether an update the display has started is taking longer than one should, so that someone can stop
    /// waiting for it. By the hub's own times: when the display said it was starting, and the hub's clock
    /// when it last answered. Not while the hub can't be reached: how it is going isn't known then, and
    /// nothing can be stopped.
    pub fn update_overdue(&self, fw: &DisplayFirmware) -> bool {
        let (true, Some(r), Some((offer, Phase::Downloading | Phase::Sent | Phase::Going(_)))) =
            (self.can_start_update(), &self.last, &fw.offer)
        else {
            return false;
        };
        offer.updated_at.seconds_until(r.status.now) > firmware::LONG_UPDATE_MINUTES * 60
    }

    /// When an update started now would begin on a display.
    fn update_begins(&self, name: &str, fw: &DisplayFirmware) -> String {
        if fw.paused {
            format!(
                "{name} has used up its update attempts for now, so it waits about 4 hours switched on \
                 before it installs it."
            )
        } else if fw.checks_in == CheckingIn::OnTime {
            format!(
                "The update starts at {name}'s next check-in, within {}.",
                self.poll_text()
            )
        } else {
            format!(
                "The hub hasn't heard from {name} lately. The update starts when it next checks in, if that is \
                 within 24 hours."
            )
        }
    }

    /// The Update button: asks first, naming the version, who signed it and the summary.
    pub fn ask_update(&mut self, display: &str, package: &str, now: Instant) {
        if !self.can_start_update() {
            return;
        }
        let Some(fw) = self
            .display_firmware(display, now)
            .filter(DisplayFirmware::can_be_offered)
        else {
            return;
        };
        let Some(choice) = fw
            .available
            .iter()
            .chain(fw.others.iter())
            .find(|c| c.package_id == package)
            .cloned()
        else {
            return;
        };
        let name = self.display_name(display);
        let current = fw
            .version
            .clone()
            .unwrap_or_else(|| "the version it has now".into());
        let official = choice.signer.kind == SignerKind::Official;
        let begins = self.update_begins(&name, &fw);
        let vouched = official
            .then(|| "It's official Display firmware, signed with the project's own key.".to_string());
        let fallback = format!("If the update doesn't work, {name} goes back to {current} by itself.");
        let signed = (!official).then(|| {
            format!(
                "This isn't official Display firmware. It's signed by {}. The key fingerprint is a short code that \
                 identifies the key. Go on only if you trust where it came from.",
                signer_phrase(&choice.signer)
            )
        });
        let second = choice.asks_twice().then(|| {
            let mut why = Vec::new();
            if choice.unsure {
                why.push(format!(
                    "{name} reports its version as \"{current}\", which this app can't compare with {}, so it \
                     can't tell whether this is newer or older.",
                    choice.version
                ));
            }
            if choice.older {
                why.push(format!(
                    "{} is older than {current}, which {name} runs now. Going back is allowed while the older \
                     release has the same security level, for example to undo an update that went wrong. Pages \
                     and settings are kept.",
                    choice.version
                ));
            }
            if choice.pre_release {
                why.push(format!(
                    "{} is a pre-release: a test version from its maker, which may not work as well as a full \
                     release.",
                    choice.version
                ));
            }
            let title = match (choice.older, choice.pre_release) {
                (true, true) => format!("{} is an older pre-release", choice.version),
                (true, false) => format!("{} is an older version", choice.version),
                (false, true) => format!("{} is a pre-release", choice.version),
                (false, false) => format!("{} may be older than {current}", choice.version),
            };
            (title, format!("{} Install it anyway?", why.join(" ")))
        });
        let title = if choice.older {
            format!("Go back to {} on {name}?", choice.version)
        } else if choice.unsure {
            format!("Install {} on {name}?", choice.version)
        } else {
            format!("Update {name} to Display firmware {}?", choice.version)
        };
        self.confirm = Some(Confirm::Update {
            display: display.to_string(),
            package: package.to_string(),
            title,
            begins,
            vouched,
            fallback,
            signed,
            says: PackageSays {
                facts: Vec::new(),
                note: choice.summary.clone(),
            },
            second,
        });
    }

    pub fn cancel_offer(&mut self, display: &str) -> Option<Op> {
        let name = self.display_name(display);
        let d = self.displays().iter().find(|d| d.id == display);
        let offer = d.and_then(|d| d.firmware.as_ref()?.offer.as_ref());
        let done = if offer.is_some_and(|o| firmware::phase(o) != Phase::Waiting) {
            format!(
                "Stopped waiting for {name}. It had started, so it may still finish: leave it plugged in until it \
                 shows its pages again."
            )
        } else {
            // It may have started since the hub last answered, and then the hub can't stop it.
            format!(
                "Cancelled the update for {name}. If {name} had already started it, it may still finish: leave it \
                 plugged in until it shows its pages again."
            )
        };
        self.start(
            Busy::Saving { done },
            Op::CancelOffer {
                display: display.to_string(),
            },
        )
    }

    /// The Update confirmation was accepted: a second question for an older version or a
    /// pre-release, else the offer.
    pub(super) fn confirm_update(
        &mut self,
        display: String,
        package: String,
        second: Option<(String, String)>,
    ) -> Option<Op> {
        if !self.can_start_update() {
            return self.problem(guidance::update_needs_hub());
        }
        if let Some((title, detail)) = second {
            self.confirm = Some(Confirm::UpdateAgain {
                display,
                package,
                title,
                detail,
            });
            return None;
        }
        self.offer(display, package)
    }

    pub(super) fn offer(&mut self, display: String, package: String) -> Option<Op> {
        if !self.can_start_update() {
            return self.problem(guidance::update_needs_hub());
        }
        let name = self.display_name(&display);
        let version = self
            .firmware_packages()
            .iter()
            .find(|p| p.package_id == package)
            .map_or_else(String::new, |p| format!(" {}", p.firmware_version));
        let begins = self
            .answered_at
            .and_then(|at| self.display_firmware(&display, at))
            .map(|fw| self.update_begins(&name, &fw))
            .unwrap_or_default();
        let done = format!("Offered{version} to {name}. {begins} Its card shows how it goes.");
        self.start(Busy::Offering { done }, Op::OfferFirmware { display, package })
    }

    // ---- signer names ------------------------------------------------------------------------------

    pub fn begin_label(&mut self, key_id: &str) {
        self.field_error = None;
        let mut field = Field::new(48);
        if let Some(l) = self.signer_labels().iter().find(|l| l.key_id == key_id) {
            field.set(&l.label);
        }
        self.fw.label_edit = Some(LabelEdit {
            key_id: key_id.to_string(),
            field,
        });
    }

    pub fn cancel_label(&mut self) {
        self.fw.label_edit = None;
        self.field_error = None;
    }

    /// Saves the owner's name for a key. An empty name removes it. The form closes once the hub has it,
    /// so a name it refuses is still there to change.
    pub fn save_label(&mut self) -> Option<Op> {
        let edit = self.fw.label_edit.as_ref()?;
        let key_id = edit.key_id.clone();
        let typed = edit.field.trimmed().to_string();
        let label = if typed.is_empty() {
            None
        } else {
            match clean_title(&typed) {
                Some(l) if firmware::reserved_label(&l) => {
                    return self.wrong(FieldId::SignerLabel, reserved_name())
                }
                Some(l) => Some(l),
                None => {
                    return self.wrong(
                        FieldId::SignerLabel,
                        "Names are 1 to 48 characters of plain text, such as the maker's name.",
                    )
                }
            }
        };
        let done = match &label {
            Some(l) => format!(
                "The hub now calls the key {} \"{l}\".",
                firmware::fingerprint(&key_id)
            ),
            None => format!(
                "Removed the hub's name for the key {}.",
                firmware::fingerprint(&key_id)
            ),
        };
        self.field_error = None;
        self.start(Busy::Naming { done }, Op::SetSignerLabel { key_id, label })
    }

    // ---- publishers --------------------------------------------------------------------------------

    pub fn open_publisher(&mut self) {
        self.fw.publisher_label.clear();
        self.fw.publisher_string = None;
        self.fw.publisher_open = true;
        // As for `open_enrol`.
        self.clear_said();
    }

    /// Closes "Add a publisher". The string goes with it: it was shown once.
    pub fn close_publisher(&mut self) {
        self.copied = None;
        self.fw.publisher_open = false;
        self.fw.publisher_string = None;
        self.drop_form_notice();
    }

    pub fn create_publisher(&mut self) -> Option<Op> {
        let Some(label) = clean_title(self.fw.publisher_label.trimmed()) else {
            return self.wrong(
                FieldId::PublisherLabel,
                "Give the publisher (who may add Display firmware to the hub) a name, such as the maker, or the \
                 computer they build it on.",
            );
        };
        let op = self.start_asked(Busy::Saving { done: String::new() }, Op::NewPublisher { label })?;
        self.fw.publisher_string = None;
        self.copied = None;
        Some(op)
    }

    pub fn ask_revoke_publisher(&mut self, id: &str) {
        if let Some(p) = self.publishers().iter().find(|p| p.id == id) {
            self.confirm = Some(Confirm::RevokePublisher {
                id: p.id.clone(),
                label: p.label.clone(),
            });
        }
    }

    pub(super) fn take_publisher_invite(&mut self, invite: PublisherInvite) {
        match self.invite_string(&invite.secret) {
            Some(s) => {
                self.fw.publisher_string = Some(Zeroizing::new(s));
                self.fw.publisher_expires = Some(invite.expires_at);
                self.fw.publisher_label.clear();
            }
            None => self.notice = Some(not_understood()),
        }
    }

    // ---- installing firmware --------------------------------------------------------------------------

    /// Reads and checks a package for a USB install, from a file or the hub.
    pub fn load_package(&mut self, from: PackageSource) -> Option<Op> {
        self.start_asked(Busy::Loading, Op::LoadPackage { from })
    }

    /// The warning for a package that isn't made for the display it is to go on.
    pub fn wrong_hardware(&self) -> Option<String> {
        let m = &self.enrol.loaded.as_ref()?.checked.manifest;
        if self.fits_here(&m.device_type, &m.hardware_revisions) != Some(false) {
            return None;
        }
        // By what the display on the port says it is, or else by the card this was opened from.
        let whose = match (self.answered_port(), &self.enrol.display) {
            (Some(port), _) => format!("the hardware of the display on {port}"),
            (None, id) => format!("{}'s hardware", self.display_name(id.as_ref()?)),
        };
        Some(guidance::wrong_hardware(&whose))
    }

    /// Install firmware with the official package that came with the app. It is already read and checked.
    pub fn use_bundled(&mut self) {
        if self.busy.is_some() || self.enrol.stage != EnrolStage::Choose {
            return;
        }
        if let Some(loaded) = self.bundled().map(|b| b.loaded.clone()) {
            self.clear_said();
            self.take_loaded(loaded);
        }
    }

    pub(super) fn take_loaded(&mut self, loaded: Loaded) {
        if Plan::of(&loaded.checked).is_err() {
            self.notice = Some(Guidance {
                tone: Tone::Problem,
                title: "This Display firmware file can't be installed over USB".into(),
                detail: format!(
                    "{} has no USB-install parts, which a first install needs. It can still update displays that \
                     already trust its maker. Ask the maker for a file made for USB installs.",
                    loaded.title()
                ),
                next: Next::None,
            });
            return;
        }
        let e = &mut self.enrol;
        e.open = true;
        e.route = Route::Install;
        e.loaded = Some(loaded);
        // It was for the package before.
        e.maker.clear();
        e.stage = EnrolStage::Form;
        self.section = super::Section::Displays;
    }

    /// Goes to choosing another package. The one chosen stays until then.
    pub fn choose_again(&mut self) {
        if self.enrol.stage == EnrolStage::Form && self.installs() {
            self.clear_said();
            self.enrol.stage = EnrolStage::Choose;
        }
    }

    /// Whether to ask for a name for the maker of the package chosen: only for a key nothing names yet,
    /// and an older hub can't keep names for keys. Whatever is typed counts only while this holds.
    pub fn asks_maker(&self) -> bool {
        self.hub_has_firmware()
            && self
                .install_signer()
                .is_some_and(|s| s.kind == SignerKind::Unknown)
    }

    /// The signer of the package chosen for installing.
    pub fn install_signer(&self) -> Option<Signer> {
        Some(self.enrol.loaded.as_ref()?.signer(self.signer_labels()))
    }

    pub fn install_progress(&self) -> Progress {
        self.enrol.progress.get()
    }

    /// "Erase and install" on a port: checks the details, then asks, showing the fingerprint again.
    pub fn ask_install(&mut self, port: &str) -> Option<Op> {
        let port = self.listed_port(port);
        let loaded = self.enrol.loaded.clone()?;
        if port.is_empty() || self.port_taken(&port) {
            return None;
        }
        if let Err(e) = self.install_details() {
            return self.refuse(super::Refusal::Field(e));
        }
        if self.hub_away() {
            return self.problem(guidance::install_needs_hub());
        }
        self.note_board_on(&port);
        if self.board_changed() {
            self.back_to_find();
            return None;
        }
        let signer = loaded.signer(self.signer_labels());
        let m = &loaded.checked.manifest;
        let who = match signer.kind {
            SignerKind::Official => format!(
                "It is signed by {} (key fingerprint, a short code that identifies the key: {}).",
                signer.name(),
                signer.fingerprint
            ),
            SignerKind::Labelled(ref l) => format!(
                "It is signed by the key the hub calls \"{l}\", key fingerprint (a short code that identifies the \
                 key) {}. The hub keeps that name, so it is only as trustworthy as the hub: check the fingerprint \
                 against the one the maker publishes.",
                signer.fingerprint
            ),
            SignerKind::Unknown => format!(
                "It is signed by a maker this app doesn't know. Its key fingerprint (a short code that identifies \
                 the key) is {}. Compare it with the fingerprint the maker publishes, such as on their website or \
                 release page, and go on only if they match.",
                signer.fingerprint
            ),
        };
        let keys: Vec<String> = loaded
            .trusted_keys(self.signer_labels())
            .iter()
            .map(|k| {
                // Its maker and fingerprint are above.
                if k.key_id == signer.key_id {
                    "the key that signed this Display firmware file".into()
                } else {
                    signer_phrase(k)
                }
            })
            .collect();
        let trusts = match keys.as_slice() {
            [one] => format!("Afterwards it accepts updates only if they are signed by {one}."),
            _ => format!(
                "Afterwards it accepts updates only if they are signed by one of these {} keys: {}.",
                keys.len(),
                keys.join("; ")
            ),
        };
        let mut facts = vec![
            ("Device type".to_string(), m.device_type.clone()),
            ("Version".to_string(), m.firmware_version.clone()),
        ];
        facts.push((
            if m.hardware_revisions.len() == 1 {
                "Hardware".to_string()
            } else {
                "Hardware (any of)".to_string()
            },
            m.hardware_revisions.join(", "),
        ));
        let place = self.place_to_take(&port);
        let takes = place.as_ref().map_or(String::new(), |p| {
            // For a board known to be that display there is no "if", and the install checks it again.
            let words = match self.is_the_one(&port) {
                true => p.kept_words(),
                false => p.words(&format!("the display on {port}")),
            };
            format!("\n\n{words}")
        });
        self.enrol.asked_place = place;
        self.clear_said();
        self.confirm = Some(Confirm::Install {
            port: port.clone(),
            title: format!("Erase the display on {port} and install this Display firmware?"),
            detail: format!(
                "{who}\n\nEverything on the display is erased: its hub details, Wi-Fi settings and trusted firmware \
                 keys. {trusts}{takes}"
            ),
            wrong_hardware: self.wrong_hardware(),
            says: PackageSays {
                facts,
                note: m.summary.clone(),
            },
        });
        None
    }

    /// Whether the hub is known not to answer. An install then would leave a display with nothing to show.
    fn hub_away(&self) -> bool {
        self.online == Some(false)
    }

    /// The display's name, its Wi-Fi details and any maker's name, checked.
    #[allow(clippy::type_complexity)]
    fn install_details(&self) -> Result<(String, Wifi, Option<String>), FormError> {
        let wrong = |at, words: &str| FormError::new(Some(at), words);
        let (name, wifi) = self.typed_details()?;
        let typed = if self.asks_maker() {
            self.enrol.maker.trimmed()
        } else {
            ""
        };
        let maker = if typed.is_empty() {
            None
        } else {
            let m = clean_title(typed).ok_or_else(|| {
                wrong(
                    FieldId::InstallMaker,
                    "Names are 1 to 48 characters of plain text. You can leave it empty.",
                )
            })?;
            if firmware::reserved_label(&m) {
                return Err(wrong(FieldId::InstallMaker, &reserved_name()));
            }
            Some(m)
        };
        Ok((name, wifi, maker))
    }

    /// The confirmation was accepted: flash, then provision.
    pub(super) fn start_install(&mut self, port: String) -> Option<Op> {
        // What the question was about has to be there still.
        if self.board_changed() {
            self.back_to_find();
            return None;
        }
        if self.hub_away() {
            return self.problem(guidance::install_needs_hub());
        }
        let loaded = self.enrol.loaded.clone()?;
        let plan = Plan::of(&loaded.checked).ok()?;
        let (name, wifi, maker) = match self.install_details() {
            Ok(d) => d,
            Err(e) => return self.refuse(super::Refusal::Field(e)),
        };
        let signer = loaded.signer(self.signer_labels());
        // As it is called from here on, whatever was typed before the hub was to keep its name.
        self.enrol.name.set(&name);
        // A name is saved only for a key the app doesn't name itself, and only when it changes.
        let label = maker
            .filter(|_| signer.kind != SignerKind::Official)
            .filter(|m| signer.kind != SignerKind::Labelled(m.clone()))
            .map(|m| (signer.key_id.clone(), m));
        let progress = ProgressCell::default();
        let watch = Watch::on(&port);
        // Only what the question said, and only if that still holds.
        let asked = self.enrol.asked_place.take();
        let place = self
            .place_to_take(&port)
            .filter(|p| asked.is_some_and(|asked| asked.id == p.id));
        let job = InstallJob {
            port: port.clone(),
            listed: self.board_listed(&port),
            watch: watch.clone(),
            firmware: bundle_firmware(&loaded.checked),
            loaded,
            plan,
            name,
            hosts: self.bundle_hosts(),
            hub_port: self.bundle_port(),
            wifi: Some(wifi),
            label,
            progress: progress.clone(),
            replaces: place.as_ref().map(|p| p.id.clone()),
            guard: self.board_guard(),
        };
        let op = self.start_asked(
            Busy::Installing { port: port.clone() },
            Op::Install(Box::new(job)),
        )?;
        // Keys and setup details left from an earlier install are for that display, not this one.
        self.pending_firmware = None;
        // So is any name that may be on its way to join.
        self.note_outstanding();
        let known = self.displays().iter().map(|d| d.id.clone()).collect();
        let e = &mut self.enrol;
        e.place = place;
        e.beside = None;
        e.chip_code = None;
        e.bundle = None;
        e.progress = progress;
        e.watch = watch;
        e.stage = EnrolStage::Installing { port };
        // Together: a network's name with no password would be taken for an open network. They come back if
        // the hub turns out to have gone.
        e.wifi_kept = Some((e.ssid.clone(), e.password.clone()));
        e.ssid.clear();
        e.password.clear();
        e.known = known;
        self.enrol.began = self.hub_now(Instant::now());
        Some(op)
    }

    /// After an install: send the setup details, or say what to do next. `label` says what became
    /// of the owner's name for the maker's key; whichever way the install ended, the notice says if
    /// it wasn't saved. True if the refresh it brought couldn't read the firmware lists.
    #[must_use = "whether the firmware lists were unreadable, for tell_unreadable_lists"]
    pub(super) fn take_installed(
        &mut self,
        after: AfterFlash,
        refresh: Option<Refresh>,
        label: MakerName,
        now: Instant,
    ) -> bool {
        self.enrol.wifi_kept = None;
        let answered = refresh.is_some();
        let port = match &self.enrol.stage {
            EnrolStage::Installing { port } => port.clone(),
            _ => String::new(),
        };
        let labels = self.signer_labels().to_vec();
        let name = clean_title(self.enrol.name.trimmed()).unwrap_or_default();
        let pending = self.enrol.loaded.as_ref().map(|l| PendingKeys {
            name: name.clone(),
            firmware: bundle_firmware(&l.checked),
            port: port.clone(),
            keys: l.trusted_keys(&labels),
            include: true,
        });
        let title = self
            .enrol
            .loaded
            .as_ref()
            .map(|l| l.friendly_title(&labels))
            .unwrap_or_default();
        let maker = clean_title(self.enrol.maker.trimmed()).unwrap_or_default();
        let mut unsaved = self.maker_not_saved(&maker, label);
        if let Some(old) = &self.enrol.beside {
            unsaved.push_str(&format!(" {}", guidance::still_in_use(old, false)));
        }
        let unreadable = self.take_refresh_opt(refresh, now);
        self.enrol.called = Some(name.clone());
        // Set up again after no check-in, it may already have a card from before.
        if let Some(id) = self.enrol.display.clone().filter(|_| self.enrol.beside.is_none()) {
            let since = self.enrol.began;
            self.enrol.replaces = Some(Replaced { id, since });
        }
        self.erased(self.board_listed(&port).as_ref());
        // Anything more to do is on the port just installed on.
        self.enrol.watch.begin(super::Moment::of(now));
        self.installed_on(&port, now);
        self.clear_said();
        // The firmware is in, and its maker named.
        self.enrol.loaded = None;
        self.enrol.maker.clear();
        match after {
            AfterFlash::Sent(shown) => {
                let board = self.enrol.chip_code.take();
                self.details_on(board, true, now);
                self.wait_for_it(
                    Some(&port),
                    format!("Installed Display firmware and sent the setup details to {port}"),
                    Some(shown.device.clone()),
                    now,
                );
                let mut detail = format!(
                    "{} {} on {port} accepted its setup details and its maker's trusted firmware keys, as {name}. It \
                     should join Wi-Fi and check in within a minute or so.",
                    shown.device.device_type, shown.device.firmware_version
                );
                detail.push_str(&unsaved);
                self.notice = Some(Guidance::done(
                    format!("Installed {title} on the display on {port}"),
                    detail,
                ));
            }
            AfterFlash::Usb { error, mut bundle } => {
                // The firmware is in; only the setup details are missing. The wizard has them to
                // send again, and the keys wait to go with them to this port.
                bundle.firmware = None;
                self.enrol.bundle = Some(*bundle);
                self.enrol.details = self.next_number();
                self.enrol.stage = EnrolStage::Ready;
                self.enrol.tried = true;
                self.pending_firmware = pending;
                let why = match &error {
                    Some(e) => guidance::from_usb(e, self.keys_may_go(&port)),
                    None => guidance::port_changed(&port, guidance::Kept::Installed),
                };
                let (title, again) = match error.and_then(|e| self.doubt_details(&port, &e)) {
                    Some(words) => (
                        "The Display firmware is installed, but the display may not have received its setup details",
                        format!("{words} If it doesn't, send them to {port} again below"),
                    ),
                    None => (
                        "The Display firmware is installed, but the setup details weren't sent",
                        format!("Send them to {port} again below"),
                    ),
                };
                self.notice = Some(Guidance {
                    tone: Tone::Problem,
                    title: title.into(),
                    detail: format!("{}. {} {again}.{unsaved}", why.title, why.detail),
                    next: Next::None,
                });
                self.section = super::Section::Displays;
            }
            AfterFlash::Hub(e) => {
                // The refresh came after it.
                if !answered {
                    self.note_unreachable(&e, now);
                }
                // The details step makes the setup details instead, and sends the firmware's keys to this
                // port with them.
                self.pending_firmware = pending;
                self.enrol.stage = EnrolStage::Form;
                let why = crate::guidance::from_client(&e, crate::guidance::Doing::Other, &self.address());
                let says = Guidance {
                    tone: Tone::Problem,
                    title: "The Display firmware is installed, but the hub couldn't make setup details".into(),
                    detail: format!(
                        "{}. {} The name is kept, but the app doesn't keep your Wi-Fi details: type them again, then \
                         try again to send them to {port}.{unsaved}",
                        why.title, why.detail
                    ),
                    next: why.next.lasting(),
                };
                self.enrol.why = Some(says.clone());
                self.notice = Some(says);
                self.section = super::Section::Displays;
            }
        }
        unreadable
    }

    /// The sentence for a notice when the owner's name for the maker's key wasn't saved, with a
    /// space before it; empty if it was, or there was none.
    fn maker_not_saved(&self, maker: &str, label: MakerName) -> String {
        let later = "You can name the key under Settings, Advanced, in Trusted firmware keys";
        match label {
            MakerName::Done => String::new(),
            MakerName::Failed(e) => {
                let why = crate::guidance::from_client(&e, crate::guidance::Doing::Naming, &self.address());
                format!(
                    " The name \"{maker}\" for the maker's key wasn't saved on the hub ({}: {}). {later}.",
                    why.title.to_lowercase(),
                    why.detail.trim_end_matches('.')
                )
            }
            MakerName::Unreachable => format!(
                " The name \"{maker}\" for the maker's key wasn't saved either, as the hub couldn't be reached. \
                 {later}, once the hub answers."
            ),
        }
    }

    /// An install that stopped: back to its details, the package kept, or to finding the display if what was
    /// on its port had changed.
    pub(super) fn install_failed(&mut self, f: &super::Failure, now: Instant) {
        self.port_used(now);
        self.enrol.known.clear();
        let wifi = self.enrol.wifi_kept.take();
        if matches!(self.enrol.stage, EnrolStage::Installing { .. }) {
            use firmware::InstallError::{PortChanged, WrongBoard};
            let wrong_board = matches!(f, super::Failure::Install(WrongBoard { .. }));
            if let super::Failure::Install(e @ WrongBoard { .. }) = f {
                self.stopped_by(e);
            }
            // It never got as far as the display, or only as far as finding that it is another.
            if let (Some((ssid, password)), true) =
                (wifi, wrong_board || !matches!(f, super::Failure::Install(_)))
            {
                (self.enrol.ssid, self.enrol.password) = (ssid, password);
            }
            self.enrol.stage = EnrolStage::Form;
            if wrong_board {
                // Its port stays chosen, to check again once the right one is on it.
                let port = self.enrol.port.clone();
                self.back_to_find();
                self.enrol.port = port;
            } else if matches!(f, super::Failure::Install(PortChanged)) {
                self.back_to_find();
            }
        }
    }

    /// Setup details for `port`, with the keys waiting from an install if they may go there and the owner
    /// hasn't left them out.
    pub(super) fn bundle_with_pending(&self, mut b: Bundle, port: &str) -> Bundle {
        if b.firmware.is_none() {
            b.firmware = self
                .pending_firmware
                .as_ref()
                .filter(|p| p.include && self.keys_may_go(port))
                .map(|p| p.firmware.clone());
        }
        b
    }

    /// After setup details sent to `port` failed like this: what to look for, if they may have reached a
    /// display. Once they may have, a later refusal doesn't settle it: another board may be on that port by
    /// then.
    pub(super) fn doubt_details(&mut self, port: &str, e: &UsbError) -> Option<String> {
        if may_have_arrived(e) {
            let board = match self.keys_may_go(port) {
                true => self.enrol.chip_code.clone(),
                false => self.board_by_itself(port),
            };
            self.details_on(board, false, Instant::now());
            self.details_out(Some(port));
        }
        let installed = self.installed_port().filter(|p| super::same_port(p, port));
        self.names_sent(installed).map(|n| guidance::look_for(&n))
    }

    /// What to look for once setup details may have reached a display: the one just installed on, or else
    /// whichever it was.
    pub(super) fn look_for_sent(&self) -> Option<String> {
        let installed = self.installed_port().and_then(|p| self.names_sent(Some(p)));
        let names = installed.or_else(|| self.names_sent(None));
        names.map(|n| guidance::look_for(&n))
    }

    /// The port of the display just installed on, while its keys wait.
    fn installed_port(&self) -> Option<&str> {
        self.pending_firmware.as_ref().map(|p| p.port.as_str())
    }

    /// Whether the display just installed on may have setup details though no answer said so.
    pub(super) fn installed_in_doubt(&self) -> bool {
        self.installed_port()
            .is_some_and(|p| self.names_sent(Some(p)).is_some())
    }

    /// The one-time codes that may have reached it.
    pub(super) fn codes_in_doubt(&self) -> Vec<u32> {
        self.installed_port().map_or(Vec::new(), |p| self.codes_sent(p))
    }

    /// Keys waiting from an install, for the Add a display form to show.
    pub fn pending_keys(&self) -> Option<&PendingKeys> {
        self.pending_firmware.as_ref()
    }

    /// Leaves the waiting keys out of the next setup details, or puts them back.
    pub fn include_pending_keys(&mut self, include: bool) {
        if let Some(p) = self.pending_firmware.as_mut() {
            p.include = include;
        }
    }

    pub(super) fn uploaded(&mut self, p: &FirmwarePackageView, new: bool, gone: Option<String>) {
        let signer = self.signer(&p.signer_key_id);
        let title = title_in_sentence(&signer, &p.device_type, &p.firmware_version);
        let mut detail = format!(
            "Signed by {}. {}",
            signer_phrase(&signer),
            if p.usb_install {
                "It can update displays that trust this key, and do a first install over USB."
            } else {
                "It can update displays that trust this key."
            }
        );
        detail.push(' ');
        detail.push_str(guidance::INSTALLS_NOTHING);
        if let Some(gone) = gone {
            detail.push_str(&format!(" To make room, the hub removed {gone}."));
        }
        self.notice = Some(Guidance::done(
            if new {
                format!("Added {title} to the hub")
            } else {
                format!("The hub already had {title}")
            },
            detail,
        ));
    }
}

/// A name the app keeps for its own official keys.
fn reserved_name() -> String {
    format!(
        "That name is kept for official Display firmware. \"{}\" is what the app calls keys built into it, so a key \
         you name can't use it or anything like it. Name the key after its maker instead.",
        firmware::OFFICIAL_NAME
    )
}

fn not_understood() -> Guidance {
    Guidance {
        tone: Tone::Problem,
        title: "The hub's answer wasn't understood".into(),
        detail: "Update the Hub software and this app to the same release.".into(),
        next: Next::None,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::{connected, page, ts};
    use super::*;
    use crate::firmware::tests::usb_package;
    use crate::firmware::UnderWay;
    use crate::firmware::{BoardError, InstallError, Step};
    use crate::model::{Failure, Outcome, PortNews, Section, SettingsTab};
    use hub_core::api::{DisplayFirmware as HubFirmware, DisplayView, FirmwareOfferView};
    use hub_core::model::Source;
    use hub_protocol::device::DeviceInfo;
    use hub_protocol::firmware::FirmwareInfo;

    pub(in crate::model) fn package(id: &str, version: &str, signer: &str) -> FirmwarePackageView {
        FirmwarePackageView {
            package_id: id.repeat(64),
            device_type: "desk".into(),
            hardware_revisions: vec!["rev-a".into()],
            firmware_version: version.into(),
            security_counter: 1,
            summary: Some(format!("Release {version}.")),
            signer_key_id: signer.repeat(64),
            signer_fingerprint: firmware::fingerprint(&signer.repeat(64)),
            signer_label: None,
            size: 1_500_000,
            update_size: 1_400_000,
            image_size: 1_395_000,
            usb_install: true,
            key_set: None,
            damaged: false,
            uploaded_at: ts("2026-11-10T19:00:00Z"),
            uploaded_by_role: "admin".into(),
            uploaded_by: "a".into(),
            uploaded_by_label: None,
            offered_to: vec![],
            evicted: None,
        }
    }

    fn display(id: &str, keys: Vec<&str>, version: &str, available: Option<&str>) -> DisplayView {
        DisplayView {
            id: id.into(),
            name: id.to_uppercase(),
            enrolled_at: ts("2026-11-10T19:00:00Z"),
            last_seen_at: None,
            device: Some(DeviceInfo {
                device_type: "desk".into(),
                firmware_version: version.into(),
                hardware_revision: "rev-a".into(),
                protocol_version: 1,
                firmware: Some(FirmwareInfo {
                    key_ids: keys.iter().map(|k| k.repeat(64)).collect(),
                    security_floor: 1,
                    slot_bytes: 1 << 21,
                    attempts_left: None,
                }),
            }),
            pages: Some(vec![]),
            firmware: Some(HubFirmware {
                reported: None,
                offer: None,
                available_package_id: available.map(|a| a.repeat(64)),
                auto_update: false,
            }),
        }
    }

    /// A connected model whose hub holds 1.1.0, 1.2.0 and 1.3.0-beta.1, all signed by key `k`, and
    /// one display running 1.2.0 that trusts `k`, with 1.3.0-beta.1 available.
    pub(in crate::model) fn with_firmware() -> (Model, Instant) {
        let (mut m, now) = connected(vec![]);
        let r = m.last.as_mut().unwrap();
        r.displays = vec![display("d", vec!["k"], "1.2.0", Some("c"))];
        r.displays[0].last_seen_at = Some(ts("2026-11-10T19:59:00Z"));
        r.firmware = Some(Shelf {
            packages: vec![
                package("a", "1.1.0", "k"),
                package("b", "1.2.0", "k"),
                package("c", "1.3.0-beta.1", "k"),
            ],
            signers: vec![SignerView {
                key_id: "k".repeat(64),
                fingerprint: firmware::fingerprint(&"k".repeat(64)),
                label: "Kea Displays".into(),
                updated_at: ts("2026-11-10T19:00:00Z"),
            }],
            publishers: vec![],
        });
        (m, now)
    }

    #[test]
    fn packages_are_listed_newest_first() {
        let (m, _) = with_firmware();
        let rows = m.package_rows();
        let versions: Vec<&str> = rows.iter().map(|r| r.version.as_str()).collect();
        assert_eq!(versions, ["1.3.0-beta.1", "1.2.0", "1.1.0"]);
        assert_eq!(rows[0].signer.name(), "Kea Displays");
        let keys = m.key_rows();
        assert_eq!(keys.len(), 1);
        assert_eq!(
            (keys[0].packages, keys[0].trusted_by.as_slice()),
            (3, ["D".to_string()].as_slice())
        );
    }

    /// The offer a display's hub holds, as it says it.
    fn offered(version: &str, state: &str) -> FirmwareOfferView {
        FirmwareOfferView {
            offer_id: "o".into(),
            package_id: "b".repeat(64),
            firmware_version: version.into(),
            state: state.into(),
            reason: None,
            reported_version: None,
            made_at: ts("2026-11-10T19:50:00Z"),
            expires_at: ts("2026-11-11T19:50:00Z"),
            updated_at: ts("2026-11-10T19:55:00Z"),
            ended_at: (state == "installed").then(|| ts("2026-11-10T19:58:00Z")),
            sent_at: None,
        }
    }

    fn give_offer(m: &mut Model, offer: FirmwareOfferView) {
        let d = &mut m.last.as_mut().unwrap().displays[0];
        d.firmware.as_mut().unwrap().offer = Some(offer);
    }

    #[test]
    fn an_update_waits_for_someone_until_it_is_started() {
        let (mut m, now) = with_firmware();
        assert_eq!(m.updates_waiting(now), 1);
        assert!(!m.up_to_date("d", now));
        for state in ["offered", "downloading"] {
            give_offer(&mut m, offered("1.3.0-beta.1", state));
            assert_eq!(m.updates_waiting(now), 0, "{state}");
            assert_eq!(m.updates_under_way(now), 1, "{state}");
            assert!(!m.up_to_date("d", now), "{state}");
        }
        give_offer(&mut m, offered("1.3.0-beta.1", "failed"));
        assert_eq!(m.updates_waiting(now), 1, "it can be started again");
    }

    #[test]
    fn up_to_date_is_said_only_when_the_hub_has_the_version_to_compare() {
        let (mut m, now) = with_firmware();
        let packages = |m: &mut Model, keep: &[&str]| {
            let shelf = m.last.as_mut().unwrap().firmware.as_mut().unwrap();
            shelf
                .packages
                .retain(|p| keep.contains(&p.firmware_version.as_str()));
        };
        packages(&mut m, &["1.1.0", "1.2.0"]);
        assert!(m.up_to_date("d", now));
        assert_eq!(m.updates_waiting(now), 0);
        packages(&mut m, &["1.1.0"]);
        assert!(!m.up_to_date("d", now), "only something older is known");
        m.last.as_mut().unwrap().displays[0].device = None;
        assert!(!m.up_to_date("d", now), "it hasn't said what it runs");
        assert!(!m.up_to_date("gone", now));
    }

    #[test]
    fn updated_over_wifi_needs_the_offer_and_the_display_to_agree() {
        let (mut m, now) = with_firmware();
        let when = |m: &Model| m.display_firmware("d", now).unwrap().updated_over_wifi();
        assert_eq!(when(&m), None, "never offered anything");
        give_offer(&mut m, offered("1.2.0", "installed"));
        assert_eq!(when(&m), Some(ts("2026-11-10T19:58:00Z")));
        give_offer(&mut m, offered("1.1.0", "installed"));
        assert_eq!(when(&m), None, "something else was installed since, over USB");
        give_offer(&mut m, offered("1.2.0", "expired"));
        assert_eq!(when(&m), None);
    }

    #[test]
    fn a_damaged_package_is_listed_but_never_the_update_or_an_install_over_usb() {
        let (mut m, _) = with_firmware();
        // The hub couldn't read 1.3.0-beta.1, the update the display would otherwise be shown.
        m.last.as_mut().unwrap().firmware.as_mut().unwrap().packages[2].damaged = true;
        let rows = m.package_rows();
        assert_eq!(rows.len(), 3);
        let damaged = rows.iter().find(|r| r.version == "1.3.0-beta.1").unwrap();
        assert!(damaged.damaged && damaged.usb_install && !damaged.for_usb_install());
        assert!(rows
            .iter()
            .filter(|r| !r.damaged)
            .all(PackageRow::for_usb_install));
        let f = firmware::display_firmware(
            &m.displays()[0],
            Some(m.firmware_packages()),
            &[],
            firmware::CheckingIn::Silent,
        );
        assert!(f.available.is_none());
        let others: Vec<&str> = f.others.iter().map(|o| o.version.as_str()).collect();
        assert_eq!(others, ["1.1.0"]);
    }

    #[test]
    fn update_names_version_signer_and_summary_and_asks_twice_for_a_pre_release() {
        let (mut m, now) = with_firmware();
        let fw = m.display_firmware("d", now).unwrap();
        let up = fw.available.clone().unwrap();
        assert_eq!(up.version, "1.3.0-beta.1");
        m.ask_update("d", &up.package_id, now);
        let (title, detail, action) = m.confirm.as_ref().unwrap().question();
        assert_eq!(title, "Update D to Display firmware 1.3.0-beta.1?");
        assert_eq!(
            detail,
            "The update starts at D's next check-in, within 5 minutes."
        );
        let Some(Confirm::Update { fallback, signed, .. }) = &m.confirm else {
            panic!("the update question")
        };
        // Whatever goes wrong with it: a trial that can't reach the hub goes back too.
        assert_eq!(
            fallback,
            "If the update doesn't work, D goes back to 1.2.0 by itself."
        );
        let signed = signed.as_deref().unwrap();
        assert!(
            signed.contains("signed by the key the hub calls \"Kea Displays\" (key fingerprint kkkk-"),
            "{signed}"
        );
        assert!(!signed.contains("Release 1.3.0-beta.1."), "{signed}");
        assert_eq!(
            m.confirm
                .as_ref()
                .unwrap()
                .package_says()
                .unwrap()
                .note
                .as_deref(),
            Some("Release 1.3.0-beta.1.")
        );
        assert_eq!(action, "Update display");
        // First yes: the second question, saying why. Nothing is sent yet.
        assert!(m.confirm_yes().is_none());
        let (title, detail, action) = m.confirm.as_ref().unwrap().question();
        assert_eq!(title, "1.3.0-beta.1 is a pre-release");
        assert!(detail.contains("test version"));
        assert_eq!(action, "Install anyway");
        match m.confirm_yes() {
            Some(Op::OfferFirmware { display, package }) => {
                assert_eq!((display.as_str(), package), ("d", "c".repeat(64)))
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_question_says_who_signed_it_with_a_warning_only_when_it_isnt_official() {
        let (mut m, now) = with_firmware();
        let signed = |m: &mut Model| {
            m.ask_update("d", &"a".repeat(64), now);
            match m.confirm.take() {
                Some(c @ Confirm::Update { .. }) => {
                    let detail = c.question().1;
                    let Confirm::Update { signed, .. } = c else {
                        unreachable!()
                    };
                    (signed, detail)
                }
                other => panic!("{other:?}"),
            }
        };
        let (warning, detail) = signed(&mut m);
        let warning = warning.unwrap();
        assert!(
            warning.contains("isn't official Display firmware")
                && warning.ends_with("Go on only if you trust where it came from."),
            "{warning}"
        );
        assert!(!detail.contains("official"), "{detail}");
        let shelf = m.last.as_mut().unwrap().firmware.as_mut().unwrap();
        for p in &mut shelf.packages {
            p.signer_key_id = firmware::OFFICIAL_KEYS[0].into();
            p.signer_label = None;
        }
        let device = m.last.as_mut().unwrap().displays[0].device.as_mut().unwrap();
        device.firmware.as_mut().unwrap().key_ids = vec![firmware::OFFICIAL_KEYS[0].into()];
        let (warning, detail) = signed(&mut m);
        assert_eq!(warning, None);
        assert!(
            detail.ends_with("It's official Display firmware, signed with the project's own key."),
            "{detail}"
        );
    }

    #[test]
    fn going_back_to_an_older_version_says_why_and_a_newer_full_release_asks_once() {
        let (mut m, now) = with_firmware();
        m.ask_update("d", &"a".repeat(64), now);
        assert_eq!(m.confirm.as_ref().unwrap().question().0, "Go back to 1.1.0 on D?");
        assert!(m.confirm_yes().is_none());
        let (title, detail, _) = m.confirm.as_ref().unwrap().question();
        assert_eq!(title, "1.1.0 is an older version");
        assert!(detail.contains("older than 1.2.0"), "{detail}");
        m.confirm_no();

        // A newer full release: one question, then the offer.
        m.last
            .as_mut()
            .unwrap()
            .firmware
            .as_mut()
            .unwrap()
            .packages
            .push(package("e", "1.4.0", "k"));
        m.last.as_mut().unwrap().displays[0]
            .firmware
            .as_mut()
            .unwrap()
            .available_package_id = Some("e".repeat(64));
        m.ask_update("d", &"e".repeat(64), now);
        assert!(matches!(m.confirm_yes(), Some(Op::OfferFirmware { .. })));
        assert!(matches!(m.busy, Some(Busy::Offering { ref done }) if done.contains("Offered 1.4.0 to D")));
    }

    fn offer(state: &str, reason: Option<&str>) -> FirmwareOfferView {
        FirmwareOfferView {
            offer_id: "0".repeat(32),
            package_id: "c".repeat(64),
            firmware_version: "1.3.0-beta.1".into(),
            state: state.into(),
            reason: reason.map(Into::into),
            reported_version: Some("1.2.0".into()),
            made_at: ts("2026-11-10T19:59:00Z"),
            expires_at: ts("2026-11-11T19:59:00Z"),
            updated_at: ts("2026-11-10T19:59:30Z"),
            ended_at: None,
            sent_at: None,
        }
    }

    #[test]
    fn an_open_offer_can_be_cancelled_and_the_app_checks_more_often() {
        let (mut m, now) = with_firmware();
        m.last.as_mut().unwrap().displays[0]
            .firmware
            .as_mut()
            .unwrap()
            .offer = Some(offer("offered", None));
        let fw = m.display_firmware("d", now).unwrap();
        assert_eq!(fw.offer.as_ref().unwrap().1, Phase::Waiting);
        assert!(m.watching_offers());
        // Due after 15 seconds, not 30.
        assert!(m.refresh_due(now + std::time::Duration::from_secs(10)).is_none());
        let op = m.refresh_due(now + std::time::Duration::from_secs(16));
        assert!(matches!(op, Some(Op::Refresh { .. })));
        m.busy = None;
        assert!(matches!(m.cancel_offer("d"), Some(Op::CancelOffer { display }) if display == "d"));
    }

    #[test]
    fn every_offer_phase_has_plain_words() {
        let o = offer("rolled_back", None);
        let (title, detail) =
            crate::guidance::offer_words(&Phase::RolledBack, &o, Some("1.2.0"), Some("5 minutes"), None);
        assert_eq!(title, "Update didn't work. This display went back to 1.2.0");
        assert_eq!(
            detail,
            "Its pages and settings were kept. That happens when new Display firmware (1.3.0-beta.1) doesn't start \
             properly or can't reach the hub. To try again, add its Display firmware file to the hub again. Or leave it: it is working on 1.2.0."
        );
        let words = |p: Phase| crate::guidance::offer_words(&p, &o, Some("1.2.0"), Some("5 minutes"), None);
        assert_eq!(
            words(Phase::Waiting).0,
            "Waiting for its next check-in, within 5 minutes"
        );
        let minutes = format!("longer than {} minutes", firmware::LONG_UPDATE_MINUTES);
        assert!(words(Phase::Downloading).1.contains(&minutes));
        // For a display that isn't checking in, no time is given.
        let (title, _) = crate::guidance::offer_words(&Phase::Waiting, &o, Some("1.2.0"), None, None);
        assert_eq!(title, "Waiting for its next check-in");
        assert_eq!(
            words(Phase::Downloading).0,
            "Downloading and installing Display firmware 1.3.0-beta.1"
        );
        assert_eq!(words(Phase::Installed).0, "Updated to 1.3.0-beta.1");
        // While the hub can't be reached, each is only the last thing it said.
        for (phase, paused) in [
            (Phase::Waiting, false),
            (Phase::Waiting, true),
            (Phase::Downloading, false),
        ] {
            let title = crate::guidance::last_known(&phase, &o, paused);
            assert!(title.ends_with("when the hub last answered"), "{title}");
        }
        // It may have been waiting or part way: the hub doesn't say which.
        let expired = words(Phase::Expired).1;
        assert!(
            expired.starts_with("It wasn't finished within 24 hours"),
            "{expired}"
        );
        // Nor whether the display had started on one that was called off.
        let cancelled = words(Phase::Cancelled("by_admin".into())).1;
        assert!(cancelled.contains("may still finish"), "{cancelled}");
        assert!(words(Phase::Cancelled("package_deleted".into()))
            .1
            .contains("removed from the hub"));
        assert!(words(Phase::Unknown("exploded".into())).1.contains("exploded"));
        let mut seen = std::collections::HashSet::new();
        for r in hub_protocol::firmware::ReportReason::ALL {
            let p = if r.is_refusal() {
                Phase::Refused(r)
            } else {
                Phase::Failed(r)
            };
            let (t, d) = words(p);
            assert!(!t.is_empty() && d.ends_with("It still runs 1.2.0."), "{r:?}: {d}");
            assert!(!d.contains("doesn't know"), "{r:?} has its own sentence");
            assert!(seen.insert(d), "{r:?} has a sentence of its own");
        }
    }

    #[test]
    fn a_display_without_keys_points_to_install_firmware() {
        let (mut m, now) = with_firmware();
        m.last.as_mut().unwrap().displays = vec![display("d", vec![], "1.0.0", None)];
        let fw = m.display_firmware("d", now).unwrap();
        assert_eq!(fw.trust, firmware::Trust::NoKeys);
        assert!(fw.available.is_none() && fw.others.is_empty());
        m.section = Section::Settings;
        m.open_install();
        assert_eq!(m.section, Section::Displays);
        assert!(m.enrol.open);
    }

    #[test]
    fn naming_a_key_and_inviting_a_publisher() {
        let (mut m, _) = with_firmware();
        let key = "k".repeat(64);
        m.begin_label(&key);
        assert_eq!(m.fw.label_edit.as_ref().unwrap().field.text, "Kea Displays");
        m.fw.label_edit.as_mut().unwrap().field.set("  ");
        match m.save_label() {
            Some(Op::SetSignerLabel { key_id, label: None }) => assert_eq!(key_id, key),
            other => panic!("{other:?}"),
        }
        m.finish(Ok(Outcome::Refreshed(None)), Instant::now());
        assert!(m.fw.label_edit.is_none(), "closed once the hub has it");

        assert!(m.create_publisher().is_none(), "a publisher needs a name");
        m.fw.publisher_label.set("Kea build PC");
        assert!(matches!(m.create_publisher(), Some(Op::NewPublisher { label }) if label == "Kea build PC"));
        let invite = PublisherInvite {
            secret: "AAAAAAAAAAAAAAAAAAAAAA".into(),
            expires_at: ts("2026-11-10T20:10:00Z"),
            identity: m.last.as_ref().unwrap().status.identity.clone(),
        };
        m.finish(
            Ok(Outcome::PublisherInvite {
                invite,
                refresh: None,
            }),
            Instant::now(),
        );
        let s = m.fw.publisher_string.as_ref().unwrap();
        let p = hub_protocol::pairing::PairingString::decode(s).unwrap();
        assert_eq!((p.host.as_str(), p.port), ("192.168.1.20", 8443));
        assert!(m.fw.publisher_label.text.is_empty());
    }

    #[test]
    fn removing_a_package_on_offer_says_its_update_is_cancelled() {
        let (mut m, _) = with_firmware();
        m.last.as_mut().unwrap().firmware.as_mut().unwrap().packages[2].offered_to = vec!["d".into()];
        m.ask_remove_package(&"c".repeat(64));
        let (title, detail, _) = m.confirm.as_ref().unwrap().question();
        assert_eq!(title, "Remove \"desk\" 1.3.0-beta.1?");
        assert!(detail.contains("update to it on D"), "{detail}");
        assert!(detail.contains("is for \"rev-a\""), "{detail}");
        assert_eq!(m.package_rows()[0].hardware_revisions, ["rev-a"]);
        assert!(matches!(m.confirm_yes(), Some(Op::RemoveFirmware { .. })));
    }

    #[test]
    fn a_name_claiming_to_be_official_is_refused_before_anything_is_sent() {
        let (mut m, _) = with_firmware();
        (m.section, m.settings_tab) = (Section::Settings, SettingsTab::Advanced);
        m.begin_label(&"k".repeat(64));
        for bad in [
            "Official Display Hub firmware",
            "official display firmware",
            "Key for official Display firmware",
            "official-display hub",
            "The OFFICIAL Display-Hub build",
        ] {
            m.fw.label_edit.as_mut().unwrap().field.set(bad);
            assert!(m.save_label().is_none(), "{bad}");
            let words = &m.form_error().unwrap().words;
            assert!(words.starts_with("That name is kept for official Display firmware"));
        }
        m.fw.label_edit.as_mut().unwrap().field.set("Kea Displays");
        assert!(matches!(m.save_label(), Some(Op::SetSignerLabel { .. })));
        assert!(
            matches!(m.busy, Some(Busy::Naming { ref done }) if done.contains("The hub now calls the key"))
        );
        // The hub refuses one too, and its reason is shown.
        let refused = ClientError::Status {
            status: 400,
            body: Some(hub_protocol::ErrorBody::new(
                hub_protocol::ErrorCode::BadRequest,
                "That name is kept for firmware whose key is built into the app.",
            )),
        };
        m.finish(Err(Failure::Client(refused)), Instant::now());
        let words = &m.form_error().unwrap().words;
        assert!(words.starts_with("The hub won't use that name"));
        assert!(words.contains("built into the app"));

        // And as the maker's name typed during Install firmware.
        let (mut m, _) = with_firmware();
        ready_to_install(&mut m, false);
        m.enrol.ssid.set("Home");
        m.enrol.maker.set("Official Display Hub Firmware!");
        assert!(m.ask_install("COM5").is_none());
        assert!(m.confirm.is_none());
        let wrong = m.form_error().unwrap();
        assert!(wrong
            .words
            .starts_with("That name is kept for official Display firmware"));
        assert_eq!(wrong.at, Some(FieldId::InstallMaker));
    }

    #[test]
    fn a_display_pausing_its_updates_says_so_and_the_update_waits() {
        let (mut m, now) = with_firmware();
        let d = &mut m.last.as_mut().unwrap().displays[0];
        d.device
            .as_mut()
            .unwrap()
            .firmware
            .as_mut()
            .unwrap()
            .attempts_left = Some(0);
        let fw = m.display_firmware("d", now).unwrap();
        assert!(fw.paused);
        assert!(fw.available.is_some(), "the offer is never blocked");
        assert_eq!(
            crate::guidance::paused_words("D"),
            "D has tried 5 updates recently and is pausing to protect its memory. It will try again after \
             about 4 hours switched on. To update now, use Reinstall firmware over USB in its … menu."
        );
        m.ask_update("d", &"c".repeat(64), now);
        let (_, detail, _) = m.confirm.as_ref().unwrap().question();
        assert!(detail.contains("waits about 4 hours switched on"), "{detail}");
        m.confirm_yes();
        m.confirm_yes();
        let Some(Busy::Offering { done }) = &m.busy else {
            panic!("{:?}", m.busy)
        };
        assert!(
            done.contains("waits about 4 hours") && !done.contains("next check-in"),
            "{done}"
        );

        let d = &mut m.last.as_mut().unwrap().displays[0];
        d.device
            .as_mut()
            .unwrap()
            .firmware
            .as_mut()
            .unwrap()
            .attempts_left = Some(3);
        assert!(!m.display_firmware("d", now).unwrap().paused);
    }

    #[test]
    fn a_version_the_app_cant_read_asks_twice() {
        let (mut m, now) = with_firmware();
        m.last.as_mut().unwrap().displays[0]
            .device
            .as_mut()
            .unwrap()
            .firmware_version = "custom build".into();
        let fw = m.display_firmware("d", now).unwrap();
        assert!(fw.available.is_none(), "nothing is known to be newer");
        assert!(fw.others.iter().all(|o| o.unsure && o.asks_twice()));
        m.ask_update("d", &"b".repeat(64), now);
        assert_eq!(m.confirm.as_ref().unwrap().question().0, "Install 1.2.0 on D?");
        assert!(m.confirm_yes().is_none(), "a second question first");
        let (title, detail, _) = m.confirm.as_ref().unwrap().question();
        assert_eq!(title, "1.2.0 may be older than custom build");
        assert!(detail.contains("can't compare"), "{detail}");
    }

    #[test]
    fn an_upload_that_made_room_says_which_package_went() {
        let (mut m, now) = with_firmware();
        let mut p = package("e", "1.4.0", "k");
        p.evicted = Some(hub_core::api::EvictedPackage {
            package_id: "a".repeat(64),
            device_type: "desk".into(),
            firmware_version: "1.1.0".into(),
        });
        m.finish(
            Ok(Outcome::Uploaded {
                package: Box::new(p),
                new: true,
                refresh: None,
            }),
            now,
        );
        let n = m.notice.as_ref().unwrap();
        assert_eq!(n.title, "Added \"desk\" 1.4.0 to the hub");
        assert!(
            n.detail.contains("To make room, the hub removed \"desk\" 1.1.0 (signed by the key the hub calls \"Kea Displays\")."),
            "{}",
            n.detail
        );
        assert!(n.detail.contains("the key the hub calls \"Kea Displays\""));
    }

    #[test]
    fn firmware_lists_that_fail_to_load_keep_the_last_ones_and_say_so() {
        let (mut m, now) = with_firmware();
        let mut r = m.last.clone().unwrap();
        r.firmware = None;
        r.firmware_error = Some(std::sync::Arc::new(ClientError::Status {
            status: 500,
            body: None,
        }));
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(m.hub_has_firmware(), "not taken for an older hub");
        assert_eq!(m.firmware_packages().len(), 3, "the lists it had");
        assert_eq!(
            m.notice.as_ref().unwrap().title,
            "Couldn't read the Display firmware lists"
        );
        // From a fresh start there is nothing to keep, but it still isn't an older hub.
        let (mut m, now) = connected(vec![]);
        let mut r = m.last.clone().unwrap();
        r.firmware_error = Some(std::sync::Arc::new(ClientError::Timeout));
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(m.hub_has_firmware());
    }

    #[test]
    fn the_firmware_lists_notice_is_shown_once_a_spell_and_never_over_another() {
        let failing = |m: &Model| {
            let mut r = m.last.clone().unwrap();
            r.firmware = None;
            r.firmware_error = Some(std::sync::Arc::new(ClientError::Timeout));
            r
        };
        let title = |m: &Model| m.notice.as_ref().map(|n| n.title.clone());
        let lists = "Couldn't read the Display firmware lists".to_string();
        let (mut m, now) = with_firmware();
        let readable = m.last.clone().unwrap();
        // Another notice is showing: it stays, and the failure is told once it has been dismissed.
        m.notice = Some(Guidance::done("Saved", "Something else."));
        m.finish(Ok(Outcome::Refreshed(Some(failing(&m)))), now);
        assert_eq!(title(&m).as_deref(), Some("Saved"));
        m.notice = None;
        m.finish(Ok(Outcome::Refreshed(Some(failing(&m)))), now);
        assert_eq!(title(&m), Some(lists.clone()));
        // Dismissed: the next failing refreshes don't bring it back.
        m.notice = None;
        m.finish(Ok(Outcome::Refreshed(Some(failing(&m)))), now);
        m.finish(Ok(Outcome::Refreshed(Some(failing(&m)))), now);
        assert_eq!(title(&m), None);
        // Readable again, then failing again: told again.
        m.finish(Ok(Outcome::Refreshed(Some(readable))), now);
        assert!(!m.lists_told);
        m.finish(Ok(Outcome::Refreshed(Some(failing(&m)))), now);
        assert_eq!(title(&m), Some(lists));
    }

    #[test]
    fn the_firmware_lists_notice_waits_for_a_notice_the_same_answer_brings() {
        let failing = |m: &Model| {
            let mut r = m.last.clone().unwrap();
            r.firmware = None;
            r.firmware_error = Some(std::sync::Arc::new(ClientError::Timeout));
            r
        };
        let title = |m: &Model| m.notice.as_ref().map(|n| n.title.clone());
        let (mut m, now) = with_firmware();
        // A save whose refresh finds the lists unreadable: the save's own notice is what shows.
        m.busy = Some(Busy::Saving {
            done: "Removed Weather.".into(),
        });
        m.finish(Ok(Outcome::Refreshed(Some(failing(&m)))), now);
        assert_eq!(title(&m).as_deref(), Some("Removed Weather."));
        assert!(!m.lists_told, "not counted as told");
        // Once that has been dismissed, an answer that brings no refresh doesn't say it.
        m.notice = None;
        ready_to_install(&mut m, false);
        assert_eq!(title(&m), None);
        assert!(!m.lists_told);
        // The next refresh that still can't read them does.
        m.finish(Ok(Outcome::Refreshed(Some(failing(&m)))), now);
        assert_eq!(
            title(&m).as_deref(),
            Some("Couldn't read the Display firmware lists")
        );
        assert!(m.lists_told);
    }

    #[test]
    fn an_old_firmware_lists_failure_is_never_told_by_an_answer_without_a_refresh() {
        let (mut m, now) = with_firmware();
        let mut r = m.last.clone().unwrap();
        r.firmware = None;
        r.firmware_error = Some(std::sync::Arc::new(ClientError::Timeout));
        m.notice = Some(Guidance::done("Saved", "Something else."));
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(m.last.as_ref().unwrap().firmware_error.is_some());
        m.notice = None;
        // Loading a package file brings no refresh: the error left from before stays unsaid.
        let (loaded, _) = usb_package("esp32s3", false);
        m.finish(Ok(Outcome::PackageLoaded(Box::new(loaded))), now);
        assert!(m.notice.is_none(), "{:?}", m.notice);
        assert!(!m.lists_told);
    }

    #[test]
    fn pairing_again_tells_about_unreadable_firmware_lists_afresh() {
        let failing = |m: &Model| {
            let mut r = m.last.clone().unwrap();
            r.firmware = None;
            r.firmware_error = Some(std::sync::Arc::new(ClientError::Timeout));
            r
        };
        let title = |m: &Model| m.notice.as_ref().map(|n| n.title.clone());
        let (mut m, now) = with_firmware();
        m.finish(Ok(Outcome::Refreshed(Some(failing(&m)))), now);
        assert!(m.lists_told);
        m.notice = None;
        // Paired again while the lists still can't be read: the pairing's notice shows first, and
        // the failure is told again at the next refresh, not taken as already said.
        let hub = m.hub.clone().unwrap();
        let refresh = Some(failing(&m));
        m.finish(Ok(Outcome::Paired { hub, refresh }), now);
        assert_eq!(title(&m).as_deref(), Some("Connected"));
        assert!(!m.lists_told);
        m.notice = None;
        m.finish(Ok(Outcome::Refreshed(Some(failing(&m)))), now);
        assert_eq!(
            title(&m).as_deref(),
            Some("Couldn't read the Display firmware lists")
        );
    }

    #[test]
    fn a_refused_offer_or_upload_gets_a_title_that_says_what_it_was() {
        let conflict = |msg: &str| {
            Failure::Client(ClientError::Status {
                status: 409,
                body: Some(hub_protocol::ErrorBody::new(
                    hub_protocol::ErrorCode::Conflict,
                    msg,
                )),
            })
        };
        let (mut m, now) = with_firmware();
        m.ask_update("d", &"c".repeat(64), now);
        m.confirm_yes();
        assert!(matches!(m.confirm_yes(), Some(Op::OfferFirmware { .. })));
        m.finish(
            Err(conflict(
                "This firmware is 3145728 bytes, too big for the display's spare space of 2097152 bytes.",
            )),
            now,
        );
        let n = m.notice.as_ref().unwrap();
        assert_eq!(n.title, "The display would refuse this update");
        assert_eq!(
            n.detail,
            "This firmware is 3.0 MB, too big for the display's spare space of 2.0 MB."
        );

        assert!(m.upload_firmware("x.dhfw".into()).is_some());
        m.finish(
            Err(conflict(
                "The hub keeps at most 64 MiB of firmware from each publisher, and this package would take yours \
                 past that.",
            )),
            now,
        );
        let n = m.notice.as_ref().unwrap();
        assert_eq!(n.title, "The hub has no room for this Display firmware file");
        assert!(n.detail.contains("64 MiB"));

        assert!(m.upload_firmware("x.dhfw".into()).is_some());
        m.finish(
            Err(Failure::Client(ClientError::Status {
                status: 408,
                body: Some(hub_protocol::ErrorBody::new(
                    hub_protocol::ErrorCode::Unavailable,
                    "The upload sent nothing for 60 s, so the hub gave up on it. Try again.",
                )),
            })),
            now,
        );
        let n = m.notice.as_ref().unwrap();
        assert_eq!(n.title, "The upload stopped part way");
        assert!(n.detail.contains("sent nothing for 60 s"));
    }

    #[test]
    fn a_failed_write_points_to_the_button_the_card_shows() {
        let (mut m, now) = with_firmware();
        let mut o = offer("failed", Some("flash"));
        // The offer was for 1.1.0, which the card offers under the other versions.
        o.package_id = "a".repeat(64);
        o.firmware_version = "1.1.0".into();
        m.last.as_mut().unwrap().displays[0]
            .firmware
            .as_mut()
            .unwrap()
            .offer = Some(o.clone());
        let fw = m.display_firmware("d", now).unwrap();
        let retry = fw.retry(&o.package_id);
        assert_eq!(retry, Some(firmware::Retry::Install("1.1.0".into())));
        let (_, detail) = crate::guidance::offer_words(
            &fw.offer.as_ref().unwrap().1,
            &o,
            Some("1.2.0"),
            Some("5 minutes"),
            retry.as_ref(),
        );
        assert!(
            detail.contains("To try again, choose Install another version in its … menu, then 1.1.0."),
            "{detail}"
        );
        assert!(!detail.contains("Press Update"), "{detail}");
        // The headline's package says Update.
        assert_eq!(
            fw.retry(&"c".repeat(64)),
            Some(firmware::Retry::Update("1.3.0-beta.1".into()))
        );
        let retry = fw.retry(&"c".repeat(64));
        let (_, detail) =
            crate::guidance::offer_words(&Phase::Expired, &o, None, Some("5 minutes"), retry.as_ref());
        assert!(
            detail.contains("Press Update over Wi-Fi to try 1.3.0-beta.1 again."),
            "{detail}"
        );
        assert_eq!(fw.retry(&"z".repeat(64)), None);
    }

    fn ready_to_install(m: &mut Model, key_set: bool) {
        let (loaded, _) = usb_package("esp32s3", key_set);
        m.finish(Ok(Outcome::PackageLoaded(Box::new(loaded))), Instant::now());
        assert_eq!(m.enrol.stage, EnrolStage::Form);
    }

    #[test]
    fn the_official_firmware_that_came_with_the_app_needs_no_file() {
        // Without one, there is nothing to use or add.
        let (mut m, _) = connected(vec![]);
        assert!(m.bundled().is_none());
        assert!(!m.bundled_on_hub());
        assert!(m.upload_bundled().is_none());
        m.use_bundled();
        assert!(m.enrol.loaded.is_none());
        m.open_install();
        assert_eq!(m.enrol.stage, EnrolStage::Choose);
        m.use_bundled();
        assert_eq!(m.enrol.stage, EnrolStage::Choose, "there is none");

        let (loaded, _) = usb_package("esp32s3", true);
        let (m0, now) = with_firmware();
        let mut m = m0.with_bundled(Some(firmware::Bundled {
            loaded: loaded.clone(),
            board: firmware::OFFICIAL_BOARD,
        }));
        assert_eq!(m.bundled().map(|b| b.version()), Some("1.0.0"));

        // Straight to the details, with the very package that was checked.
        m.open_install();
        m.use_bundled();
        assert_eq!(m.enrol.stage, EnrolStage::Form);
        assert!(m.enrol.open);
        assert_eq!(
            m.enrol.loaded.as_ref().map(|l| l.checked.package_id),
            Some(loaded.checked.package_id)
        );
        // Closing the install keeps the package for next time.
        m.close_enrol();
        assert!(m.bundled().is_some());

        // While something else runs, adding it is refused and what was said stays up.
        m.notice = Some(Guidance::done("Saved", ""));
        m.busy = Some(Busy::Refreshing);
        assert!(m.upload_bundled().is_none());
        assert!(m.notice.is_some());
        m.busy = None;

        // Adding it to the hub sends the checked package, and then there is nothing left to add.
        assert!(!m.bundled_on_hub());
        match m.upload_bundled() {
            Some(Op::UploadLoaded { loaded: sent }) => assert_eq!(sent.bytes, loaded.bytes),
            other => panic!("{other:?}"),
        }
        assert!(m.notice.is_none(), "cleared once the upload starts");
        let mut on_hub = package("a", "1.0.0", "k");
        on_hub.package_id = loaded.checked.package_id.to_hex();
        let mut r = m.last.clone().unwrap();
        r.firmware.as_mut().unwrap().packages.push(on_hub.clone());
        m.finish(
            Ok(Outcome::Uploaded {
                package: Box::new(on_hub),
                new: true,
                refresh: Some(r),
            }),
            now,
        );
        assert!(m.bundled_on_hub(), "{:?}", m.notice);
        // A copy the hub can't read doesn't count: adding it again repairs it.
        m.last.as_mut().unwrap().firmware.as_mut().unwrap().packages[3].damaged = true;
        assert!(!m.bundled_on_hub());
    }

    #[test]
    fn a_package_without_usb_parts_cant_be_installed() {
        let (mut m, _) = connected(vec![]);
        m.open_install();
        let key = firmware_package::SigningKey::generate().unwrap().0;
        let built = firmware_package::build_and_sign(
            &key,
            &firmware_package::Release {
                device_type: "desk".into(),
                hardware_revisions: vec!["r".into()],
                firmware_version: "1.0.0".into(),
                ..Default::default()
            },
            &[1; 10],
        )
        .unwrap();
        let loaded = Loaded::check(built.bytes).unwrap();
        m.finish(Ok(Outcome::PackageLoaded(Box::new(loaded))), Instant::now());
        assert_eq!(m.enrol.stage, EnrolStage::Choose);
        assert_eq!(
            m.notice.as_ref().unwrap().title,
            "This Display firmware file can't be installed over USB"
        );
    }

    #[test]
    fn nothing_is_erased_while_the_hub_cant_be_reached() {
        let refused = |m: &Model| {
            let n = m.notice.clone().expect("why not");
            assert_eq!(n.title, "Can't reach the hub");
            assert!(n.detail.contains("Nothing was erased"), "{}", n.detail);
            assert!(m.confirm.is_none() && m.busy.is_none());
            assert_eq!(m.enrol.stage, EnrolStage::Form);
            assert_eq!(
                (m.enrol.ssid.trimmed(), m.enrol.password.text.as_str()),
                ("Home", "correct horse")
            );
        };
        let (mut m, now) = connected(vec![]);
        ready_to_install(&mut m, true);
        m.enrol.ssid.set("Home");
        m.enrol.password.set("correct horse");
        m.online = Some(false);
        assert!(m.ask_install("COM5").is_none());
        refused(&m);
        // It goes away while the question is open.
        m.online = Some(true);
        m.ask_install("COM5");
        assert!(m.confirm.is_some());
        m.online = Some(false);
        assert!(m.confirm_yes().is_none());
        refused(&m);
        // Once it answers, that is no longer said, and the install can go on.
        m.refresh().unwrap();
        let r = m.last.clone().unwrap();
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(m.notice.is_none());
        m.ask_install("COM5");
        assert!(matches!(m.confirm_yes(), Some(Op::Install(_))));
    }

    #[test]
    fn install_shows_the_fingerprint_and_asks_before_anything_is_written() {
        let (mut m, _) = connected(vec![]);
        m.last.as_mut().unwrap().firmware = Some(Shelf::default());
        ready_to_install(&mut m, true);
        let signer = m.install_signer().unwrap();
        assert_eq!(signer.kind, SignerKind::Unknown);
        // Wi-Fi is needed: the install erases it.
        assert!(m.ask_install("COM5").is_none());
        assert!(m.confirm.is_none());
        let words = &m.form_error().unwrap().words;
        assert!(words.starts_with("Enter the Wi-Fi network's name"));
        m.enrol.ssid.set("Home");
        m.enrol.password.set("correct horse");
        m.enrol.maker.set("Kea Displays");
        assert!(m.ask_install("COM5").is_none(), "only a question so far");
        let (title, detail, action) = m.confirm.as_ref().unwrap().question();
        assert_eq!(
            title,
            "Erase the display on COM5 and install this Display firmware?"
        );
        assert!(detail.contains("a maker this app doesn't know"));
        assert!(detail.contains(&signer.fingerprint));
        assert!(detail.contains("erased"));
        assert_eq!(action, "Erase and install");
        // Every key the display will trust, and the package's own words kept apart.
        let keys = m.enrol.loaded.as_ref().unwrap().trusted_keys(&[]);
        assert_eq!(keys.len(), 2);
        for k in &keys {
            assert!(detail.contains(&k.fingerprint), "{detail}");
        }
        assert!(detail.contains("one of these 2 keys"), "{detail}");
        assert!(
            !detail.contains("First release."),
            "the maker's note isn't the app's words"
        );
        let says = m.confirm.as_ref().unwrap().package_says().unwrap();
        assert_eq!(says.note.as_deref(), Some("First release."));
        assert!(says.facts.contains(&("Device type".into(), "desk".into())));
        assert!(says.facts.contains(&("Hardware".into(), "simulated".into())));
        let Some(Op::Install(job)) = m.confirm_yes() else {
            panic!("an install")
        };
        assert_eq!(job.port, "COM5");
        assert_eq!(job.name, "Desk");
        assert_eq!(job.firmware.trusted_keys.len(), 2, "the package's key set");
        assert_eq!(job.firmware.security_counter, 4);
        assert_eq!(job.label, Some((signer.key_id.clone(), "Kea Displays".into())));
        assert_eq!(job.hosts.last().map(String::as_str), Some("192.168.1.20"));
        assert!(!format!("{job:?}").contains("correct horse"));
        assert!(m.enrol.password.text.is_empty(), "the password isn't kept");
        assert_eq!(m.enrol.stage, EnrolStage::Installing { port: "COM5".into() });
        job.progress.set(Step::Erasing);
        assert_eq!(
            m.install_progress().step,
            Step::Erasing,
            "the view sees the worker's progress"
        );
    }

    fn running(m: &mut Model) {
        // It has answered since any install before this one.
        m.online = Some(true);
        ready_to_install(m, false);
        m.enrol.ssid.set("Home");
        m.ask_install("COM5");
        assert!(matches!(m.confirm_yes(), Some(Op::Install(_))));
    }

    #[test]
    fn a_stopped_install_explains_what_to_do_and_keeps_the_package() {
        let (mut m, now) = connected(vec![]);
        running(&mut m);
        m.finish(
            Err(Failure::Install(InstallError::Board {
                error: BoardError::NotInDownloadMode("no sync".into()),
                erased: false,
            })),
            now,
        );
        let n = m.notice.as_ref().unwrap();
        assert_eq!(n.title, "The board didn't get ready to be installed on");
        assert!(
            n.detail
                .contains("hold the BOOT button while you plug it back in"),
            "{}",
            n.detail
        );
        assert!(n.detail.contains("If your board has a RESET button"));
        assert!(n.detail.contains("Nothing was written"));
        assert_eq!(m.enrol.stage, EnrolStage::Form);
        assert!(m.enrol.loaded.is_some());

        for (e, title) in [
            (
                InstallError::Board {
                    error: BoardError::NoBoard("x".into()),
                    erased: false,
                },
                "No board found on COM5",
            ),
            (
                InstallError::Board {
                    error: BoardError::Busy("x".into()),
                    erased: false,
                },
                "COM5 is busy",
            ),
            (
                InstallError::WrongChip {
                    expected: "esp32s3".into(),
                    found: "esp32c3".into(),
                },
                "This Display firmware is for a different chip",
            ),
            (
                InstallError::FlashTooSmall {
                    needed: 16 << 20,
                    found: 4 << 20,
                },
                "This board's flash is too small",
            ),
        ] {
            running(&mut m);
            m.finish(Err(Failure::Install(e)), now);
            assert_eq!(m.notice.as_ref().unwrap().title, title);
        }
        running(&mut m);
        m.finish(
            Err(Failure::Install(InstallError::Board {
                error: BoardError::Lost("cable".into()),
                erased: true,
            })),
            now,
        );
        assert!(m
            .notice
            .as_ref()
            .unwrap()
            .detail
            .contains("won't start properly until an install finishes"));
    }

    fn usb_display() -> UsbDisplay {
        UsbDisplay {
            device: DeviceInfo {
                device_type: "desk".into(),
                firmware_version: "1.0.0".into(),
                hardware_revision: "simulated".into(),
                protocol_version: 1,
                firmware: None,
            },
            provisioned: false,
            chip_code: None,
        }
    }

    #[test]
    fn after_the_install_the_displays_screen_watches_for_the_new_display() {
        let (mut m, now) = connected(vec![]);
        running(&mut m);
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Sent(usb_display()),
                refresh: None,
                label: MakerName::Done,
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        assert!(matches!(m.enrol.stage, EnrolStage::Waiting { .. }));
        assert!(
            m.enrol.open && m.section == Section::Displays,
            "the wizard stays, to watch"
        );
        assert!(m
            .notice
            .as_ref()
            .unwrap()
            .title
            .starts_with("Installed \"desk\" 1.0.0"));
    }

    #[test]
    fn a_maker_name_the_hub_didnt_save_is_reported_but_the_install_still_counts() {
        let (mut m, now) = connected(vec![]);
        m.last.as_mut().unwrap().firmware = Some(Shelf::default());
        running(&mut m);
        m.enrol.maker.set("Kea Displays");
        let refused = ClientError::Status {
            status: 409,
            body: Some(hub_protocol::ErrorBody::new(
                hub_protocol::ErrorCode::Conflict,
                "nope",
            )),
        };
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Sent(usb_display()),
                refresh: None,
                label: MakerName::Failed(refused),
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        assert!(matches!(m.enrol.stage, EnrolStage::Waiting { .. }));
        let n = m.notice.as_ref().unwrap();
        assert_eq!(n.tone, Tone::Done);
        assert!(
            n.detail
                .contains("The name \"Kea Displays\" for the maker's key wasn't saved on the hub"),
            "{}",
            n.detail
        );
        assert!(n.detail.contains("nope"), "{}", n.detail);
    }

    #[test]
    fn a_maker_name_not_saved_is_reported_whichever_way_the_install_ended() {
        let refused = || ClientError::Status {
            status: 409,
            body: Some(hub_protocol::ErrorBody::new(
                hub_protocol::ErrorCode::Conflict,
                "nope",
            )),
        };
        // The setup details weren't taken over USB, and the hub refused the name.
        let (mut m, now) = connected(vec![]);
        m.last.as_mut().unwrap().firmware = Some(Shelf::default());
        running(&mut m);
        m.enrol.maker.set("Kea Displays");
        let bundle: Bundle = serde_json::from_str(include_str!(
            "../../../../protocol/v1/examples/device/provisioning-bundle.json"
        ))
        .unwrap();
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Usb {
                    error: Some(UsbError::FirmwareKeysLocked),
                    bundle: Box::new(bundle),
                },
                refresh: None,
                label: MakerName::Failed(refused()),
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        let d = &m.notice.as_ref().unwrap().detail;
        assert!(
            d.contains("The name \"Kea Displays\" for the maker's key wasn't saved on the hub")
                && d.contains("nope"),
            "{d}"
        );
        // The hub couldn't be reached at all, so the name wasn't tried.
        let (mut m, now) = connected(vec![]);
        m.last.as_mut().unwrap().firmware = Some(Shelf::default());
        running(&mut m);
        m.enrol.maker.set("Kea Displays");
        let after = AfterFlash::Hub(ClientError::Timeout);
        assert!(!after.hub_reachable());
        m.finish(
            Ok(Outcome::Installed {
                after,
                refresh: None,
                label: MakerName::Unreachable,
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        let d = &m.notice.as_ref().unwrap().detail;
        assert!(
            d.contains("The name \"Kea Displays\" for the maker's key wasn't saved either, as the hub couldn't be reached"),
            "{d}"
        );
        // A hub that answered with a refusal can still be told the name.
        assert!(AfterFlash::Hub(refused()).hub_reachable());
        assert!(AfterFlash::Sent(usb_display()).hub_reachable());
    }

    #[test]
    fn an_older_hub_gets_no_maker_name() {
        let (mut m, _) = connected(vec![]);
        assert!(!m.hub_has_firmware());
        ready_to_install(&mut m, false);
        m.enrol.ssid.set("Home");
        m.enrol.maker.set("Kea Displays");
        m.ask_install("COM5");
        let Some(Op::Install(job)) = m.confirm_yes() else {
            panic!("an install")
        };
        assert_eq!(job.label, None);
    }

    #[test]
    fn keys_locked_or_a_lost_answer_keeps_the_setup_details_with_their_keys() {
        let (mut m, now) = connected(vec![]);
        running(&mut m);
        let mut bundle: Bundle = serde_json::from_str(include_str!(
            "../../../../protocol/v1/examples/device/provisioning-bundle.json"
        ))
        .unwrap();
        bundle.firmware = m.enrol.loaded.as_ref().map(|l| bundle_firmware(&l.checked));
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Usb {
                    error: Some(UsbError::FirmwareKeysLocked),
                    bundle: Box::new(bundle),
                },
                refresh: None,
                label: MakerName::Done,
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        let n = m.notice.as_ref().unwrap();
        assert_eq!(
            n.title,
            "The Display firmware is installed, but the setup details weren't sent"
        );
        assert!(
            n.detail
                .contains("This display trusts another maker's Display firmware"),
            "{}",
            n.detail
        );
        assert!(
            n.detail.contains("Only installing Display firmware over USB"),
            "{}",
            n.detail
        );
        assert_eq!(m.section, Section::Displays);
        assert_eq!(m.enrol.stage, EnrolStage::Ready);
        // The keys wait for the same port, and go with the details sent there.
        assert!(m.enrol.bundle.as_ref().unwrap().firmware.is_none());
        assert_eq!(m.pending_keys().unwrap().port, "COM5");
        match m.send_usb("COM5") {
            Some(Op::SendUsb { port, bundle, .. }) => {
                assert_eq!(port, "COM5");
                assert!(bundle.firmware.is_some());
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_hub_found_unreachable_after_an_install_is_shown_so_everywhere() {
        let after = |e: ClientError, answered: bool| {
            let (mut m, now) = connected(vec![]);
            running(&mut m);
            let installed = Outcome::Installed {
                after: AfterFlash::Hub(e),
                refresh: answered.then(|| m.last.clone().unwrap()),
                label: MakerName::Done,
                grant: None,
                still_in_use: None,
                chip_code: None,
            };
            m.finish(Ok(installed), now);
            m.online
        };
        assert_eq!(after(ClientError::Timeout, false), Some(false));
        // It answered the refresh, which came later.
        assert_eq!(after(ClientError::Timeout, true), Some(true));
        // One that answered is there.
        let busy = ClientError::Status {
            status: 503,
            body: None,
        };
        assert_eq!(after(busy, false), Some(true));
    }

    #[test]
    fn when_the_hub_cant_make_setup_details_the_next_setup_carries_the_keys() {
        let (mut m, now) = connected(vec![]);
        running(&mut m);
        let fw = bundle_firmware(&m.enrol.loaded.as_ref().unwrap().checked);
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Hub(ClientError::Timeout),
                refresh: None,
                label: MakerName::Done,
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        assert_eq!(m.pending_keys().map(|p| &p.firmware), Some(&fw));
        assert_eq!(m.pending_keys().unwrap().port, "COM5");
        assert!(m.keys_may_go("COM5"));
        // Add a display: the bundle it makes carries them.
        m.enrol.ssid.set("Home");
        let op = m.create_setup();
        assert!(matches!(op, Some(Op::NewEnrolment { .. })), "{:?}", m.notice);
        m.finish(
            Ok(Outcome::Enrolment {
                grant: grant(),
                refresh: None,
            }),
            now,
        );
        assert_eq!(m.enrol.stage, EnrolStage::Ready, "{:?}", m.notice);
        match m.send_usb("COM5") {
            Some(Op::SendUsb { bundle, .. }) => assert_eq!(bundle.firmware, Some(fw)),
            other => panic!("{other:?}"),
        }
    }

    /// What the hub answers when it is asked for setup details.
    fn grant() -> hub_core::api::EnrolmentGrant {
        hub_core::api::EnrolmentGrant {
            secret: "s".repeat(22),
            expires_at: ts("2026-11-10T20:10:00Z"),
            identity: hub_core::api::HubIdentity {
                certificate_pem: include_str!(
                    "../../../../protocol/v1/examples/device/provisioning-bundle.json"
                )
                .split("\"certificate_pem\": \"")
                .nth(1)
                .and_then(|r| r.split('"').next())
                .unwrap()
                .replace("\\n", "\n"),
                spki_sha256: "ab".repeat(32),
                server_name: hub_protocol::provisioning::HUB_SERVER_NAME.into(),
            },
            id: None,
        }
    }

    /// A model whose install on COM5 worked but whose setup details the hub couldn't make, with the
    /// setup details then made: the keys are waiting for COM5.
    fn keys_waiting() -> (Model, Instant) {
        let (mut m, now) = connected(vec![]);
        running(&mut m);
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Hub(ClientError::Timeout),
                refresh: None,
                label: MakerName::Done,
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        m.enrol.bundle = Some(
            serde_json::from_str(include_str!(
                "../../../../protocol/v1/examples/device/provisioning-bundle.json"
            ))
            .unwrap(),
        );
        m.enrol.bundle.as_mut().unwrap().firmware = None;
        m.enrol.stage = EnrolStage::Ready;
        (m, now)
    }

    /// The dialog for a setup file, with the details made.
    fn file_ready() -> (Model, Instant) {
        let (mut m, now) = connected(vec![]);
        m.open_enrol();
        m.save_as_file();
        m.enrol.bundle = keys_waiting().0.enrol.bundle;
        m.enrol.stage = EnrolStage::Ready;
        (m, now)
    }

    #[test]
    fn waiting_keys_go_only_to_the_port_just_flashed_and_can_be_left_out() {
        // Another port: sent without the keys, which are dropped once it has worked.
        let (mut m, _) = keys_waiting();
        let p = m.pending_keys().unwrap();
        assert!(p.include);
        assert_eq!(p.keys.len(), 1, "the signer, as the package has no key set");
        match m.send_usb("COM9") {
            Some(Op::SendUsb { bundle, .. }) => assert!(bundle.firmware.is_none()),
            other => panic!("{other:?}"),
        }
        assert!(m.pending_keys().is_some(), "until it is known to have arrived");
        m.finish(Ok(Outcome::Sent(usb_display())), Instant::now());
        assert!(m.pending_keys().is_none());
        assert!(
            m.notice
                .as_ref()
                .unwrap()
                .title
                .contains("without its maker's trusted firmware keys"),
            "{:?}",
            m.notice
        );

        // Left out by the owner: the same port gets the details without them.
        let (mut m, _) = keys_waiting();
        m.include_pending_keys(false);
        match m.send_usb("COM5") {
            Some(Op::SendUsb { bundle, .. }) => assert!(bundle.firmware.is_none()),
            other => panic!("{other:?}"),
        }
        m.finish(Ok(Outcome::Sent(usb_display())), Instant::now());
        assert!(m.pending_keys().is_none(), "done with once sent");

        // Busy: nothing is sent to the other port, and the keys still wait.
        let (mut m, _) = keys_waiting();
        m.busy = Some(Busy::SavingFile);
        assert!(m.send_usb("COM9").is_none());
        assert_eq!(m.pending_keys().unwrap().port, "COM5");

        // Never saved to a file, with the keys or without: what is typed here goes over USB only.
        let (mut m, _) = keys_waiting();
        assert!(m.save_bundle(PathBuf::from("setup.json")).is_none());
        let picked = crate::model::Picked::SetupFile("setup.json".into(), m.enrol.details);
        assert!(m.pick(picked).is_none());
        assert_eq!(m.pending_keys().unwrap().port, "COM5", "and they wait still");

        // Setting up a different display drops them; so does starting another install.
        let (mut m, _) = keys_waiting();
        m.set_up_another();
        assert!(m.pending_keys().is_none() && m.enrol.bundle.is_none());
        assert!(m.enrol.open && m.enrol.stage == EnrolStage::Find);
        let (mut m, _) = keys_waiting();
        running(&mut m);
        assert!(m.pending_keys().is_none());

        // Sent with them: the notice says so.
        let (mut m, _) = keys_waiting();
        assert!(matches!(m.send_usb("COM5"), Some(Op::SendUsb { bundle, .. }) if bundle.firmware.is_some()));
        m.finish(Ok(Outcome::Sent(usb_display())), Instant::now());
        assert!(m.notice.as_ref().unwrap().detail.contains("now trusts the keys"));
        assert!(m.pending_keys().is_none());
    }

    #[test]
    fn closing_after_an_install_without_its_setup_details_asks_first_and_keeps_nothing() {
        let (mut m, now) = keys_waiting();
        m.enrol.ports = vec![crate::model::PortInfo {
            name: "COM5".into(),
            description: String::new(),
            usb: true,
            device: None,
        }];
        // Typed over since: the keys are still for the display that was installed.
        m.enrol.name.set("Hall");
        m.escape();
        assert!(m.enrol.open && m.pending_keys().is_some(), "it asks first");
        let (title, detail, _) = m.confirm.as_ref().unwrap().question();
        assert!(title.contains("Desk"), "{title}");
        assert!(
            detail.contains("firmware is installed")
                && detail.contains("no Wi-Fi or hub details")
                && detail.contains("over USB again"),
            "{detail}"
        );
        // Cancel goes back to the dialog, as it was.
        m.escape();
        assert!(m.confirm.is_none() && m.enrol.open && m.enrol.stage == EnrolStage::Ready);
        assert_eq!(m.pending_keys().unwrap().port, "COM5");

        m.escape();
        assert!(m.confirm_yes().is_none(), "nothing to send");
        assert!(!m.enrol.open && m.enrol.bundle.is_none() && m.pending_keys().is_none());
        assert!(m.enrol.ports.is_empty() && m.enrol.name.text == "Desk");
        let n = m.notice.clone().unwrap();
        assert!(n.title.contains("Desk") && n.detail == detail, "{n:?}");
        assert!(!n.detail.contains("ready"), "{}", n.detail);
        // Add a display is an ordinary one again.
        m.open_enrol();
        assert!(m.enrol.stage == EnrolStage::Find && m.pending_keys().is_none());
        m.escape();
        assert!(!m.enrol.open && m.confirm.is_none());

        // Once the details are sent there is nothing to ask.
        let (mut m, _) = keys_waiting();
        m.send_usb("COM5").unwrap();
        m.finish(Ok(Outcome::Sent(usb_display())), now);
        m.escape();
        assert!(!m.enrol.open && m.confirm.is_none());

        // Turning to a different display says how the first was left.
        let (mut m, _) = keys_waiting();
        m.set_up_another();
        assert!(m.notice.as_ref().unwrap().title.contains("Desk"));
    }

    #[test]
    fn setup_details_made_again_after_an_install_need_the_network_again() {
        let (mut m, now) = keys_waiting();
        m.enrol.bundle.as_mut().unwrap().enrolment.expires_at = ts("2020-01-01T00:00:00Z");
        assert!(m.expire_setup(now));
        assert!(!m.expire_setup(now), "once");
        assert!(m.enrol.stage == EnrolStage::Form && m.enrol.bundle.is_none());
        assert!(m.pending_keys().is_some() && m.enrol.name.text == "Desk");
        // The display was erased, so an empty network can't mean that it has one.
        assert!(m.create_setup().is_none());
        let wrong = m.form_error().unwrap();
        assert_eq!(wrong.at, Some(FieldId::Ssid));
        assert!(
            wrong.words.contains("erased the display's Wi-Fi settings"),
            "{}",
            wrong.words
        );
        m.enrol.ssid.set("Home");
        assert!(matches!(m.create_setup(), Some(Op::NewEnrolment { .. })));

        // Details that still work, or are being sent, are left alone.
        let (mut m, now) = keys_waiting();
        m.enrol.bundle.as_mut().unwrap().enrolment.expires_at = ts("2027-11-10T20:10:00Z");
        assert!(!m.expire_setup(now));
        m.enrol.bundle.as_mut().unwrap().enrolment.expires_at = ts("2020-01-01T00:00:00Z");
        m.send_usb("COM5").unwrap();
        assert!(!m.expire_setup(now));

        // Any other display needs one too: the app can't tell whether it has one.
        let (mut m, _) = connected(vec![]);
        m.open_enrol();
        assert!(m.create_setup().is_none());
        let wrong = m.form_error().unwrap();
        assert!(wrong.at == Some(FieldId::Ssid) && !wrong.words.contains("erase"));
    }

    #[test]
    fn wi_fi_details_come_back_only_after_an_install_that_never_began() {
        let status = || ClientError::Status {
            status: 503,
            body: None,
        };
        for (error, kept) in [
            (Failure::Client(ClientError::Timeout), true),
            (Failure::Client(status()), true),
            (Failure::Client(ClientError::IdentityMismatch), true),
            (Failure::Store("locked".into()), true),
            // Pairing again closes the dialog.
            (Failure::NoCredential, false),
            (
                Failure::Install(InstallError::Board {
                    error: BoardError::Lost("cable".into()),
                    erased: false,
                }),
                false,
            ),
        ] {
            let (mut m, now) = connected(vec![]);
            ready_to_install(&mut m, false);
            m.enrol.ssid.set("Home");
            m.enrol.password.set("correct horse");
            m.port_news(PortNews::List(vec![port("COM5")]), now);
            m.ask_install("COM5");
            m.confirm_yes().unwrap();
            assert!(m.enrol.password.text.is_empty(), "not in the form meanwhile");
            let client = matches!(error, Failure::Client(_));
            m.finish(Err(error), now);
            let back = (m.enrol.ssid.text.as_str(), m.enrol.password.text.as_str());
            assert_eq!(back == ("Home", "correct horse"), kept, "{:?}", m.notice);
            let n = m.notice.clone().unwrap();
            assert!(!client || n.detail.contains("Nothing was erased"), "{n:?}");
            // It never outlives the dialog.
            m.close_enrol();
            m.open_enrol();
            assert!(m.enrol.password.text.is_empty() && m.enrol.wifi_kept.is_none());
        }
    }

    #[test]
    fn a_failed_install_still_lists_the_ports_and_asks_for_the_network_again() {
        let (mut m, now) = connected(vec![]);
        ready_to_install(&mut m, false);
        m.enrol.ssid.set("Home");
        m.enrol.password.set("correct horse");
        m.port_news(PortNews::List(vec![port("COM5")]), now);
        m.ask_install("COM5");
        m.confirm_yes().unwrap();
        m.finish(
            Err(Failure::Install(InstallError::Board {
                error: BoardError::Lost("cable".into()),
                erased: true,
            })),
            now,
        );
        assert_eq!(m.enrol.stage, EnrolStage::Form);
        assert_eq!(m.enrol.ports.len(), 1, "the board is still there to try again");
        // The password isn't kept. The network's name alone would install for an open network.
        assert!(m.enrol.password.text.is_empty());
        m.ask_install("COM5");
        assert!(m.confirm.is_none(), "the Wi-Fi details have to be typed again");
    }

    #[test]
    fn a_problem_with_a_field_is_said_at_that_field() {
        let at = |m: &Model| m.form_error().and_then(|e| e.at);
        let (mut m, _) = connected(vec![]);
        m.last.as_mut().unwrap().firmware = Some(Shelf::default());
        ready_to_install(&mut m, false);
        m.enrol.ssid.clear();
        m.ask_install("COM5");
        assert_eq!(at(&m), Some(FieldId::Ssid));
        m.enrol.ssid.set("Home");
        m.enrol.password.set("short");
        m.ask_install("COM5");
        assert_eq!(at(&m), Some(FieldId::Password));
        m.enrol.password.set("correct horse");
        m.enrol.maker.set(firmware::OFFICIAL_NAME);
        m.ask_install("COM5");
        assert_eq!(at(&m), Some(FieldId::InstallMaker));
        m.enrol.name.clear();
        m.ask_install("COM5");
        assert_eq!(at(&m), Some(FieldId::EnrolName));
        assert!(m.notice.is_none() && m.confirm.is_none());
        m.close_enrol();
        assert_eq!(at(&m), None, "it goes with the form");

        m.section = Section::Settings;
        m.open_publisher();
        m.create_publisher();
        assert_eq!(at(&m), Some(FieldId::PublisherLabel));
        m.close_publisher();

        // A name the app refuses, then one the hub does: the form stays for another try.
        m.settings_tab = SettingsTab::Advanced;
        m.begin_label("k");
        m.fw.label_edit
            .as_mut()
            .unwrap()
            .field
            .set(firmware::OFFICIAL_NAME);
        assert!(m.save_label().is_none());
        assert_eq!(at(&m), Some(FieldId::SignerLabel));
        m.section = Section::Hub;
        assert_eq!(at(&m), None, "that form is on Settings");
        m.section = Section::Settings;
        m.fw.label_edit.as_mut().unwrap().field.set("Kea");
        m.save_label().unwrap();
        assert_eq!(at(&m), None);
        let refused = ClientError::Status {
            status: 400,
            body: Some(hub_protocol::ErrorBody::new(
                hub_protocol::ErrorCode::BadRequest,
                "Not that one.",
            )),
        };
        m.finish(Err(Failure::Client(refused)), Instant::now());
        let wrong = m.form_error().unwrap();
        assert!(wrong.at == Some(FieldId::SignerLabel) && wrong.words.contains("Not that one."));
        assert!(m.notice.is_none());
        assert_eq!(m.fw.label_edit.as_ref().unwrap().field.text, "Kea");
        // On another section it is out of view, and Pages has errors of its own.
        m.section = Section::Pages;
        assert_eq!(at(&m), None);
    }

    #[test]
    fn a_pause_matters_only_to_a_display_with_an_update() {
        let (mut m, now) = with_firmware();
        let fw = |m: &Model| m.display_firmware("d", now).unwrap();
        let info = m.last.as_mut().unwrap().displays[0].device.as_mut().unwrap();
        info.firmware.as_mut().unwrap().attempts_left = Some(0);
        assert!(fw(&m).available.is_some() && fw(&m).pause_matters());
        m.last.as_mut().unwrap().firmware = Some(Shelf::default());
        assert!(fw(&m).paused && !fw(&m).pause_matters(), "nothing to wait for");
        give_offer(&mut m, offered("1.3.0-beta.1", "offered"));
        assert!(fw(&m).pause_matters());
    }

    #[test]
    fn an_update_can_be_cancelled_only_while_it_waits_however_long_a_download_takes() {
        let (mut m, now) = with_firmware();
        let mut at = |state: &str, updated: &str| {
            let mut o = offered("1.3.0-beta.1", state);
            o.updated_at = ts(updated);
            give_offer(&mut m, o);
            let fw = m.display_firmware("d", now).unwrap();
            (fw.can_cancel(), fw.started())
        };
        assert_eq!(at("offered", "2026-11-10T19:59:00Z"), (true, false));
        assert_eq!(at("downloading", "2026-11-10T19:59:30Z"), (false, true));
        assert_eq!(at("downloading", "2026-11-10T19:30:00Z"), (false, true));
        assert_eq!(at("installed", "2026-11-10T19:30:00Z"), (false, false));
    }

    #[test]
    fn waiting_can_be_stopped_only_once_a_download_has_taken_longer_than_it_can() {
        let (mut m, now) = with_firmware();
        m.last.as_mut().unwrap().status.now = ts("2026-11-10T20:00:00Z");
        let at = |m: &mut Model, state: &str, updated: &str| {
            let mut o = offered("1.3.0-beta.1", state);
            o.updated_at = ts(updated);
            give_offer(m, o);
            let fw = m.display_firmware("d", now).unwrap();
            assert!(!(m.update_overdue(&fw) && fw.can_cancel()), "one or the other");
            m.update_overdue(&fw)
        };
        assert!(!at(&mut m, "downloading", "2026-11-10T19:40:00Z"), "20 minutes");
        assert!(at(&mut m, "downloading", "2026-11-10T19:39:59Z"), "and longer");
        assert!(
            at(&mut m, "verifying", "2026-11-10T19:39:59Z"),
            "a later hub's step"
        );
        assert!(!at(&mut m, "offered", "2026-11-10T19:00:00Z"), "still waiting");
        assert!(!at(&mut m, "installed", "2026-11-10T19:00:00Z"));
        m.online = Some(false);
        assert!(
            !at(&mut m, "downloading", "2026-11-10T19:00:00Z"),
            "the hub can't be reached"
        );
    }

    #[test]
    fn cancelling_an_update_never_promises_that_the_display_stops() {
        let (mut m, _) = with_firmware();
        give_offer(&mut m, offered("1.3.0-beta.1", "offered"));
        m.cancel_offer("d").unwrap();
        let Some(Busy::Saving { done }) = &m.busy else {
            panic!("{:?}", m.busy)
        };
        assert_eq!(
            done,
            "Cancelled the update for D. If D had already started it, it may still finish: leave it plugged in \
             until it shows its pages again."
        );
    }

    #[test]
    fn an_update_cant_be_started_while_the_hub_cant_be_reached() {
        let (mut m, now) = with_firmware();
        m.online = Some(false);
        m.ask_update("d", &"c".repeat(64), now);
        assert!(m.confirm.is_none());
        m.online = Some(true);
        m.ask_update("d", &"c".repeat(64), now);
        assert!(m.confirm.is_some());
    }

    /// An offer that ended at 19:58, a minute before the display's last check-in.
    fn ended(version: &str, state: &str, reason: Option<&str>) -> FirmwareOfferView {
        FirmwareOfferView {
            package_id: "c".repeat(64),
            reason: reason.map(Into::into),
            ended_at: Some(ts("2026-11-10T19:58:00Z")),
            ..offered(version, state)
        }
    }

    #[test]
    fn a_package_the_display_refused_isnt_offered_to_it_again() {
        let (mut m, now) = with_firmware();
        for reason in hub_protocol::firmware::ReportReason::ALL {
            let refused = reason.is_refusal();
            let state = if refused { "refused" } else { "failed" };
            let said = serde_json::to_value(reason).unwrap();
            give_offer(&mut m, ended("1.3.0-beta.1", state, said.as_str()));
            let fw = m.display_firmware("d", now).unwrap();
            assert_eq!(fw.offerable().is_none(), refused, "{reason:?}");
            assert_eq!(m.updates_waiting(now), usize::from(!refused), "{reason:?}");
            let listed: Vec<&str> = fw.others.iter().map(|o| o.version.as_str()).collect();
            assert_eq!(listed, ["1.1.0"], "nor is it under the other versions");
            m.ask_update("d", &"c".repeat(64), now);
            assert_eq!(m.confirm.take().is_none(), refused, "{reason:?}");
            assert!(!m.up_to_date("d", now), "a newer one exists all the same");
        }
        // The one it refused only: another package is offered as ever.
        give_offer(&mut m, ended("1.3.0-beta.1", "refused", Some("bad_signature")));
        let shelf = m.last.as_mut().unwrap().firmware.as_mut().unwrap();
        shelf.packages.push(package("e", "1.4.0", "k"));
        let fw = m.display_firmware("d", now).unwrap();
        assert_eq!(fw.offerable().unwrap().version, "1.4.0");
        // Other firmware put on over USB since may well take it.
        m.last.as_mut().unwrap().firmware.as_mut().unwrap().packages.pop();
        let mut o = ended("1.3.0-beta.1", "refused", Some("bad_signature"));
        o.reported_version = Some("1.1.0".into());
        give_offer(&mut m, o);
        assert!(m.display_firmware("d", now).unwrap().offerable().is_some());
    }

    #[test]
    fn an_update_could_be_under_way_until_the_display_checks_in_after_it_was_called_off() {
        let (mut m, now) = with_firmware();
        let at = |m: &mut Model, o: FirmwareOfferView, seen: Option<&str>| {
            give_offer(m, o);
            m.last.as_mut().unwrap().displays[0].last_seen_at = seen.map(ts);
            let fw = m.display_firmware("d", now).unwrap();
            (fw.under_way, fw.offerable().is_some())
        };
        let (before, after) = (Some("2026-11-10T19:55:00Z"), Some("2026-11-10T19:59:00Z"));
        let v = "1.3.0-beta.1";
        assert_eq!(
            at(&mut m, offered(v, "offered"), before),
            (UnderWay::Maybe, false)
        );
        assert_eq!(
            at(&mut m, offered(v, "downloading"), before),
            (UnderWay::Started, false)
        );
        assert_eq!(
            at(&mut m, offered(v, "verifying"), before),
            (UnderWay::Started, false)
        );
        // Called off before the display said anything, and after it said that it was starting: only that
        // report gives its version.
        let mut o = ended(v, "cancelled", Some("by_admin"));
        assert_eq!(at(&mut m, o.clone(), before), (UnderWay::Maybe, false));
        assert_eq!(at(&mut m, o.clone(), None), (UnderWay::Maybe, false));
        assert_eq!(at(&mut m, o.clone(), after), (UnderWay::No, true));
        o.reported_version = Some("1.2.0".into());
        assert_eq!(at(&mut m, o.clone(), before), (UnderWay::Started, false));
        assert_eq!(m.updates_waiting(now), 0);
        m.ask_update("d", &"c".repeat(64), now);
        assert!(m.confirm.is_none());
        // A display doesn't check in while it downloads, so once it does, that is over.
        assert_eq!(at(&mut m, o, after), (UnderWay::No, true));
        for state in [
            "installed",
            "failed",
            "refused",
            "rolled_back",
            "expired",
            "exploded",
        ] {
            assert_eq!(
                at(&mut m, ended(v, state, None), before).0,
                UnderWay::No,
                "{state}"
            );
        }
    }

    #[test]
    fn an_update_called_off_while_it_waited_is_offered_again_after_the_next_check_in() {
        let (mut m, now) = with_firmware();
        let package = "c".repeat(64);
        let offers = |m: &mut Model, seen: &str| {
            m.last.as_mut().unwrap().displays[0].last_seen_at = Some(ts(seen));
            m.ask_update("d", &package, now);
            let fw = m.display_firmware("d", now).unwrap();
            let line = guidance::leave_plugged_in("D", &fw, true);
            (m.updates_waiting(now), m.confirm.take().is_some(), line)
        };
        give_offer(&mut m, ended("1.3.0-beta.1", "cancelled", Some("by_admin")));
        let (waiting, asks, line) = offers(&mut m, "2026-11-10T19:57:00Z");
        assert_eq!((waiting, asks), (0, false), "it may have started");
        assert!(!m.up_to_date("d", now));
        let line = line.unwrap();
        assert!(
            line.ends_with("You can update it again after its next check-in."),
            "{line}"
        );
        // It checked in and still runs what it did, so no download had begun.
        assert_eq!(offers(&mut m, "2026-11-10T19:59:00Z"), (1, true, None));
    }

    #[test]
    fn a_saved_change_gives_a_time_only_while_every_display_checks_in_on_time() {
        let (mut m, _) = with_firmware();
        let timed = "Displays show it at their next check-in, within 5 minutes.";
        let untimed = "Displays show it at their next check-in.";
        let seen = |m: &mut Model, at: Option<&str>| {
            m.last.as_mut().unwrap().displays[0].last_seen_at = at.map(ts);
        };
        for d in &mut m.last.as_mut().unwrap().displays {
            d.last_seen_at = Some(ts("2026-11-10T19:59:00Z"));
        }
        assert_eq!(m.next_poll_text(), timed);
        for at in [Some("2026-11-10T19:53:00Z"), Some("2026-11-10T17:00:00Z"), None] {
            seen(&mut m, at);
            assert_eq!(m.next_poll_text(), untimed, "{at:?}");
        }
        seen(&mut m, Some("2026-11-10T19:59:00Z"));
        m.online = Some(false);
        assert_eq!(m.next_poll_text(), untimed, "the hub can't be reached");
        m.online = Some(true);
        m.last.as_mut().unwrap().displays.clear();
        assert_eq!(m.next_poll_text(), untimed, "no display is known to check in");
    }

    #[test]
    fn a_state_from_a_later_hub_is_an_update_going_on_not_a_failure() {
        let (mut m, now) = with_firmware();
        give_offer(&mut m, offered("1.3.0-beta.1", "verifying"));
        let fw = m.display_firmware("d", now).unwrap();
        assert!(fw.updating() && fw.offerable().is_none() && !fw.can_cancel());
        assert_eq!((m.updates_waiting(now), m.updates_under_way(now)), (0, 1));
        let (offer, phase) = fw.offer.as_ref().unwrap();
        let (title, _) = guidance::offer_words(phase, offer, None, None, None);
        assert_eq!(title, "Updating to Display firmware 1.3.0-beta.1");
        assert!(guidance::leave_plugged_in("D", &fw, true)
            .unwrap()
            .contains("plugged in"));
    }

    #[test]
    fn the_card_says_to_leave_a_display_plugged_in_whenever_it_may_be_updating() {
        let (mut m, now) = with_firmware();
        let mut words = |o: FirmwareOfferView, seen: &str, known| {
            give_offer(&mut m, o);
            m.last.as_mut().unwrap().displays[0].last_seen_at = Some(ts(seen));
            let fw = m.display_firmware("d", now).unwrap();
            guidance::leave_plugged_in("D", &fw, known).unwrap_or_default()
        };
        let waiting = || offered("1.3.0-beta.1", "offered");
        assert_eq!(
            words(waiting(), "2026-11-10T19:59:00Z", true),
            "Leave D plugged in: the update starts at its next check-in."
        );
        // It may have checked in since the hub was last heard from.
        assert_eq!(
            words(waiting(), "2026-11-10T19:59:00Z", false),
            "D may have started the update since then, so leave it plugged in."
        );
        let silent = words(waiting(), "2026-11-10T17:00:00Z", true);
        assert!(
            silent.contains("switched on and in range of its Wi-Fi") && silent.contains("24 hours"),
            "{silent}"
        );
        let mut off = ended("1.3.0-beta.1", "cancelled", Some("by_admin"));
        let until = "leave it plugged in until it shows its pages again.";
        let maybe = words(off.clone(), "2026-11-10T19:57:00Z", true);
        assert!(
            maybe.contains("may have started") && maybe.contains(until),
            "{maybe}"
        );
        off.reported_version = Some("1.2.0".into());
        let started = words(off.clone(), "2026-11-10T19:57:00Z", true);
        assert!(
            started.contains("had started") && started.contains(until),
            "{started}"
        );
        assert_eq!(words(off, "2026-11-10T19:59:00Z", true), "", "it is over");
        // The amber warning has this one.
        assert_eq!(
            words(
                offered("1.3.0-beta.1", "downloading"),
                "2026-11-10T19:55:00Z",
                true
            ),
            ""
        );
    }

    #[test]
    fn a_long_update_says_out_of_range_only_of_a_display_that_is_silent() {
        let silent = guidance::overdue_words("D", CheckingIn::Silent);
        assert!(silent.contains("off or out of Wi-Fi range"), "{silent}");
        for at in [CheckingIn::OnTime, CheckingIn::Late] {
            let words = guidance::overdue_words("D", at);
            assert!(
                words.contains("still checking in") && !words.contains("out of"),
                "{words}"
            );
            assert!(
                words.starts_with("This has taken more than 20 minutes."),
                "{words}"
            );
        }
    }

    #[test]
    fn stopping_a_wait_calls_the_offer_off_and_says_it_had_started() {
        let (mut m, _) = with_firmware();
        give_offer(&mut m, offered("1.3.0-beta.1", "downloading"));
        assert!(matches!(m.cancel_offer("d"), Some(Op::CancelOffer { display }) if display == "d"));
        let Some(Busy::Saving { done }) = &m.busy else {
            panic!("{:?}", m.busy)
        };
        assert_eq!(
            done,
            "Stopped waiting for D. It had started, so it may still finish: leave it plugged in until it shows \
             its pages again."
        );
    }

    #[test]
    fn a_display_that_missed_a_check_in_is_online_but_given_no_time() {
        let (mut m, now) = with_firmware();
        let mut at = |seen: &str| {
            m.last.as_mut().unwrap().displays[0].last_seen_at = Some(ts(seen));
            let online = m.check_in(&m.displays()[0], now).online;
            m.ask_update("d", &"c".repeat(64), now);
            let words = m.confirm.take().unwrap().question().1;
            let on_time = m.display_firmware("d", now).unwrap().checks_in;
            (online, words.contains("within 5 minutes"), on_time)
        };
        assert_eq!(at("2026-11-10T19:54:30Z"), (true, true, CheckingIn::OnTime));
        assert_eq!(at("2026-11-10T19:53:00Z"), (true, false, CheckingIn::Late));
        assert_eq!(at("2026-11-10T19:44:00Z"), (false, false, CheckingIn::Silent));
    }

    #[test]
    fn the_done_notice_gives_a_silent_display_no_time() {
        let (mut m, now) = with_firmware();
        m.last.as_mut().unwrap().displays[0].last_seen_at = Some(ts("2026-11-10T18:00:00Z"));
        m.ask_update("d", &"c".repeat(64), now);
        m.confirm_yes();
        assert!(matches!(m.confirm_yes(), Some(Op::OfferFirmware { .. })));
        let Some(Busy::Offering { done }) = &m.busy else {
            panic!("{:?}", m.busy)
        };
        assert!(
            done.contains("hasn't heard from D lately") && !done.contains("within 5 minutes"),
            "{done}"
        );
    }

    #[test]
    fn an_update_agreed_to_after_the_hub_went_away_isnt_started_and_says_why() {
        for yeses in [1, 2] {
            let (mut m, now) = with_firmware();
            m.ask_update("d", &"c".repeat(64), now);
            if yeses == 2 {
                m.confirm_yes();
            }
            m.online = Some(false);
            assert!(m.confirm_yes().is_none());
            assert!(m.busy.is_none() && m.confirm.is_none());
            let n = m.notice.as_ref().expect("why");
            assert!(n.detail.contains("can't be reached"), "{n:?}");
        }
    }

    #[test]
    fn a_time_for_the_next_check_in_is_given_only_for_a_display_that_is_checking_in() {
        let (mut m, now) = with_firmware();
        let when = |m: &mut Model| {
            m.ask_update("d", &"c".repeat(64), now);
            m.confirm.take().unwrap().question().1
        };
        assert!(when(&mut m).contains("within 5 minutes"));
        for seen in [Some(ts("2026-11-10T18:00:00Z")), None] {
            m.last.as_mut().unwrap().displays[0].last_seen_at = seen;
            let words = when(&mut m);
            assert_eq!(
                words,
                "The hub hasn't heard from D lately. The update starts when it next checks in, if that is \
                 within 24 hours."
            );
        }
    }

    #[test]
    fn a_package_is_matched_to_a_displays_hardware_and_a_reinstall_keeps_its_name() {
        let (mut m, _) = with_firmware();
        let revs = |r: &str| vec![r.to_string()];
        m.open_reinstall("d");
        assert_eq!(m.fits_here("desk", &revs("rev-a")), Some(true));
        assert_eq!(m.fits_here("desk", &revs("rev-b")), Some(false));
        assert_eq!(m.fits_here("wall", &revs("rev-a")), Some(false));
        assert_eq!(m.enrol.display.as_deref(), Some("d"));
        assert_eq!(m.enrol.name.text, "D");
        m.close_enrol();
        m.open_install();
        assert!(m.enrol.display.is_none());
        assert_eq!(
            m.fits_here("desk", &revs("rev-a")),
            None,
            "for no display in particular"
        );
        m.open_reinstall("d");
        m.last.as_mut().unwrap().displays[0].device = None;
        assert_eq!(m.fits_here("desk", &revs("rev-a")), None, "it hasn't said");
    }

    #[test]
    fn a_publisher_string_goes_when_its_dialog_closes() {
        let (mut m, _) = with_firmware();
        m.section = Section::Settings;
        m.open_publisher();
        assert!(m.create_publisher().is_none());
        m.escape();
        assert!(!m.fw.publisher_open && m.notice.is_none());
        m.open_publisher();
        m.fw.publisher_string = Some(Zeroizing::new("dh1.x".into()));
        m.escape();
        assert!(m.fw.publisher_string.is_none());
    }

    #[test]
    fn a_damaged_file_is_explained_and_nothing_is_sent() {
        let (mut m, now) = connected(vec![]);
        let op = m.upload_firmware("x.dhfw".into());
        assert!(matches!(op, Some(Op::UploadFirmware { .. })));
        m.finish(Err(Failure::Package("the package ended early".into())), now);
        let n = m.notice.as_ref().unwrap();
        assert_eq!(n.title, "This Display firmware file failed its checks");
        assert!(n
            .detail
            .starts_with("The package ended early. Nothing was sent or written."));
    }

    fn port(name: &str) -> crate::model::PortInfo {
        crate::model::PortInfo {
            name: name.into(),
            description: String::new(),
            usb: true,
            device: None,
        }
    }

    #[test]
    fn a_makers_name_counts_only_for_the_unknown_maker_it_was_typed_for() {
        let (mut m, now) = with_firmware();
        ready_to_install(&mut m, false);
        m.enrol.ssid.set("Home");
        m.enrol.maker.set(firmware::OFFICIAL_NAME);
        m.ask_install("COM5");
        assert!(m.confirm.is_none());
        assert_eq!(m.form_error().unwrap().at, Some(FieldId::InstallMaker));

        // Another package: the name goes with the one it was for.
        m.choose_again();
        ready_to_install(&mut m, false);
        assert!(m.enrol.maker.text.is_empty());
        m.ask_install("COM5");
        assert!(
            matches!(m.confirm, Some(Confirm::Install { .. })),
            "{:?}",
            m.form_error()
        );

        // Its key is named meanwhile, from another computer, so nothing asks for a name any more.
        m.confirm_no();
        m.enrol.maker.set(firmware::OFFICIAL_NAME);
        let signer = m.install_signer().unwrap();
        let mut r = m.last.clone().unwrap();
        r.firmware.as_mut().unwrap().signers.push(SignerView {
            key_id: signer.key_id,
            fingerprint: signer.fingerprint,
            label: "Tui Displays".into(),
            updated_at: ts("2026-11-10T19:00:00Z"),
        });
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(matches!(
            m.install_signer().unwrap().kind,
            SignerKind::Labelled(_)
        ));
        m.ask_install("COM5");
        assert!(
            matches!(m.confirm, Some(Confirm::Install { .. })),
            "{:?}",
            m.form_error()
        );
    }

    #[test]
    fn a_mistake_at_a_field_that_isnt_drawn_is_still_told() {
        let (mut m, _) = with_firmware();
        ready_to_install(&mut m, false);
        m.enrol.ssid.set("Home");
        m.enrol.maker.set(firmware::OFFICIAL_NAME);
        m.ask_install("COM5");
        // Drawn with its field: told there, and nowhere else.
        m.start_drawing();
        assert!(m.error_at(FieldId::EnrolName).is_none());
        assert!(m.error_at(FieldId::InstallMaker).is_some());
        assert!(m.unplaced_error().is_none());
        // Drawn without it: told as the whole form's, once.
        m.start_drawing();
        assert!(m.error_at(FieldId::EnrolName).is_none());
        let told = m.unplaced_error().expect("told somewhere");
        assert_eq!(told.at, Some(FieldId::InstallMaker));
        assert!(m.unplaced_error().is_none(), "once");
    }

    /// Every way a send can fail.
    fn usb_errors() -> Vec<UsbError> {
        vec![
            UsbError::Port("gone".into()),
            UsbError::NoAnswer,
            UsbError::Unexpected,
            UsbError::Incompatible(9),
            UsbError::AlreadyProvisioned,
            UsbError::InvalidBundle("x".into()),
            UsbError::StorageFailed("x".into()),
            UsbError::FirmwareKeysLocked,
            UsbError::Refused("x".into()),
            UsbError::Stopped,
        ]
    }

    #[test]
    fn a_failed_send_to_another_port_changes_nothing_about_the_display_installed_on() {
        for e in usb_errors() {
            let (mut m, now) = keys_waiting();
            let before = m.pending_keys().unwrap().clone();
            m.send_usb("COM3").unwrap();
            assert_eq!(m.pending_keys(), Some(&before), "while it is sent");
            m.finish(Err(Failure::Usb(e)), now);
            assert_eq!(m.pending_keys(), Some(&before));
            // The keys still go to the display they are for.
            assert!(
                matches!(m.send_usb("COM5"), Some(Op::SendUsb { bundle, .. }) if bundle.firmware.is_some())
            );
            m.finish(Err(Failure::Usb(UsbError::StorageFailed("x".into()))), now);
            // Closing still asks, and new details still need a network.
            m.escape();
            let (_, detail, _) = m.confirm.as_ref().expect("it asks").question();
            assert!(detail.contains("no Wi-Fi or hub details"), "{detail}");
            m.escape();
            m.enrol.bundle.as_mut().unwrap().enrolment.expires_at = ts("2020-01-01T00:00:00Z");
            assert!(m.expire_setup(now));
            assert!(m.create_setup().is_none());
            assert_eq!(m.form_error().unwrap().at, Some(FieldId::Ssid));
        }
    }

    #[test]
    fn a_send_to_another_port_never_carries_keys_whatever_happened_before() {
        // Everything that can happen between the install and the send, in every order of three.
        type Step = fn(&mut Model, Instant);
        let steps: [Step; 9] = [
            |m, now| {
                m.send_usb("COM5");
                m.finish(Err(Failure::Usb(UsbError::NoAnswer)), now);
            },
            |m, now| {
                m.send_usb("COM3");
                m.finish(Err(Failure::Usb(UsbError::NoAnswer)), now);
            },
            |m, now| {
                m.send_usb("COM5");
                m.finish(Err(Failure::Usb(UsbError::AlreadyProvisioned)), now);
            },
            |m, now| {
                m.send_usb("COM3");
                m.finish(Ok(Outcome::Sent(usb_display())), now);
                m.enrol.stage = EnrolStage::Ready;
            },
            |m, _| m.include_pending_keys(false),
            |m, _| m.include_pending_keys(true),
            |m, _| assert!(m.save_bundle(PathBuf::from("setup.json")).is_none()),
            |m, now| {
                m.busy = None;
                m.port_news(PortNews::List(vec![port("COM3"), port("COM5")]), now);
            },
            |m, now| {
                if let Some(b) = m.enrol.bundle.as_mut() {
                    b.enrolment.expires_at = ts("2020-01-01T00:00:00Z");
                }
                m.expire_setup(now);
                m.enrol.ssid.set("Home");
                m.create_setup();
                m.finish(
                    Ok(Outcome::Enrolment {
                        grant: grant(),
                        refresh: None,
                    }),
                    now,
                );
            },
        ];
        for a in steps {
            for b in steps {
                for c in steps {
                    let (mut m, now) = keys_waiting();
                    for step in [a, b, c] {
                        step(&mut m, now);
                    }
                    for other in ["COM3", "com3", " COM55 ", "COM", "/dev/ttyACM0"] {
                        match m.send_usb(other) {
                            Some(Op::SendUsb { bundle, .. }) => assert!(bundle.firmware.is_none()),
                            other => panic!("{other:?}"),
                        }
                        m.finish(Err(Failure::Usb(UsbError::NoAnswer)), now);
                    }
                }
            }
        }
    }

    #[test]
    fn only_windows_takes_a_ports_name_in_any_case() {
        use crate::model::same_port;
        assert_eq!(same_port("com5", "COM5"), cfg!(windows));
        assert!(same_port("/dev/ttyACM0", "/dev/ttyACM0") && !same_port("COM5", "COM55"));
    }

    #[cfg(windows)]
    #[test]
    fn a_ports_name_is_the_same_in_any_case_on_windows() {
        // Installed on a port typed in small letters, and listed in capitals.
        let (mut m, _) = keys_waiting();
        m.pending_firmware.as_mut().unwrap().port = "com5".into();
        assert!(matches!(m.send_usb("COM5"), Some(Op::SendUsb { bundle, .. }) if bundle.firmware.is_some()));
        assert!(matches!(&m.busy, Some(Busy::Sending { keys: Some(true), .. })));

        // Typed for a port in the list: called what the list calls it.
        let (mut m, _) = keys_waiting();
        m.enrol.ports = vec![port("COM5")];
        assert!(matches!(m.send_usb(" com5 "), Some(Op::SendUsb { port, .. }) if port == "COM5"));

        let (mut m, _) = connected(vec![]);
        ready_to_install(&mut m, false);
        m.enrol.ssid.set("Home");
        m.enrol.ports = vec![port("COM3"), port("COM5")];
        m.ask_install("com5");
        assert!(matches!(&m.confirm, Some(Confirm::Install { port, .. }) if port == "COM5"));
        assert!(matches!(m.confirm_yes(), Some(Op::Install(job)) if job.port == "COM5"));
    }

    /// A refresh with these displays, by id and name.
    fn with_displays(m: &Model, displays: &[(&str, &str)]) -> Refresh {
        let mut r = m.last.clone().unwrap();
        r.displays = displays
            .iter()
            .map(|(id, name)| {
                let mut d = display(id, vec![], "1.0.0", None);
                d.name = (*name).into();
                // Checked in, and as the display on USB says of itself.
                d.last_seen_at = Some(d.enrolled_at);
                d.device.as_mut().unwrap().hardware_revision = usb_display().device.hardware_revision;
                d
            })
            .collect();
        r
    }

    #[test]
    fn a_display_that_may_have_its_details_isnt_said_to_have_none() {
        for e in usb_errors() {
            let unsure = matches!(
                e,
                UsbError::Port(_)
                    | UsbError::NoAnswer
                    | UsbError::Stopped
                    | UsbError::Unexpected
                    | UsbError::AlreadyProvisioned
            );
            let words = format!("{e:?}");
            let (mut m, now) = keys_waiting();
            m.send_usb("COM5").unwrap();
            m.finish(Err(Failure::Usb(e)), now);
            let said = m.notice.clone().unwrap().detail;
            assert_eq!(
                said.contains("its own screen shows your pages"),
                unsure,
                "{words}: {said}"
            );
            // Neither what it asks before closing, nor what closing leaves, claims to know.
            m.escape();
            let (_, detail, _) = m.confirm.as_ref().unwrap().question();
            m.confirm_yes();
            let left = m.notice.clone().unwrap();
            assert_eq!(detail, left.detail);
            assert_eq!(
                detail.contains("no Wi-Fi or hub details"),
                !unsure,
                "{words}: {detail}"
            );
            assert_eq!(
                detail.contains("may not have received"),
                unsure,
                "{words}: {detail}"
            );
            assert_eq!(
                detail.contains("its own screen shows your pages"),
                unsure,
                "{words}: {detail}"
            );
            assert_eq!(
                left.title.contains("isn't set up"),
                !unsure,
                "{words}: {}",
                left.title
            );
        }

        // Nor when the details run out.
        let (mut m, now) = keys_waiting();
        m.send_usb("COM5").unwrap();
        m.finish(Err(Failure::Usb(UsbError::Stopped)), now);
        m.enrol.bundle.as_mut().unwrap().enrolment.expires_at = ts("2020-01-01T00:00:00Z");
        assert!(m.expire_setup(now));
        let n = m.notice.as_ref().unwrap();
        assert!(
            !n.title.contains("before they were sent")
                && n.detail.contains("its own screen shows your pages")
        );

        // Once in doubt, a later refusal doesn't settle it: another board may be on that port by then.
        let (mut m, now) = keys_waiting();
        for e in [UsbError::NoAnswer, UsbError::StorageFailed("x".into())] {
            m.send_usb("COM5").unwrap();
            m.finish(Err(Failure::Usb(e)), now);
        }
        m.set_up_another();
        assert!(m
            .notice
            .as_ref()
            .unwrap()
            .detail
            .contains("may not have received"));
    }

    #[test]
    fn an_install_whose_details_got_no_answer_says_what_to_look_for() {
        let (mut m, now) = connected(vec![]);
        running(&mut m);
        let (waiting, _) = keys_waiting();
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Usb {
                    error: Some(UsbError::NoAnswer),
                    bundle: Box::new(waiting.enrol.bundle.clone().unwrap()),
                },
                refresh: None,
                label: MakerName::Done,
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        let n = m.notice.clone().unwrap();
        assert!(!n.title.contains("weren't sent"), "{}", n.title);
        assert!(
            n.detail.contains("its own screen shows your pages"),
            "{}",
            n.detail
        );
        assert!(m.joined_meanwhile().is_empty());

        // One joins: said, by its name on the hub, and not taken for the one being set up.
        let r = with_displays(&m, &[("new", "Desk")]);
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert_eq!(m.joined_meanwhile(), ["Desk"]);
        assert!(m.enrol.stage == EnrolStage::Ready && m.pending_keys().is_some());
        // Still said after another try.
        m.send_usb("COM5").unwrap();
        m.finish(Err(Failure::Usb(UsbError::AlreadyProvisioned)), now);
        assert_eq!(m.joined_meanwhile(), ["Desk"]);

        // Not when the display is known to have nothing.
        let (mut m, now) = keys_waiting();
        let r = with_displays(&m, &[("new", "Hall")]);
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(m.joined_meanwhile().is_empty());
        // Nor one that was there before the send that went unanswered.
        m.send_usb("COM5").unwrap();
        m.finish(Err(Failure::Usb(UsbError::Stopped)), now);
        assert!(m.joined_meanwhile().is_empty());
    }

    #[test]
    fn setup_details_have_the_network_that_was_checked() {
        let (mut m, now) = keys_waiting();
        m.enrol.stage = EnrolStage::Form;
        m.enrol.bundle = None;
        m.enrol.ssid.set("Home");
        m.enrol.password.set("long enough");
        m.create_setup().unwrap();
        // Changed while the hub makes them.
        m.enrol.ssid.clear();
        m.enrol.password.set("other");
        m.finish(
            Ok(Outcome::Enrolment {
                grant: grant(),
                refresh: None,
            }),
            now,
        );
        let wifi = m.enrol.bundle.as_ref().unwrap().wifi.as_ref().expect("a network");
        assert!(wifi.ssid == "Home" && wifi.password == "long enough");
        assert!(m.enrol.password.text.is_empty());

        // Nor does a try that failed leave its network for the next one.
        let (mut m, now) = connected(vec![]);
        m.open_enrol();
        m.enrol.ssid.set("Home");
        m.create_setup().unwrap();
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        m.enrol.ssid.set("Shed");
        m.create_setup().unwrap();
        m.finish(
            Ok(Outcome::Enrolment {
                grant: grant(),
                refresh: None,
            }),
            now,
        );
        let wifi = m.enrol.bundle.as_ref().unwrap().wifi.as_ref().unwrap();
        assert!(wifi.ssid == "Shed" && wifi.password.is_empty());
    }

    #[test]
    fn setup_details_made_again_after_an_install_go_to_its_port_by_themselves() {
        let (mut m, now) = keys_waiting();
        assert!(
            m.first_send().is_none(),
            "sending these again is for the person to say"
        );
        m.enrol.bundle.as_mut().unwrap().enrolment.expires_at = ts("2020-01-01T00:00:00Z");
        assert!(m.expire_setup(now));
        m.enrol.ssid.set("Home");
        m.submit_details().unwrap();
        assert!(m.first_send().is_none(), "not before they are made");
        m.finish(
            Ok(Outcome::Enrolment {
                grant: grant(),
                refresh: None,
            }),
            now,
        );
        let Some(Op::SendUsb { port, bundle, .. }) = m.first_send() else {
            panic!("sent")
        };
        assert!(port == "COM5" && bundle.firmware.is_some(), "with their keys");
        m.finish(Err(Failure::Usb(UsbError::Stopped)), now);
        assert!(m.first_send().is_none(), "once");
    }

    /// Every way a request to the hub can fail.
    fn client_errors() -> Vec<ClientError> {
        use hub_protocol::ErrorCode::*;
        let status = |code| ClientError::Status {
            status: 400,
            body: Some(hub_protocol::ErrorBody::new(code, "why")),
        };
        let mut out = vec![
            ClientError::AddressRefused("no".into()),
            ClientError::Unreachable("x".into()),
            ClientError::NameNotFound {
                host: "raspberrypi.local".into(),
                detail: "x".into(),
            },
            ClientError::IdentityMismatch,
            ClientError::Timeout,
            ClientError::Status {
                status: 500,
                body: None,
            },
            ClientError::TooLarge(1),
            ClientError::Malformed("x".into()),
            ClientError::Invalid("x".into()),
        ];
        out.extend(
            [
                BadRequest,
                Conflict,
                EnrolmentExpired,
                EnrolmentUsed,
                Forbidden,
                IncompatibleVersion,
                NotFound,
                RateLimited,
                Unavailable,
            ]
            .map(status),
        );
        out
    }

    #[test]
    fn only_a_hub_that_answers_again_takes_back_that_it_couldnt_be_reached() {
        let refresh = |m: &mut Model, now| {
            m.busy = None;
            let r = m.last.clone().unwrap();
            m.refresh().unwrap();
            m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        };
        let unreachable = |e: &ClientError| e.is_connection() && !matches!(e, ClientError::IdentityMismatch);
        let mut why: Vec<(Failure, bool)> = client_errors()
            .into_iter()
            .map(|e| {
                let gone = unreachable(&e);
                (Failure::Client(e), gone)
            })
            .collect();
        why.extend(usb_errors().into_iter().map(|e| (Failure::Usb(e), false)));
        why.extend([
            (Failure::Store("x".into()), false),
            (Failure::Settings("x".into()), false),
            (Failure::File("x".into()), false),
            (Failure::ReadFile("x".into()), false),
            (Failure::Package("x".into()), false),
            (
                Failure::Install(InstallError::Board {
                    error: BoardError::Busy("x".into()),
                    erased: true,
                }),
                false,
            ),
        ]);
        let mut wrong = Vec::new();
        for (f, clears) in why {
            let words = format!("{f:?}");
            let (mut m, now) = connected(vec![]);
            m.busy = Some(Busy::Saving {
                done: "Saved.".into(),
            });
            m.finish(Err(f), now);
            // Being told to pair again is on a screen of its own.
            if m.needs_pairing {
                continue;
            }
            assert!(m.notice.is_some(), "{words}");
            refresh(&mut m, now);
            if m.notice.is_none() != clears {
                wrong.push(words);
            }
        }
        // A send that the display didn't answer, with its dialog open.
        for e in usb_errors() {
            let words = format!("a send: {e:?}");
            let (mut m, now) = connected(vec![]);
            m.open_enrol();
            m.enrol.bundle = keys_waiting().0.enrol.bundle;
            m.enrol.stage = EnrolStage::Ready;
            m.send_usb("COM5").unwrap();
            m.finish(Err(Failure::Usb(e)), now);
            refresh(&mut m, now);
            if m.notice.is_none() {
                wrong.push(words);
            }
            m.escape();
            assert!(m.notice.is_none(), "it goes with its dialog");
        }
        // An install that worked, but the hub couldn't make the details.
        for e in client_errors() {
            let words = format!("after an install: {e:?}");
            let (mut m, now) = connected(vec![]);
            running(&mut m);
            m.finish(
                Ok(Outcome::Installed {
                    after: AfterFlash::Hub(e),
                    refresh: None,
                    label: MakerName::Unreachable,
                    grant: None,
                    still_in_use: None,
                    chip_code: None,
                }),
                now,
            );
            refresh(&mut m, now);
            if m.notice.is_none() {
                wrong.push(words);
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_refresh_that_works_settles_what_an_earlier_one_said() {
        for e in client_errors() {
            let words = format!("{e:?}");
            let settled = !matches!(e, ClientError::IdentityMismatch);
            let (mut m, now) = connected(vec![]);
            let r = m.last.clone().unwrap();
            m.refresh().unwrap();
            m.finish(Err(Failure::Client(e)), now);
            if m.needs_pairing {
                continue;
            }
            m.refresh().unwrap();
            m.finish(Ok(Outcome::Refreshed(Some(r))), now);
            assert_eq!(m.notice.is_none(), settled, "{words}");
        }
    }

    #[test]
    fn details_sent_to_another_port_say_the_display_installed_on_isnt_set_up() {
        for unsure in [false, true] {
            let (mut m, now) = keys_waiting();
            if unsure {
                m.send_usb("COM5").unwrap();
                m.finish(Err(Failure::Usb(UsbError::NoAnswer)), now);
            }
            m.send_usb("COM7").unwrap();
            m.finish(Ok(Outcome::Sent(usb_display())), now);
            let n = m.notice.clone().unwrap();
            for part in ["COM7", "COM5", "Desk", "keys", "over USB"] {
                assert!(n.detail.contains(part), "{part}: {}", n.detail);
            }
            assert_eq!(n.tone, Tone::Problem);
            // It stays once the dialog closes, whether or not that display joined first.
            let mut joined = with_displays(&m, &[("new", "Hall")]);
            m.refresh().unwrap();
            m.finish(Ok(Outcome::Refreshed(Some(joined.clone()))), now);
            joined.displays[0].name = "Desk".into();
            m.refresh().unwrap();
            m.finish(Ok(Outcome::Refreshed(Some(joined))), now);
            m.escape();
            assert!(!m.enrol.open && m.confirm.is_none());
            assert_eq!(m.notice.as_ref(), Some(&n));
        }
        // On the port it was installed through there is nothing more to say, even with its keys left out.
        let (mut m, now) = keys_waiting();
        m.include_pending_keys(false);
        m.send_usb("COM5").unwrap();
        m.finish(Ok(Outcome::Sent(usb_display())), now);
        assert_eq!(m.notice.as_ref().unwrap().tone, Tone::Done);
    }

    #[test]
    fn closing_once_the_display_may_have_joined_agrees_with_what_the_dialog_said() {
        let joined = || {
            let (mut m, now) = keys_waiting();
            m.send_usb("COM5").unwrap();
            m.finish(Err(Failure::Usb(UsbError::NoAnswer)), now);
            let r = with_displays(&m, &[("new", "Desk")]);
            m.refresh().unwrap();
            m.finish(Ok(Outcome::Refreshed(Some(r))), now);
            assert_eq!(m.joined_meanwhile(), ["Desk"]);
            m
        };
        let told = |m: &Model| {
            let n = m.notice.as_ref().expect("it says what it knows");
            assert!(!n.title.contains("may not be set up"), "{}", n.title);
            assert!(n.detail.contains("COM5") && n.title.contains("Desk"), "{n:?}");
            assert!(n.detail.contains("it has its setup details"), "{}", n.detail);
            assert!(!n.detail.contains("is set up"), "that isn't known: {}", n.detail);
        };
        let mut m = joined();
        m.escape();
        assert!(m.confirm.is_none(), "{:?}", m.confirm);
        assert!(!m.enrol.open && m.pending_keys().is_none());
        told(&m);
        let mut m = joined();
        m.set_up_another();
        assert!(m.enrol.open);
        told(&m);
    }

    #[test]
    fn a_long_download_is_never_taken_for_something_the_hub_didnt_say() {
        let (mut m, now) = with_firmware();
        let mut o = offer("downloading", None);
        o.updated_at = ts("2026-11-10T19:59:30Z");
        give_offer(&mut m, o);
        let phase = |m: &Model, at| m.display_firmware("d", at).unwrap().offer.unwrap().1;
        let later = now + std::time::Duration::from_secs(3600);
        assert_eq!(phase(&m, now), Phase::Downloading);
        assert_eq!(phase(&m, later), Phase::Downloading, "while the hub answers");
        m.refresh().unwrap();
        m.finish(Err(Failure::Client(ClientError::Timeout)), later);
        assert_eq!(m.online, Some(false));
        assert_eq!(phase(&m, later), Phase::Downloading, "and while it doesn't");
    }

    #[test]
    fn firmware_for_other_hardware_is_said_before_the_display_is_erased() {
        let ask = |revision: &str, named: bool| {
            let (mut m, _) = with_firmware();
            m.last.as_mut().unwrap().displays[0]
                .device
                .as_mut()
                .unwrap()
                .hardware_revision = revision.into();
            if named {
                m.open_reinstall("d");
            } else {
                m.open_install();
            }
            ready_to_install(&mut m, false);
            m.enrol.ssid.set("Home");
            m.ask_install("COM5");
            format!("{:?}", m.confirm.expect("the question"))
        };
        let made_for = usb_package("esp32s3", false)
            .0
            .checked
            .manifest
            .hardware_revisions[0]
            .clone();
        let warning = "isn't made for D's hardware";
        assert!(!ask(&made_for, true).contains(warning));
        assert!(ask("rev-z", true).contains(warning), "{}", ask("rev-z", true));
        assert!(!ask("rev-z", false).contains(warning), "no display was named");
    }

    #[test]
    fn a_display_with_another_name_isnt_the_one_just_set_up() {
        let (mut m, now) = connected(vec![]);
        m.open_enrol();
        m.enrol.name.set("  Hall ");
        m.enrol.ssid.set("Home");
        m.create_setup().unwrap();
        m.finish(
            Ok(Outcome::Enrolment {
                grant: grant(),
                refresh: None,
            }),
            now,
        );
        m.send_usb("COM5").unwrap();
        m.finish(Ok(Outcome::Sent(usb_display())), now);
        // Added from another computer just before, which this app hadn't heard of yet.
        let r = with_displays(&m, &[("k", "Kitchen")]);
        m.refresh().unwrap();
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(
            matches!(m.enrol.stage, EnrolStage::Waiting { .. }),
            "{:?}",
            m.enrol.stage
        );
        let r = with_displays(&m, &[("k", "Kitchen"), ("h", "Hall")]);
        m.refresh().unwrap();
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert_eq!(m.enrol.stage, EnrolStage::Joined { name: "Hall".into() });
    }

    #[test]
    fn a_reinstalled_display_offers_to_remove_its_old_card_once_it_is_back() {
        for sent in [true, false] {
            let (mut m, now) = with_firmware();
            m.open_reinstall("d");
            running(&mut m);
            let after = if sent {
                AfterFlash::Sent(usb_display())
            } else {
                AfterFlash::Usb {
                    error: Some(UsbError::StorageFailed("full".into())),
                    bundle: Box::new(keys_waiting().0.enrol.bundle.unwrap()),
                }
            };
            m.finish(
                Ok(Outcome::Installed {
                    after,
                    refresh: None,
                    label: MakerName::Done,
                    grant: None,
                    still_in_use: None,
                    chip_code: None,
                }),
                now,
            );
            if !sent {
                m.send_usb("COM5").unwrap();
                m.finish(Ok(Outcome::Sent(usb_display())), now);
            }
            assert_eq!(m.old_card(), None, "not before it is back");
            // The hub gives it a new id, and the same name.
            let r = with_displays(&m, &[("d", "D"), ("new", "D")]);
            m.refresh().unwrap();
            m.finish(Ok(Outcome::Refreshed(Some(r))), now);
            assert_eq!(m.enrol.stage, EnrolStage::Joined { name: "D".into() });
            assert_eq!(m.old_card(), Some(("d".into(), "D".into())));
            m.ask_remove_old();
            let (title, detail, _) = m.confirm.as_ref().unwrap().question();
            assert!(title.contains("the old D"), "{title}");
            assert!(detail.contains("BOOT"), "{detail}");
            assert!(matches!(m.confirm_yes(), Some(Op::RemoveOld { id, .. }) if id == "d"));
            let r = with_displays(&m, &[("new", "D")]);
            m.finish(Ok(Outcome::Refreshed(Some(r))), now);
            assert_eq!(m.old_card(), None);
        }
        // An ordinary install replaces nothing.
        let (mut m, now) = with_firmware();
        m.open_install();
        running(&mut m);
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Sent(usb_display()),
                refresh: None,
                label: MakerName::Done,
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        let r = with_displays(&m, &[("d", "D"), ("new", "Desk")]);
        m.refresh().unwrap();
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(matches!(m.enrol.stage, EnrolStage::Joined { .. }) && m.old_card().is_none());
    }

    /// A reinstall started from D's menu, on a hub that can give the new display D's place, up to its details.
    fn reinstalling_d() -> (Model, Instant) {
        let (mut m, now) = with_firmware();
        let hub = m.last.as_mut().unwrap();
        hub.status.version = DISPLAYS_HUB.into();
        hub.ticks.insert("d".into(), vec!["bus".into(), "power".into()]);
        m.open_reinstall("d");
        m.online = Some(true);
        ready_to_install(&mut m, false);
        m.enrol.port = Some("COM5".into());
        m.enrol.ssid.set("Home");
        (m, now)
    }

    fn install_job(m: &mut Model) -> (String, InstallJob) {
        m.ask_install("COM5");
        let words = asked(m);
        let Some(Op::Install(job)) = m.confirm_yes() else {
            panic!("an install")
        };
        (words, *job)
    }

    #[test]
    fn a_reinstalled_display_takes_its_own_place_and_is_said_to_only_once_it_has() {
        let (mut m, now) = reinstalling_d();
        let (words, job) = install_job(&mut m);
        assert_eq!(job.replaces.as_deref(), Some("d"));
        // The question says what happens if another display is on the port.
        for part in ["It takes D's place on the hub", "D would lose access"] {
            assert!(words.contains(part), "{part}: {words}");
        }
        m.enrol.grant = Some("g".into());
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Sent(usb_display()),
                refresh: None,
                label: MakerName::Done,
                grant: Some("g".into()),
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        assert_eq!(m.kept_its_place(), None, "it isn't back yet");
        let mut r = with_displays(&m, &[("new", "D")]);
        r.ticks = [("new".to_string(), vec!["power".to_string(), "bus".into()])].into();
        m.note_used(&[("g".to_string(), "new".to_string())].into());
        m.refresh().unwrap();
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(matches!(m.enrol.stage, EnrolStage::Joined { .. }));
        assert_eq!(m.kept_its_place(), Some("D"));
        assert_eq!(m.old_card(), None, "nothing is left to remove");
        // Not if its pages aren't the ones it had, or the old one is still there.
        let ticks = &mut m.last.as_mut().unwrap().ticks;
        ticks.insert("new".into(), vec!["bus".into()]);
        assert_eq!(m.kept_its_place(), None);
        let mut r = with_displays(&m, &[("d", "D"), ("new", "D")]);
        r.ticks.insert("new".into(), vec!["bus".into(), "power".into()]);
        m.last = Some(r);
        assert_eq!(m.kept_its_place(), None);
    }

    #[test]
    fn a_display_keeps_its_place_only_when_the_board_may_be_it() {
        // An older hub can't do it: nothing is said, and the old card is offered for removal as before.
        let (mut m, _) = reinstalling_d();
        m.last.as_mut().unwrap().status.version = "0.1.1".into();
        let (words, job) = install_job(&mut m);
        assert!(
            job.replaces.is_none() && !words.contains("place on the hub"),
            "{words}"
        );
        // Nor does an ordinary install take one.
        let (mut m, _) = reinstalling_d();
        m.enrol.display = None;
        assert!(install_job(&mut m).1.replaces.is_none());
    }

    #[test]
    fn details_made_after_the_install_take_the_place_unless_the_old_display_is_still_in_use() {
        let (mut m, now) = reinstalling_d();
        install_job(&mut m);
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Hub(ClientError::Timeout),
                refresh: None,
                label: MakerName::Done,
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        assert_eq!(m.takes_place_of().as_deref(), Some("d"));
        // Kept when it is set up again after no check-in.
        m.set_up_again();
        assert_eq!(m.takes_place_of().as_deref(), Some("d"));
        // It checks in: another board was on the port, and the real one mustn't lose access.
        let hub = m.last.as_mut().unwrap();
        hub.displays[0].last_seen_at = Some(hub.status.now.plus_seconds(3600));
        assert_eq!(m.takes_place_of(), None);
    }

    /// D was installed on again but didn't check in, and is being set up again: up to another install.
    fn setting_d_up_again() -> Model {
        let (mut m, now) = reinstalling_d();
        install_job(&mut m);
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Sent(usb_display()),
                refresh: None,
                label: MakerName::Done,
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        m.set_up_again();
        assert!(m.enrol.display.is_none());
        m.enrol.port = Some("COM5".into());
        m
    }

    fn install_again(m: &mut Model) {
        m.enrol.route = Route::Install;
        ready_to_install(m, false);
        m.enrol.ssid.set("Home");
    }

    #[test]
    fn the_erase_question_after_set_up_again_names_the_display_whose_place_is_taken() {
        let mut m = setting_d_up_again();
        install_again(&mut m);
        let (words, job) = install_job(&mut m);
        assert_eq!(job.replaces.as_deref(), Some("d"));
        for part in ["It takes D's place on the hub", "D would lose access"] {
            assert!(words.contains(part), "{part}: {words}");
        }
        // The old display is in use after all: nothing is said, and nothing is taken.
        let in_use = |m: &mut Model| {
            let hub = m.last.as_mut().unwrap();
            hub.displays[0].last_seen_at = Some(hub.status.now.plus_seconds(3600));
        };
        let mut m = setting_d_up_again();
        in_use(&mut m);
        install_again(&mut m);
        let (words, job) = install_job(&mut m);
        assert!(
            job.replaces.is_none() && !words.contains("lose access"),
            "{words}"
        );
        // Nor is it taken if that turns out while the question is open.
        let mut m = setting_d_up_again();
        install_again(&mut m);
        m.ask_install("COM5");
        in_use(&mut m);
        assert!(matches!(m.confirm_yes(), Some(Op::Install(job)) if job.replaces.is_none()));
    }

    #[test]
    fn an_install_takes_no_place_that_its_question_didnt_name() {
        let (mut m, _) = reinstalling_d();
        let version = |m: &mut Model, v: &str| m.last.as_mut().unwrap().status.version = v.into();
        version(&mut m, "0.1.1");
        m.ask_install("COM5");
        assert!(!asked(&m).contains("lose access"));
        // The hub was updated while the question was open.
        version(&mut m, DISPLAYS_HUB);
        assert!(matches!(m.confirm_yes(), Some(Op::Install(job)) if job.replaces.is_none()));
        assert!(m.enrol.place.is_none(), "nor do any details made later");
    }

    #[test]
    fn setup_details_that_take_a_place_say_so_first() {
        let mut m = setting_d_up_again();
        let says = |m: &Model| {
            let words = m.place_warning();
            assert_eq!(words.is_some(), m.takes_place_of().is_some());
            words.is_some_and(|w| w.contains("If this display isn't D") && w.contains("D would lose access"))
        };
        assert!(says(&m));
        // The same for a file.
        m.save_as_file();
        assert!(says(&m));
        let hub = m.last.as_mut().unwrap();
        hub.displays[0].last_seen_at = Some(hub.status.now.plus_seconds(3600));
        assert!(!says(&m));
        let (mut m, _) = with_firmware();
        m.open_enrol();
        assert!(!says(&m));
    }

    #[test]
    fn the_hub_is_asked_for_the_place_and_which_display_used_the_code() {
        let (mut m, now) = reinstalling_d();
        install_job(&mut m);
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Hub(ClientError::Timeout),
                refresh: None,
                label: MakerName::Done,
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        m.enrol.ssid.set("Home");
        let Some(Op::NewEnrolment { replaces, .. }) = m.create_setup() else {
            panic!("setup details: {:?}", m.form_error())
        };
        assert_eq!(replaces.as_deref(), Some("d"));
        let grant = hub_core::api::EnrolmentGrant {
            id: Some("g".into()),
            ..grant()
        };
        m.finish(Ok(Outcome::Enrolment { grant, refresh: None }), now);
        m.send_usb("COM5").unwrap();
        m.finish(Ok(Outcome::Sent(usb_display())), now);
        let Some(Op::Refresh { codes }) = m.refresh() else {
            panic!("a refresh")
        };
        assert_eq!(codes, ["g"]);
        // Two alike, and the hub says which.
        let mut r = with_displays(&m, &[("other", "D"), ("new", "D")]);
        r.ticks.insert("new".into(), vec!["bus".into(), "power".into()]);
        r.used.insert("g".into(), "new".into());
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert_eq!(m.enrol.stage, EnrolStage::Joined { name: "D".into() });
        assert_eq!(m.kept_its_place(), Some("D"));
        // The Rename dialog's own problems are said in it, and Escape closes it.
        m.escape();
        m.open_rename("new");
        assert!(m.form_in_dialog());
        m.escape();
        assert!(m.rename.is_none());
    }

    #[test]
    fn an_update_has_a_third_step_only_with_a_hub_that_reports_it() {
        let (mut m, now) = with_firmware();
        m.last.as_mut().unwrap().status.version = "0.1.1".into();
        assert_eq!(m.update_step(&Phase::Waiting), Some((0, 2)));
        assert_eq!(m.update_step(&Phase::Downloading), Some((1, 2)));
        m.last.as_mut().unwrap().status.version = DISPLAYS_HUB.into();
        assert_eq!(m.update_step(&Phase::Waiting), Some((0, 3)));
        assert_eq!(m.update_step(&Phase::Downloading), Some((1, 3)));
        assert_eq!(m.update_step(&Phase::Sent), Some((2, 3)));
        assert_eq!(m.update_step(&Phase::Going("new".into())), None);
        // Once it is sent, it can't be cancelled, but one that takes too long can still be given up on.
        let mut o = offered("1.3.0-beta.1", "downloading");
        o.sent_at = Some(o.updated_at);
        give_offer(&mut m, o);
        let fw = m.display_firmware("d", now).unwrap();
        assert!(!fw.can_cancel() && !m.update_overdue(&fw));
        m.last.as_mut().unwrap().status.now = ts("2026-11-10T20:20:00Z");
        assert!(m.update_overdue(&fw));
    }

    #[test]
    fn a_file_chosen_while_the_hub_is_checked_isnt_lost() {
        use crate::model::Picked;
        let done = |m: &mut Model, now| {
            let r = m.last.clone().unwrap();
            m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        };
        let file = || PathBuf::from("x.dhfw");
        let (mut m, now) = with_firmware();
        m.refresh().unwrap();
        assert!(m.pick(Picked::Upload(file())).is_none());
        assert!(m.take_picked().is_none(), "still busy");
        done(&mut m, now);
        assert!(matches!(m.take_picked(), Some(Op::UploadFirmware { .. })));

        // What was said stays until it starts.
        let (mut m, now) = with_firmware();
        m.open_install();
        m.notice = Some(Guidance::done("Saved", ""));
        m.refresh().unwrap();
        assert!(m.pick(Picked::Package(file(), m.enrol.opened)).is_none() && m.notice.is_some());
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        assert!(matches!(m.take_picked(), Some(Op::LoadPackage { .. })));
        assert!(m.take_picked().is_none(), "once");

        let (mut m, now) = file_ready();
        m.refresh().unwrap();
        assert!(m
            .pick(Picked::SetupFile("setup.json".into(), m.enrol.details))
            .is_none());
        done(&mut m, now);
        assert!(matches!(m.take_picked(), Some(Op::SaveBundle { .. })));

        // Not for a dialog that has closed since.
        let (mut m, now) = with_firmware();
        m.open_install();
        m.refresh().unwrap();
        m.pick(Picked::Package(file(), m.enrol.opened));
        m.close_enrol();
        done(&mut m, now);
        assert!(m.take_picked().is_none());
    }

    #[test]
    fn closing_the_window_asks_while_firmware_is_installing() {
        let (mut m, now) = connected(vec![]);
        assert!(m.may_close());
        ready_to_install(&mut m, false);
        assert!(m.may_close(), "nothing is written yet");
        running(&mut m);
        assert!(!m.may_close());
        let (_, detail, _) = m.confirm.as_ref().unwrap().question();
        assert!(detail.contains("COM5") && detail.contains("without working Display firmware"));
        m.confirm_no();
        assert!(!m.closing && !m.may_close());
        assert!(m.confirm_yes().is_none() && m.closing);

        // It finishes while the question is open.
        let (mut m, _) = connected(vec![]);
        running(&mut m);
        m.may_close();
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Sent(usb_display()),
                refresh: None,
                label: MakerName::Done,
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        assert!(m.confirm.is_none() && m.may_close());
    }

    #[test]
    fn an_open_section_of_key_details_doesnt_outlive_its_hub() {
        let (mut m, now) = with_firmware();
        m.key_details = Some("k".into());
        m.finish(Ok(Outcome::Forgotten), now);
        assert!(m.key_details.is_none());
        let (mut m, _) = with_firmware();
        m.key_details = Some("k".into());
        m.pair_again();
        assert!(m.key_details.is_none());
    }

    /// A page with a change that hasn't been saved.
    fn with_a_changed_page() -> (Model, Instant) {
        let (mut m, now) = connected(vec![page("bins", Source::Manual)]);
        let title = m.pages()[0].title.clone();
        m.begin_edit("bins", now);
        m.edit.as_mut().unwrap().title.set("Rubbish");
        assert_eq!(m.changed_pages(), [title]);
        (m, now)
    }

    fn asked(m: &Model) -> String {
        let (title, detail, _) = m.confirm.as_ref().expect("a question").question();
        format!("{title} {detail}")
    }

    /// An install that has written the firmware, though the display said no to its details.
    fn installed_without_details() -> Outcome {
        Outcome::Installed {
            after: AfterFlash::Usb {
                error: Some(UsbError::StorageFailed("full".into())),
                bundle: Box::new(keys_waiting().0.enrol.bundle.unwrap()),
            },
            refresh: None,
            label: MakerName::Done,
            grant: None,
            still_in_use: None,
            chip_code: None,
        }
    }

    #[test]
    fn closing_while_firmware_is_installing_names_the_changes_it_would_lose_too() {
        let (mut m, _) = with_a_changed_page();
        let title = m.pages()[0].title.clone();
        running(&mut m);
        assert!(!m.may_close());
        let words = asked(&m);
        assert!(
            words.contains("COM5") && words.contains(&format!("Your changes to {title}")),
            "{words}"
        );
    }

    #[test]
    fn closing_the_window_asks_about_a_display_whose_setup_isnt_finished() {
        let (mut m, _) = keys_waiting();
        assert!(!m.may_close());
        let words = asked(&m);
        m.confirm_no();
        m.escape();
        let (_, detail, _) = m.confirm.as_ref().unwrap().question();
        assert!(words.contains(&detail), "the same truth: {words}");

        // While the details are on their way, nobody knows whether they have arrived.
        let (mut m, now) = keys_waiting();
        m.send_usb("COM5").unwrap();
        assert!(!m.may_close());
        assert!(asked(&m).contains("may not have received"), "{}", asked(&m));
        // They have by the time it is answered.
        m.finish(Ok(Outcome::Sent(usb_display())), now);
        assert!(m.confirm.is_none() && m.may_close());

        // Nor does it hide changes to pages.
        let (mut m, now) = with_a_changed_page();
        let title = m.pages()[0].title.clone();
        running(&mut m);
        m.finish(Ok(installed_without_details()), now);
        assert!(!m.may_close());
        assert!(
            asked(&m).contains("Desk") && asked(&m).contains(&title),
            "{}",
            asked(&m)
        );
    }

    #[test]
    fn the_install_question_gives_an_unknown_makers_key_once() {
        let (mut m, _) = connected(vec![]);
        ready_to_install(&mut m, false);
        m.enrol.ssid.set("Home");
        let print = m.install_signer().unwrap().fingerprint;
        m.ask_install("COM5");
        let words = asked(&m);
        assert_eq!(words.matches(&print).count(), 1, "{words}");
        assert_eq!(words.matches("doesn't know").count(), 1, "{words}");
        assert!(
            words.contains("signed by the key that signed this Display firmware file"),
            "{words}"
        );
    }

    #[test]
    fn a_question_about_closing_follows_what_has_happened_since() {
        let (mut m, now) = connected(vec![]);
        running(&mut m);
        m.may_close();
        assert!(asked(&m).contains("Closing the app stops the install"));
        m.finish(Ok(installed_without_details()), now);
        let words = asked(&m);
        assert!(!words.contains("stops the install"), "{words}");
        assert!(words.contains("no Wi-Fi or hub details"), "{words}");
        assert!(m.confirm_yes().is_none() && m.closing);
    }

    #[test]
    fn an_old_card_that_is_still_in_use_isnt_offered_for_removal() {
        let (mut m, now) = with_firmware();
        m.open_reinstall("d");
        running(&mut m);
        m.finish(
            Ok(Outcome::Installed {
                after: AfterFlash::Sent(usb_display()),
                refresh: None,
                label: MakerName::Done,
                grant: None,
                still_in_use: None,
                chip_code: None,
            }),
            now,
        );
        let both = |m: &Model, seen: Option<i64>| {
            let mut r = with_displays(m, &[("d", "D"), ("new", "D")]);
            r.displays[0].last_seen_at = seen.map(|s| r.status.now.plus_seconds(s));
            r
        };
        let refresh = |m: &mut Model, r| {
            m.busy = None;
            m.refresh().unwrap();
            m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        };
        // Last seen before the install began.
        let r = both(&m, Some(-600));
        refresh(&mut m, r);
        assert!(m.old_card().is_some());
        m.ask_remove_old();
        let words = asked(&m);
        assert!(!words.contains("no display uses it"), "{words}");
        for part in [
            "loses access straight away",
            "BOOT button for 10 seconds",
            "hasn't checked in since",
        ] {
            assert!(words.contains(part), "{part}: {words}");
        }
        // It checks in after all: another board was on the port. The question goes too.
        let r = both(&m, Some(60));
        refresh(&mut m, r);
        assert_eq!(m.old_card(), None);
        assert!(m.confirm.is_none(), "{:?}", m.confirm);
        m.ask_remove_old();
        assert!(m.confirm.is_none());
    }

    #[test]
    fn only_a_display_with_the_right_name_may_be_the_one_whose_details_got_no_answer() {
        let (mut m, now) = keys_waiting();
        m.send_usb("COM5").unwrap();
        m.finish(Err(Failure::Usb(UsbError::NoAnswer)), now);
        let r = with_displays(&m, &[("k", "Kitchen")]);
        m.refresh().unwrap();
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(m.joined_meanwhile().is_empty());
        m.escape();
        assert!(matches!(m.confirm, Some(Confirm::StopSetup { unsure: true, .. })));
        m.confirm_no();

        // The name it went out with counts, not one typed since.
        m.enrol.stage = EnrolStage::Form;
        m.enrol.name.set("Hall");
        m.enrol.ssid.set("Home");
        m.create_setup().unwrap();
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        for (name, joined) in [("Hall", false), ("Desk", true)] {
            let r = with_displays(&m, &[("k", "Kitchen"), ("new", name)]);
            m.busy = None;
            m.refresh().unwrap();
            m.finish(Ok(Outcome::Refreshed(Some(r))), now);
            assert_eq!(!m.joined_meanwhile().is_empty(), joined, "{name}");
        }
    }

    #[test]
    fn starting_something_in_a_dialog_clears_the_last_problem_there() {
        let old = || {
            Some(Guidance {
                tone: Tone::Problem,
                title: "The last try failed".into(),
                detail: String::new(),
                next: Next::None,
            })
        };
        type Start = fn(&mut Model) -> bool;
        let starts: [(&str, Start); 8] = [
            ("helper", |m| {
                m.open_helper();
                m.notice = None;
                true
            }),
            ("publisher", |m| {
                m.open_publisher();
                m.fw.publisher_label.set("Kea");
                true
            }),
            ("setup", |m| {
                m.open_enrol();
                m.enrol.ssid.set("Home");
                true
            }),
            ("send", |m| {
                *m = keys_waiting().0;
                true
            }),
            ("save", |m| {
                *m = file_ready().0;
                true
            }),
            ("load", |m| {
                m.open_install();
                true
            }),
            ("install", |m| {
                m.open_install();
                ready_to_install(m, false);
                m.enrol.ssid.set("Home");
                m.ask_install("COM5");
                true
            }),
            ("page", |m| {
                m.section = Section::Pages;
                m.open_helper_page();
                let f = m.add.helper_page.as_mut().unwrap();
                f.title.set("Bus");
                f.feed.set("bus");
                true
            }),
        ];
        for (what, ready) in starts {
            let (mut m, _) = connected(vec![]);
            assert!(ready(&mut m));
            let go = |m: &mut Model| match what {
                "helper" => m.create_helper(),
                "publisher" => m.create_publisher(),
                "setup" => m.create_setup(),
                "send" => m.send_usb("COM5"),
                "save" => m.save_bundle("x.json".into()),
                "load" => m.load_package(PackageSource::File("x".into())),
                "install" => m.confirm_yes(),
                _ => m.submit_helper_page(),
            };
            m.notice = old();
            assert!(go(&mut m).is_some(), "{what} starts");
            assert_eq!(m.notice, None, "{what}");
        }
    }

    #[test]
    fn a_file_that_came_to_nothing_never_hides_why_the_computer_must_be_paired_again() {
        use crate::model::Picked;
        let (mut m, now) = keys_waiting();
        m.refresh().unwrap();
        m.pick(Picked::SetupFile("setup.json".into(), m.enrol.details));
        let revoked = ClientError::Status {
            status: 401,
            body: Some(hub_protocol::ErrorBody::new(
                hub_protocol::ErrorCode::TokenRevoked,
                "revoked",
            )),
        };
        m.finish(Err(Failure::Client(revoked)), now);
        assert!(m.needs_pairing && m.take_picked().is_none());
        let said = format!("{:?}", m.notice);
        for part in [
            "isn't connected to the hub any more",
            "Desk's Display firmware is installed",
            "wasn't saved",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
        // One chosen only now is no reason to hide it either.
        m.pick(Picked::Upload("x.dhfw".into()));
        let said = format!("{:?}", m.notice);
        assert!(
            said.contains("isn't connected to the hub any more") && said.contains("wasn't added"),
            "{said}"
        );
        // Nor one that a check that failed is said beside.
        let (mut m, now) = with_firmware();
        m.open_install();
        m.refresh().unwrap();
        m.pick(Picked::Package("x.dhfw".into(), m.enrol.opened));
        m.close_enrol();
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        assert!(m.take_picked().is_none());
        let said = format!("{:?}", m.notice);
        assert!(
            said.contains("Can't reach the hub") && said.contains("wasn't loaded"),
            "{said}"
        );
    }

    #[test]
    fn a_place_chosen_for_one_displays_setup_file_is_never_used_for_anothers() {
        use crate::model::Picked;
        let details = |m: &mut Model, name: &str, now| {
            m.open_enrol();
            m.enrol.name.set(name);
            m.enrol.ssid.set("Home");
            m.create_setup().unwrap();
            m.finish(
                Ok(Outcome::Enrolment {
                    grant: grant(),
                    refresh: None,
                }),
                now,
            );
        };
        let (mut m, now) = connected(vec![]);
        details(&mut m, "Hall", now);
        let hall = Picked::SetupFile("hall.json".into(), m.enrol.details);
        m.close_enrol();
        details(&mut m, "Kitchen", now);
        assert!(m.pick(hall).is_none(), "Kitchen's details, in Hall's file");
        assert!(m.notice.as_ref().unwrap().title.contains("wasn't saved"));

        let (mut m, _) = with_firmware();
        m.open_install();
        let first = Picked::Package("x.dhfw".into(), m.enrol.opened);
        m.close_enrol();
        m.open_reinstall("d");
        assert!(m.pick(first.clone()).is_none());
        assert!(m.notice.as_ref().unwrap().title.contains("wasn't loaded"));
        // Nor by the first dialog after the hub was disconnected.
        let bundled = m.fw.bundled.clone();
        m.finish(Ok(Outcome::Forgotten), now);
        m.hub = connected(vec![]).0.hub;
        m.fw.bundled = bundled;
        m.open_install();
        assert!(m.enrol.open && m.pick(first).is_none());
    }

    #[test]
    fn closing_the_window_asks_while_setup_details_are_being_sent() {
        let (mut m, now) = connected(vec![]);
        m.open_enrol();
        m.enrol.bundle = keys_waiting().0.enrol.bundle;
        m.enrol.stage = EnrolStage::Ready;
        assert!(m.may_close(), "nothing has been sent yet");
        m.send_usb("COM5").unwrap();
        assert!(!m.may_close());
        assert!(asked(&m).contains("COM5"), "{}", asked(&m));
        // Over by the time it is answered.
        m.finish(Ok(Outcome::Sent(usb_display())), now);
        assert!(m.confirm.is_none() && m.may_close());
    }

    #[test]
    fn a_file_chosen_for_a_dialog_that_has_moved_on_is_dropped_and_said_to_be() {
        use crate::model::Picked;
        // The details went over USB while the file's place was being chosen.
        let (mut m, now) = keys_waiting();
        m.send_usb("COM5").unwrap();
        assert!(m
            .pick(Picked::SetupFile("setup.json".into(), m.enrol.details))
            .is_none());
        m.finish(Ok(Outcome::Sent(usb_display())), now);
        assert!(m.take_picked().is_none(), "a one-time secret that is used");
        let n = m.notice.as_ref().unwrap();
        assert!(n.title.contains("wasn't saved"), "{n:?}");
        // Or to another port: what that left undone is still said.
        let (mut m, now) = keys_waiting();
        m.send_usb("COM9").unwrap();
        m.pick(Picked::SetupFile("setup.json".into(), m.enrol.details));
        m.finish(Ok(Outcome::Sent(usb_display())), now);
        assert!(m.take_picked().is_none());
        let said = format!("{:?}", m.notice);
        assert!(said.contains("wasn't saved") && said.contains("COM5"), "{said}");
        // They ran out, or the dialog closed.
        let (mut m, now) = file_ready();
        m.enrol.bundle.as_mut().unwrap().enrolment.expires_at = ts("2020-01-01T00:00:00Z");
        assert!(m.expire_setup(now));
        assert!(m
            .pick(Picked::SetupFile("setup.json".into(), m.enrol.details))
            .is_none());
        assert!(format!("{:?}", m.notice).contains("wasn't saved"));
        let (mut m, _) = with_firmware();
        assert!(m.pick(Picked::Package("x.dhfw".into(), m.enrol.opened)).is_none());
        assert!(m.notice.as_ref().unwrap().title.contains("wasn't loaded"));
    }
}
