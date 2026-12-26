//! The manager's state and rules, without any GPUI, so they're tested without a window.
//!
//! The view turns clicks and keys into calls here. A call that needs the hub returns an [`Op`], which
//! the view hands to the worker; the worker's answer comes back through [`Model::finish`]. One
//! operation runs at a time, so changes reach the hub in the order they were made.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use hub_client::usb::{ChipCode, UsbDisplay};
use hub_client::ClientError;
use hub_core::api::{
    DisplayView, EnrolmentGrant, HelperInvite, HelperView, HubStatus, NewHelper, NewPage, PageChange,
    PageContentInput, PageView,
};
use hub_core::build::{build_snapshot, DEFAULT_REFRESH_SECONDS};
use hub_core::freshness::short_duration;
use hub_core::model::{clean_title, feed_rule, valid_feed, StoredPage};
use hub_core::Source;
use hub_protocol::limits::{MAX_PAGES, MAX_TITLE_LEN};
use hub_protocol::pairing::PairingString;
use hub_protocol::provisioning::{Bundle, Wifi, MAX_HOSTS};
use hub_protocol::shapes::KIND_LAYOUT;
use hub_protocol::{DataQuality, ErrorCode, Snapshot, Timestamp};
use zeroize::Zeroizing;

use hub_templates::{Imported, Template};
use usage::{clean_percent, Service};

use crate::field::{Field, FieldId};
use crate::firmware::official_title;
use crate::forms::{FormError, HelperPageForm, TemplateForm};
use crate::guidance::{self, Doing, Guidance, Next, Tone};
use crate::settings::{ChipCodes, SavedHub};
use crate::shown::{kind_label, origin_text, Shown};
use crate::templates_store::{LeftOut, ReadRefusal};

mod editing;
mod import;
mod official;
pub mod pi_install;
mod rename;
mod setup;
mod updates;
mod watch;
mod wizard;
pub use editing::*;
pub use import::*;
pub use official::{OfficialRoom, OfficialState, SHELF_KEEPS};
pub use rename::*;
pub use setup::*;
pub use updates::*;
pub use watch::*;
pub use wizard::*;

/// The most pages the hub holds. Each display shows at most its first ten ticked ones. This is the
/// hub's own limit (`hubd::store::MAX_STORED_PAGES`); a test keeps the two equal, and the hub
/// refuses a page past its limit whatever this says.
pub const HUB_PAGE_LIMIT: usize = 50;

/// How often the open app checks the hub, and how often while waiting for a new display to appear.
pub const REFRESH_EVERY: Duration = Duration::from_secs(30);
pub const WATCH_EVERY: Duration = Duration::from_secs(5);
/// How soon a background refresh is tried again after its first miss, before anything is said.
pub const RETRY_SOON: Duration = Duration::from_secs(5);
/// A display is online while its last check-in is within this many of the times it waits between
/// check-ins: 15 minutes by default.
pub const ONLINE_POLLS: i64 = 3;
/// Background refreshes that must miss in a row before the manager says the hub can't be reached.
/// One miss is usually a VPN or Wi-Fi hiccup on a single connection.
pub const QUIET_MISSES: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    /// Home.
    Displays,
    Pages,
    Hub,
    Settings,
}

impl Section {
    /// In the top bar's order.
    pub const ALL: [Section; 4] = [Section::Displays, Section::Pages, Section::Hub, Section::Settings];

    pub fn label(self) -> &'static str {
        match self {
            Section::Displays => "Displays",
            Section::Pages => "Pages",
            Section::Hub => "Hub",
            Section::Settings => "Settings",
        }
    }
}

/// The parts of Settings, in the order of its switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Advanced,
    About,
}

impl SettingsTab {
    pub const ALL: [SettingsTab; 3] = [SettingsTab::General, SettingsTab::Advanced, SettingsTab::About];

    pub fn label(self) -> &'static str {
        match self {
            SettingsTab::General => "General",
            SettingsTab::Advanced => "Advanced",
            SettingsTab::About => "About",
        }
    }
}

/// Everything the hub said on the last refresh.
#[derive(Clone, Debug)]
pub struct Refresh {
    pub status: HubStatus,
    pub pages: Vec<PageView>,
    pub displays: Vec<DisplayView>,
    pub preview: Snapshot,
    pub helpers: Vec<HelperView>,
    /// For each display (by id), the ids of the pages ticked on it. A display removed while this was
    /// being gathered has no entry, and isn't in `displays` either.
    pub ticks: HashMap<String, Vec<String>>,
    /// Firmware packages, signer names and publishers. `None` from a hub without signed updates.
    pub firmware: Option<Shelf>,
    /// Why the firmware lists couldn't be read from a hub that has them. The model then keeps the
    /// lists it had, rather than taking the hub for one without signed updates.
    pub firmware_error: Option<std::sync::Arc<ClientError>>,
    /// The displays that used setup codes, for the codes asked about ([`Op::Refresh`]): the grant's id,
    /// then the display's. One that no display has used yet, or that the hub didn't say, isn't there.
    pub used: HashMap<String, String>,
}

/// A serial port a display might be on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortInfo {
    pub name: String,
    pub description: String,
    /// It is a USB one, as a display's is.
    pub usb: bool,
    /// Which device is on it, as far as the listing says: for USB its maker, model and serial number. Told
    /// from another by this, and never shown.
    pub device: Option<String>,
}

impl PortInfo {
    /// Whether the device's serial number tells it from any other. Some makers leave it out, or give every
    /// one the same short number.
    pub fn has_serial(&self) -> bool {
        let serial = self.device.as_ref().and_then(|d| d.splitn(3, ':').nth(2));
        serial.is_some_and(|s| s.trim().len() >= 6)
    }
}

/// Work for the worker. `Debug` never shows a secret.
#[derive(Debug)]
pub enum Op {
    Pair {
        pairing: PairingString,
        label: String,
    },
    Refresh {
        /// The ids of setup codes ([`EnrolmentGrant::id`]) to ask the hub about: which display used each.
        codes: Vec<String>,
    },
    /// Adds these pages, one after another, in order.
    AddPages {
        pages: Vec<NewPage>,
    },
    /// Changes a page, then sets what it shows if the edit typed in new content.
    SaveEdit {
        id: String,
        change: PageChange,
        content: Option<PageContentInput>,
    },
    RemovePage {
        id: String,
    },
    Reorder {
        ids: Vec<String>,
    },
    RevokeDisplay {
        id: String,
    },
    /// Removes the card left from before a reinstall, unless it turns out to have checked in `since`.
    RemoveOld {
        id: String,
        since: Option<Timestamp>,
    },
    /// Sets the pages ticked on one display, all at once.
    SetDisplayPages {
        display: String,
        ids: Vec<String>,
    },
    NewEnrolment {
        name: String,
        /// The id of the display that this one takes the place of.
        replaces: Option<String>,
    },
    /// Gives a Custom layout page a new design.
    ReplaceDesign {
        /// The page's id.
        page: String,
        design: serde_json::Value,
        /// The id of the template the design came from.
        template: String,
        /// Sample figures that suit it, for a page that shows those.
        sample: Option<serde_json::Value>,
    },
    RenameDisplay {
        id: String,
        name: String,
    },
    NewHelper(NewHelper),
    /// Remembers whether the setup checklist was closed, in `manager.json`.
    SaveGuide {
        dismissed: bool,
    },
    RevokeHelper {
        id: String,
    },
    SendUsb {
        port: String,
        /// How the port was listed when it was chosen. Nothing is sent if that has changed.
        listed: Option<PortInfo>,
        bundle: Bundle,
        /// The board that any maker's keys in the bundle are for.
        watch: Watch,
    },
    SaveBundle {
        path: PathBuf,
        bundle: Bundle,
    },
    Forget,
    /// Checks a firmware file here, then uploads it.
    UploadFirmware {
        path: PathBuf,
    },
    /// Uploads a package this app has already read and checked: the one that came with it.
    UploadLoaded {
        loaded: Box<crate::firmware::Loaded>,
    },
    /// Remembers, in `manager.json`, that this hub (by its key) has had this official package.
    SaveOfficial {
        hub: String,
        package: String,
    },
    /// Remembers, in `manager.json`, the code of the board that this display of this hub (by its key) is on.
    SaveChipCode {
        hub: String,
        /// The display's id.
        display: String,
        code: ChipCode,
    },
    RemoveFirmware {
        id: String,
    },
    /// The Update button.
    OfferFirmware {
        display: String,
        package: String,
    },
    CancelOffer {
        display: String,
    },
    /// The owner's name for a signing key; `None` removes it.
    SetSignerLabel {
        key_id: String,
        label: Option<String>,
    },
    NewPublisher {
        label: String,
    },
    RevokePublisher {
        id: String,
    },
    /// Reads and checks a package for a USB install.
    LoadPackage {
        from: PackageSource,
    },
    /// Install firmware over USB, then send the setup details.
    Install(Box<InstallJob>),
    /// Reads and checks a template file to import.
    ReadTemplate {
        path: PathBuf,
    },
    /// Keeps an imported template on this computer.
    SaveTemplate {
        template: Box<Template>,
    },
    RemoveTemplate {
        id: String,
    },
    /// Writes a page as a template file, here.
    SaveExport {
        path: PathBuf,
        json: String,
    },
}

#[derive(Debug)]
pub enum Outcome {
    Paired {
        hub: SavedHub,
        refresh: Option<Refresh>,
    },
    /// A refresh, or a change followed by one. After a change the refresh may be `None` (it failed
    /// but the change was made), and the next ordinary refresh brings the lists up to date.
    Refreshed(Option<Refresh>),
    /// The card left from before a reinstall wasn't removed, as a display still uses it.
    StillInUse {
        name: String,
        refresh: Refresh,
    },
    /// Pages were added. `failed` is set when one of them wasn't, and the ones after it weren't tried.
    Added {
        /// `None` when the list couldn't be read again afterwards: the pages are on the hub, so the
        /// next ordinary refresh brings the list up to date.
        refresh: Option<Refresh>,
        failed: Option<AddFailure>,
    },
    Enrolment {
        grant: EnrolmentGrant,
        refresh: Option<Refresh>,
    },
    HelperInvite {
        invite: HelperInvite,
        refresh: Option<Refresh>,
    },
    GuideSaved,
    OfficialSaved,
    ChipCodeSaved,
    Sent(UsbDisplay),
    Saved(PathBuf),
    Forgotten,
    Uploaded {
        package: Box<hub_core::api::FirmwarePackageView>,
        /// `false` when the hub already had it.
        new: bool,
        refresh: Option<Refresh>,
    },
    PublisherInvite {
        invite: hub_core::api::PublisherInvite,
        refresh: Option<Refresh>,
    },
    PackageLoaded(Box<crate::firmware::Loaded>),
    Installed {
        after: AfterFlash,
        refresh: Option<Refresh>,
        /// What became of the owner's name for the maker's key. The install counts either way.
        label: MakerName,
        /// The id of the setup code it was sent, if the hub gave one.
        grant: Option<String>,
        /// The name of the display whose place it was to take, if that one has checked in since the install
        /// began: it is still in use, so it keeps its place, and this one joins as another display.
        still_in_use: Option<String>,
        /// The code of the board installed on, to remember the display by once the hub says which one it is.
        /// With [`AfterFlash::Sent`] it has been through [`crate::firmware::code_to_keep`]. Otherwise no display
        /// has answered since the install, so it has to go through that with the one that takes the details later.
        chip_code: Option<ChipCode>,
    },
    /// A page has its new design.
    DesignReplaced {
        /// The page as the hub answered with it. Its content is gone if the last figures don't fit the new
        /// design.
        page: Box<PageView>,
        refresh: Option<Refresh>,
    },
    DisplayRenamed {
        refresh: Option<Refresh>,
    },
    /// A template file was read. `file` is its name, already through [`hub_templates::quoted`].
    TemplateRead {
        file: String,
        result: Result<Box<Imported>, ReadRefusal>,
    },
    TemplateSaved,
    TemplateRemoved {
        id: String,
    },
    Exported(PathBuf),
}

/// The page that couldn't be added, and why.
#[derive(Debug)]
pub struct AddFailure {
    /// How many pages were added before it.
    pub added: usize,
    pub total: usize,
    pub title: String,
    pub error: ClientError,
}

#[derive(Debug)]
pub enum Failure {
    Client(ClientError),
    Store(String),
    /// The hub paired this computer, which then couldn't keep what it was given: the string is spent.
    PairedNotKept(String),
    /// The credential store works, but has nothing for the saved hub.
    NoCredential,
    Settings(String),
    Usb(hub_client::usb::UsbError),
    File(String),
    /// A file to read that couldn't be.
    ReadFile(String),
    /// A firmware package that failed this app's checks, in words.
    Package(String),
    Install(crate::firmware::InstallError),
    /// What was on the port chosen has gone or changed, so no setup details were sent.
    PortChanged,
}

/// What is running, for the busy label and to know what a failure meant.
#[derive(Clone, Debug, PartialEq)]
pub enum Busy {
    Pairing {
        /// The hub's address in the pairing string being tried.
        address: String,
    },
    Refreshing,
    Saving {
        done: String,
    },
    /// Saving an edit of a page. The editor stays open until the hub has it, so a save that fails
    /// loses nothing.
    SavingPage {
        done: String,
        saving: Box<Saving>,
    },
    /// Removing a page. Its unsaved changes stay in the editor until the hub has done it.
    RemovingPage {
        done: String,
        id: String,
    },
    /// Saving the pages ticked on a display: `sent` is all of them.
    Ticking {
        display: String,
        sent: Vec<String>,
    },
    /// Offering an update to a display; `done` is said once it is made.
    Offering {
        done: String,
    },
    /// Saving a name for a signing key; `done` is said once it is saved.
    Naming {
        done: String,
    },
    /// Adding pages from a template, or a page for the maker's own helper.
    Adding {
        done: String,
        setup: Option<SetupNote>,
        /// For pages that a helper still has to be set up for: one for each feed.
        feed: Vec<FeedSteps>,
    },
    Enrolling,
    Sending {
        port: String,
        /// Whether keys from an install were waiting: sent with these details (`Some(true)`), or
        /// left out (`Some(false)`).
        keys: Option<bool>,
    },
    SavingFile,
    SavingGuide,
    Forgetting,
    Uploading,
    /// Copying the official firmware that came with the app to the hub, which nobody asked for.
    CopyingOfficial,
    /// Remembering that the hub has had it.
    SavingOfficial,
    /// Remembering which board a display is on.
    SavingChipCode,
    /// Reading a package for a USB install.
    Loading,
    Installing {
        port: String,
    },
    ReadingTemplate,
    /// Keeping an imported template on this computer.
    SavingTemplate,
    RemovingTemplate,
    /// Writing a page as a template file.
    Exporting,
    ReplacingDesign,
    RenamingDisplay,
}

impl Busy {
    pub fn label(&self) -> &'static str {
        match self {
            Busy::Pairing { .. } => "Connecting",
            Busy::Refreshing => "Checking the hub",
            Busy::Saving { .. } | Busy::SavingPage { .. } | Busy::Ticking { .. } | Busy::Naming { .. } => {
                "Saving"
            }
            Busy::RemovingPage { .. } => "Removing",
            Busy::Offering { .. } => "Offering the update",
            Busy::Adding { .. } => "Adding",
            Busy::Enrolling => "Preparing setup details",
            Busy::Sending { .. } => "Sending over USB",
            Busy::SavingFile => "Saving the file",
            Busy::SavingGuide => "Saving",
            Busy::Forgetting => "Disconnecting from the hub",
            Busy::Uploading => "Uploading Display firmware",
            Busy::CopyingOfficial => "Copying Display firmware to the hub, not to a display",
            Busy::SavingOfficial | Busy::SavingChipCode => "Saving",
            Busy::Loading => "Checking the Display firmware file",
            Busy::Installing { .. } => "Installing Display firmware",
            Busy::ReadingTemplate => "Checking the template file",
            Busy::SavingTemplate => "Saving the template",
            Busy::RemovingTemplate => "Removing the template",
            Busy::Exporting => "Saving the file",
            Busy::ReplacingDesign => "Replacing the design",
            Busy::RenamingDisplay => "Renaming the display",
        }
    }
}

/// What is known about the last save of a page being left, for the question about its other changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastSave {
    /// The hub has what the editor started from.
    Known,
    /// It is under way.
    Going,
    /// It failed, and may have got there.
    Unsure,
}

/// Why changes to a page aren't known to be on the hub.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsaved {
    /// The hub refused them, or they haven't been sent.
    NotSent,
    /// They were sent, and the hub's answer didn't come: it may have them.
    Unsure,
    /// The page is set to sample data, but its figures didn't get there.
    NoSample,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirm {
    /// Changes to a page, by its title, would be lost by opening another: `then`, by its id.
    DiscardEdit {
        title: String,
        then: String,
        last_save: LastSave,
    },
    RemovePage {
        id: String,
        title: String,
    },
    RevokeDisplay {
        id: String,
        name: String,
        /// It is what is left of a display whose firmware was installed again.
        old: bool,
    },
    RevokeHelper {
        id: String,
        label: String,
    },
    /// Disconnect from the hub. `changed` names the pages with changes that aren't on it.
    Forget {
        changed: Vec<String>,
    },
    /// Close the window, though something would be lost.
    CloseWindow(Closing),
    /// Close Add a display on one whose firmware was just installed, but that has no setup details.
    StopSetup {
        name: String,
        /// See [`PendingKeys::unsure`].
        unsure: bool,
    },
    RemovePackage {
        id: String,
        title: String,
        detail: String,
    },
    /// Copy the official firmware to a hub that removes `gone` to make room.
    CopyOfficial {
        version: String,
        gone: String,
    },
    /// Update a display. `second` is the further question for an older version or a pre-release.
    Update {
        display: String,
        package: String,
        title: String,
        /// When it starts.
        begins: String,
        /// That it is official firmware, if it is.
        vouched: Option<String>,
        /// What happens if it goes wrong.
        fallback: String,
        /// Who signed it, by name and then fingerprint, unless it is official firmware.
        signed: Option<String>,
        says: PackageSays,
        second: Option<(String, String)>,
    },
    UpdateAgain {
        display: String,
        package: String,
        title: String,
        detail: String,
    },
    RevokePublisher {
        id: String,
        label: String,
    },
    /// Install firmware over USB, which erases the display.
    Install {
        port: String,
        title: String,
        detail: String,
        /// That it isn't made for the hardware of the display it was opened for.
        wrong_hardware: Option<String>,
        says: PackageSays,
    },
    /// Remove an imported template from this computer.
    RemoveTemplate {
        id: String,
        name: String,
    },
}

/// What closing the window would interrupt or lose: all of it, as one question answers for it all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closing {
    pub leaves: Option<Unfinished>,
    /// Pages with changes that aren't on the hub.
    pub changed: Vec<String>,
}

/// A display that closing the window would leave part way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unfinished {
    /// Firmware is being installed over USB on this port.
    Installing { port: String },
    /// As for [`Confirm::StopSetup`].
    Setup { name: String, unsure: bool },
    /// Setup details are being sent over USB on this port.
    Sending { port: String },
}

/// What a package says about itself, shown apart from the app's own sentences and marked as the
/// maker's: a package can't name itself or speak in the app's voice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageSays {
    /// What each value is, and the maker's value: ("Device type", "llm-usage-display").
    pub facts: Vec<(String, String)>,
    /// The manifest's `summary`.
    pub note: Option<String>,
}

impl PackageSays {
    pub fn is_empty(&self) -> bool {
        self.facts.is_empty() && self.note.is_none()
    }
}

impl Confirm {
    /// The package's own words, for the questions that show them.
    pub fn package_says(&self) -> Option<&PackageSays> {
        match self {
            Confirm::Update { says, .. } | Confirm::Install { says, .. } => {
                Some(says).filter(|s| !s.is_empty())
            }
            _ => None,
        }
    }

    /// Commands to run elsewhere as well, and the words that go before them.
    pub fn commands(&self) -> Option<(&'static str, &'static [&'static str])> {
        match self {
            Confirm::RevokeHelper { .. } => Some((
                "To tidy up on that computer too, run the command of the program it uses there:",
                &["usage-helper logout", "hub-send logout"],
            )),
            Confirm::Forget { .. } => Some((
                "To cut this computer off on the hub too, run these on the Pi. The first lists the computers, each \
                 with its id. Put this computer's in place of <id> in the second.",
                &[ADMIN_LIST_COMMAND, ADMIN_REVOKE_COMMAND],
            )),
            _ => None,
        }
    }

    pub fn question(&self) -> (String, String, &'static str) {
        match self {
            Confirm::StopSetup { name, unsure } => (
                format!("Stop setting up {name}?"),
                guidance::not_set_up(name, *unsure),
                "Stop setting up",
            ),
            Confirm::DiscardEdit { title, last_save, .. } => (
                format!("Discard changes to {title}?"),
                match last_save {
                    LastSave::Known => "They haven't been saved. The page stays as it is on the hub.",
                    LastSave::Going => {
                        "What is being saved still goes to the hub. Your other changes are lost."
                    }
                    LastSave::Unsure => {
                        "The last save failed, but the hub may already have some or all of it. If so, the page \
                         keeps that."
                    }
                }
                .into(),
                "Discard changes",
            ),
            Confirm::RemovePage { title, .. } => (
                format!("Remove {title}?"),
                "Displays stop showing it at their next check-in. What it holds is deleted.".into(),
                "Remove page",
            ),
            Confirm::RevokeDisplay { name, old: true, .. } => (
                format!("Remove the old {name}?"),
                format!(
                    "This is the old {name} card, from before its Display firmware was installed again. It hasn't \
                     checked in since. The new {name} stays. The pages ticked on the old one aren't copied to it. If \
                     a display does still use this card, it loses access straight away. To use it again, clear its \
                     settings, then add it over USB. {}",
                    guidance::CLEAR_SETTINGS
                ),
                "Remove old display",
            ),
            Confirm::RevokeDisplay { name, .. } => (
                format!("Remove {name}?"),
                format!(
                    "{name} loses access straight away. To use it again, clear its settings, then add it over USB. {}",
                    guidance::CLEAR_SETTINGS
                ),
                "Remove display",
            ),
            Confirm::RevokeHelper { label, .. } => (
                format!("Remove the helper on {label}?"),
                "The helper, a small program that sends figures to the hub, can't send anything from now on. Pages \
                 it fed keep their last figures, and go out of date."
                    .into(),
                "Remove helper",
            ),
            Confirm::RemovePackage { title, detail, .. } => {
                (format!("Remove {title}?"), detail.clone(), "Remove file")
            }
            Confirm::Update {
                title,
                begins,
                vouched,
                ..
            } => {
                let words: Vec<&str> = [Some(begins), vouched.as_ref()]
                    .into_iter()
                    .flatten()
                    .map(String::as_str)
                    .collect();
                (title.clone(), words.join("\n\n"), "Update display")
            }
            Confirm::CopyOfficial { version, gone } => (
                format!("Copy {} to the hub?", official_title(version)),
                format!(
                    "The hub keeps {SHELF_KEEPS} versions for each kind of display, so it removes {gone} to make \
                     room for this one. A display already running {gone} keeps it. {}",
                    guidance::INSTALLS_NOTHING
                ),
                "Copy and remove",
            ),
            Confirm::UpdateAgain { title, detail, .. } => (title.clone(), detail.clone(), "Install anyway"),
            Confirm::RevokePublisher { label, .. } => (
                format!("Remove the publisher {label}?"),
                "This publisher won't be able to add Display firmware files any more. Files they added stay on the hub."
                    .into(),
                "Remove publisher",
            ),
            Confirm::Install { title, detail, .. } => (title.clone(), detail.clone(), "Erase and install"),
            Confirm::RemoveTemplate { name, .. } => (
                format!("Remove the {name} template?"),
                "Pages you've already made stay. To use it again, import its file.".into(),
                "Remove",
            ),
            Confirm::Forget { changed } => {
                let mut detail = "This computer forgets your hub and its own access to it. The hub and your displays \
                                  keep working. To connect again you need a new pairing code."
                    .to_string();
                detail.push_str(&changes_lost(changed));
                ("Disconnect from hub?".into(), detail, "Disconnect")
            }
            Confirm::CloseWindow(Closing { leaves, changed }) => match leaves {
                Some(Unfinished::Installing { port }) => (
                    "Close while Display firmware is installing?".into(),
                    format!(
                        "Closing the app stops the install. The display on {port} is then left without working \
                         Display firmware, and you need to install it again.{}",
                        changes_lost(changed)
                    ),
                    "Stop and close",
                ),
                Some(Unfinished::Setup { name, unsure }) => (
                    format!("Close and stop setting up {name}?"),
                    guidance::not_set_up(name, *unsure) + &changes_lost(changed),
                    "Stop and close",
                ),
                Some(Unfinished::Sending { port }) => (
                    "Close while the setup details are being sent?".into(),
                    format!(
                        "They work only once, so closing the app now may leave the display on {port} half set up.{}",
                        changes_lost(changed)
                    ),
                    "Stop and close",
                ),
                None => (
                    "Close without saving?".into(),
                    format!(
                        "Your changes to {} haven't been saved. Closing the app loses them.",
                        guidance::all_of(changed)
                    ),
                    "Discard and close",
                ),
            },
        }
    }
}

/// The sentence, with a space before it, that a question about something else ends with if answering it
/// loses changes to these pages too.
fn changes_lost(pages: &[String]) -> String {
    if pages.is_empty() {
        return String::new();
    }
    format!(
        " Your changes to {} aren't saved, and are lost.",
        guidance::all_of(pages)
    )
}

/// Where a page's content comes from, as the edit form words it.
pub fn source_label(s: Source) -> &'static str {
    match s {
        Source::Demo => "Sample data",
        Source::Manual => "Typed in",
        Source::Helper => "A helper",
        Source::None => "Nothing yet",
    }
}

/// The templates that come with the app, in the order they are offered: what is filled in by itself, then
/// from figures to words. One the list doesn't know goes last.
fn starting_points() -> Vec<Template> {
    const ORDER: [&str; 6] = [
        "usage-limits/1",
        "pi-status/1",
        "big-number/1",
        "meter/1",
        "short-text/1",
        "list/1",
    ];
    let mut all = hub_templates::built_in();
    all.sort_by_key(|t| ORDER.iter().position(|id| *id == t.id).unwrap_or(ORDER.len()));
    all
}

/// What [`page_tag`] calls a helper's data that is older than it should be.
const OUT_OF_DATE: &str = "Out of date";

/// What a page's data is, in a few words. Only a helper's data is ever "live", and only while it is
/// fresh: a hub keeps the last figures it was sent for ever, and calls them reported however old.
/// What was typed in doesn't go out of date by itself.
pub fn page_tag(p: &PageView, hub_now: Option<Timestamp>) -> String {
    let content = p.content.as_ref();
    let quality = content.map_or(DataQuality::Unavailable, |c| c.quality);
    if p.source == Source::Demo || quality == DataQuality::Demo {
        return "Sample data".into();
    }
    let Some(updated) = content
        .filter(|c| c.data.as_ref().is_some_and(|d| !d.is_null()) && quality.shows_figures())
        .and_then(|c| c.updated_at)
    else {
        return match (p.source, content.and_then(|c| c.updated_at)) {
            (Source::Manual, _) => "Nothing typed in yet",
            (Source::Helper, None) => "Waiting for its helper",
            (_, None) => "No content yet",
            (_, Some(_)) => "No data",
        }
        .into();
    };
    match p.source {
        Source::Manual => "Typed in".into(),
        Source::Helper => {
            let fresh =
                hub_now.is_some_and(|now| updated.seconds_until(now) <= i64::from(p.stale_after_seconds));
            let what = if quality == DataQuality::Estimated {
                "Estimate"
            } else {
                "Live"
            };
            match (&p.feed, fresh) {
                (_, false) => OUT_OF_DATE.into(),
                (Some(feed), true) => format!("{what}, from {feed}"),
                (None, true) => what.into(),
            }
        }
        Source::Demo | Source::None => "No data".into(),
    }
}

/// What to do once, by hand, after adding pages: a command to run on the hub's Pi, shown with a Copy
/// button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupNote {
    pub help: String,
    pub command: String,
}

/// The longest name `display-hub-helper` takes for a helper on the Pi (it becomes part of a user
/// name). A longer feed is given to it with `--feed`, under a shorter name.
pub const PI_HELPER_NAME_LEN: usize = 20;

/// How to feed a page made for the maker's own helper, shown once it is added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedSteps {
    pub feed: String,
    pub kind: String,
    /// The helper's name on the Pi, which is also the program's file name in `pi_command`.
    pub pi_name: String,
    /// Sets the helper up on the hub's Pi, run in the folder that holds its program.
    pub pi_command: String,
    /// Sends one page from another computer once `hub-send login` has paired it, with the page's
    /// data as JSON on standard input.
    pub send_command: String,
    /// Data of the page's kind to try `send_command` with: an imported file's sample, if it has one. Shown
    /// as plain text and never part of a command. `None` for a kind of the maker's own without a sample.
    pub example: Option<String>,
}

/// The Pi helper's name for a feed: the feed itself when it fits, else its start and a short hash of
/// the whole feed, so long feeds sharing a start get different names, the same each time.
fn pi_helper_name(feed: &str) -> String {
    if feed.len() <= PI_HELPER_NAME_LEN {
        return feed.to_string();
    }
    // FNV-1a, 32 bits, written as seven base-36 digits at most.
    let mut hash: u32 = 0x811c_9dc5;
    for b in feed.bytes() {
        hash = (hash ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    let mut tail = String::new();
    let mut rest = hash;
    while rest > 0 {
        tail.insert(0, char::from_digit(rest % 36, 36).unwrap_or('0'));
        rest /= 36;
    }
    if tail.is_empty() {
        tail.push('0');
    }
    // A feed is a slug, so its start is usable once a cut-off hyphen is dropped.
    let room = PI_HELPER_NAME_LEN - tail.len() - 1;
    let start = feed[..room].trim_end_matches('-');
    format!("{start}-{tail}")
}

impl FeedSteps {
    pub fn new(feed: &str, kind: &str) -> Self {
        let pi_name = pi_helper_name(feed);
        let mut pi_command = format!("sudo display-hub-helper add {pi_name} --run \"$PWD/{pi_name}\"");
        if pi_name != feed {
            pi_command.push_str(&format!(" --feed {feed}"));
        }
        Self {
            feed: feed.to_string(),
            kind: kind.to_string(),
            send_command: format!("hub-send page {feed} --kind {kind} --data -"),
            example: example_data(kind).map(str::to_string),
            pi_name,
            pi_command,
        }
    }
}

/// Small, valid data for each of the four shapes, for a first try of a helper.
pub fn example_data(kind: &str) -> Option<&'static str> {
    use hub_protocol::shapes::{KIND_BIG_NUMBER, KIND_LIST, KIND_METER, KIND_TEXT};
    Some(match kind {
        KIND_METER => r#"{"items": [{"id": "tank", "label": "Tank", "percent": 80}]}"#,
        KIND_BIG_NUMBER => r#"{"value": 21.5, "decimals": 1, "unit": "°C"}"#,
        KIND_TEXT => r#"{"text": "Hello from my helper."}"#,
        KIND_LIST => r#"{"items": [{"text": "Bins", "detail": "Tuesday"}]}"#,
        _ => return None,
    })
}

/// Adding pages from a template, or a page for the maker's own helper: pick one, fill in its form,
/// then perhaps a setup step.
pub struct AddFlow {
    /// The New page dialog is open. It shows on Pages only, so its steps are still there after a trip
    /// to Settings to invite a helper.
    pub open: bool,
    /// The templates that come with the app, then the imported ones.
    pub templates: Vec<Template>,
    /// The chosen template's form. Without one (or `helper_page`), the picker shows.
    pub form: Option<TemplateForm>,
    /// The form for a page the maker's own helper fills.
    pub helper_page: Option<HelperPageForm>,
    /// What to do next, after pages were added.
    pub setup: Option<SetupNote>,
    /// How to feed the pages just made for the maker's own helper: one for each feed, shown one at a time.
    pub feed: Vec<FeedSteps>,
    /// Importing a template file.
    pub import: Option<ImportStep>,
    /// The name of the file `import` is about, already through [`hub_templates::quoted`].
    pub import_file: String,
    /// The number of the dialog a file is being read for ([`AddFlow::opened`]).
    pub(super) reading: Option<u32>,
    /// What is still to be done to the templates kept on this computer.
    pub(super) keeping: Keeping,
    /// The ids of the templates in `templates` that were imported.
    pub imported: Vec<String>,
    /// Imported templates on this computer that can't be used any more.
    pub left_out: Vec<LeftOut>,
    /// Tells this dialog from any opened before or after it, for [`Picked::Template`].
    pub opened: u32,
}

/// One page as the Pages list shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct PageRow {
    pub id: String,
    pub title: String,
    /// "Big number", "Own design".
    pub kind: String,
    /// Where the content comes from, in words.
    pub origin: String,
    /// See [`page_tag`].
    pub tag: String,
    /// The tag says its data is live.
    pub live: bool,
    /// The tag says its data is older than it should be.
    pub stale: bool,
    /// Why its changes aren't known to be on the hub, after a save that failed.
    pub unsaved: Option<Unsaved>,
    /// When it last changed, or what it is waiting for.
    pub freshness: String,
    pub note: Option<String>,
    pub shown: Shown,
    /// Which displays show it, in words. `None` when there are no displays yet.
    pub on_displays: Option<String>,
}

/// One page in a display's "Pages on this display" list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickRow {
    pub id: String,
    pub title: String,
    /// What the page is, in words ("Big number"), to tell pages with one title apart.
    pub kind: String,
    pub ticked: bool,
    /// Ticked, but past the first ten, so the display doesn't show it yet.
    pub waiting: bool,
    /// Whether the box can be changed: unticking always can, ticking only below the limit.
    pub can_change: bool,
}

/// A display's page ticks, as the person last set them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickView {
    pub rows: Vec<TickRow>,
    pub ticked: usize,
    /// Some of these ticks are still on their way to the hub.
    pub saving: bool,
    /// Ten are ticked, so the rest can't be.
    pub full: bool,
    /// The last change made here didn't reach the hub, and the boxes went back without it.
    pub lost: bool,
}

impl TickView {
    /// "3 of 10", or "11 ticked, 10 shown" on a display that was given too many.
    pub fn count_text(&self) -> String {
        if self.ticked > MAX_PAGES {
            format!("{} ticked, {MAX_PAGES} shown", self.ticked)
        } else {
            format!("{} of {MAX_PAGES}", self.ticked)
        }
    }

    /// The plain note under the list, if it has something to say.
    pub fn note(&self) -> Option<String> {
        if self.ticked > MAX_PAGES {
            Some(format!(
                "A display shows at most {MAX_PAGES} pages. This one has {} ticked, so it shows only the first \
                 {MAX_PAGES}.",
                self.ticked
            ))
        } else if self.full && self.rows.len() > MAX_PAGES {
            Some(format!(
                "A display shows at most {MAX_PAGES} pages. Untick one to choose another."
            ))
        } else {
            None
        }
    }
}

/// When a display last checked in with the hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckIn {
    /// It checked in lately, by [`ONLINE_POLLS`].
    pub online: bool,
    pub words: String,
}

/// Inviting a helper on another computer: `usage-helper` for the usage feeds, or `hub-send` for
/// any feed.
#[derive(Default)]
pub struct HelperForm {
    /// The "Connect a helper" dialog is showing.
    pub open: bool,
    pub claude: bool,
    pub chatgpt: bool,
    /// Other feeds ticked, from the hub's helper pages.
    pub feeds: Vec<String>,
    /// More feed names typed in, separated by spaces or commas, for feeds no page has yet.
    pub other: Field,
    /// The `dh1.` string for `usage-helper login` or `hub-send login`, once made. A secret until
    /// used or expired.
    pub string: Option<Zeroizing<String>>,
    pub expires_at: Option<Timestamp>,
    /// The feeds the last string asked for, to say which program takes it.
    pub invited: Vec<String>,
}

impl HelperForm {
    fn blank() -> Self {
        Self {
            claude: true,
            chatgpt: true,
            other: Field::new(HELPER_OTHER_MAX),
            ..Self::default()
        }
    }
}

/// One helper, as Hub lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelperRow {
    pub id: String,
    pub label: String,
    /// The titles of the pages on the hub that its feeds fill.
    pub fills: Vec<String>,
    /// Its feeds that no page takes: a usage service by its usual title, any other by its name.
    pub unused: Vec<String>,
    pub connected: Timestamp,
    pub removed: bool,
}

/// A feed that a helper page on the hub takes, to tick when inviting a helper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedChoice {
    pub feed: String,
    /// The titles of the pages it fills, to say what it is.
    pub pages: Vec<String>,
    pub ticked: bool,
}

/// Room for the "other feeds" field: the longest legal list (every page's feed, one space between)
/// with plenty to spare, so a legal list is never cut. Text that fills it is refused, not cut.
const HELPER_OTHER_MAX: usize = 4096;

/// The usage feeds, which have boxes of their own.
const USAGE_FEEDS: [Service; 2] = [Service::ClaudeMax, Service::ChatgptPlus];

/// Whether a feed is one of the usage helper's, which have their own boxes.
fn is_usage_feed(feed: &str) -> bool {
    USAGE_FEEDS.iter().any(|s| s.slug() == feed)
}

pub struct Model {
    pub hub: Option<SavedHub>,
    /// The saved credential stopped working; show the pairing screen with the hub's details kept.
    pub needs_pairing: bool,
    pub section: Section,
    /// What Settings is showing.
    pub settings_tab: SettingsTab,
    pub last: Option<Refresh>,
    /// When the next background refresh is counted from: the last answer, or a try that failed.
    pub refreshed_at: Option<Instant>,
    /// When `last` arrived, for the hub's clock. A failed try moves `refreshed_at` but not this.
    answered_at: Option<Instant>,
    /// Whether the last call reached the hub. `None` before the first.
    pub online: Option<bool>,
    /// The running refresh was started by the timer, not by the person.
    background_refresh: bool,
    /// Background refreshes in a row that couldn't reach the hub and were not shown.
    missed_refreshes: u8,
    pub notice: Option<Guidance>,
    pub busy: Option<Busy>,
    /// The saved hub's credential couldn't be read. Only a person's refresh tries it again.
    pub credential_unread: bool,
    /// A file chosen while something was running, to act on once that is done.
    picked: Option<Picked>,
    /// One that every dialog closed on, to say so once the answer that closed them has had its say.
    pick_lost: Option<Picked>,
    /// The last number given to a dialog or its setup details, for `Picked`.
    numbered: u32,
    pub confirm: Option<Confirm>,
    /// Whose key details are showing in Settings: a key's id, or `settings_view::HUB_KEY`.
    pub key_details: Option<String>,
    /// The person chose to close the window whatever that loses.
    pub closing: bool,
    pub pairing: Field,
    pub pc_name: Field,
    pub add: AddFlow,
    /// The page selected on Pages, in its editor.
    pub edit: Option<EditPage>,
    /// Pages with changes that aren't on the hub, kept aside because another was opened while they
    /// were being saved.
    unsaved: Vec<EditPage>,
    /// What went wrong with changes to pages, for each page.
    pub edit_notices: Vec<EditNotice>,
    /// The page selected there last and its place, to go back to when `edit` is empty.
    selected: Option<(String, usize)>,
    /// Tick changes waiting to be sent: per display, page id to whether it should be ticked. Only
    /// what the person changed, so a page added meanwhile follows the hub. A display's changes leave
    /// here when their save starts, and then they are in [`Busy::Ticking`].
    tick_changes: HashMap<String, HashMap<String, bool>>,
    /// Tick changes that weren't saved, as far as this app knows, held like `tick_changes`. Each is kept
    /// until the hub has it or the person takes it back, since the notice doesn't last.
    ticks_lost: HashMap<String, HashMap<String, bool>>,
    /// What is wrong with a field of a form that isn't on Pages. That form is the only one in view.
    field_error: Option<FormError>,
    /// Whether what is wrong with the form in view has been said in the frame being drawn.
    error_told: Cell<bool>,
    /// More to do about a pairing string that didn't work.
    pub pairing_help: Option<PairingHelp>,
    /// First-time setup.
    pub setup: FirstSetup,
    /// Add a display.
    pub enrol: Enrol,
    /// When the list of ports being made now was asked for.
    listing: Option<Moment>,
    /// The port that is being asked what is on it, and the number of the dialog that asked. It goes on
    /// after that dialog closes, and until it ends nothing else may use the port.
    probing: Option<wizard::Probing>,
    /// The names that went out in setup details, for displays that haven't been seen to join.
    names_out: Vec<wizard::NameOut>,
    /// The displays left without all they need. It outlives the wizard.
    left: Vec<wizard::Left>,
    pub helper: HelperForm,
    /// The person closed the setup checklist (kept in `manager.json`).
    pub guide_dismissed: bool,
    /// A change to the above that couldn't be saved yet because another operation was running.
    guide_save_pending: Option<bool>,
    /// The Copy button whose text is on the clipboard, by its id: the only one that says "Copied".
    copied: Option<&'static str>,
    /// The one line that downloads and installs the hub, which only a release build has.
    pub install_line: Option<&'static str>,
    /// Display firmware on the hub, and installing over USB.
    pub fw: FirmwareUi,
    /// The keys from an install whose setup details weren't sent, to go with them to the same port
    /// while Add a display stays open on that display.
    pub pending_firmware: Option<PendingKeys>,
    /// The owner has been shown that the hub's firmware lists couldn't be read, since they were
    /// last readable.
    lists_told: bool,
    /// Replace the design is open.
    pub replace: Option<Replacing>,
    /// The page a template file is being read for, to take its design.
    design_for: Option<String>,
    /// Rename a display is open.
    pub rename: Option<Rename>,
    /// Which board each display is on, as `manager.json` remembers it.
    chip_codes: ChipCodes,
    /// The boards that setup codes went to, until the hub says which display used each.
    boards_out: Vec<wizard::BoardOut>,
    /// Displays whose board has just been learnt, still to be saved there.
    chip_codes_unsaved: Vec<wizard::Learnt>,
}

/// The one command that sets the hub up, run on the Pi from the folder the files were copied into.
/// `docs/deploy-raspberry-pi.md` shows the same line (a test keeps them together). A release build
/// shows [`pi_install::built_in`] instead, which fetches the files too.
pub const INSTALL_COMMAND: &str = "sudo bash display-hub-pi/install.sh";
/// For a pairing string that has expired or was lost.
pub const NEW_PAIRING_COMMAND: &str = "sudo -u display-hub hubd pair-admin";
/// For a pairing string that has the Pi's address in it, for a PC that can't look up its name.
pub const PAIR_BY_ADDRESS_COMMAND: &str = "sudo -u display-hub hubd pair-admin --host <address>";
/// Where the releases are. The notes of each hold its own install line, filled in.
pub const RELEASES_ADDRESS: &str = "github.com/penguin97040/display-hub/releases";
/// Getting a Pi ready, connecting to it and copying the files over, in detail.
pub const PI_GUIDE_ADDRESS: &str =
    "github.com/penguin97040/display-hub/blob/main/docs/deploy-raspberry-pi.md";
/// Shows the Pi's address.
pub const ADDRESS_COMMAND: &str = "hostname -I";
pub const ADMIN_LIST_COMMAND: &str = "sudo -u display-hub hubd admin list";
pub const ADMIN_REVOKE_COMMAND: &str = "sudo -u display-hub hubd admin revoke <id>";
pub const FINGERPRINT_COMMAND: &str = "sudo -u display-hub hubd fingerprint";

/// What more there is to do about a pairing string that didn't work, beside what is wrong with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingHelp {
    /// It was used already, perhaps by someone else.
    Used,
    /// The hub may only be reachable by its address.
    ByAddress,
}

/// Whether this app has a command that updates the hub.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubUpdate {
    /// The hub runs this app's version or an older one.
    Offered,
    /// The hub is newer: the command here would put on an older version, which can't read its data.
    AppOlder,
    /// The hub's version can't be compared with this app's.
    Unreadable,
    /// The hub hasn't answered yet.
    NotKnown,
}

/// Whether text is a pairing string, or was meant as one: a secret that mustn't stay on the clipboard.
pub fn is_pairing_string(text: &str) -> bool {
    text.trim_start().starts_with("dh1.")
}

/// A file or a place for one, chosen in the system's own window, and what it is for. That window stays
/// open while the app goes on checking the hub, so what it was opened for may be over by then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picked {
    /// Save the setup details here: the ones with this number ([`Enrol::details`]).
    SetupFile(PathBuf, u32),
    /// Install this package over USB, in the dialog with this number ([`Enrol::opened`]).
    Package(PathBuf, u32),
    /// Add this package to the hub.
    Upload(PathBuf),
    /// Import this template file, in the New page dialog with this number ([`AddFlow::opened`]).
    Template(PathBuf, u32),
    /// Save the page with this id here, as a template file.
    Export(PathBuf, String),
    /// Take the design in this template file for the page with this id.
    Design(PathBuf, String),
}

/// Why a form can't be sent.
enum Refusal {
    /// Something about one field, to say under it.
    Field(FormError),
    /// About the form as a whole.
    Form(Guidance),
}

/// One line of the setup checklist on Displays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuideItem {
    pub title: &'static str,
    pub help: &'static str,
    /// Ticked off by what the hub really has, not by clicking.
    pub done: bool,
    /// Where to do it, when that isn't on the display cards under the checklist.
    pub go: Option<GuideGo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuideGo {
    AddDisplay,
    Pages,
}

impl Model {
    pub fn new(hub: Option<SavedHub>, pc_name: &str) -> Self {
        let mut name = Field::new(48);
        name.set(pc_name);
        Self {
            hub,
            needs_pairing: false,
            section: Section::Displays,
            settings_tab: SettingsTab::General,
            last: None,
            refreshed_at: None,
            answered_at: None,
            online: None,
            background_refresh: false,
            missed_refreshes: 0,
            notice: None,
            busy: None,
            credential_unread: false,
            picked: None,
            pick_lost: None,
            numbered: 0,
            confirm: None,
            key_details: None,
            closing: false,
            pairing: Field::new(512),
            pc_name: name,
            add: AddFlow {
                open: false,
                templates: starting_points(),
                form: None,
                helper_page: None,
                setup: None,
                feed: Vec::new(),
                import: None,
                import_file: String::new(),
                reading: None,
                keeping: Keeping::default(),
                imported: Vec::new(),
                left_out: Vec::new(),
                opened: 0,
            },
            edit: None,
            unsaved: Vec::new(),
            edit_notices: Vec::new(),
            selected: None,
            tick_changes: HashMap::new(),
            ticks_lost: HashMap::new(),
            field_error: None,
            error_told: Cell::new(false),
            pairing_help: None,
            setup: FirstSetup::default(),
            enrol: Enrol::default(),
            listing: None,
            probing: None,
            names_out: Vec::new(),
            left: Vec::new(),
            helper: HelperForm::blank(),
            guide_dismissed: false,
            guide_save_pending: None,
            copied: None,
            install_line: pi_install::built_in(),
            fw: FirmwareUi::default(),
            pending_firmware: None,
            lists_told: false,
            replace: None,
            design_for: None,
            rename: None,
            chip_codes: ChipCodes::new(),
            boards_out: Vec::new(),
            chip_codes_unsaved: Vec::new(),
        }
    }

    /// Starts with the setup checklist already closed or not, as `manager.json` says.
    pub fn with_guide_dismissed(mut self, dismissed: bool) -> Self {
        self.guide_dismissed = dismissed;
        self
    }

    /// Starts with the codes of displays' boards that `manager.json` remembers.
    pub fn with_chip_codes(mut self, codes: ChipCodes) -> Self {
        self.chip_codes = codes;
        self
    }

    /// Starts with the official firmware package that came with the app, if one did.
    pub fn with_bundled(mut self, bundled: Option<crate::firmware::Bundled>) -> Self {
        self.fw.bundled = bundled;
        self
    }

    // ---- the setup guide -------------------------------------------------------------------------

    /// No hub is paired here, so all of first-time setup is there, not only pairing.
    pub(super) fn first_run(&self) -> bool {
        self.hub.is_none()
    }

    /// The install step's command: the one line that downloads, checks and installs, in a release
    /// build; in a developer build, the command to run once the folder is on the Pi.
    pub fn install_command(&self) -> &'static str {
        self.install_line.unwrap_or(INSTALL_COMMAND)
    }

    /// Whether the install step's command downloads the files itself (a release build).
    pub fn install_downloads(&self) -> bool {
        self.install_line.is_some()
    }

    /// Notes what was just put on the clipboard: the text of the Copy button with this id, or something
    /// that has none.
    pub fn note_copied(&mut self, id: Option<&'static str>) {
        self.copied = id;
    }

    /// Whether the text of the Copy button with this id was the last thing copied.
    pub fn was_copied(&self, id: &str) -> bool {
        self.copied == Some(id)
    }

    /// The steps left after pairing, ticked from what the hub has. `None` when it shouldn't show:
    /// closed, not paired, or the hub hasn't answered yet.
    pub fn guide_items(&self) -> Option<Vec<GuideItem>> {
        if self.guide_dismissed || !self.connected() || self.last.is_none() {
            return None;
        }
        let shows = self
            .displays()
            .iter()
            .any(|d| self.shown_ids(&d.id).is_some_and(|ids| !ids.is_empty()));
        Some(vec![
            GuideItem {
                title: "Add a display",
                help: "Plug it into this computer with a USB cable.",
                done: !self.displays().is_empty(),
                go: Some(GuideGo::AddDisplay),
            },
            GuideItem {
                title: "Add a page",
                help: "A page is one thing to show, such as your usage limits. Pick one from a template.",
                done: !self.pages().is_empty(),
                go: Some(GuideGo::Pages),
            },
            GuideItem {
                title: "Choose what a display shows",
                help: "Tick its pages on its card.",
                done: shows,
                go: None,
            },
        ])
    }

    /// The first checklist step not done yet, if any.
    pub fn guide_next(&self) -> Option<usize> {
        self.guide_items()?.iter().position(|i| !i.done)
    }

    /// Closes the checklist and remembers it.
    pub fn dismiss_guide(&mut self) -> Option<Op> {
        self.set_guide(true)
    }

    /// Settings: brings the guide back.
    pub fn show_guide_again(&mut self) -> Option<Op> {
        self.section = Section::Displays;
        self.set_guide(false)
    }

    /// Shows or hides the checklist at once and saves the choice: now, or as soon as the operation
    /// running has finished, so it is never lost.
    fn set_guide(&mut self, dismissed: bool) -> Option<Op> {
        self.guide_dismissed = dismissed;
        self.guide_save_pending = Some(dismissed);
        self.save_guide_if_pending()
    }

    /// Saves a checklist choice that had to wait, once nothing else is running.
    pub fn save_guide_if_pending(&mut self) -> Option<Op> {
        if self.busy.is_some() {
            return None;
        }
        let dismissed = self.guide_save_pending.take()?;
        self.start(Busy::SavingGuide, Op::SaveGuide { dismissed })
    }

    pub fn connected(&self) -> bool {
        self.hub.is_some() && !self.needs_pairing
    }

    pub fn address(&self) -> String {
        self.hub
            .as_ref()
            .map(|h| format!("{}:{}", h.host, h.port))
            .unwrap_or_default()
    }

    /// The hub's version, and how it compares with this app's: the two go together.
    pub fn hub_software(&self, app: &str) -> String {
        use std::cmp::Ordering;
        let Some(r) = &self.last else {
            return "Not known yet".into();
        };
        let hub = &r.status.version;
        match crate::firmware::compare_versions(hub, app) {
            Some(Ordering::Equal) => format!("{hub}, the same as this app"),
            Some(Ordering::Less) => format!("{hub}, older than this app ({app})"),
            Some(Ordering::Greater) => format!("{hub}, newer than this app ({app})"),
            None => format!("{hub}. This app is {app}."),
        }
    }

    /// Whether "How to update the hub" can give this app's command, which installs this app's version.
    pub fn hub_update(&self, app: &str) -> HubUpdate {
        use std::cmp::Ordering;
        let Some(r) = &self.last else {
            return HubUpdate::NotKnown;
        };
        match crate::firmware::compare_versions(&r.status.version, app) {
            Some(Ordering::Greater) => HubUpdate::AppOlder,
            Some(_) => HubUpdate::Offered,
            None => HubUpdate::Unreadable,
        }
    }

    /// Whether the hub, when it last answered, was of this version or a newer one. False before it has.
    pub fn hub_at_least(&self, wanted: &str) -> bool {
        use std::cmp::Ordering;
        let order = |r: &Refresh| crate::firmware::compare_versions(&r.status.version, wanted);
        matches!(
            self.last.as_ref().and_then(order),
            Some(Ordering::Equal | Ordering::Greater)
        )
    }

    /// The hub's clock now, from its last answer plus the time since.
    pub fn hub_now(&self, now: Instant) -> Option<Timestamp> {
        let r = self.last.as_ref()?;
        let since = now.saturating_duration_since(self.answered_at?).as_secs() as i64;
        Some(r.status.now.plus_seconds(since))
    }

    fn start(&mut self, busy: Busy, op: Op) -> Option<Op> {
        if self.busy.is_some() {
            return None;
        }
        self.busy = Some(busy);
        Some(op)
    }

    /// Starts what someone asked for in a dialog. If it starts, what the last thing they did there had to
    /// say is over.
    fn start_asked(&mut self, busy: Busy, op: Op) -> Option<Op> {
        let op = self.start(busy, op)?;
        self.clear_said();
        Some(op)
    }

    /// A number no dialog, nor its setup details, has had before.
    fn next_number(&mut self) -> u32 {
        self.numbered += 1;
        self.numbered
    }

    fn problem(&mut self, g: Guidance) -> Option<Op> {
        self.clear_said();
        self.notice = Some(g);
        None
    }

    /// Something is wrong with a field: said under it, in place of any notice.
    fn wrong(&mut self, at: FieldId, words: impl Into<String>) -> Option<Op> {
        self.refuse(Refusal::Field(FormError::new(Some(at), words)))
    }

    fn refuse(&mut self, why: Refusal) -> Option<Op> {
        match why {
            Refusal::Field(e) => {
                self.clear_said();
                self.field_error = Some(e);
                None
            }
            Refusal::Form(g) => self.problem(g),
        }
    }

    /// Clears what was last said, as something new starts or opens.
    fn clear_said(&mut self) {
        self.notice = None;
        self.field_error = None;
    }

    // ---- connecting ------------------------------------------------------------------------------

    pub fn submit_pairing(&mut self) -> Option<Op> {
        if self.busy.is_some() {
            return None;
        }
        self.pairing_help = None;
        let pairing = match PairingString::decode(self.pairing.trimmed()) {
            Ok(p) => p,
            Err(e) => return self.wrong(FieldId::Pairing, guidance::from_pairing(&e)),
        };
        let Some(label) = clean_title(self.pc_name.trimmed()) else {
            return self.wrong(
                FieldId::PcName,
                "Give this computer a name. The hub lists each connected computer by name, so you can tell them \
                 apart later.",
            );
        };
        self.clear_said();
        let address = format!("{}:{}", pairing.host, pairing.port);
        self.start(Busy::Pairing { address }, Op::Pair { pairing, label })
    }

    pub fn refresh(&mut self) -> Option<Op> {
        if !self.connected() {
            return None;
        }
        let codes = self.codes_to_ask();
        let op = self.start(Busy::Refreshing, Op::Refresh { codes });
        if op.is_some() {
            self.background_refresh = false;
        }
        op
    }

    /// A background refresh, when one is due and nothing else is running. None while the credential can't be
    /// read: each would try its store again, which may ask the person to unlock it.
    pub fn refresh_due(&mut self, now: Instant) -> Option<Op> {
        if self.credential_unread {
            return None;
        }
        let every = if self.awaiting() {
            WATCH_EVERY
        } else if self.watching_offers() {
            FIRMWARE_WATCH_EVERY
        } else {
            REFRESH_EVERY
        };
        let every = if self.missed_refreshes > 0 {
            every.min(RETRY_SOON)
        } else {
            every
        };
        let due = self
            .refreshed_at
            .is_none_or(|t| now.saturating_duration_since(t) >= every);
        if due && self.confirm.is_none() {
            let op = self.refresh();
            self.background_refresh = op.is_some();
            op
        } else {
            None
        }
    }

    pub fn forget(&mut self) -> Option<Op> {
        self.confirm = Some(Confirm::Forget {
            changed: self.changed_pages(),
        });
        None
    }

    // ---- pages -----------------------------------------------------------------------------------

    pub fn pages(&self) -> &[PageView] {
        self.last.as_ref().map(|r| r.pages.as_slice()).unwrap_or_default()
    }

    pub fn can_add_page(&self) -> bool {
        self.pages().len() < HUB_PAGE_LIMIT
    }

    /// How soon displays pick up a change, for the confirmation message: a time only while every display is
    /// checking in as it should.
    fn next_poll_text(&self) -> String {
        if self.all_on_time() {
            format!(
                "Displays show it at their next check-in, within {}.",
                self.poll_text()
            )
        } else {
            "Displays show it at their next check-in.".into()
        }
    }

    /// The hub is full, or adding this many pages would fill it past its limit.
    fn page_limit_problem(&self, adding: usize) -> Option<Guidance> {
        let have = self.pages().len();
        if have + adding <= HUB_PAGE_LIMIT {
            return None;
        }
        Some(Guidance {
            tone: Tone::Problem,
            title: format!("The hub holds at most {HUB_PAGE_LIMIT} pages"),
            detail: if adding > 1 {
                format!("This would add {adding} pages, and the hub has {have}. Remove some pages first.")
            } else {
                "Remove a page first.".into()
            },
            next: Next::None,
        })
    }

    /// Opens the New page dialog.
    pub fn open_new_page(&mut self) {
        self.show_new_page();
        self.notice = None;
    }

    /// The New page dialog shows. One that wasn't open gets a number of its own.
    fn show_new_page(&mut self) {
        if !self.add.open {
            self.add.opened = self.next_number();
            self.add.open = true;
        }
    }

    /// Whether the New page dialog is showing: it is Pages' own.
    pub fn new_page_shown(&self) -> bool {
        self.add.open && self.section == Section::Pages
    }

    /// This computer has to be paired again. The pairing screen is all there is until then.
    pub fn pair_again(&mut self) {
        self.needs_pairing = true;
        self.close_dialogs();
    }

    /// Forgets what mustn't outlive a new pairing, before `hub` replaces the old one. What the old
    /// pairing had asked for always goes: dialogs, with their strings and setup details, and ticks not
    /// yet sent. What the hub last said, and changes to its pages, stay only if this is the same hub,
    /// told by its key, as it may answer at a new address.
    fn leave_old_pairing(&mut self, hub: &SavedHub) {
        self.close_dialogs();
        self.tick_changes.clear();
        self.ticks_lost.clear();
        // Nothing has been said yet about this pairing's firmware lists.
        self.lists_told = false;
        if self.hub.as_ref().is_none_or(|h| h.spki_sha256 != hub.spki_sha256) {
            self.forget_pages();
            self.names_out.clear();
            self.boards_out.clear();
            self.leave_official();
        }
    }

    /// Closes every dialog and question, and forgets what they held: setup details and keys made with
    /// the hub's old pairing are no use to a new one, and what was open mustn't come back after it.
    fn close_dialogs(&mut self) {
        self.confirm = None;
        self.add.open = false;
        self.finish_setup();
        self.helper = HelperForm::blank();
        self.fw.publisher_open = false;
        self.fw.publisher_string = None;
        self.fw.publisher_label.clear();
        self.fw.label_edit = None;
        self.key_details = None;
        self.replace = None;
        self.design_for = None;
        self.rename = None;
        self.pick_lost = self.picked.take();
        self.note_outstanding();
        self.enrol = Enrol::default();
        self.pending_firmware = None;
        self.drop_form_notice();
    }

    /// Closes the New page dialog, whichever step it is on. What was typed in it goes.
    pub fn close_new_page(&mut self) {
        self.add.open = false;
        self.finish_setup();
        self.drop_form_notice();
    }

    /// A problem with a form is shown in its dialog, and goes when the dialog closes. That the hub
    /// can't be reached, or isn't the paired one, isn't about the form, so it stays.
    fn drop_form_notice(&mut self) {
        self.field_error = None;
        let form = |n: &Guidance| n.tone == Tone::Problem && n.next != Next::Retry;
        if self.notice.as_ref().is_some_and(form) {
            self.notice = None;
        }
    }

    /// Chooses a template from the picker, and shows its form.
    pub fn pick_template(&mut self, i: usize) {
        if let Some(g) = self.page_limit_problem(1) {
            self.notice = Some(g);
            return;
        }
        self.show_new_page();
        if let Some(t) = self.add.templates.get(i) {
            self.add.import = None;
            self.add.form = Some(TemplateForm::new(t.clone(), None));
            self.add.setup = None;
            self.add.feed.clear();
            self.notice = None;
        }
    }

    /// Chooses "A page for your own helper" from the picker, and shows its form.
    pub fn open_helper_page(&mut self) {
        if let Some(g) = self.page_limit_problem(1) {
            self.notice = Some(g);
            return;
        }
        self.show_new_page();
        self.add.import = None;
        self.add.helper_page = Some(HelperPageForm::default());
        self.add.setup = None;
        self.add.feed.clear();
        self.notice = None;
    }

    /// Back to the list of templates.
    pub fn leave_form(&mut self) {
        self.add.import = None;
        self.add.form = None;
        self.add.helper_page = None;
    }

    /// Checks the form for a page the maker's own helper fills, and adds it.
    pub fn submit_helper_page(&mut self) -> Option<Op> {
        let form = self.add.helper_page.as_mut()?;
        let mut page = match form.check() {
            Ok(p) => p,
            Err(e) => {
                form.error = Some(e);
                return None;
            }
        };
        if page.kind == KIND_LAYOUT {
            form.error = Some(FormError::new(
                Some(FieldId::HelperPageKind),
                "A Custom layout page needs a design. Make it from a template file that has one.",
            ));
            return None;
        }
        form.error = None;
        let taken: Vec<String> = self.pages().iter().map(|p| p.title.clone()).collect();
        page.title = unique_title(&page.title, &taken);
        if let Some(g) = self.page_limit_problem(1) {
            self.notice = Some(g);
            return None;
        }
        let feed = page.feed.clone().unwrap_or_default();
        let done = format!(
            "Added {}. It stays empty until a helper sends to the feed {feed}.",
            page.title
        );
        let steps = FeedSteps::new(&feed, &page.kind);
        self.start_asked(
            Busy::Adding {
                done,
                setup: None,
                feed: vec![steps],
            },
            Op::AddPages { pages: vec![page] },
        )
    }

    /// Whether a dialog can be closed now: nothing it started is running. The app's own copy of its firmware
    /// goes on without one.
    pub fn can_leave(&self) -> bool {
        !self.working() || self.busy == Some(Busy::CopyingOfficial)
    }

    /// What Escape closes: a dialog, else the innermost thing shown on the current section, else the
    /// notice. A dialog stays while something it started is running.
    pub fn escape(&mut self) {
        let idle = self.can_leave();
        if self.confirm.is_some() {
            self.confirm_no();
            return;
        }
        if self.setup_only_reads() {
            return;
        }
        // Drawn over whichever section is showing.
        if self.enrol.open {
            if idle {
                self.close_enrol();
            }
            return;
        }
        if self.rename.is_some() {
            if idle {
                self.close_rename();
            }
            return;
        }
        match self.section {
            Section::Pages if self.add.open => {
                if idle {
                    self.close_new_page();
                }
            }
            Section::Pages if self.replace.is_some() => {
                if idle {
                    self.close_replace();
                }
            }
            Section::Hub if self.helper.open => {
                if idle {
                    self.close_helper();
                }
            }
            Section::Settings if self.fw.publisher_open => {
                if idle {
                    self.close_publisher();
                }
            }
            Section::Settings if self.fw.label_edit.is_some() => self.cancel_label(),
            _ => self.dismiss_notice(),
        }
    }

    /// Opens the "Connect a helper" dialog, which is Hub's own, on its form.
    pub fn open_helper(&mut self) {
        self.helper = HelperForm {
            open: true,
            ..HelperForm::blank()
        };
        self.section = Section::Hub;
        // As for `open_enrol`.
        self.clear_said();
    }

    /// Closes it. The helper string goes with it: it was shown once.
    pub fn close_helper(&mut self) {
        self.copied = None;
        self.helper = HelperForm::blank();
        self.drop_form_notice();
    }

    /// Goes to Hub with the "Connect a helper" dialog open, ready to invite a helper for just this feed.
    pub fn invite_for_feed(&mut self, feed: &str) {
        self.open_helper();
        self.helper.claude = feed == Service::ClaudeMax.slug();
        self.helper.chatgpt = feed == Service::ChatgptPlus.slug();
        // A usage feed has its own box, ticked above.
        self.helper.feeds = if is_usage_feed(feed) {
            Vec::new()
        } else {
            vec![feed.to_string()]
        };
        self.confirm = None;
    }

    /// Checks the form and adds the pages it makes.
    pub fn submit_add(&mut self) -> Option<Op> {
        let form = self.add.form.as_mut()?;
        let mut pages = match form.check() {
            Ok(p) => p,
            Err(e) => {
                form.error = Some(form.wrong(FieldId::add_setting, e));
                return None;
            }
        };
        form.error = None;
        let (template, answers) = (form.template.clone(), form.answers());
        // Pages with the same title can't be told apart in the lists, so a new one gets a number.
        let mut taken: Vec<String> = self.pages().iter().map(|p| p.title.clone()).collect();
        for p in &mut pages {
            p.title = unique_title(&p.title, &taken);
            taken.push(p.title.clone());
        }
        if let Some(g) = self.page_limit_problem(pages.len()) {
            self.notice = Some(g);
            return None;
        }
        // Before anything is sent: a hub that old would refuse the page, and not say why.
        if let Some(hub) = self
            .hub_too_old_for_layout()
            .filter(|_| pages.iter().any(|p| p.kind == KIND_LAYOUT))
        {
            return self.problem(layout_needs_hub(&hub));
        }
        let shown = match pages.as_slice() {
            [one] => one.title.clone(),
            many => format!("{} pages", many.len()),
        };
        // A command from someone else's file is never shown. Its pages get the app's own steps instead.
        let imported = self.add.import.is_some() || self.is_imported(&template.id);
        let feed = if imported {
            self.feeds_to_set_up(&template, &answers)
        } else {
            Vec::new()
        };
        let next = match feed.as_slice() {
            [] => self.next_poll_text(),
            [one] if pages.len() == 1 => {
                format!("It stays empty until a helper sends to the feed {}.", one.feed)
            }
            [one] => format!(
                "What a helper fills stays empty until one sends to the feed {}.",
                one.feed
            ),
            many => format!(
                "What a helper fills stays empty until one sends to its feed: {}.",
                guidance::all_of(&many.iter().map(|s| s.feed.clone()).collect::<Vec<_>>())
            ),
        };
        let done = format!("Added {shown}. {next}");
        let setup = template.setup.filter(|_| !imported).map(|s| SetupNote {
            help: s.help,
            command: s.command,
        });
        self.start_asked(Busy::Adding { done, setup, feed }, Op::AddPages { pages })
    }

    /// Done with the setup step: back to the list of templates, for the next new page.
    pub fn finish_setup(&mut self) {
        self.copied = None;
        self.add.setup = None;
        self.add.feed.clear();
        self.add.import = None;
        self.add.import_file.clear();
        self.add.form = None;
        self.add.helper_page = None;
    }

    /// What is wrong with the form in view.
    pub fn form_error(&self) -> Option<&FormError> {
        if self.setup_only_reads() {
            return None;
        }
        let on_pages = self.connected() && self.section == Section::Pages && !self.enrol.open;
        if !on_pages {
            // A key's name is typed on a page one can leave, unlike a dialog.
            let naming = (self.section, self.settings_tab) == (Section::Settings, SettingsTab::Advanced);
            let shown = |e: &&FormError| naming || e.at != Some(FieldId::SignerLabel);
            return self.field_error.as_ref().filter(shown);
        }
        if self.replace_shown() {
            // It has no fields, and the editor behind it isn't what it is about.
            return None;
        }
        if !self.new_page_shown() {
            return self.edit.as_ref()?.error.as_ref();
        }
        match (&self.add.form, &self.add.helper_page) {
            (Some(f), _) => f.error.as_ref(),
            (_, Some(f)) => f.error.as_ref(),
            _ => None,
        }
    }

    /// A frame is about to be drawn: nothing has said what is wrong with the form in view yet.
    pub fn start_drawing(&self) {
        self.error_told.set(false);
    }

    /// What is wrong with a field, for the field to say as it is drawn.
    pub fn error_at(&self, id: FieldId) -> Option<String> {
        let e = self.form_error().filter(|e| e.at == Some(id))?;
        self.error_told.set(true);
        Some(e.words.clone())
    }

    /// What is wrong with the form in view, if nothing drawn in this frame has said it: it is about the
    /// form as a whole, or about a field that isn't showing. Ask once the fields are drawn, and show the
    /// answer: a button that is refused must never seem to do nothing.
    pub fn unplaced_error(&self) -> Option<FormError> {
        let e = self.form_error().filter(|_| !self.error_told.get())?;
        self.error_told.set(true);
        Some(e.clone())
    }

    /// Whether the form in view is in a dialog, rather than on a section's own page.
    pub fn form_in_dialog(&self) -> bool {
        self.enrol.open
            || self.helper.open
            || self.fw.publisher_open
            || self.new_page_shown()
            || self.replace_shown()
            || self.rename.is_some()
    }

    /// Displays that joined the hub since setup details that may have reached the display just
    /// installed on, by name. One of them may be it: the hub can't tell.
    pub fn joined_meanwhile(&self) -> Vec<String> {
        let Some(p) = &self.pending_firmware else {
            return Vec::new();
        };
        // One added from another computer may be new here too, so it has to have the right name.
        self.joined_from(&p.port).map(|d| d.name.clone()).collect()
    }

    /// Clears messages about what was typed once someone types again.
    pub fn typing(&mut self) {
        self.field_error = None;
        if let Some(f) = self.add.form.as_mut() {
            f.error = None;
        }
        if let Some(f) = self.add.helper_page.as_mut() {
            f.error = None;
        }
        if let Some(e) = self.edit.as_mut() {
            e.error = None;
        }
    }

    /// Moves a page up (`-1`) or down (`1`).
    pub fn move_page(&mut self, id: &str, delta: i32) -> Option<Op> {
        // Before the list is changed below: a move that isn't sent mustn't show.
        if self.busy.is_some() {
            return None;
        }
        let mut ids: Vec<String> = self.pages().iter().map(|p| p.id.clone()).collect();
        let from = ids.iter().position(|p| p == id)?;
        let to = from as i64 + delta as i64;
        if to < 0 || to >= ids.len() as i64 {
            return None;
        }
        ids.swap(from, to as usize);
        // Shown at once, so repeated presses feel immediate; the hub's answer replaces it.
        if let Some(r) = self.last.as_mut() {
            r.pages.swap(from, to as usize);
        }
        let done = format!("Order saved. {}", self.next_poll_text());
        self.start(Busy::Saving { done }, Op::Reorder { ids })
    }

    pub fn ask_remove_page(&mut self, id: &str) {
        if let Some(p) = self.pages().iter().find(|p| p.id == id) {
            self.confirm = Some(Confirm::RemovePage {
                id: p.id.clone(),
                title: p.title.clone(),
            });
        }
    }

    pub fn page_rows(&self, now: Instant) -> Vec<PageRow> {
        let hub_now = self.hub_now(now);
        self.pages()
            .iter()
            .map(|p| {
                let content = p.content.as_ref();
                let updated = content.and_then(|c| c.updated_at);
                let tag = page_tag(p, hub_now);
                let (live, stale) = (tag.starts_with("Live"), tag == OUT_OF_DATE);
                let ago = |at: Timestamp, now| short_duration(at.seconds_until(now).max(0));
                let freshness = match (p.source, updated, hub_now) {
                    (Source::Demo, _, _) => String::new(),
                    (_, None, _) => tag.clone(),
                    (_, Some(_), None) => String::new(),
                    (Source::Manual, Some(at), Some(now)) => format!("Changed {} ago", ago(at, now)),
                    (_, Some(at), Some(now)) if live => format!("Updated {} ago", ago(at, now)),
                    (_, Some(at), Some(now)) => format!("{tag}, updated {} ago", ago(at, now)),
                };
                PageRow {
                    id: p.id.clone(),
                    title: p.title.clone(),
                    kind: kind_label(&p.kind),
                    origin: origin_text(p.source, p.feed.as_deref()),
                    live,
                    stale,
                    unsaved: self.why_unsaved(&p.id),
                    tag,
                    freshness,
                    note: content.and_then(|c| c.note.clone()),
                    shown: Shown::of_page(p, hub_now),
                    on_displays: self.on_displays_text(&p.id),
                }
            })
            .collect()
    }

    // ---- displays ----------------------------------------------------------------------------------

    pub fn displays(&self) -> &[DisplayView] {
        self.last
            .as_ref()
            .map(|r| r.displays.as_slice())
            .unwrap_or_default()
    }

    /// The ids of the pages a display really shows: the first ten ticked, in the shared order. `None`
    /// if the last refresh had nothing for it.
    fn shown_ids(&self, display: &str) -> Option<Vec<&str>> {
        let ticked = self.last.as_ref()?.ticks.get(display)?;
        Some(
            self.pages()
                .iter()
                .map(|p| p.id.as_str())
                .filter(|id| ticked.iter().any(|t| t == id))
                .take(MAX_PAGES)
                .collect(),
        )
    }

    /// The names of the displays that show a page. `None` when there are no displays, or when the hub
    /// doesn't say what they show.
    pub fn shown_on(&self, page: &str) -> Option<Vec<&str>> {
        if self.displays().iter().all(|d| self.shown_ids(&d.id).is_none()) {
            return None;
        }
        Some(
            self.displays()
                .iter()
                .filter(|d| self.shown_ids(&d.id).is_some_and(|ids| ids.contains(&page)))
                .map(|d| d.name.as_str())
                .collect(),
        )
    }

    /// [`Model::shown_on`] in words.
    pub fn on_displays_text(&self, page: &str) -> Option<String> {
        let names = self.shown_on(page)?;
        Some(if names.is_empty() {
            "Not on any display".into()
        } else {
            format!("On: {}", names.join(", "))
        })
    }

    /// What the hub has ticked on a display, or will have once the save under way is answered.
    fn saved_ticks(&self, display: &str) -> Option<&[String]> {
        match &self.busy {
            Some(Busy::Ticking { display: d, sent }) if d == display => Some(sent),
            _ => self.last.as_ref()?.ticks.get(display).map(Vec::as_slice),
        }
    }

    /// The pages ticked on a display now, with changes still waiting to be sent.
    fn effective_ticks(&self, display: &str) -> Option<HashSet<String>> {
        Some(self.with_changes(display, self.saved_ticks(display)?))
    }

    /// These ticks with a display's waiting changes made to them.
    fn with_changes(&self, display: &str, saved: &[String]) -> HashSet<String> {
        let mut on: HashSet<String> = saved.iter().cloned().collect();
        for (page, want) in self.tick_changes.get(display).into_iter().flatten() {
            if *want {
                on.insert(page.clone());
            } else {
                on.remove(page);
            }
        }
        on
    }

    /// The pages a display shows, just as the hub sends them to it. `None` if the hub doesn't say
    /// which they are.
    pub fn display_pages(&self, display: &str, now: Instant) -> Option<Vec<hub_protocol::Page>> {
        let on = self.effective_ticks(display)?;
        let pages: Vec<StoredPage> = self
            .pages()
            .iter()
            .filter(|p| on.contains(&p.id))
            .take(MAX_PAGES)
            .cloned()
            .collect();
        Some(build_snapshot(self.hub_now(now)?, self.poll_seconds(), &pages).pages)
    }

    /// Every page as the hub would send it to a display, by its id. A page too damaged to send isn't
    /// there.
    pub fn sent_pages(&self, now: Instant) -> HashMap<String, hub_protocol::Page> {
        let Some(hub_now) = self.hub_now(now) else {
            return HashMap::new();
        };
        // One snapshot takes as many as one display shows.
        self.pages()
            .chunks(MAX_PAGES)
            .flat_map(|some| build_snapshot(hub_now, self.poll_seconds(), some).pages)
            .map(|p| (p.id.clone(), p))
            .collect()
    }

    /// How long a display waits between check-ins.
    fn poll_seconds(&self) -> u32 {
        self.last
            .as_ref()
            .map_or(DEFAULT_REFRESH_SECONDS, |r| r.preview.refresh_after_seconds)
    }

    /// A display's "Pages on this display" list. `None` if the hub's answer had nothing for it.
    pub fn tick_view(&self, display: &str) -> Option<TickView> {
        let on = self.effective_ticks(display)?;
        let ticked = self.pages().iter().filter(|p| on.contains(&p.id)).count();
        let mut seen = 0;
        let rows = self
            .pages()
            .iter()
            .map(|p| {
                let is_on = on.contains(&p.id);
                if is_on {
                    seen += 1;
                }
                TickRow {
                    id: p.id.clone(),
                    title: p.title.clone(),
                    kind: crate::shown::kind_label(&p.kind),
                    ticked: is_on,
                    waiting: is_on && seen > MAX_PAGES,
                    can_change: is_on || ticked < MAX_PAGES,
                }
            })
            .collect();
        Some(TickView {
            rows,
            ticked,
            saving: self.tick_changes.contains_key(display)
                || matches!(&self.busy, Some(Busy::Ticking { display: d, .. }) if d == display),
            full: ticked >= MAX_PAGES,
            // Not while the boxes show it again, on its way to the hub.
            lost: self
                .ticks_lost
                .get(display)
                .is_some_and(|l| l.iter().any(|(page, want)| on.contains(page) != *want)),
        })
    }

    /// Ticks or unticks a page on a display. Ticking past ten does nothing. The change waits for
    /// [`Model::save_due_ticks`].
    pub fn toggle_tick(&mut self, display: &str, page: &str) {
        let Some(on) = self.effective_ticks(display) else {
            return;
        };
        if !self.pages().iter().any(|p| p.id == page) {
            return;
        }
        let want = !on.contains(page);
        let ticked = self.pages().iter().filter(|p| on.contains(&p.id)).count();
        if want && ticked >= MAX_PAGES {
            return;
        }
        let saved = self
            .saved_ticks(display)
            .is_some_and(|t| t.iter().any(|x| x == page));
        let changes = self.tick_changes.entry(display.to_string()).or_default();
        // Back to what the hub has, or is being sent: nothing more to save for this page.
        if want == saved {
            changes.remove(page);
        } else {
            changes.insert(page.to_string(), want);
        }
        if changes.is_empty() {
            self.tick_changes.remove(display);
        }
        // What was lost there is wanted this way now. If the hub has it so, that is over.
        if let Some(lost) = self.ticks_lost.get_mut(display).and_then(|l| l.get_mut(page)) {
            *lost = want;
            self.prune_ticks_lost();
        }
    }

    /// Sends the first display's waiting tick changes, once nothing else is running. Call it after a
    /// tick and after every answer: ticks made while something runs then go one display at a time,
    /// and several on one display go together.
    pub fn save_due_ticks(&mut self) -> Option<Op> {
        if self.busy.is_some() || !self.connected() {
            return None;
        }
        let display = self
            .displays()
            .iter()
            .find(|d| self.tick_changes.contains_key(&d.id))?
            .id
            .clone();
        let ids: Vec<String> = self
            .tick_view(&display)?
            .rows
            .into_iter()
            .filter(|r| r.ticked)
            .map(|r| r.id)
            .collect();
        self.tick_changes.remove(&display);
        self.start(
            Busy::Ticking {
                display: display.clone(),
                sent: ids.clone(),
            },
            Op::SetDisplayPages { display, ids },
        )
    }

    /// A display's ticks weren't saved, so its boxes go back to what the hub has, along with any
    /// changes made to them since. When the hub can't be reached, so do those waiting for other
    /// displays: each would only fail in its turn.
    fn ticks_failed(&mut self, display: &str, sent: &[String], unreachable: bool, why: Guidance) -> Guidance {
        let mut names = vec![self.display_name(display)];
        // What was sent and isn't on the hub, then what was changed since.
        let has = self.saved_ticks(display).unwrap_or_default();
        let ticked = sent
            .iter()
            .filter(|p| !has.contains(p))
            .map(|p| (p.clone(), true));
        let unticked = has
            .iter()
            .filter(|p| !sent.contains(p))
            .map(|p| (p.clone(), false));
        let mut wanted: HashMap<String, bool> = ticked.chain(unticked).collect();
        wanted.extend(self.tick_changes.remove(display).unwrap_or_default());
        self.ticks_lost
            .entry(display.to_string())
            .or_default()
            .extend(wanted);
        if unreachable {
            names.extend(
                self.displays()
                    .iter()
                    .filter(|d| self.tick_changes.contains_key(&d.id))
                    .map(|d| d.name.clone()),
            );
            for (other, wanted) in std::mem::take(&mut self.tick_changes) {
                self.ticks_lost.entry(other).or_default().extend(wanted);
            }
        }
        // What to check when nothing answers is for the notice about that, at the next check. A hub
        // that isn't the paired one has more to say, and says it here.
        let reason = if unreachable && why.next == Next::Retry {
            format!("{}.", why.title)
        } else {
            format!("{}. {}", why.title, why.detail)
        };
        Guidance {
            tone: why.tone,
            title: format!("The pages on {} {NOT_SAVED}", names.join(" and ")),
            detail: format!("{reason} The boxes show what the hub had when it last answered."),
            next: why.next.lasting(),
        }
    }

    /// Selects the first page not on the hub before, unless that would lose changes to another.
    fn select_added(&mut self, old: &[String], now: Instant) {
        if self.edit.as_ref().is_some_and(EditPage::holds_changes) {
            return;
        }
        let added = self.pages().iter().find(|p| !old.contains(&p.id));
        if let Some(id) = added.map(|p| p.id.clone()) {
            self.begin_edit(&id, now);
        }
    }

    /// New pages the hub ticked on a display that already shows ten, so it doesn't show them yet.
    fn held_back(&self, old: &[String], new: &Refresh) -> String {
        let fresh: Vec<&str> = new
            .pages
            .iter()
            .map(|p| p.id.as_str())
            .filter(|id| !old.iter().any(|o| o == id))
            .collect();
        let mut out = Vec::new();
        for d in &new.displays {
            let Some(ticked) = new.ticks.get(&d.id) else {
                continue;
            };
            let shown: Vec<&str> = new
                .pages
                .iter()
                .map(|p| p.id.as_str())
                .filter(|id| ticked.iter().any(|t| t == id))
                .take(MAX_PAGES)
                .collect();
            if fresh
                .iter()
                .any(|id| ticked.iter().any(|t| t == id) && !shown.contains(id))
            {
                out.push(format!(
                    "Not shown on {} yet: it already shows {MAX_PAGES} pages.",
                    d.name
                ));
            }
        }
        out.join(" ")
    }

    pub fn ask_revoke(&mut self, id: &str) {
        if let Some(d) = self.displays().iter().find(|d| d.id == id) {
            self.confirm = Some(Confirm::RevokeDisplay {
                id: d.id.clone(),
                name: d.name.clone(),
                old: false,
            });
        }
    }

    /// The card left over from before a display's firmware was installed again, by its id and name, once
    /// the display has come back as a new one. Not if that card has checked in since. There is none once the new
    /// display has taken the old one's place, as the hub then removes it.
    pub fn old_card(&self) -> Option<(String, String)> {
        let Replaced { id, since } = self.enrol.replaces.as_ref()?;
        let old = self.displays().iter().find(|d| d.id == *id)?;
        let back = matches!(self.enrol.stage, EnrolStage::Joined { .. });
        (back && !checked_in_since(old, *since)).then(|| (id.clone(), old.name.clone()))
    }

    /// Asks before removing that card.
    pub fn ask_remove_old(&mut self) {
        if let Some((id, name)) = self.old_card() {
            self.confirm = Some(Confirm::RevokeDisplay { id, name, old: true });
        }
    }

    /// Whether the window can close now. If that would lose something, it asks first, and `closing` says
    /// if the answer is yes.
    pub fn may_close(&mut self) -> bool {
        let lost = self.closing_loses();
        let may = lost.is_none();
        if let Some(lost) = lost {
            self.confirm = Some(Confirm::CloseWindow(lost));
        }
        may
    }

    /// What closing the window now would interrupt or lose, if anything.
    fn closing_loses(&self) -> Option<Closing> {
        let leaves = match (&self.enrol.stage, self.setup_unfinished()) {
            (EnrolStage::Installing { port }, _) => Some(Unfinished::Installing { port: port.clone() }),
            (_, Some((name, unsure))) => Some(Unfinished::Setup { name, unsure }),
            _ => match &self.busy {
                Some(Busy::Sending { port, .. }) => Some(Unfinished::Sending { port: port.clone() }),
                _ => None,
            },
        };
        let changed = self.changed_pages();
        (leaves.is_some() || !changed.is_empty()).then_some(Closing { leaves, changed })
    }

    /// The display that closing Add a display would leave half set up, by name, and whether its details may
    /// have reached it: its firmware was just installed. One that may have joined since is as good as done.
    fn setup_unfinished(&self) -> Option<(String, bool)> {
        let p = self.pending_firmware.as_ref()?;
        // On their way, they may be there already.
        let unsure = self.installed_in_doubt() || matches!(self.busy, Some(Busy::Sending { .. }));
        self.joined_meanwhile()
            .is_empty()
            .then(|| (p.name.clone(), unsure))
    }

    /// Whether a display is online, and when it last checked in. The hub only knows the last time a
    /// display asked for its pages, so "online" is the app's own rule. While the hub can't be
    /// reached, no display is said to be.
    pub fn check_in(&self, d: &DisplayView, now: Instant) -> CheckIn {
        let (Some(at), Some(now)) = (d.last_seen_at, self.hub_now(now)) else {
            return CheckIn {
                online: false,
                words: "Not checked in yet".into(),
            };
        };
        let ago = at.seconds_until(now).max(0);
        let online = self.online != Some(false) && ago <= ONLINE_POLLS * i64::from(self.poll_seconds());
        CheckIn {
            online,
            words: format!(
                "{}Last check-in {} ago",
                if online { "Online. " } else { "" },
                short_duration(ago)
            ),
        }
    }

    /// Asks the hub for setup details with the name and network typed in.
    pub fn create_setup(&mut self) -> Option<Op> {
        let (name, wifi) = match self.typed_details() {
            Ok(typed) => typed,
            Err(e) => return self.refuse(Refusal::Field(e)),
        };
        let asked = Op::NewEnrolment {
            name: name.clone(),
            replaces: self.takes_place_of(),
        };
        let op = self.start_asked(Busy::Enrolling, asked)?;
        self.enrol.name.set(&name);
        self.enrol.checked_wifi = Some(wifi);
        self.enrol.called = Some(name);
        Some(op)
    }

    /// The display's name and its Wi-Fi details, checked. The network is always needed: an install erases
    /// it, and whether a display already has one, the app can't tell.
    fn typed_details(&self) -> Result<(String, Wifi), FormError> {
        let e = &self.enrol;
        let name = match self.name_kept() {
            Some(name) => name.to_string(),
            None => clean_title(e.name.trimmed())
                .ok_or_else(|| FormError::new(Some(FieldId::EnrolName), NAME_A_DISPLAY))?,
        };
        let wifi = wifi_of((FieldId::Ssid, &e.ssid), (FieldId::Password, &e.password))?;
        let why = if self.pending_firmware.is_some() {
            "Installing erased the display's Wi-Fi settings, so it needs them again."
        } else if self.installs() {
            "Installing erases the display's Wi-Fi settings, so it needs them again."
        } else {
            "Without it the display can't reach the hub."
        };
        let missing = || {
            FormError::new(
                Some(FieldId::Ssid),
                format!("Enter the Wi-Fi network's name. {why}"),
            )
        };
        Ok((name, wifi.ok_or_else(missing)?))
    }

    /// Goes back to the form once the setup details run out, as the hub won't take them any more. True if
    /// they just did.
    pub fn expire_setup(&mut self, now: Instant) -> bool {
        if self.busy.is_some()
            || self.enrol.stage != EnrolStage::Ready
            || self.setup_expires_in(now).is_none_or(|s| s > 0)
        {
            return false;
        }
        self.enrol.bundle = None;
        self.enrol.stage = EnrolStage::Form;
        self.enrol.tried = false;
        let (title, detail) = match self.look_for_sent() {
            Some(look) => (
                "The setup details have run out",
                format!("{look} If it doesn't, type your Wi-Fi details again and send new ones."),
            ),
            None => (
                "The setup details ran out before they were sent",
                "Type your Wi-Fi details again to make new ones, as the app doesn't keep them.".into(),
            ),
        };
        let why = Guidance {
            tone: Tone::Problem,
            title: title.into(),
            detail,
            next: Next::None,
        };
        self.enrol.why = Some(why.clone());
        self.problem(why);
        true
    }

    /// The addresses a display should try: the hub's own list, then the address this PC uses.
    pub fn bundle_hosts(&self) -> Vec<String> {
        let mut hosts: Vec<String> = self
            .last
            .as_ref()
            .map(|r| r.status.hosts.clone())
            .unwrap_or_default();
        if let Some(h) = &self.hub {
            if !hosts.iter().any(|x| x.eq_ignore_ascii_case(&h.host)) {
                hosts.push(h.host.clone());
            }
        }
        hosts.truncate(MAX_HOSTS);
        hosts
    }

    /// The port a display should use: the one this PC reaches the hub on is known to work; the
    /// hub's own idea is the fallback.
    pub fn bundle_port(&self) -> u16 {
        match (self.hub.as_ref(), self.last.as_ref().map(|r| r.status.port)) {
            (Some(h), _) => h.port,
            (None, Some(p)) if p != 0 => p,
            _ => 8443,
        }
    }

    /// The `dh1.` string that pairs a helper or publisher with this hub, from an invite's secret.
    fn invite_string(&self, secret: &str) -> Option<String> {
        use base64::Engine;
        let h = self.hub.as_ref()?;
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(secret)
            .ok()?;
        let secret: [u8; 16] = raw.try_into().ok()?;
        Some(
            PairingString {
                host: h.host.clone(),
                port: h.port,
                spki_sha256: h.pin()?,
                secret,
            }
            .encode(),
        )
    }

    pub fn send_usb(&mut self, port: &str) -> Option<Op> {
        let bundle = self.enrol.bundle.clone()?;
        let port = self.listed_port(port);
        if port.is_empty() || self.busy.is_some() || self.port_taken(&port) {
            return None;
        }
        // Keys from an install go only to the board installed on: they would make any other display trust
        // that maker. They wait while details go without them, and are dropped once those have been sent.
        let bundle = self.bundle_with_pending(bundle, &port);
        let keys = self.pending_firmware.as_ref().map(|_| bundle.firmware.is_some());
        let op = self.start_asked(
            Busy::Sending {
                port: port.clone(),
                keys,
            },
            Op::SendUsb {
                listed: self.board_listed(&port),
                watch: self.enrol.watch.clone(),
                port,
                bundle,
            },
        );
        self.note_known(op.is_some());
        op
    }

    /// Whether a port can't be used yet, as the app is still asking what is on it. Says so.
    fn port_taken(&mut self, port: &str) -> bool {
        let taken = self.port_in_use(port);
        if taken {
            self.problem(Guidance {
                tone: Tone::Problem,
                title: format!("The app is still checking {port}"),
                detail: "That takes up to 10 seconds. Then try again.".into(),
                next: Next::None,
            });
        }
        taken
    }

    /// The port someone chose or typed, called what the list calls it if it is there.
    fn listed_port(&self, typed: &str) -> String {
        let typed = typed.trim();
        let listed = self.enrol.ports.iter().find(|p| same_port(&p.name, typed));
        listed.map_or(typed, |p| &p.name).to_string()
    }

    /// Notes the displays there are as setup details go out, so that only one added since is taken for
    /// the one they are for.
    fn note_known(&mut self, going: bool) {
        if going {
            self.enrol.known = self.displays().iter().map(|d| d.id.clone()).collect();
        }
    }

    /// Saves the setup details to a file, from the dialog for that only. Keys waiting from an install are
    /// never there: they go only over USB, to the port the firmware was installed through.
    pub fn save_bundle(&mut self, path: PathBuf) -> Option<Op> {
        // The wizard has said that what is typed there goes over USB only.
        if self.enrol.route != Route::File {
            return None;
        }
        let bundle = self.enrol.bundle.clone()?;
        let op = self.start_asked(Busy::SavingFile, Op::SaveBundle { path, bundle });
        self.note_known(op.is_some());
        op
    }

    /// Acts on a file someone chose, now or as soon as what is running is done.
    pub fn pick(&mut self, picked: Picked) -> Option<Op> {
        self.picked = Some(picked);
        self.take_picked()
    }

    /// The operation for a file chosen while something else was running, once that is done.
    pub fn take_picked(&mut self) -> Option<Op> {
        if self.busy.is_some() {
            return None;
        }
        // Not if the dialog it was for has closed or moved on since: a setup file's one-time secret may be
        // used by now, or another display's.
        let enrol = &self.enrol;
        match self.picked.take()? {
            Picked::SetupFile(path, details)
                if enrol.open
                    && enrol.route == Route::File
                    && enrol.stage == EnrolStage::Ready
                    && enrol.details == details =>
            {
                self.save_bundle(path)
            }
            Picked::Package(path, opened)
                if enrol.open && enrol.stage == EnrolStage::Choose && enrol.opened == opened =>
            {
                self.load_package(PackageSource::File(path))
            }
            Picked::Upload(path) if self.connected() => self.upload_firmware(path),
            Picked::Template(path, opened)
                if self.connected() && self.add.opened == opened && self.can_choose_template() =>
            {
                self.read_template(path)
            }
            Picked::Design(path, page) if self.can_take_design(&page) => self.read_design(path, page),
            Picked::Export(path, page) if self.connected() && self.pages().iter().any(|p| p.id == page) => {
                self.save_export(path, &page)
            }
            over => {
                self.pick_dropped(&over);
                None
            }
        }
    }

    /// Says that a file someone chose came to nothing, after any problem that is still to be read.
    fn pick_dropped(&mut self, picked: &Picked) {
        let (title, why) = match picked {
            Picked::SetupFile(..) => (
                "The setup file wasn't saved",
                "The setup details it was to hold have been used or have run out, or their dialog was closed.",
            ),
            Picked::Package(..) => (
                "The Display firmware file wasn't loaded",
                "The dialog it was chosen for has closed or moved on. To use it, choose it again there.",
            ),
            Picked::Upload(_) => (
                "The Display firmware file wasn't added",
                "This computer has to be connected to the hub first. Once it is, choose the file again.",
            ),
            Picked::Template(..) => (
                "The template file wasn't opened",
                "The dialog it was chosen for has closed or moved on. To use it, choose it again there.",
            ),
            Picked::Export(..) => (
                "The template file wasn't saved",
                "The page it was for has gone, or this computer isn't connected to the hub any more.",
            ),
            Picked::Design(..) => (
                "The template file wasn't opened",
                "The page it was chosen for has gone, or its dialog has closed. To use it, choose it again there.",
            ),
        };
        match &mut self.notice {
            Some(n) if n.tone != Tone::Done => {
                n.detail = format!("{} {title}. {why}", n.detail);
            }
            notice => {
                *notice = Some(Guidance {
                    tone: Tone::Problem,
                    title: title.into(),
                    detail: why.into(),
                    next: Next::None,
                });
            }
        }
    }

    /// Cancels Add a display, or closes it once done: nothing about the display outlives the dialog. One
    /// whose firmware was just installed and that still has no setup details can then only be finished
    /// by installing again, so that asks first.
    pub fn close_enrol(&mut self) {
        if let Some((name, unsure)) = self.setup_unfinished() {
            self.confirm = Some(Confirm::StopSetup { name, unsure });
        } else if let Some(p) = &self.pending_firmware {
            // The dialog has just said it can be closed.
            let name = p.name.clone();
            self.stop_setup(&name, self.installed_in_doubt());
        } else {
            self.enrol_closed();
        }
    }

    /// Empties Add a display. What it leaves undone is said from now on by the window.
    fn enrol_closed(&mut self) {
        self.note_outstanding();
        self.enrol = Enrol::default();
        self.drop_form_notice();
        self.say_whats_left_too();
    }

    /// Leaves a display whose firmware was just installed without its setup details, and says so. If one
    /// has joined since they may have reached it, that is what to say.
    fn stop_setup(&mut self, name: &str, unsure: bool) {
        let joined = self.joined_meanwhile();
        let codes = if unsure { self.codes_in_doubt() } else { Vec::new() };
        let port = self.pending_firmware.take().map(|p| p.port).unwrap_or_default();
        self.field_error = None;
        if !joined.is_empty() {
            let (title, if_so) = guidance::joined_since(&joined, &port);
            let detail = format!(
                "{if_so} and nothing more is needed. If not, choose Add a display and install Display \
                 firmware on the display on {port} over USB again."
            );
            self.notice = Some(Guidance::done(title, detail));
            self.say_whats_left_too();
        } else {
            self.leave_undone(guidance::left_unfinished(name, unsure), name, codes);
        }
        // Last, as one that has joined since ends what was just noted about it.
        self.note_outstanding();
        self.enrol = Enrol::default();
    }

    /// In Add a display, after an install: starts again for a different display, without the first one's
    /// setup details and keys, and says how that one was left.
    pub fn set_up_another(&mut self) {
        let Some(p) = &self.pending_firmware else {
            return;
        };
        let name = p.name.clone();
        self.stop_setup(&name, self.installed_in_doubt());
        let says = self.notice.take();
        self.open_enrol();
        self.notice = says;
    }

    /// The setup details' expiry, by the hub's clock.
    pub fn setup_expires_in(&self, now: Instant) -> Option<i64> {
        let b = self.enrol.bundle.as_ref()?;
        Some(self.hub_now(now)?.seconds_until(b.enrolment.expires_at))
    }

    // ---- helpers -----------------------------------------------------------------------------------

    pub fn helpers(&self) -> &[HelperView] {
        self.last
            .as_ref()
            .map(|r| r.helpers.as_slice())
            .unwrap_or_default()
    }

    /// The hub's helpers, with what each one fills worked out from the feeds it may send to.
    pub fn helper_rows(&self) -> Vec<HelperRow> {
        let row = |h: &HelperView| {
            let (mut fills, mut unused) = (Vec::new(), Vec::new());
            for feed in &h.feeds {
                let before = fills.len();
                fills.extend(
                    self.pages()
                        .iter()
                        .filter(|p| p.source == Source::Helper && p.feed.as_ref() == Some(feed))
                        .map(|p| p.title.clone()),
                );
                if fills.len() == before {
                    unused.push(
                        Service::from_slug(feed)
                            .map_or_else(|| feed.clone(), |s| format!("{} usage", s.default_title())),
                    );
                }
            }
            HelperRow {
                id: h.id.clone(),
                label: h.label.clone(),
                fills,
                unused,
                connected: h.created_at,
                removed: h.revoked,
            }
        };
        self.helpers().iter().map(row).collect()
    }

    /// The feeds of the hub's helper pages, other than the usage feeds, to tick when inviting a
    /// helper. In page order, each once. A feed that is ticked stays offered (last) even when no
    /// listed page takes it, so it can still be sent or unticked.
    pub fn helper_feed_choices(&self) -> Vec<FeedChoice> {
        let mut out: Vec<FeedChoice> = Vec::new();
        for p in self.pages().iter().filter(|p| p.source == Source::Helper) {
            let Some(feed) = p.feed.as_deref() else { continue };
            if is_usage_feed(feed) {
                continue;
            }
            match out.iter_mut().find(|c| c.feed == feed) {
                Some(c) => c.pages.push(p.title.clone()),
                None => out.push(FeedChoice {
                    feed: feed.to_string(),
                    pages: vec![p.title.clone()],
                    ticked: self.helper.feeds.iter().any(|f| f == feed),
                }),
            }
        }
        for feed in &self.helper.feeds {
            if !out.iter().any(|c| &c.feed == feed) && !is_usage_feed(feed) {
                out.push(FeedChoice {
                    feed: feed.clone(),
                    pages: Vec::new(),
                    ticked: true,
                });
            }
        }
        out
    }

    /// Ticks or unticks one of the hub's helper-page feeds for the next invite.
    pub fn toggle_helper_feed(&mut self, feed: &str) {
        match self.helper.feeds.iter().position(|f| f == feed) {
            Some(at) => {
                self.helper.feeds.remove(at);
            }
            None => self.helper.feeds.push(feed.to_string()),
        }
    }

    /// The feeds the helper form asks for, checked by the hub's rules, or what is wrong.
    fn helper_feeds(&self) -> Result<Vec<String>, Refusal> {
        let typed_wrong = |words: String| Refusal::Field(FormError::new(Some(FieldId::HelperOther), words));
        // Each service the usage helper reports is the feed of the same name.
        let mut feeds: Vec<String> = [
            (self.helper.claude, Service::ClaudeMax),
            (self.helper.chatgpt, Service::ChatgptPlus),
        ]
        .into_iter()
        .filter(|&(on, _)| on)
        .map(|(_, s)| s.slug().to_string())
        .collect();
        for c in self.helper_feed_choices().into_iter().filter(|c| c.ticked) {
            feeds.push(c.feed);
        }
        // A paste is cut to fit, back to a character boundary, so treat a box within one character
        // (at most 4 bytes) of full as cut.
        if self.helper.other.text.len() + 4 > self.helper.other.max_len {
            return Err(typed_wrong(
                "That list of feeds is too long. Type fewer, or tick the ones your pages already have."
                    .into(),
            ));
        }
        for typed in self
            .helper
            .other
            .text
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|t| !t.is_empty())
        {
            if !valid_feed(typed) {
                return Err(typed_wrong(format!(
                    "{typed} can't be a feed's name. {}",
                    feed_rule()
                )));
            }
            feeds.push(typed.to_string());
        }
        let mut seen = HashSet::new();
        feeds.retain(|f| seen.insert(f.clone()));
        if feeds.is_empty() {
            return Err(Refusal::Form(Guidance {
                tone: Tone::Problem,
                title: "Choose what the helper sends to".into(),
                detail: "A feed is the name a helper, a small program that sends figures to the hub, sends data to. \
                         Choose Claude Max (from Claude Code), ChatGPT Plus (from Codex), or a feed of your own: tick \
                         one of your helper pages' feeds, or type its name."
                    .into(),
                next: Next::None,
            }));
        }
        if feeds.len() > HUB_PAGE_LIMIT {
            return Err(Refusal::Form(Guidance {
                tone: Tone::Problem,
                title: format!("A helper can send to at most {HUB_PAGE_LIMIT} feeds"),
                detail: "Choose fewer.".into(),
                next: Next::None,
            }));
        }
        Ok(feeds)
    }

    pub fn create_helper(&mut self) -> Option<Op> {
        let feeds = match self.helper_feeds() {
            Ok(f) => f,
            Err(why) => return self.refuse(why),
        };
        let label = clean_title(self.pc_name.trimmed()).unwrap_or_else(|| "Helper".into());
        if self.busy.is_some() {
            return None;
        }
        self.helper.string = None;
        self.copied = None;
        self.helper.invited = feeds.clone();
        self.start_asked(
            Busy::Saving { done: String::new() },
            Op::NewHelper(NewHelper { label, feeds }),
        )
    }

    /// Whether the last helper string is for `usage-helper`, for `hub-send`, or for both: the usage
    /// feeds are usage-helper's, any other feed hub-send's.
    pub fn invite_programs(&self) -> (bool, bool) {
        let usage = |f: &String| is_usage_feed(f);
        (
            self.helper.invited.iter().any(usage),
            self.helper.invited.iter().any(|f| !usage(f)),
        )
    }

    /// The feeds the last helper string covers, other than the usage ones.
    pub fn invited_own_feeds(&self) -> Vec<&str> {
        self.helper
            .invited
            .iter()
            .filter(|f| !is_usage_feed(f))
            .map(String::as_str)
            .collect()
    }

    pub fn ask_revoke_helper(&mut self, id: &str) {
        if let Some(h) = self.helpers().iter().find(|h| h.id == id) {
            self.confirm = Some(Confirm::RevokeHelper {
                id: h.id.clone(),
                label: h.label.clone(),
            });
        }
    }

    // ---- confirmations -------------------------------------------------------------------------------

    pub fn confirm_yes(&mut self) -> Option<Op> {
        let c = self.confirm.take()?;
        self.copied = None;
        match c {
            Confirm::RemovePage { id, title } => {
                let done = format!("Removed {title}. {}", self.next_poll_text());
                self.start(Busy::RemovingPage { done, id: id.clone() }, Op::RemovePage { id })
            }
            Confirm::DiscardEdit { then, .. } => {
                self.discard_and_select(then);
                None
            }
            Confirm::RevokeDisplay { id, name, old } => {
                let done = format!("Removed {}{name}.", if old { "the old " } else { "" });
                let op = if old {
                    // It may have checked in while the question was open, when nothing is checked.
                    let since = self.enrol.replaces.as_ref().and_then(|r| r.since);
                    Op::RemoveOld { id, since }
                } else {
                    Op::RevokeDisplay { id }
                };
                self.start(Busy::Saving { done }, op)
            }
            Confirm::RevokeHelper { id, label } => {
                let done = format!("Removed the helper on {label}.");
                self.start(Busy::Saving { done }, Op::RevokeHelper { id })
            }
            Confirm::CloseWindow(_) => {
                self.closing = true;
                None
            }
            Confirm::Forget { .. } => self.start(Busy::Forgetting, Op::Forget),
            Confirm::StopSetup { name, unsure } => {
                self.stop_setup(&name, unsure);
                None
            }
            Confirm::CopyOfficial { .. } => self.upload_bundled(),
            Confirm::RemovePackage { id, title, .. } => {
                let done = format!("Removed {title} from the hub.");
                self.start(Busy::Saving { done }, Op::RemoveFirmware { id })
            }
            Confirm::Update {
                display,
                package,
                second,
                ..
            } => self.confirm_update(display, package, second),
            Confirm::UpdateAgain { display, package, .. } => self.offer(display, package),
            Confirm::RevokePublisher { id, label } => {
                let done = format!("Removed the publisher {label}.");
                self.start(Busy::Saving { done }, Op::RevokePublisher { id })
            }
            Confirm::Install { port, .. } => self.start_install(port),
            Confirm::RemoveTemplate { id, .. } => self.remove_template(id),
        }
    }

    /// Something the person started is running, which a form must stay open for. Checking the hub and
    /// saving ticks go on by themselves, and so does remembering what was copied to the hub, or a template
    /// just used. Copying firmware to the hub can take a while, and stops anything else starting meanwhile,
    /// so it counts and is said.
    pub fn working(&self) -> bool {
        !matches!(
            self.busy,
            None | Some(
                Busy::Refreshing
                    | Busy::Ticking { .. }
                    | Busy::SavingOfficial
                    | Busy::SavingChipCode
                    | Busy::SavingTemplate
            )
        )
    }

    pub fn confirm_no(&mut self) {
        self.copied = None;
        self.confirm = None;
    }

    // ---- answers ------------------------------------------------------------------------------------

    /// Takes a refresh that may be missing. If it is, one is due at once. True if it couldn't read
    /// the firmware lists, as for `take_refresh`.
    #[must_use = "whether the firmware lists were unreadable, for tell_unreadable_lists"]
    fn take_refresh_opt(&mut self, r: Option<Refresh>, now: Instant) -> bool {
        match r {
            Some(r) => self.take_refresh(r, now),
            None => {
                self.refreshed_at = None;
                self.shelf_seen(false);
                false
            }
        }
    }

    /// Takes a refresh. True if it couldn't read the firmware lists, for `tell_unreadable_lists`.
    #[must_use = "whether the firmware lists were unreadable, for tell_unreadable_lists"]
    fn take_refresh(&mut self, mut r: Refresh, now: Instant) -> bool {
        let unreadable = r.firmware_error.is_some();
        if unreadable {
            // The hub has firmware lists, but they couldn't be read this time: keep the ones it had
            // rather than showing it as a hub without signed updates. The error stays, for
            // `tell_unreadable_lists`.
            r.firmware = Some(
                self.last
                    .as_ref()
                    .and_then(|l| l.firmware.clone())
                    .unwrap_or_default(),
            );
        } else {
            self.lists_told = false;
        }
        self.note_used(&r.used);
        self.note_boards(&r.used, r.status.now);
        self.look_for_joined(&r.displays, r.status.now);
        self.setup_displays(&r.displays);
        self.follow_edited_pages(&r);
        self.last = Some(r);
        self.refreshed_at = Some(now);
        self.answered_at = Some(now);
        self.online = Some(true);
        self.missed_refreshes = 0;
        self.prune_tick_changes();
        self.prune_ticks_lost();
        self.prune_helper_feeds();
        self.shelf_seen(!unreadable);
        unreadable
    }

    /// Drops ticked helper feeds that no page on the hub takes any more, so a page removed since
    /// isn't still granted to the next helper.
    fn prune_helper_feeds(&mut self) {
        let Some(last) = &self.last else { return };
        let taken: HashSet<&str> = last
            .pages
            .iter()
            .filter(|p| p.source == Source::Helper)
            .filter_map(|p| p.feed.as_deref())
            .collect();
        self.helper.feeds.retain(|f| taken.contains(f.as_str()));
    }

    /// Forgets waiting tick changes that no longer mean anything: the display or page has gone, or
    /// the hub already has what was asked for.
    fn prune_tick_changes(&mut self) {
        let Some(r) = self.last.as_ref() else { return };
        keep_unsaved(&mut self.tick_changes, r);
    }

    /// Does the same for tick changes that weren't saved: the hub may have taken them, and only its answer
    /// been lost, or they worked at a later try.
    fn prune_ticks_lost(&mut self) {
        let Some(r) = self.last.as_ref() else { return };
        keep_unsaved(&mut self.ticks_lost, r);
        let said = |n: &Guidance| n.title.ends_with(NOT_SAVED);
        if self.ticks_lost.is_empty() && self.notice.as_ref().is_some_and(said) {
            self.notice = None;
        }
    }

    pub fn finish(&mut self, result: Result<Outcome, Failure>, now: Instant) {
        // Whatever the answer has to say, it doesn't take the place of what is left undone.
        let left = self.whats_left();
        let told = self
            .notice
            .as_ref()
            .zip(left)
            .is_some_and(|(n, l)| n.title == l.title || n.detail.contains(&l.title));
        if self.take_outcome(result, now) {
            self.tell_unreadable_lists();
        }
        if let Some(lost) = self.pick_lost.take() {
            self.pick_dropped(&lost);
        }
        // What the question was about may be over by now, or have changed.
        match &self.confirm {
            Some(Confirm::CloseWindow(_)) => {
                self.confirm = self.closing_loses().map(Confirm::CloseWindow);
            }
            Some(Confirm::RevokeDisplay { old: true, .. }) if self.old_card().is_none() => {
                self.confirm = None;
            }
            Some(Confirm::RemoveTemplate { id, .. }) if !self.is_imported(id) => self.confirm = None,
            _ => {}
        }
        if told {
            self.say_whats_left_too();
        }
        self.tell_official();
    }

    /// Says the firmware lists couldn't be read by the refresh just taken: once each time they stop
    /// being readable, not at every refresh while they stay so, and never over another notice,
    /// including one the outcome just set. If one is showing, the next refresh that still can't
    /// read them says it instead, once that notice has been dismissed; an answer without a refresh
    /// never does, so an old failure isn't brought up over something unrelated.
    fn tell_unreadable_lists(&mut self) {
        if self.lists_told || self.notice.is_some() {
            return;
        }
        let Some(e) = self.last.as_ref().and_then(|r| r.firmware_error.clone()) else {
            return;
        };
        let why = guidance::from_client(&e, Doing::Other, &self.address());
        self.notice = Some(Guidance {
            tone: Tone::Problem,
            title: "Couldn't read the Display firmware lists".into(),
            detail: format!(
                "{}. {} The app shows the Display firmware the hub held when it last answered.",
                why.title, why.detail
            ),
            next: Next::None,
        });
        self.lists_told = true;
    }

    /// Takes an answer. True if it brought a refresh that couldn't read the firmware lists.
    #[must_use = "whether the firmware lists were unreadable, for tell_unreadable_lists"]
    fn take_outcome(&mut self, result: Result<Outcome, Failure>, now: Instant) -> bool {
        let busy = self.busy.take();
        if busy == Some(Busy::Refreshing) {
            // Settings that can't be read stop it before it gets to the store.
            self.credential_unread = matches!(result, Err(Failure::Store(_) | Failure::ReadFile(_)));
        }
        let mut unreadable = false;
        if result.is_err() {
            self.shelf_seen(false);
        }
        match result {
            Ok(Outcome::Paired { hub, refresh }) => {
                self.pairing_help = None;
                self.pairing.clear();
                self.setup_paired();
                self.leave_old_pairing(&hub);
                self.hub = Some(hub);
                self.needs_pairing = false;
                self.section = Section::Displays;
                unreadable = self.take_refresh_opt(refresh, now);
                // The last step of first-time setup says it itself.
                self.notice = self.setup_step().is_none().then(|| {
                    let mut detail = "This computer can now manage your hub.".to_string();
                    if self.guide_items().is_some() {
                        detail.push_str(" The Setup checklist under Displays shows what's left to do.");
                    }
                    Guidance::done("Connected", detail)
                });
            }
            Ok(Outcome::Refreshed(r)) => {
                // Saved, but the lists couldn't be read again afterwards.
                if let (None, Some(Busy::Ticking { display, sent }), Some(last)) =
                    (&r, &busy, self.last.as_mut())
                {
                    last.ticks.insert(display.clone(), sent.clone());
                    self.prune_ticks_lost();
                }
                match &busy {
                    Some(Busy::SavingPage { saving, .. }) => self.edit_saved(saving, now),
                    Some(Busy::RemovingPage { id, .. }) => self.page_removed(id),
                    Some(Busy::Naming { .. }) => self.fw.label_edit = None,
                    _ => {}
                }
                if r.is_some() {
                    self.drop_retry_notices();
                }
                unreadable = self.take_refresh_opt(r, now);
                let done = match busy {
                    // Not where that refresh says otherwise about the page.
                    Some(Busy::SavingPage { saving, .. })
                        if self.edit_notices.iter().any(|n| n.page == saving.id) =>
                    {
                        None
                    }
                    Some(
                        Busy::SavingPage { done, .. }
                        | Busy::RemovingPage { done, .. }
                        | Busy::Saving { done }
                        | Busy::Offering { done }
                        | Busy::Naming { done },
                    ) => Some(done),
                    _ => None,
                };
                if let Some(done) = done.filter(|d| !d.is_empty()) {
                    self.notice = Some(Guidance::done(done, ""));
                } else if self.notice.as_ref().is_some_and(|n| n.next == Next::Retry) {
                    // The hub is back. What the notice also said is left undone still is.
                    let told = self.notice.take().map(|n| n.detail).unwrap_or_default();
                    self.notice = self.whats_left().filter(|l| told.contains(&l.title));
                }
            }
            Ok(Outcome::StillInUse { name, refresh }) => {
                unreadable = self.take_refresh(refresh, now);
                self.notice = Some(Guidance {
                    tone: Tone::Problem,
                    title: format!("The old {name} wasn't removed"),
                    detail:
                        "It has checked in with the hub since the install, so a display still uses that card."
                            .into(),
                    next: Next::None,
                });
            }
            Ok(Outcome::Added { refresh, failed }) => {
                // Some of its pages are on the hub, even if not all. First, as the editor opens one of them
                // below with the template's form.
                self.keep_imported();
                let old: Vec<String> = self.pages().iter().map(|p| p.id.clone()).collect();
                let held = match refresh {
                    Some(r) => {
                        let held = self.held_back(&old, &r);
                        unreadable = self.take_refresh(r, now);
                        self.select_added(&old, now);
                        held
                    }
                    None => {
                        // The form closes either way, so pressing Add again can't double what was
                        // added; a refresh is due at once.
                        if let Some(f) = &failed {
                            self.note_unreachable(&f.error, now);
                        }
                        self.refreshed_at = None;
                        String::new()
                    }
                };
                self.add.form = None;
                self.add.helper_page = None;
                match (failed, busy) {
                    (None, Some(Busy::Adding { done, setup, feed })) => {
                        self.add.open = setup.is_some() || !feed.is_empty();
                        self.add.setup = setup;
                        self.add.feed = feed;
                        self.notice = Some(Guidance::done(done, held));
                    }
                    (None, _) => {}
                    (Some(f), _) => {
                        // What was added stays, so adding again would double it: start over from the
                        // list, and say what happened.
                        let address = self.address();
                        let why = guidance::from_client(&f.error, Doing::Other, &address);
                        self.notice = Some(Guidance {
                            tone: Tone::Problem,
                            title: format!("Added {} of {} pages", f.added, f.total),
                            detail: format!(
                                "{} wasn't added: {}. {} The pages added before it are on the list. {held}",
                                f.title,
                                why.title.to_lowercase(),
                                why.detail
                            )
                            .trim_end()
                            .to_string(),
                            next: why.next.lasting(),
                        });
                    }
                }
            }
            Ok(Outcome::Enrolment { grant, refresh }) => {
                unreadable = self.take_refresh_opt(refresh, now);
                let wifi = self.enrol.checked_wifi.take();
                // It had the ones sent before after all.
                if matches!(self.enrol.stage, EnrolStage::Joined { .. }) {
                    return unreadable;
                }
                let port = self.bundle_port();
                let to_a_port = self.enrol.route != Route::File && self.enrol.port.is_some();
                match hub_client::provisioning::bundle(&grant, self.bundle_hosts(), port, wifi) {
                    Ok(b) => {
                        // The password isn't kept, nor the network's name: with a name alone, the form
                        // would make details for an open network if it were ever shown again.
                        self.enrol.ssid.clear();
                        self.enrol.password.clear();
                        // Keys waiting from an install are added when the details are sent, to the
                        // port it was installed through.
                        self.enrol.bundle = Some(b);
                        self.enrol.grant = grant.id.clone();
                        self.enrol.details = self.next_number();
                        self.enrol.stage = EnrolStage::Ready;
                        self.enrol.why = None;
                        self.enrol.tried = false;
                        self.enrol.send_next = to_a_port;
                        self.enrol.known = self.displays().iter().map(|d| d.id.clone()).collect();
                    }
                    Err(e) => {
                        self.notice = Some(Guidance {
                            tone: Tone::Problem,
                            title: "The setup details aren't valid".into(),
                            detail: e,
                            next: Next::None,
                        })
                    }
                }
            }
            Ok(Outcome::HelperInvite { invite, refresh }) => {
                unreadable = self.take_refresh_opt(refresh, now);
                match self.invite_string(&invite.secret) {
                    Some(s) => {
                        self.helper.string = Some(Zeroizing::new(s));
                        self.helper.expires_at = Some(invite.expires_at);
                    }
                    None => {
                        self.notice = Some(Guidance {
                            tone: Tone::Problem,
                            title: "The hub's answer wasn't understood".into(),
                            detail: "Update the Hub software and this app to the same release.".into(),
                            next: Next::None,
                        })
                    }
                }
            }
            Ok(Outcome::GuideSaved | Outcome::OfficialSaved | Outcome::ChipCodeSaved) => {}
            Ok(Outcome::TemplateRead { file, result }) => match self.design_for.take() {
                Some(page) => self.take_design(&page, file, result),
                None => self.take_template(file, result),
            },
            Ok(Outcome::TemplateSaved) => self.add.keeping.saving = None,
            Ok(Outcome::TemplateRemoved { id }) => self.template_removed(&id),
            Ok(Outcome::Exported(path)) => {
                self.notice = Some(Guidance::done(
                    "Template file saved",
                    format!("Saved to {}", path.display()),
                ));
            }
            Ok(Outcome::Sent(display)) => {
                let (port, keys) = match busy {
                    Some(Busy::Sending { port, keys }) => (port, keys),
                    _ => (String::new(), None),
                };
                let unsure = self.installed_in_doubt();
                let board = self.board_that_took(&port, &display);
                self.details_on(board, true, now);
                self.wait_for_it(
                    Some(&port),
                    format!("Sent to {port}"),
                    Some(display.device.clone()),
                    now,
                );
                // Any keys waiting from an install went with these setup details, or were left out: either
                // way they are done with. The display they were for isn't, if this may be another.
                let may_be_other = keys != Some(true) && !self.keys_may_go(&port);
                if let Some(p) = self.pending_firmware.take().filter(|_| may_be_other) {
                    let called = self.names_sent(Some(&port)).unwrap_or_default();
                    let left = guidance::sent_elsewhere(&p.name, &p.port, &called, &port, unsure);
                    self.leave_undone(left, &p.name, Vec::new());
                    // As far as the app knows, no firmware went on the one it is waiting for now.
                    self.enrol.route = Route::Send;
                    return unreadable;
                }
                let keys = match keys {
                    Some(true) => " It now trusts the keys from the Display firmware just installed.",
                    Some(false) => {
                        " The keys from the Display firmware just installed weren't sent with them."
                    }
                    None => "",
                };
                self.notice = Some(Guidance::done(
                    format!("Sent to the display on {port}"),
                    format!(
                        "{} {} accepted the setup details.{keys} It should join Wi-Fi and check in within a minute or \
                         so.",
                        display.device.device_type, display.device.firmware_version
                    ),
                ));
            }
            Ok(Outcome::Saved(path)) => {
                self.wait_for_it(None, format!("Saved to {}", path.display()), None, now);
                self.notice = Some(Guidance::done(
                    "Setup file saved",
                    "It holds a one-time secret and your Wi-Fi password. Delete it once the display has checked in.",
                ));
            }
            Ok(Outcome::Forgotten) => {
                let name = self.pc_name.text.clone();
                // It came with the app, not from the hub.
                let bundled = self.fw.bundled.take();
                // Pairing with it again mustn't put back firmware that was removed from it.
                let copied = self.official_copies();
                // The codes of this hub's displays go with it, as they do from `manager.json`.
                let mut codes = std::mem::take(&mut self.chip_codes);
                if let Some(hub) = &self.hub {
                    codes.remove(&hub.spki_sha256);
                }
                // A file window opened before this may still be open.
                let numbered = self.numbered;
                // And the ports may still be being looked at.
                let (listing, probing) = (self.listing, self.probing.take());
                // A display without its keys needs them whatever the hub.
                let left = std::mem::take(&mut self.left);
                // Imported templates belong to this computer, not to the hub.
                let kept = self.imported_kept();
                *self = Model::new(None, &name)
                    .with_bundled(bundled)
                    .with_official_copied(copied)
                    .with_chip_codes(codes);
                self.put_back_imported(kept);
                (self.numbered, self.left) = (numbered, left);
                (self.listing, self.probing) = (listing, probing);
                // The hub is still there, and so is whatever set it up.
                self.start_at_pairing();
                self.notice = Some(Guidance::done(
                    "Disconnected from the hub",
                    "Paste a new pairing code to connect again.",
                ));
                self.say_whats_left_too();
            }
            Ok(Outcome::Uploaded {
                package,
                new,
                refresh,
            }) => {
                // Named by the shelf from before it went.
                let gone = package.evicted.as_ref().map(|gone| self.named_gone(gone));
                unreadable = self.take_refresh_opt(refresh, now);
                if busy == Some(Busy::CopyingOfficial) {
                    self.official_copied(&package, new);
                } else {
                    self.uploaded(&package, new, gone);
                }
            }
            Ok(Outcome::PublisherInvite { invite, refresh }) => {
                unreadable = self.take_refresh_opt(refresh, now);
                self.take_publisher_invite(invite);
            }
            Ok(Outcome::PackageLoaded(loaded)) => self.take_loaded(*loaded),
            Ok(Outcome::Installed {
                after,
                refresh,
                label,
                grant,
                still_in_use,
                chip_code,
            }) => {
                self.enrol.grant = grant;
                self.enrol.chip_code = chip_code;
                if still_in_use.is_some() {
                    self.keep_both(still_in_use);
                }
                unreadable = self.take_installed(after, refresh, label, now);
            }
            Ok(Outcome::DesignReplaced { page, refresh }) => {
                unreadable = self.design_replaced(*page, refresh, now);
            }
            Ok(Outcome::DisplayRenamed { refresh }) => {
                self.rename = None;
                unreadable = self.take_refresh_opt(refresh, now);
            }
            Err(f) if busy == Some(Busy::CopyingOfficial) => self.official_not_copied(&f, now),
            Err(f) if busy == Some(Busy::SavingOfficial) => self.official_not_saved(&f),
            // Nobody asked for it. It still holds until the app closes, and after that a reinstall is only as
            // careful as for a display whose board was never remembered.
            Err(_) if busy == Some(Busy::SavingChipCode) => {}
            Err(_) if busy == Some(Busy::SavingTemplate) => self.template_not_kept(),
            Err(f) if busy == Some(Busy::RemovingTemplate) => self.template_not_removed(&f),
            Err(f) => self.failed(f, busy, now),
        }
        unreadable
    }

    /// Notes that the hub couldn't be reached, if that is what this says, for everything that shows it.
    pub(super) fn note_unreachable(&mut self, e: &ClientError, now: Instant) {
        if e.is_connection() {
            self.online = Some(false);
            // Don't retry straight away.
            self.refreshed_at = Some(now);
        }
    }

    fn failed(&mut self, f: Failure, busy: Option<Busy>, now: Instant) {
        let doing = match busy {
            Some(Busy::Pairing { .. }) => Doing::Pairing,
            Some(Busy::Uploading) => Doing::Uploading,
            Some(Busy::Offering { .. }) => Doing::Offering,
            Some(Busy::Naming { .. }) => Doing::Naming,
            _ => Doing::Other,
        };
        let quiet = self.background_refresh && busy == Some(Busy::Refreshing) && self.online != Some(false);
        let address = match &busy {
            Some(Busy::Pairing { address }) => address.clone(),
            _ => self.address(),
        };
        let mut g = match &f {
            Failure::Client(e) if quiet && is_blip(e) && self.missed_refreshes < QUIET_MISSES => {
                // The first background miss keeps what is on screen and tries again soon.
                self.missed_refreshes += 1;
                self.refreshed_at = Some(now);
                return;
            }
            Failure::Client(e) => {
                self.note_unreachable(e, now);
                let mut g = guidance::from_client(e, doing, &address);
                // The hub is asked before anything is erased, and never fails an install after that.
                if matches!(busy, Some(Busy::Installing { .. })) {
                    if g.next == Next::Retry && e.is_connection() {
                        g = guidance::install_needs_hub();
                    } else {
                        g.detail.push_str(" Nothing was erased.");
                    }
                }
                g
            }
            Failure::Store(d) => guidance::from_store(d, doing),
            Failure::PairedNotKept(d) => guidance::paired_not_kept(d),
            Failure::NoCredential => guidance::credential_missing(),
            Failure::Settings(d) | Failure::File(d) => Guidance {
                tone: Tone::Problem,
                title: "Couldn't save on this computer".into(),
                detail: d.clone(),
                next: Next::None,
            },
            Failure::Usb(e) => {
                let port = match &busy {
                    Some(Busy::Sending { port, .. }) => port.as_str(),
                    _ => "",
                };
                guidance::from_usb(e, self.keys_may_go(port))
            }
            Failure::ReadFile(d) => Guidance {
                tone: Tone::Problem,
                title: "Couldn't read the file".into(),
                detail: d.clone(),
                next: Next::None,
            },
            Failure::Package(d) => guidance::from_package(d),
            Failure::PortChanged => {
                let port = match &busy {
                    Some(Busy::Sending { port, .. }) => port.clone(),
                    _ => String::new(),
                };
                self.unchoose_port();
                guidance::port_changed(&port, guidance::Kept::Details)
            }
            Failure::Install(e) => {
                let port = match &busy {
                    Some(Busy::Installing { port }) => port.clone(),
                    _ => String::new(),
                };
                guidance::from_install(e, &port)
            }
        };
        // The hub won't take this string again.
        let spent = match &f {
            Failure::Client(e) => matches!(
                e.code(),
                Some(ErrorCode::EnrolmentExpired | ErrorCode::EnrolmentUsed)
            ),
            Failure::PairedNotKept(_) => true,
            _ => false,
        };
        if spent && doing == Doing::Pairing {
            self.pairing.clear();
        }
        if let (Failure::Usb(e), Some(Busy::Sending { port, .. })) = (&f, &busy) {
            self.port_used(now);
            self.enrol.tried = true;
            if let Some(words) = self.doubt_details(port, e) {
                g.detail = format!("{} {words}", g.detail);
            }
        }
        // While the credential can't be read, trying that again is what puts any of them right.
        if busy == Some(Busy::Refreshing) || (self.credential_unread && matches!(f, Failure::Store(_))) {
            g = g.stopped_a_check();
        }
        // Only the quiet miss above waits for a quick second try; after a refresh that failed any
        // other way, the usual wait. Another operation's failure leaves a quick try that is due.
        if busy == Some(Busy::Refreshing) {
            self.missed_refreshes = 0;
        }
        if matches!(busy, Some(Busy::Installing { .. })) {
            self.install_failed(&f, now);
        }
        self.enrol.checked_wifi = None;
        if g.next == Next::PairAgain && self.hub.is_some() {
            // The dialog that would have finished setting up a display goes too, or that says how one was
            // left.
            if let Some(p) = &self.pending_firmware {
                let (name, codes) = (p.name.clone(), self.codes_in_doubt());
                self.leave_undone(guidance::left_unfinished(&name, !codes.is_empty()), &name, codes);
            }
            if let Some(left) = self.whats_left() {
                g.detail = format!("{} {}. {}", g.detail, left.title, left.detail);
            }
            self.pair_again();
        }
        // A reorder shown early is put back by the next refresh.
        if matches!(
            busy,
            Some(
                Busy::Saving { .. }
                    | Busy::SavingPage { .. }
                    | Busy::RemovingPage { .. }
                    | Busy::Ticking { .. }
                    | Busy::Offering { .. }
                    | Busy::Naming { .. }
                    | Busy::Adding { .. }
                    | Busy::ReplacingDesign
                    | Busy::RenamingDisplay
            )
        ) {
            self.refreshed_at = None;
        } else if busy == Some(Busy::Refreshing) {
            // A refresh that failed for any reason waits its turn before the next, never every tick.
            self.refreshed_at = Some(now);
        }
        if let Some(Busy::SavingPage { saving, .. }) = &busy {
            // It may have got there unless the hub said no, or was never asked.
            let answered = match &f {
                Failure::Client(e) => matches!(
                    e,
                    ClientError::Status { .. }
                        | ClientError::Invalid(_)
                        | ClientError::AddressRefused(_)
                        | ClientError::NameNotFound { .. }
                        | ClientError::IdentityMismatch
                ),
                _ => true,
            };
            self.edit_failed(saving, &g, answered);
            // Said about the page, unless it is about this computer.
            if g.next != Next::PairAgain {
                return;
            }
        }
        if let Failure::Client(e) = &f {
            // What the hub says about a field is said under it, like what this app finds itself.
            let field = match (e.code(), &busy) {
                (
                    Some(ErrorCode::EnrolmentExpired | ErrorCode::EnrolmentUsed),
                    Some(Busy::Pairing { .. }),
                ) => Some(FieldId::Pairing),
                (Some(ErrorCode::BadRequest), Some(Busy::Naming { .. })) if self.fw.label_edit.is_some() => {
                    Some(FieldId::SignerLabel)
                }
                _ => None,
            };
            if doing == Doing::Pairing {
                self.pairing_help = guidance::pairing_help(e, &address);
            }
            if let Some(field) = field {
                self.wrong(field, format!("{}. {}", g.title, g.detail));
                return;
            }
        }
        self.notice = Some(match busy {
            Some(Busy::Ticking { display, sent }) => {
                let unreachable = matches!(&f, Failure::Client(e) if e.is_connection());
                self.ticks_failed(&display, &sent, unreachable, g)
            }
            _ => g,
        });
    }

    /// For Settings: a summary to paste into a support message. Never a credential or Wi-Fi details.
    pub fn diagnostics(&self, app_version: &str, os: &str) -> String {
        let mut out = vec![format!("Display Hub app {app_version} on {os}")];
        if let Some(h) = &self.hub {
            out.push(format!("Hub: {}:{}", h.host, h.port));
            out.push(format!("Hub key: {}", h.fingerprint()));
        } else {
            out.push("Hub: not connected".into());
        }
        if let Some(r) = &self.last {
            let s = &r.status;
            out.push(format!(
                "Hub software {}; clock {}; {} pages, {} displays, {} connected computers",
                s.version,
                match s.clock_synchronised {
                    Some(true) => "synchronised",
                    Some(false) => "NOT synchronised",
                    None => "unknown",
                },
                s.pages,
                s.displays,
                s.admins
            ));
        }
        out.push(format!(
            "Reachable: {}",
            match self.online {
                Some(true) => "yes",
                Some(false) => "no",
                None => "not checked",
            }
        ));
        if let Some(n) = &self.notice {
            out.push(format!("Last message: {}", n.title));
        }
        out.join("\n")
    }
}

/// Whether two port names mean the same port. Windows takes them in any case.
fn same_port(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// A reachability failure that may be a passing hiccup. A changed hub key is never one.
fn is_blip(e: &ClientError) -> bool {
    e.is_connection() && !matches!(e, ClientError::IdentityMismatch)
}

/// Whether a display has checked in after `since`. If that isn't known, any check-in may have been.
pub fn checked_in_since(d: &DisplayView, since: Option<Timestamp>) -> bool {
    match (since, d.last_seen_at) {
        (_, None) => false,
        (Some(since), Some(seen)) => since.seconds_until(seen) > 0,
        (None, Some(_)) => true,
    }
}

/// Drops the tick changes, held like `Model::tick_changes`, that the hub has, or that are for a display or
/// page it no longer has.
fn keep_unsaved(changes: &mut HashMap<String, HashMap<String, bool>>, hub: &Refresh) {
    changes.retain(|display, changes| {
        let Some(saved) = hub.ticks.get(display) else {
            return false;
        };
        changes.retain(|page, want| {
            hub.pages.iter().any(|p| &p.id == page) && saved.iter().any(|t| t == page) != *want
        });
        !changes.is_empty()
    });
}

/// How the notice about ticks that weren't saved ends.
const NOT_SAVED: &str = "weren't saved";

const NAME_A_DISPLAY: &str =
    "Give the display a name, such as Desk or Kitchen, so you can tell displays apart later.";

/// The network in two fields, or what is wrong with one of them. `None` if both are empty.
fn wifi_of(ssid: (FieldId, &Field), password: (FieldId, &Field)) -> Result<Option<Wifi>, FormError> {
    let wrong = |at, words: &str| Err(FormError::new(Some(at), words));
    let ((at_ssid, ssid), (at_password, password)) = (ssid, password);
    let name = ssid.trimmed();
    if name.is_empty() {
        if !password.text.is_empty() {
            return wrong(at_ssid, "Enter the Wi-Fi network's name. The password needs one.");
        }
        return Ok(None);
    }
    if name.len() > 32 {
        return wrong(at_ssid, "That's too long. Network names are up to 32 bytes.");
    }
    let len = password.text.len();
    if len != 0 && !(8..=63).contains(&len) {
        return wrong(
            at_password,
            "Wi-Fi passwords are 8 to 63 characters. Leave it empty for an open network.",
        );
    }
    Ok(Some(Wifi {
        ssid: name.into(),
        password: password.text.clone(),
    }))
}

fn minutes(secs: u32) -> String {
    match secs {
        0..=89 => "a minute".into(),
        _ => format!("{} minutes", secs.div_ceil(60)),
    }
}

pub fn format_percent(p: f64) -> String {
    if p.fract() == 0.0 {
        format!("{p:.0}")
    } else {
        format!("{p:.1}")
    }
}

/// "42", "42.5" or "42 %". Empty means unknown.
pub fn parse_percent(s: &str) -> Result<Option<f64>, ()> {
    let s = s.trim().trim_end_matches('%').trim();
    if s.is_empty() {
        return Ok(None);
    }
    s.parse::<f64>().ok().and_then(clean_percent).map(Some).ok_or(())
}

/// A title no page on the hub has yet: "Big number" becomes "Big number 2", then "Big number 3".
fn unique_title(title: &str, taken: &[String]) -> String {
    let used = |t: &str| taken.iter().any(|x| x.to_lowercase() == t.to_lowercase());
    if !used(title) {
        return title.to_string();
    }
    (2..)
        .map(|n| {
            let tail = format!(" {n}");
            let room = MAX_TITLE_LEN.saturating_sub(tail.chars().count());
            let base: String = title.chars().take(room).collect();
            format!("{}{tail}", base.trim_end())
        })
        .find(|t| !used(t))
        .expect("an endless count finds one")
}

/// "3 h 20 min", "2d 4h", "45m". Empty means unknown. At most 31 days.
pub fn parse_duration(s: &str) -> Result<Option<i64>, ()> {
    let s = s.trim().to_lowercase();
    if s.is_empty() {
        return Ok(None);
    }
    let mut total = 0i64;
    let mut rest = s.as_str();
    let mut any = false;
    while !rest.is_empty() {
        rest = rest.trim_start();
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        if digits == 0 || digits > 4 {
            return Err(());
        }
        let n: i64 = rest[..digits].parse().map_err(|_| ())?;
        rest = rest[digits..].trim_start();
        let unit_len = rest
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(rest.len());
        let unit = match &rest[..unit_len] {
            "d" | "day" | "days" => 86_400,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3600,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            _ => return Err(()),
        };
        rest = rest[unit_len..].trim_start_matches([' ', ',']);
        total += n * unit;
        any = true;
    }
    if !any || total <= 0 || total > 31 * 86_400 {
        return Err(());
    }
    Ok(Some(total))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use hub_core::api::HubIdentity;
    use hub_core::StoredContent;
    use serde_json::json;

    pub(super) fn ts(s: &str) -> Timestamp {
        Timestamp::parse(s).unwrap()
    }

    pub(super) fn page(id: &str, source: Source) -> PageView {
        PageView {
            id: id.into(),
            title: id.into(),
            kind: "text".into(),
            source,
            feed: None,
            stale_after_seconds: source.stale_after_seconds(),
            content: None,
            template: None,
            settings: None,
            design: None,
        }
    }

    /// A Custom layout page that has had no figures yet.
    pub(crate) fn layout_page(design: serde_json::Value) -> PageView {
        let mut p = page("garden", Source::Helper);
        (p.kind, p.design) = (KIND_LAYOUT.into(), Some(design));
        p.content = Some(StoredContent {
            quality: DataQuality::Unavailable,
            updated_at: None,
            data: None,
            note: None,
        });
        p
    }

    pub(super) fn with_content(
        mut p: PageView,
        quality: DataQuality,
        updated: &str,
        data: serde_json::Value,
    ) -> PageView {
        p.content = Some(StoredContent {
            quality,
            updated_at: Some(ts(updated)),
            data: Some(data),
            note: None,
        });
        p
    }

    pub(super) fn refresh(pages: Vec<PageView>) -> Refresh {
        Refresh {
            status: HubStatus {
                version: "0.1.0".into(),
                started_at: ts("2026-11-10T19:00:00Z"),
                now: ts("2026-11-10T20:00:00Z"),
                clock_synchronised: Some(true),
                identity: HubIdentity {
                    certificate_pem: String::new(),
                    spki_sha256: "ab".repeat(32),
                    server_name: String::new(),
                },
                hosts: vec!["raspberrypi.local".into()],
                port: 8443,
                pages: pages.len(),
                displays: 0,
                admins: 1,
            },
            pages,
            displays: vec![],
            preview: Snapshot {
                protocol_version: 1,
                message_type: "dashboard.snapshot".into(),
                generated_at: ts("2026-11-10T20:00:00Z"),
                refresh_after_seconds: 300,
                pages: vec![],
                firmware_update: None,
            },
            helpers: vec![],
            ticks: Default::default(),
            firmware: None,
            firmware_error: None,
            used: HashMap::new(),
        }
    }

    pub(crate) fn connected(pages: Vec<PageView>) -> (Model, Instant) {
        let hub = SavedHub::new(
            "192.168.1.20",
            8443,
            &[0xab; 32],
            "Desk PC",
            ts("2026-11-10T19:00:00Z"),
        );
        let mut m = Model::new(Some(hub), "Desk PC");
        let now = Instant::now();
        m.finish(Ok(Outcome::Refreshed(Some(refresh(pages)))), now);
        (m, now)
    }

    #[test]
    fn a_bad_pairing_string_explains_itself_and_sends_nothing() {
        let mut m = Model::new(None, "PC");
        m.start_at_pairing();
        m.pairing.set("hello");
        assert!(m.submit_pairing().is_none());
        let wrong = m.form_error().unwrap();
        assert_eq!(wrong.at, Some(FieldId::Pairing));
        assert!(wrong.words.contains("isn't a pairing code"));
        assert!(m.notice.is_none(), "said once, under the field");
        m.typing();
        assert!(m.form_error().is_none());
        let good = PairingString {
            host: "pi.local".into(),
            port: 8443,
            spki_sha256: [1; 32],
            secret: [2; 16],
        };
        m.pairing.set(&format!("  {}  ", good.encode()));
        let Some(Op::Pair { pairing, label }) = m.submit_pairing() else {
            panic!("pair")
        };
        assert_eq!((pairing, label.as_str()), (good, "PC"));
        assert!(m.submit_pairing().is_none(), "one operation at a time");
    }

    #[test]
    fn reordering_is_shown_at_once_and_sends_the_whole_order() {
        let (mut m, _) = connected(vec![
            page("a", Source::Demo),
            page("b", Source::Demo),
            page("c", Source::Demo),
        ]);
        assert!(m.move_page("a", -1).is_none(), "already first");
        let Some(Op::Reorder { ids }) = m.move_page("c", -1) else {
            panic!("reorder")
        };
        assert_eq!(ids, ["a", "c", "b"]);
        assert_eq!(
            m.pages().iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["a", "c", "b"]
        );
        // A failure leaves the next refresh due, which puts the hub's order back.
        m.finish(Err(Failure::Client(ClientError::Timeout)), Instant::now());
        assert!(m.refresh_due(Instant::now()).is_some());
    }

    fn pick(m: &mut Model, id: &str) {
        let i = m.add.templates.iter().position(|t| t.id == id).unwrap();
        m.pick_template(i);
        assert!(m.add.form.is_some());
    }

    fn set_text(m: &mut Model, key: &str, value: &str) {
        let form = m.add.form.as_mut().unwrap();
        let i = form.template.settings.iter().position(|s| s.key == key).unwrap();
        form.text_mut(i).unwrap().set(value);
    }

    #[test]
    fn the_hub_page_limit_is_the_hubs_own() {
        assert_eq!(HUB_PAGE_LIMIT, hubd::store::MAX_STORED_PAGES);
    }

    #[test]
    fn adding_from_a_template_sends_the_pages_and_reports_success() {
        let (mut m, now) = connected(vec![]);
        pick(&mut m, "big-number/1");
        set_text(&mut m, "title", "Water used");
        let Some(Op::AddPages { pages }) = m.submit_add() else {
            panic!("add")
        };
        assert_eq!(
            (pages[0].title.as_str(), pages[0].kind.as_str(), pages[0].source),
            ("Water used", "big_number", Source::Manual)
        );
        assert_eq!(pages[0].template.as_deref(), Some("big-number/1"));
        assert!(m.submit_add().is_none(), "one operation at a time");
        m.finish(
            Ok(Outcome::Added {
                refresh: Some(refresh(vec![page("x", Source::Manual)])),
                failed: None,
            }),
            now,
        );
        let n = m.notice.clone().unwrap();
        assert_eq!(n.tone, Tone::Done);
        assert!(
            n.title.contains("Added Water used") && n.title.ends_with("at their next check-in."),
            "{}",
            n.title
        );
        assert!(m.add.form.is_none(), "back to the list of templates");
        assert!(m.add.setup.is_none());
    }

    #[test]
    fn a_mistake_in_the_form_is_shown_with_the_form_and_sends_nothing() {
        let (mut m, _) = connected(vec![]);
        pick(&mut m, "short-text/1");
        set_text(&mut m, "title", &"w".repeat(80));
        assert!(m.submit_add().is_none());
        let msg = m.add.form.as_ref().unwrap().error.clone().unwrap().words;
        assert!(msg.contains("at most 48 characters"), "{msg}");
        assert!(
            m.notice.is_none(),
            "it belongs to the form, not a message along the bottom"
        );
        assert!(m.busy.is_none());
        m.typing();
        assert!(m.add.form.as_ref().unwrap().error.is_none());
    }

    #[test]
    fn the_hub_limit_is_50_pages_not_10() {
        // Eleven pages is fine: ten is how many one display shows, not how many the hub holds.
        let (mut m, _) = connected((0..11).map(|i| page(&format!("p{i}"), Source::Demo)).collect());
        assert!(m.can_add_page());
        pick(&mut m, "list/1");
        assert!(matches!(m.submit_add(), Some(Op::AddPages { .. })));

        let (mut full, _) = connected(
            (0..HUB_PAGE_LIMIT)
                .map(|i| page(&format!("p{i}"), Source::Demo))
                .collect(),
        );
        assert!(!full.can_add_page());
        let i = full.add.templates.iter().position(|t| t.id == "list/1").unwrap();
        full.pick_template(i);
        assert!(full.add.form.is_none());
        assert!(full.notice.as_ref().unwrap().title.contains("at most 50"));
    }

    #[test]
    fn pi_status_shows_its_command_afterwards_to_copy() {
        let (mut m, now) = connected(vec![]);
        pick(&mut m, "pi-status/1");
        let Some(Op::AddPages { pages }) = m.submit_add() else {
            panic!("add")
        };
        assert_eq!(
            (pages[0].source, pages[0].feed.as_deref()),
            (Source::Helper, Some("pi-status"))
        );
        m.finish(
            Ok(Outcome::Added {
                refresh: Some(refresh(vec![page("pi-status", Source::Helper)])),
                failed: None,
            }),
            now,
        );
        let setup = m.add.setup.clone().expect("a setup step");
        assert!(setup.command.starts_with("sudo display-hub-helper add pi-status"));
        assert!(setup.help.contains("Raspberry Pi"));
        m.finish_setup();
        assert!(m.add.setup.is_none() && m.add.form.is_none());
    }

    #[test]
    fn a_failure_part_way_is_reported_honestly() {
        let (mut m, now) = connected(vec![]);
        pick(&mut m, "usage-limits/1");
        assert!(m.submit_add().is_some());
        m.finish(
            Ok(Outcome::Added {
                refresh: Some(refresh(vec![page("a", Source::Manual)])),
                failed: Some(AddFailure {
                    added: 1,
                    total: 3,
                    title: "Second".into(),
                    error: ClientError::Timeout,
                }),
            }),
            now,
        );
        let n = m.notice.clone().unwrap();
        assert_eq!(n.tone, Tone::Problem);
        assert_eq!(n.title, "Added 1 of 3 pages");
        assert!(n.detail.contains("Second wasn't added"), "{}", n.detail);
        assert!(m.add.form.is_none(), "start over, so nothing is added twice");
        assert_eq!(m.online, Some(true), "the hub answered the refresh after it");
        // A failure on the first page keeps the form so it can be tried again.
        pick(&mut m, "list/1");
        assert!(m.submit_add().is_some());
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        assert!(m.add.form.is_some());
    }

    #[test]
    fn a_hub_lost_part_way_through_adding_is_shown_so_everywhere_and_tried_at_once() {
        let after = |error: ClientError| {
            let (mut m, now) = connected(vec![]);
            pick(&mut m, "usage-limits/1");
            assert!(m.submit_add().is_some());
            let failed = AddFailure {
                added: 1,
                total: 3,
                title: "Second".into(),
                error,
            };
            m.finish(
                Ok(Outcome::Added {
                    refresh: None,
                    failed: Some(failed),
                }),
                now,
            );
            let online = m.online;
            assert!(m.refresh_due(now).is_some(), "the list catches up at once");
            online
        };
        assert_eq!(after(ClientError::Timeout), Some(false));
        let busy = ClientError::Status {
            status: 503,
            body: None,
        };
        assert_eq!(after(busy), Some(true));
    }

    #[test]
    fn pages_added_but_the_list_not_read_back_close_the_form_and_refresh_soon() {
        let (mut m, now) = connected(vec![]);
        pick(&mut m, "short-text/1");
        assert!(m.submit_add().is_some());
        m.finish(
            Ok(Outcome::Added {
                refresh: None,
                failed: None,
            }),
            now,
        );
        assert!(m.add.form.is_none(), "closed, so Add can't be pressed again");
        assert_eq!(m.notice.as_ref().map(|n| n.tone), Some(Tone::Done));
        assert!(m.refresh_due(now).is_some(), "the list catches up at once");
    }

    fn typed_in(id: &str, kind: &str, data: serde_json::Value) -> PageView {
        let mut p = with_content(
            page(id, Source::Manual),
            DataQuality::Manual,
            "2026-11-10T19:00:00Z",
            data,
        );
        p.kind = kind.into();
        p
    }

    #[test]
    fn editing_a_usage_meter_keeps_its_checks_and_reset_times() {
        let mut p = typed_in(
            "claude-max",
            "meter",
            json!({"items":[{"id":"five-hour","label":"5 hours","percent":42.0,"resets_at":"2026-11-10T22:00:00Z"}]}),
        );
        p.feed = Some("claude-max".into());
        let (mut m, now) = connected(vec![p]);
        m.begin_edit("claude-max", now);
        let e = m.edit.as_mut().unwrap();
        let Some(crate::forms::ContentEdit {
            shape: crate::forms::Shape::UsageMeter { rows, .. },
            ..
        }) = e.content.as_mut()
        else {
            panic!("usage editor")
        };
        assert_eq!(rows[0].percent.text, "42");
        assert_eq!(rows[0].resets_in.text, "2 h");
        rows[1].percent.set("abc");
        assert!(m.save_edit(now).is_none());
        assert!(
            m.edit
                .as_ref()
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .words
                .contains("0 to 100"),
            "shown under the editor, not along the bottom"
        );
        assert!(m.notice.is_none());
        m.typing();
        assert!(
            m.edit.as_ref().unwrap().error.is_none(),
            "clears on the next change"
        );
        m.save_edit(now);
        let Some(crate::forms::ContentEdit {
            shape: crate::forms::Shape::UsageMeter { rows, .. },
            ..
        }) = m.edit.as_mut().unwrap().content.as_mut()
        else {
            panic!()
        };
        rows[1].percent.set("");
        rows[1].resets_in.set("2 d 4 h");
        let Some(Op::SaveEdit {
            content: Some(c),
            change,
            ..
        }) = m.save_edit(now)
        else {
            panic!("save")
        };
        assert_eq!(change.source, None, "still typed in");
        let items = c.data.unwrap()["items"].clone();
        assert_eq!(items[0]["percent"], 42.0);
        assert!(items[1]["percent"].is_null(), "empty is unknown, not zero");
        assert_eq!(items[1]["resets_at"], "2026-11-13T00:00:00Z");
        assert_eq!(c.note, None);
    }

    #[test]
    fn a_title_only_edit_keeps_content_that_the_boxes_show_rounded_or_not_at_all() {
        let mut meter = typed_in(
            "tank",
            "meter",
            json!({"items":[
                {"id":"a","label":"Soon","percent":10.0,"resets_at":"2026-11-10T20:00:30Z"},
                {"id":"b","label":"Later","percent":20.0,"resets_at":"2026-11-10T22:00:45Z"},
                {"id":"c","label":"Gone","percent":30.0,"resets_at":"2026-11-10T10:00:00Z"}]}),
        );
        meter.title = "Tank".into();
        let big = typed_in(
            "big",
            "big_number",
            json!({"value": 1234.56789, "decimals": 2, "unit": "m"}),
        );
        let whole = typed_in("whole", "big_number", json!({"value": 5.0, "decimals": 0}));
        let (mut m, now) = connected(vec![meter, big, whole]);
        for id in ["tank", "big", "whole"] {
            m.begin_edit(id, now);
            m.edit.as_mut().unwrap().title.set("Renamed");
            let Some(Op::SaveEdit { content, .. }) = m.save_edit(now) else {
                panic!("{id}: save")
            };
            assert!(
                content.is_none(),
                "{id}: nothing typed, so the content isn't touched"
            );
            m.finish(Ok(Outcome::Refreshed(Some(refresh(m.pages().to_vec())))), now);
        }
        // A sub-minute reset reads as something the box takes back.
        m.begin_edit("tank", now);
        let Some(crate::forms::ContentEdit {
            shape: crate::forms::Shape::Meter { rows },
            ..
        }) = m.edit.as_mut().unwrap().content.as_mut()
        else {
            panic!()
        };
        assert_eq!(rows[0].resets_in.text, "1 min");
        assert!(rows[2].resets_in.text.is_empty(), "a past time can't be shown");
        rows[0].percent.set("11");
        let Some(Op::SaveEdit { content: Some(c), .. }) = m.save_edit(now) else {
            panic!("save")
        };
        let items = c.data.unwrap()["items"].clone();
        assert_eq!(items[0]["percent"], 11.0);
        assert_eq!(
            items[0]["resets_at"], "2026-11-10T20:00:30Z",
            "the stored time is kept"
        );
        assert_eq!(items[1]["resets_at"], "2026-11-10T22:00:45Z");
        assert!(
            items[2]["resets_at"].is_null(),
            "a reset already past means nothing, so it is dropped once the bar is edited"
        );
    }

    #[test]
    fn a_secret_from_the_hub_is_kept_when_the_refresh_after_it_failed() {
        let (mut m, now) = connected(vec![]);
        m.enrol.name.set("Desk");
        m.enrol.ssid.set("Home");
        let Some(Op::NewEnrolment { .. }) = m.create_setup() else {
            panic!("enrol")
        };
        let grant = EnrolmentGrant {
            secret: "s".repeat(22),
            expires_at: ts("2026-11-10T20:10:00Z"),
            identity: HubIdentity {
                certificate_pem: "-----BEGIN CERTIFICATE-----\nx\n-----END CERTIFICATE-----\n".into(),
                spki_sha256: "ab".repeat(32),
                server_name: hub_protocol::provisioning::HUB_SERVER_NAME.into(),
            },
            id: None,
        };
        m.finish(Ok(Outcome::Enrolment { grant, refresh: None }), now);
        assert!(m.enrol.bundle.is_some(), "the one-time setup details are shown");
        assert!(m.refresh_due(now).is_some(), "and a refresh is due");
    }

    #[test]
    fn a_refresh_that_fails_for_any_reason_waits_before_the_next() {
        let (mut m, now) = connected(vec![]);
        m.refreshed_at = None;
        let Some(Op::Refresh { .. }) = m.refresh_due(now) else {
            panic!("due")
        };
        m.finish(Err(Failure::File("odd".into())), now);
        assert!(m.refresh_due(now + Duration::from_secs(1)).is_none(), "backs off");
        assert!(m.refresh_due(now + REFRESH_EVERY).is_some());
    }

    #[test]
    fn a_page_stays_selected_through_moves_removals_and_nothing_left() {
        let three = || ["a", "b", "c"].map(|id| typed_in(id, "text", json!({"text": id})));
        let (mut m, now) = connected(three().into());
        let selected = |m: &mut Model| {
            m.keep_selected(now);
            m.edit.as_ref().map(|e| e.id.clone())
        };
        assert_eq!(selected(&mut m).as_deref(), Some("a"), "the first, to begin with");
        m.begin_edit("b", now);
        let [a, b, c] = three();
        m.finish(Ok(Outcome::Refreshed(Some(refresh(vec![b, a, c])))), now);
        assert_eq!(selected(&mut m).as_deref(), Some("b"), "wherever it goes");
        let [a, _, c] = three();
        m.finish(Ok(Outcome::Refreshed(Some(refresh(vec![a, c])))), now);
        assert_eq!(selected(&mut m).as_deref(), Some("a"), "the one now in its place");
        m.begin_edit("c", now);
        let [a, ..] = three();
        m.finish(Ok(Outcome::Refreshed(Some(refresh(vec![a])))), now);
        assert_eq!(selected(&mut m).as_deref(), Some("a"), "the last, if it was last");
        assert!(m.notice.is_none(), "nothing was lost, so there is nothing to say");
        m.finish(Ok(Outcome::Refreshed(Some(refresh(vec![])))), now);
        assert_eq!(selected(&mut m), None);
    }

    #[test]
    fn typed_changes_outlast_a_failed_save_and_a_refresh_and_an_untouched_editor_follows_the_hub() {
        let note = |t: &str| typed_in("n", "text", json!({ "text": t }));
        let words = |m: &mut Model| {
            m.edit
                .as_mut()
                .unwrap()
                .content
                .as_mut()
                .unwrap()
                .text_mut()
                .unwrap()
                .text
                .clone()
        };
        let (mut m, now) = connected(vec![note("One")]);
        m.keep_selected(now);
        assert!(!m.edit.as_ref().unwrap().is_changed());
        m.finish(Ok(Outcome::Refreshed(Some(refresh(vec![note("Two")])))), now);
        m.keep_selected(now);
        assert_eq!(words(&mut m), "Two", "changed on another computer");

        let content = |m: &mut Model, t: &str| {
            let e = m.edit.as_mut().unwrap();
            e.content.as_mut().unwrap().text_mut().unwrap().set(t);
        };
        content(&mut m, "Three");
        assert!(m.edit.as_ref().unwrap().is_changed());
        m.finish(
            Ok(Outcome::Refreshed(Some(refresh(vec![note("Two and a half")])))),
            now,
        );
        m.keep_selected(now);
        assert_eq!(words(&mut m), "Three", "a refresh keeps what was typed");
        assert!(m.save_edit(now).is_some());
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        m.keep_selected(now);
        assert_eq!(words(&mut m), "Three", "and so does a save that failed");

        // Saved, but the list couldn't be read again: not the old words.
        assert!(m.save_edit(now).is_some());
        m.finish(Ok(Outcome::Refreshed(None)), now);
        m.keep_selected(now);
        assert_eq!(words(&mut m), "Three");
        m.finish(Ok(Outcome::Refreshed(Some(refresh(vec![note("Three")])))), now);
        m.keep_selected(now);
        assert_eq!(words(&mut m), "Three");
        assert!(!m.edit.as_ref().unwrap().is_changed());

        // Typed on while it was being saved.
        content(&mut m, "Four");
        assert!(m.save_edit(now).is_some());
        content(&mut m, "Four and more");
        m.finish(Ok(Outcome::Refreshed(Some(refresh(vec![note("Four")])))), now);
        m.keep_selected(now);
        assert_eq!(words(&mut m), "Four and more");
        m.discard_edit(now);
        assert_eq!(words(&mut m), "Four");

        content(&mut m, "Five");
        m.finish(Ok(Outcome::Refreshed(Some(refresh(vec![])))), now);
        let n = &m.edit_notices[0].words;
        assert!(n.title.contains("no longer on the hub") && n.detail.contains("weren't saved"));
    }

    #[test]
    fn a_new_page_is_selected_unless_that_would_lose_changes() {
        let (mut m, now) = connected(vec![page("a", Source::Manual)]);
        let add = |m: &mut Model, pages: Vec<PageView>| {
            m.section = Section::Pages;
            m.open_new_page();
            pick(m, "short-text/1");
            assert!(m.new_page_shown() && m.submit_add().is_some());
            m.escape();
            assert!(m.new_page_shown(), "open while the page is being added");
            let refresh = Some(refresh(pages));
            m.finish(
                Ok(Outcome::Added {
                    refresh,
                    failed: None,
                }),
                now,
            );
            assert!(!m.new_page_shown());
            m.keep_selected(now);
        };
        m.keep_selected(now);
        add(&mut m, vec![page("a", Source::Manual), page("b", Source::Manual)]);
        assert_eq!(m.edit.as_ref().unwrap().id, "b");
        m.edit.as_mut().unwrap().title.set("Changed");
        add(&mut m, ["a", "b", "c"].map(|id| page(id, Source::Manual)).into());
        assert_eq!(m.edit.as_ref().unwrap().id, "b");
        assert_eq!(m.edit.as_ref().unwrap().title.text, "Changed");
    }

    #[test]
    fn a_page_isnt_moved_while_something_else_runs() {
        let (mut m, _) = connected(vec![page("a", Source::Manual), page("b", Source::Manual)]);
        assert!(m.refresh().is_some());
        assert!(m.move_page("a", 1).is_none());
        assert_eq!(m.pages()[0].id, "a", "nor shown as moved");
    }

    #[test]
    fn every_page_has_a_preview_past_the_ten_a_display_shows() {
        let (m, now) = connected((0..23).map(|i| page(&format!("p{i}"), Source::Manual)).collect());
        let sent = m.sent_pages(now);
        assert_eq!(sent.len(), 23);
        assert_eq!(sent["p22"].id, "p22");
    }

    #[test]
    fn the_starting_points_come_with_the_likeliest_first() {
        let (m, _) = connected(vec![]);
        let ids: Vec<&str> = m.add.templates.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "usage-limits/1",
                "pi-status/1",
                "big-number/1",
                "meter/1",
                "short-text/1",
                "list/1"
            ]
        );
        assert_eq!(ids.len(), hub_templates::built_in().len(), "none is left out");
    }

    #[test]
    fn a_new_page_with_a_title_already_on_the_hub_gets_a_number() {
        let mut existing = page("a", Source::Manual);
        existing.title = "Note".into();
        let (mut m, _) = connected(vec![existing]);
        pick(&mut m, "short-text/1");
        let Some(Op::AddPages { pages }) = m.submit_add() else {
            panic!("adds")
        };
        assert_eq!(pages[0].title, "Note 2");
        assert_eq!(unique_title("Tank", &["tank".into()]), "Tank 2");
        assert_eq!(unique_title("Tank", &["Tank".into(), "Tank 2".into()]), "Tank 3");
        assert_eq!(unique_title("Tank", &[]), "Tank");
        let long = "x".repeat(MAX_TITLE_LEN);
        assert_eq!(
            unique_title(&long, std::slice::from_ref(&long)).chars().count(),
            MAX_TITLE_LEN
        );
    }

    #[test]
    fn a_title_only_edit_of_typed_in_content_doesnt_resend_it() {
        let (mut m, now) = connected(vec![typed_in("t", "text", json!({"text": "Back at 3"}))]);
        m.begin_edit("t", now);
        m.edit.as_mut().unwrap().title.set("Note");
        let Some(Op::SaveEdit { change, content, .. }) = m.save_edit(now) else {
            panic!("save")
        };
        assert_eq!(change.title.as_deref(), Some("Note"));
        assert!(
            content.is_none(),
            "the words didn't change, so they keep their time"
        );
        assert!(m.edit.is_some(), "open until the hub has it");

        let again = refresh(vec![typed_in("t", "text", json!({"text": "Back at 3"}))]);
        m.finish(Ok(Outcome::Refreshed(Some(again))), now);
        m.begin_edit("t", now);
        let Some(crate::forms::ContentEdit {
            shape: crate::forms::Shape::Text { text },
            ..
        }) = m.edit.as_mut().unwrap().content.as_mut()
        else {
            panic!()
        };
        text.set("Back at 4");
        let Some(Op::SaveEdit { content: Some(c), .. }) = m.save_edit(now) else {
            panic!("save")
        };
        assert_eq!(c.data.unwrap(), json!({"text": "Back at 4"}));
    }

    #[test]
    fn helper_demo_and_custom_pages_have_no_content_editor() {
        let mut helper = page("h", Source::Helper);
        helper.feed = Some("pi-status".into());
        helper.kind = "big_number".into();
        let mut custom = page("c", Source::Helper);
        custom.kind = "nearby-flights/1".into();
        let (mut m, now) = connected(vec![helper, custom]);
        m.begin_edit("h", now);
        assert_eq!(m.edit.as_ref().unwrap().effective_source(), Source::Helper);
        // The editor exists for the shape, but only shows while the content is typed in.
        m.begin_edit("c", now);
        assert!(m.edit.as_ref().unwrap().content.is_none());
        // A helper page whose title changes sends the title and nothing about its content.
        m.begin_edit("h", now);
        m.edit.as_mut().unwrap().title.set("CPU");
        let Some(Op::SaveEdit { change, content, .. }) = m.save_edit(now) else {
            panic!()
        };
        assert_eq!(change.title.as_deref(), Some("CPU"));
        assert_eq!((change.source, change.settings, content), (None, None, None));
    }

    #[test]
    fn a_template_page_edits_through_its_form_and_follows_its_settings() {
        let t = hub_templates::built_in_template("usage-limits/1").unwrap();
        let settings = t
            .settings_from(
                &json!({"service": "claude-max", "source": "manual"})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        let mut p = page("claude-max", Source::Manual);
        p.kind = "meter".into();
        p.feed = Some("claude-max".into());
        p.template = Some("usage-limits/1".into());
        p.settings = Some(settings);
        let (mut m, now) = connected(vec![p]);
        m.begin_edit("claude-max", now);
        {
            let e = m.edit.as_mut().unwrap();
            assert!(e.form.is_some() && !e.has_title_box(), "the title is on the form");
            let form = e.form.as_mut().unwrap();
            let title = form
                .template
                .settings
                .iter()
                .position(|s| s.key == "title")
                .unwrap();
            form.text_mut(title).unwrap().set("Work Claude");
            let src = form
                .template
                .settings
                .iter()
                .position(|s| s.key == "source")
                .unwrap();
            form.pick(src, "demo");
        }
        let Some(Op::SaveEdit { change, .. }) = m.save_edit(now) else {
            panic!("save")
        };
        assert_eq!(change.title.as_deref(), Some("Work Claude"));
        assert_eq!(change.source, Some(Source::Demo));
        assert_eq!(change.settings.unwrap()["source"], "demo");
    }

    #[test]
    fn a_rename_by_hand_survives_an_edit_that_doesnt_touch_the_title() {
        let t = hub_templates::built_in_template("usage-limits/1").unwrap();
        let settings = t
            .settings_from(
                &json!({"service": "claude-max", "source": "manual"})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        let mut p = page("claude-max", Source::Manual);
        p.title = "My Claude".into();
        p.kind = "meter".into();
        p.feed = Some("claude-max".into());
        p.template = Some("usage-limits/1".into());
        p.settings = Some(settings);
        let (mut m, now) = connected(vec![p]);
        m.begin_edit("claude-max", now);
        let form = m.edit.as_mut().unwrap().form.as_mut().unwrap();
        let src = form
            .template
            .settings
            .iter()
            .position(|s| s.key == "source")
            .unwrap();
        form.pick(src, "none");
        let Some(Op::SaveEdit { change, .. }) = m.save_edit(now) else {
            panic!("save")
        };
        assert_eq!(change.title, None, "it keeps its name");
        assert_eq!(change.source, Some(Source::None));
    }

    #[test]
    fn a_change_to_the_kind_or_feed_is_refused_in_plain_words() {
        let t = hub_templates::built_in_template("usage-limits/1").unwrap();
        let settings = t
            .settings_from(
                &json!({"service": "claude-max", "source": "manual"})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        let mut p = page("claude-max", Source::Manual);
        p.kind = "meter".into();
        p.feed = Some("claude-max".into());
        p.template = Some("usage-limits/1".into());
        p.settings = Some(settings);
        let (mut m, now) = connected(vec![p]);
        m.section = Section::Pages;
        m.begin_edit("claude-max", now);
        let form = m.edit.as_mut().unwrap().form.as_mut().unwrap();
        let svc = form
            .template
            .settings
            .iter()
            .position(|s| s.key == "service")
            .unwrap();
        form.pick(svc, "chatgpt-plus");
        assert!(m.save_edit(now).is_none());
        let wrong = m.edit.as_ref().unwrap().error.clone().unwrap();
        assert_eq!(
            wrong.at,
            Some(FieldId::edit_setting(svc)),
            "the one setting changed"
        );
        let msg = wrong.words;
        assert!(msg.contains("remove this page and add it again"), "{msg}");
        assert!(m.edit.is_some(), "the form stays open");

        // With two changed, it can't say which is to blame.
        let form = m.edit.as_mut().unwrap().form.as_mut().unwrap();
        let title = form.template.settings.iter().position(|s| s.key == "title");
        form.text_mut(title.unwrap()).unwrap().set("Mine");
        assert!(m.save_edit(now).is_none());
        assert_eq!(m.form_error().unwrap().at, None);
    }

    #[test]
    fn a_page_from_an_unknown_template_still_edits_its_title() {
        let mut p = page("x", Source::Manual);
        p.kind = "list".into();
        p.template = Some("someone-elses/3".into());
        let (mut m, now) = connected(vec![p]);
        m.section = Section::Pages;
        m.begin_edit("x", now);
        let e = m.edit.as_mut().unwrap();
        assert!(e.form.is_none() && e.has_title_box());
        e.title.set(&"t".repeat(49));
        assert!(m.save_edit(now).is_none(), "over the limit is refused, not cut");
        let wrong = m.form_error().unwrap();
        assert!(wrong.words.contains("1 to 48") && wrong.at == Some(FieldId::EditTitle));
        // It is about Pages, so no other section has it to say.
        m.section = Section::Hub;
        assert!(m.form_error().is_none());
    }

    #[test]
    fn only_a_usage_page_is_offered_sample_figures() {
        let mut usage_page = page("u", Source::Manual);
        usage_page.kind = "meter".into();
        usage_page.feed = Some("claude-max".into());
        let (mut m, now) = connected(vec![usage_page, page("t", Source::Manual)]);
        m.begin_edit("u", now);
        assert!(m.edit.as_ref().unwrap().source_choices().contains(&Source::Demo));
        assert!(
            m.edit
                .as_ref()
                .unwrap()
                .source_choices()
                .contains(&Source::Helper),
            "it has a feed"
        );
        m.begin_edit("t", now);
        let choices = m.edit.as_ref().unwrap().source_choices();
        assert!(!choices.contains(&Source::Demo) && !choices.contains(&Source::Helper));
    }

    #[test]
    fn parsing_rules() {
        assert_eq!(parse_percent(""), Ok(None));
        assert_eq!(parse_percent("42.55 %"), Ok(Some(42.6)));
        assert!(
            parse_percent("101").is_err() && parse_percent("-1").is_err() && parse_percent("NaN").is_err()
        );
        assert_eq!(parse_duration("3h 20min"), Ok(Some(12_000)));
        assert_eq!(parse_duration("2 days, 1 hour"), Ok(Some(176_400)));
        assert_eq!(parse_duration("45m"), Ok(Some(2700)));
        for bad in ["3", "h", "3 weeks", "0 h", "40 d", "99999h"] {
            assert!(parse_duration(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn page_rows_say_what_each_page_is_and_where_it_comes_from() {
        let old = with_content(
            page("m", Source::Manual),
            DataQuality::Manual,
            "2026-11-08T20:00:00Z",
            json!({"text": "Back at 3"}),
        );
        let mut helper = with_content(
            page("h", Source::Helper),
            DataQuality::ProviderReported,
            "2026-11-10T19:50:00Z",
            json!({"value": 41.0, "unit": "°C"}),
        );
        helper.kind = "big_number".into();
        helper.feed = Some("pi-status".into());
        let mut custom = page("c", Source::Helper);
        custom.kind = "nearby-flights/1".into();
        let mut list = page("l", Source::Manual);
        list.kind = "list".into();
        let (m, now) = connected(vec![
            old,
            helper,
            page("d", Source::Demo),
            custom,
            list,
            page("n", Source::None),
        ]);
        let rows = m.page_rows(now);
        assert_eq!(
            (rows[0].kind.as_str(), rows[0].origin.as_str()),
            ("Short text", "Typed in")
        );
        assert_eq!(rows[0].tag, "Typed in");
        assert_eq!(rows[0].freshness, "Changed 2 d ago");
        assert_eq!(rows[0].shown, Shown::Text("Back at 3".into()));
        assert_eq!(rows[1].kind, "Big number");
        assert_eq!(rows[1].origin, "Filled by a helper (feed pi-status)");
        assert_eq!(
            (rows[1].freshness.as_str(), rows[1].tag.as_str()),
            ("Updated 10 min ago", "Live, from pi-status")
        );
        assert_eq!(
            rows[1].shown,
            Shown::BigNumber {
                value: "41 °C".into(),
                caption: None
            }
        );
        assert_eq!(
            (rows[2].origin.as_str(), rows[2].tag.as_str()),
            ("Sample data", "Sample data")
        );
        assert_eq!(rows[3].kind, "Own design");
        assert_eq!(rows[3].freshness, "Waiting for its helper");
        assert_eq!(
            (rows[4].tag.as_str(), rows[4].freshness.as_str()),
            ("Nothing typed in yet", "Nothing typed in yet")
        );
        assert_eq!(
            (rows[5].tag.as_str(), rows[5].freshness.as_str(), &rows[5].shown),
            ("No content yet", "No content yet", &Shown::Empty)
        );
    }

    #[test]
    fn a_page_is_live_only_while_what_a_helper_sent_is_fresh() {
        let at = |quality, updated: &str| {
            let mut p = with_content(
                page("h", Source::Helper),
                quality,
                updated,
                json!({"text": "Hello"}),
            );
            p.feed = Some("pi-status".into());
            p.stale_after_seconds = 3600;
            p
        };
        let now = Some(ts("2026-11-10T20:00:00Z"));
        let reported = DataQuality::ProviderReported;
        assert_eq!(
            page_tag(&at(reported, "2026-11-10T19:00:00Z"), now),
            "Live, from pi-status"
        );
        // The hub goes on calling old figures reported.
        assert_eq!(
            page_tag(&at(reported, "2026-11-10T18:59:59Z"), now),
            "Out of date"
        );
        assert_eq!(
            page_tag(&at(DataQuality::Estimated, "2026-11-10T19:50:00Z"), now),
            "Estimate, from pi-status"
        );
        assert_eq!(
            page_tag(&at(DataQuality::Demo, "2026-11-10T19:50:00Z"), now),
            "Sample data"
        );
        assert_eq!(
            page_tag(&page("h", Source::Helper), now),
            "Waiting for its helper"
        );
        assert_eq!(page_tag(&page("m", Source::Manual), now), "Nothing typed in yet");
        // Without the hub's clock, nothing is known to be fresh.
        assert_eq!(
            page_tag(&at(reported, "2026-11-10T19:50:00Z"), None),
            "Out of date"
        );
    }

    #[test]
    fn a_display_is_online_for_three_of_its_check_ins() {
        let (mut m, now) = with_ticks(1, &[("d1", "Kitchen", vec![])]);
        let mut d = display("d1", "Kitchen");
        d.last_seen_at = None;
        let said = |m: &Model, d: &DisplayView| {
            let c = m.check_in(d, now);
            (c.online, c.words)
        };
        assert_eq!(said(&m, &d), (false, "Not checked in yet".into()));
        d.last_seen_at = Some(ts("2026-11-10T19:45:00Z"));
        assert_eq!(
            said(&m, &d),
            (true, "Online. Last check-in 15 min ago".into()),
            "every five minutes"
        );
        d.last_seen_at = Some(ts("2026-11-10T19:44:00Z"));
        assert_eq!(said(&m, &d), (false, "Last check-in 16 min ago".into()));
        // By how often this hub's displays really check in.
        m.last.as_mut().unwrap().preview.refresh_after_seconds = 600;
        assert!(said(&m, &d).0);
        // What was true when the hub last answered isn't known to be true now.
        m.online = Some(false);
        assert_eq!(said(&m, &d), (false, "Last check-in 16 min ago".into()));
    }

    #[test]
    fn errors_map_to_screens() {
        let (mut m, now) = connected(vec![]);
        m.refreshed_at = None;
        m.refresh_due(now).unwrap();
        m.finish(Err(Failure::Client(ClientError::Unreachable("x".into()))), now);
        assert_eq!(m.online, Some(true), "one missed background refresh is not shown");
        assert!(m.notice.is_none());
        assert!(m.refresh_due(now).is_none(), "no instant retry loop");
        let later = now + RETRY_SOON;
        m.refresh_due(later).unwrap();
        m.finish(Err(Failure::Client(ClientError::Unreachable("x".into()))), later);
        assert_eq!(m.online, Some(false));
        assert!(m.notice.as_ref().unwrap().detail.contains("192.168.1.20:8443"));
        assert!(m.refresh_due(later).is_none(), "no instant retry loop");
        assert!(
            m.refresh_due(later + RETRY_SOON).is_none(),
            "once shown, back to the full wait"
        );
        m.refresh_due(later + REFRESH_EVERY).unwrap();
        m.finish(
            Ok(Outcome::Refreshed(Some(refresh(vec![])))),
            later + REFRESH_EVERY,
        );
        assert!(m.notice.is_none(), "back online clears the problem");

        m.refresh().unwrap();
        let revoked = ClientError::Status {
            status: 401,
            body: Some(hub_protocol::ErrorBody::new(
                hub_protocol::ErrorCode::TokenRevoked,
                "revoked",
            )),
        };
        m.finish(Err(Failure::Client(revoked)), now);
        assert!(
            m.needs_pairing && !m.connected(),
            "a revoked PC is asked to pair again"
        );
    }

    #[test]
    fn a_missed_background_refresh_is_only_shown_when_it_repeats() {
        let miss = || Failure::Client(ClientError::Timeout);
        let (mut m, now) = connected(vec![]);
        m.refreshed_at = None;
        m.refresh_due(now).unwrap();
        m.finish(Err(miss()), now);
        assert!(m.notice.is_none() && m.online == Some(true));
        // A success starts the count again.
        m.refresh_due(now + RETRY_SOON).unwrap();
        m.finish(Ok(Outcome::Refreshed(Some(refresh(vec![])))), now + RETRY_SOON);
        let t = now + RETRY_SOON + REFRESH_EVERY;
        m.refresh_due(t).unwrap();
        m.finish(Err(miss()), t);
        assert!(
            m.notice.is_none() && m.online == Some(true),
            "the count was reset"
        );
        // The person's own refresh says so at once.
        m.refresh().unwrap();
        m.finish(Err(miss()), t);
        assert_eq!(m.online, Some(false));
        assert!(m.notice.is_some());

        // A miss followed by another kind of failure goes back to the usual wait.
        let (mut m, now) = connected(vec![]);
        m.refreshed_at = None;
        m.refresh_due(now).unwrap();
        m.finish(Err(miss()), now);
        m.refresh_due(now + RETRY_SOON).unwrap();
        m.finish(
            Err(Failure::Client(ClientError::Status {
                status: 503,
                body: None,
            })),
            now + RETRY_SOON,
        );
        let t = now + RETRY_SOON;
        assert!(m.refresh_due(t + RETRY_SOON).is_none(), "not every 5 seconds");
        assert!(m.refresh_due(t + REFRESH_EVERY).is_some());

        // A changed hub key is never put down to a hiccup.
        let (mut m, now) = connected(vec![]);
        m.refreshed_at = None;
        m.refresh_due(now).unwrap();
        m.finish(Err(Failure::Client(ClientError::IdentityMismatch)), now);
        assert!(m.notice.is_some());
    }

    #[test]
    fn another_operation_failing_keeps_the_quick_try_after_a_missed_refresh() {
        let (mut m, now) = connected(vec![]);
        m.refreshed_at = None;
        m.refresh_due(now).unwrap();
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        m.upload_firmware(PathBuf::from("board.dhfw")).unwrap();
        m.finish(
            Err(Failure::ReadFile("gone".into())),
            now + Duration::from_secs(1),
        );
        assert!(
            m.refresh_due(now + RETRY_SOON).is_some(),
            "the second try is still soon, not a full wait away"
        );
    }

    #[test]
    fn the_hub_clock_keeps_going_when_a_try_fails() {
        let (mut m, now) = connected(vec![]);
        let t = now + REFRESH_EVERY;
        let before = m.hub_now(t).unwrap();
        m.refresh_due(t).unwrap();
        m.finish(Err(Failure::Client(ClientError::Timeout)), t);
        assert_eq!(m.hub_now(t), Some(before), "a quiet miss");
        let later = t + RETRY_SOON;
        m.refresh_due(later).unwrap();
        m.finish(Err(Failure::Client(ClientError::Timeout)), later);
        assert_eq!(
            m.hub_now(later),
            Some(before.plus_seconds(RETRY_SOON.as_secs() as i64)),
            "a miss that was shown"
        );
    }

    #[test]
    fn setting_up_a_display_builds_a_bundle_and_watches_for_it() {
        let (mut m, now) = connected(vec![]);
        m.open_enrol();
        m.enrol.ssid.set("Home");
        m.enrol.password.set("short");
        assert!(m.create_setup().is_none());
        assert_eq!(m.form_error().unwrap().at, Some(FieldId::Password));
        m.enrol.password.set("long enough");
        let Some(Op::NewEnrolment { name, .. }) = m.create_setup() else {
            panic!("enrol")
        };
        assert_eq!(name, "Desk");
        let grant = EnrolmentGrant {
            secret: "s".repeat(22),
            expires_at: ts("2026-11-10T20:10:00Z"),
            identity: HubIdentity {
                certificate_pem: "-----BEGIN CERTIFICATE-----\nx\n-----END CERTIFICATE-----\n".into(),
                spki_sha256: "ab".repeat(32),
                server_name: hub_protocol::provisioning::HUB_SERVER_NAME.into(),
            },
            id: None,
        };
        m.finish(
            Ok(Outcome::Enrolment {
                grant,
                refresh: Some(refresh(vec![])),
            }),
            now,
        );
        let b = m.enrol.bundle.as_ref().expect("bundle");
        assert_eq!(b.hub.hosts, ["raspberrypi.local", "192.168.1.20"]);
        assert_eq!(b.wifi.as_ref().unwrap().password, "long enough");
        assert!(
            m.enrol.password.text.is_empty() && m.enrol.ssid.text.is_empty(),
            "both fields are wiped: a name alone would mean an open network"
        );
        assert_eq!(m.setup_expires_in(now), Some(600));

        assert!(m.first_send().is_none(), "no port was chosen for them");
        let Some(Op::SendUsb { port, .. }) = m.send_usb("COM3") else {
            panic!("send")
        };
        assert_eq!(port, "COM3");
        let display = UsbDisplay {
            device: display_simulator_like(),
            provisioned: false,
            chip_code: None,
        };
        m.finish(Ok(Outcome::Sent(display)), now);
        assert!(matches!(m.enrol.stage, EnrolStage::Waiting { .. }));
        assert!(
            m.refresh_due(now + WATCH_EVERY).is_some(),
            "watches closely while waiting"
        );
        let mut r = refresh(vec![]);
        r.displays.push(DisplayView {
            id: "d-1".into(),
            name: "Desk".into(),
            enrolled_at: ts("2026-11-10T20:01:00Z"),
            last_seen_at: Some(ts("2026-11-10T20:01:00Z")),
            device: None,
            pages: None,
            firmware: None,
        });
        m.finish(Ok(Outcome::Refreshed(Some(r))), now + WATCH_EVERY);
        assert_eq!(m.enrol.stage, EnrolStage::Joined { name: "Desk".into() });
        assert!(m.enrol.bundle.is_none(), "the used secret is dropped");
    }

    fn display_simulator_like() -> hub_protocol::device::DeviceInfo {
        hub_protocol::device::DeviceInfo {
            device_type: "llm-usage-display".into(),
            firmware_version: "1.0.0".into(),
            hardware_revision: "x".into(),
            protocol_version: 1,
            firmware: None,
        }
    }

    #[test]
    fn diagnostics_hold_no_secrets() {
        let (mut m, _) = connected(vec![]);
        m.enrol.password.set("wifi-password-123");
        m.pairing.set("dh1.secretstuff.00000000");
        let d = m.diagnostics("0.1.0", "windows");
        assert!(d.contains("192.168.1.20:8443") && d.contains("synchronised"));
        assert!(!d.contains("wifi-password") && !d.contains("secretstuff"));
    }

    #[test]
    fn the_hubs_software_is_compared_with_the_apps() {
        let (mut m, _) = connected(vec![]);
        m.last.as_mut().unwrap().status.version = "0.1.1".into();
        assert_eq!(m.hub_software("0.1.1"), "0.1.1, the same as this app");
        assert_eq!(m.hub_software("0.2.0"), "0.1.1, older than this app (0.2.0)");
        assert_eq!(m.hub_software("0.1.0"), "0.1.1, newer than this app (0.1.0)");
        assert_eq!(m.hub_software("dev build"), "0.1.1. This app is dev build.");
        m.last = None;
        assert_eq!(m.hub_software("0.1.1"), "Not known yet");
    }

    #[test]
    fn the_update_command_is_only_for_a_hub_that_isnt_newer() {
        let (mut m, _) = connected(vec![]);
        m.last.as_mut().unwrap().status.version = "0.1.1".into();
        assert_eq!(m.hub_update("0.1.1"), HubUpdate::Offered);
        assert_eq!(m.hub_update("0.2.0"), HubUpdate::Offered);
        assert_eq!(m.hub_update("0.1.0"), HubUpdate::AppOlder);
        m.last.as_mut().unwrap().status.version = "a local build".into();
        assert_eq!(m.hub_update("0.1.1"), HubUpdate::Unreadable);
        m.last = None;
        assert_eq!(m.hub_update("0.1.1"), HubUpdate::NotKnown);
    }

    #[test]
    fn what_was_pasted_says_whether_it_is_a_pairing_string() {
        assert!(is_pairing_string("dh1.AAAA.00000000"));
        assert!(is_pairing_string("  dh1.AAAA"), "copied with the space before it");
        assert!(!is_pairing_string("something else, not dh1."));
        assert!(!is_pairing_string(""));
    }

    #[test]
    fn a_pairing_string_the_hub_refuses_is_wrong_at_its_field() {
        let string = PairingString {
            host: "pi.local".into(),
            port: 8443,
            spki_sha256: [1; 32],
            secret: [2; 16],
        };
        let refuse = |error: ClientError| {
            let mut m = Model::new(None, "PC");
            m.start_at_pairing();
            m.pairing.set(&string.encode());
            m.submit_pairing().unwrap();
            m.finish(Err(Failure::Client(error)), Instant::now());
            m
        };
        let status = |code| ClientError::Status {
            status: 401,
            body: Some(hub_protocol::ErrorBody::new(code, "msg")),
        };
        let m = refuse(status(ErrorCode::EnrolmentExpired));
        let wrong = m.form_error().unwrap();
        assert!(wrong.at == Some(FieldId::Pairing) && wrong.words.contains("expired"));
        assert!(m.notice.is_none() && m.pairing_help.is_none());

        let mut m = refuse(status(ErrorCode::EnrolmentUsed));
        assert_eq!(m.form_error().unwrap().at, Some(FieldId::Pairing));
        assert_eq!(m.pairing_help, Some(PairingHelp::Used));
        m.pairing.set(&string.encode());
        m.typing();
        assert!(
            m.form_error().is_none() && m.pairing_help.is_some(),
            "that someone may have seen it doesn't go when a new one is typed"
        );
        m.submit_pairing().unwrap();
        assert!(m.pairing_help.is_none());

        // Paired before: the address is the one just tried, whatever was saved or typed since.
        let (mut m, now) = connected(vec![]);
        m.needs_pairing = true;
        m.pairing.set(&string.encode());
        m.submit_pairing().unwrap();
        m.pairing.clear();
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        let said = &m.notice.as_ref().unwrap().detail;
        assert!(said.contains("pi.local:8443"), "{said}");
        assert!(!said.contains("192.168.1.20"), "{said}");
        assert_eq!(m.pairing_help, Some(PairingHelp::ByAddress));

        // Not about the string: said as before, with how to get round it.
        let m = refuse(ClientError::Timeout);
        assert!(m.notice.is_some() && m.form_error().is_none());
        assert_eq!(m.pairing_help, Some(PairingHelp::ByAddress));

        let mut m = Model::new(None, "");
        m.start_at_pairing();
        m.pairing.set(&string.encode());
        assert!(m.submit_pairing().is_none());
        assert_eq!(m.form_error().unwrap().at, Some(FieldId::PcName));
    }

    #[test]
    fn a_display_added_elsewhere_isnt_taken_for_the_one_being_set_up() {
        let (mut m, now) = connected(vec![]);
        m.open_enrol();
        m.enrol.bundle = Some(
            serde_json::from_str(include_str!(
                "../../../protocol/v1/examples/device/provisioning-bundle.json"
            ))
            .unwrap(),
        );
        m.enrol.stage = EnrolStage::Ready;
        let with = |shown: &[(&str, &str)]| {
            let mut r = refresh(vec![]);
            r.displays = shown.iter().map(|(id, name)| display(id, name)).collect();
            for d in &mut r.displays {
                d.last_seen_at = Some(ts("2026-11-10T20:00:00Z"));
            }
            Ok(Outcome::Refreshed(Some(r)))
        };
        // Someone adds one from another computer before these details are sent.
        m.finish(with(&[("k", "Kitchen")]), now);
        m.send_usb("COM5").unwrap();
        m.finish(
            Ok(Outcome::Sent(UsbDisplay {
                device: display_simulator_like(),
                provisioned: false,
                chip_code: None,
            })),
            now,
        );
        m.finish(with(&[("k", "Kitchen")]), now);
        assert!(
            matches!(m.enrol.stage, EnrolStage::Waiting { .. }),
            "{:?}",
            m.enrol.stage
        );
        m.finish(with(&[("k", "Kitchen"), ("d", "Desk")]), now);
        assert_eq!(m.enrol.stage, EnrolStage::Joined { name: "Desk".into() });
    }

    #[test]
    fn a_change_the_hub_did_save_isnt_called_lost() {
        let shows = [("d1", "Desk", names(2)), ("d2", "Kitchen", names(1))];
        let lost = |m: &Model, d: &str| m.tick_view(d).unwrap().lost;
        let fail = |more: bool| {
            let (mut m, now) = with_ticks(4, &shows);
            m.toggle_tick("d1", "p03");
            m.save_due_ticks().unwrap();
            if more {
                m.toggle_tick("d1", "p04");
            }
            m.finish(Err(Failure::Client(ClientError::Timeout)), now);
            assert!(lost(&m, "d1"));
            m.refresh().unwrap();
            (m, now)
        };
        // Only its answer was lost.
        let (mut m, now) = fail(false);
        let r = answer(&m, &[("d1", &["p03", "p01", "p02"]), ("d2", &["p01"])]);
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(!lost(&m, "d1"));
        assert!(m.notice.is_none(), "nor does the notice say so: {:?}", m.notice);
        // Another tick came after it, and that one is lost.
        let (mut m, now) = fail(true);
        let r = answer(&m, &[("d1", &["p01", "p02", "p03"]), ("d2", &["p01"])]);
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(lost(&m, "d1") && m.notice.is_some());
    }

    #[test]
    fn disconnecting_keeps_the_firmware_that_came_with_the_app() {
        let (m, now) = connected(vec![]);
        let (loaded, _) = crate::firmware::tests::usb_package("esp32s3", false);
        let mut m = m.with_bundled(Some(crate::firmware::Bundled {
            loaded,
            board: crate::firmware::OFFICIAL_BOARD,
        }));
        m.forget();
        m.confirm_yes().unwrap();
        m.finish(Ok(Outcome::Forgotten), now);
        assert!(!m.connected() && m.bundled().is_some());
    }

    #[test]
    fn a_change_that_wasnt_saved_stays_on_its_display_after_the_notice_goes() {
        let shows = [("d1", "Desk", names(2)), ("d2", "Kitchen", names(1))];
        let (mut m, now) = with_ticks(4, &shows);
        let lost = |m: &Model, d: &str| m.tick_view(d).unwrap().lost;
        m.toggle_tick("d1", "p03");
        assert!(m.save_due_ticks().is_some());
        // Ticked while that was being sent, and never sent itself.
        m.toggle_tick("d2", "p02");
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        assert!(m.notice.as_ref().unwrap().title.contains("weren't saved"));
        assert!(lost(&m, "d1") && lost(&m, "d2"));
        assert_eq!(ticked_ids(&m, "d1"), names(2), "the boxes are back");

        // The check that follows fails too, and its notice takes the place of the first.
        assert!(m.refresh().is_some());
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        assert_eq!(m.notice.as_ref().unwrap().title, "Can't reach the hub");
        assert!(lost(&m, "d1") && lost(&m, "d2"));
        // Nor does the hub coming back, or opening Add a display, hide that the change was lost.
        m.refresh();
        let back = m.last.clone();
        m.finish(Ok(Outcome::Refreshed(back)), now);
        m.open_enrol();
        m.close_enrol();
        assert!(m.notice.is_none() && lost(&m, "d1") && lost(&m, "d2"));

        // Ticking something there again is seeing it, for that display only.
        m.toggle_tick("d1", "p03");
        assert!(!lost(&m, "d1") && lost(&m, "d2"));
        m.save_due_ticks();
        m.finish(Ok(Outcome::Refreshed(None)), now);
        assert!(!lost(&m, "d1"));
    }

    #[test]
    fn a_problem_with_a_form_goes_when_its_dialog_closes() {
        let (mut m, _) = connected(vec![]);
        m.open_enrol();
        m.enrol.name.clear();
        assert!(m.create_setup().is_none());
        assert_eq!(m.form_error().unwrap().at, Some(FieldId::EnrolName));
        assert!(m.notice.is_none());
        m.escape();
        assert!(!m.enrol.open && m.form_error().is_none());
    }

    #[test]
    fn confirmations_guard_destructive_actions() {
        let (mut m, _) = connected(vec![page("a", Source::Demo)]);
        m.ask_remove_page("a");
        assert!(m.confirm.as_ref().unwrap().question().0.contains("Remove a?"));
        m.confirm_no();
        assert!(m.confirm_yes().is_none());
        m.ask_remove_page("a");
        assert!(matches!(m.confirm_yes(), Some(Op::RemovePage { .. })));
        m.busy = None;
        m.forget();
        assert!(matches!(m.confirm_yes(), Some(Op::Forget)));
        m.finish(Ok(Outcome::Forgotten), Instant::now());
        assert!(m.hub.is_none() && m.last.is_none());
        assert_eq!(m.pc_name.text, "Desk PC");
    }
    // ---- ticks ----

    pub(super) fn display(id: &str, name: &str) -> DisplayView {
        DisplayView {
            id: id.into(),
            name: name.into(),
            enrolled_at: ts("2026-11-10T19:00:00Z"),
            last_seen_at: None,
            device: None,
            pages: None,
            firmware: None,
        }
    }

    fn names(n: usize) -> Vec<String> {
        (1..=n).map(|i| format!("p{i:02}")).collect()
    }

    /// A connected model with `pages` pages and the given displays, each with its ticked page ids.
    fn with_ticks(pages: usize, shows: &[(&str, &str, Vec<String>)]) -> (Model, Instant) {
        let (mut m, now) = connected(vec![]);
        let mut r = refresh(names(pages).iter().map(|n| page(n, Source::Manual)).collect());
        for (id, name, ticked) in shows {
            r.displays.push(display(id, name));
            r.ticks.insert((*id).into(), ticked.clone());
        }
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        (m, now)
    }

    fn ticked_ids(m: &Model, d: &str) -> Vec<String> {
        m.tick_view(d)
            .unwrap()
            .rows
            .into_iter()
            .filter(|r| r.ticked)
            .map(|r| r.id)
            .collect()
    }

    fn sent_ticks(op: Option<Op>) -> (String, Vec<String>) {
        match op {
            Some(Op::SetDisplayPages { display, ids }) => (display, ids),
            other => panic!("{other:?}"),
        }
    }

    /// The hub's answer after a save: the same pages and displays, with these ticks.
    fn answer(m: &Model, ticks: &[(&str, &[&str])]) -> Refresh {
        let mut r = refresh(m.pages().to_vec());
        for (id, on) in ticks {
            r.displays.push(display(id, &m.display_name(id)));
            r.ticks
                .insert((*id).into(), on.iter().map(|p| p.to_string()).collect());
        }
        r
    }

    #[test]
    fn a_tick_is_saved_as_it_is_made() {
        let (mut m, now) = with_ticks(3, &[("d1", "Kitchen", vec!["p01".into(), "p03".into()])]);
        let v = m.tick_view("d1").unwrap();
        assert_eq!(
            v.rows
                .iter()
                .map(|r| (r.id.as_str(), r.ticked))
                .collect::<Vec<_>>(),
            [("p01", true), ("p02", false), ("p03", true)]
        );
        assert!(!v.saving);
        assert!(m.save_due_ticks().is_none(), "nothing changed, nothing sent");

        m.toggle_tick("d1", "p02");
        assert_eq!(
            sent_ticks(m.save_due_ticks()),
            ("d1".into(), vec!["p01".into(), "p02".into(), "p03".into()])
        );
        assert!(m.tick_view("d1").unwrap().saving);
        assert_eq!(
            ticked_ids(&m, "d1"),
            ["p01", "p02", "p03"],
            "ticked while it is sent"
        );
        // The hub still has the old ticks until the save is answered.
        assert_eq!(m.last.as_ref().unwrap().ticks["d1"], ["p01", "p03"]);

        let r = answer(&m, &[("d1", &["p01", "p02", "p03"])]);
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(!m.tick_view("d1").unwrap().saving);
        assert_eq!(ticked_ids(&m, "d1"), ["p01", "p02", "p03"]);
        assert!(m.notice.is_none(), "the tick itself says it: {:?}", m.notice);
        assert!(m.save_due_ticks().is_none());
    }

    #[test]
    fn ticks_made_while_something_runs_go_together_afterwards_one_display_at_a_time() {
        let (mut m, now) = with_ticks(
            4,
            &[
                ("d1", "Kitchen", vec!["p01".into()]),
                ("d2", "Desk", vec!["p01".into()]),
            ],
        );
        m.toggle_tick("d1", "p02");
        m.save_due_ticks().unwrap();
        m.toggle_tick("d1", "p03");
        m.toggle_tick("d1", "p01");
        m.toggle_tick("d2", "p04");
        assert!(m.save_due_ticks().is_none(), "one operation at a time");
        assert_eq!(ticked_ids(&m, "d1"), ["p02", "p03"]);
        assert!(m.tick_view("d2").unwrap().saving);

        let r = answer(&m, &[("d1", &["p01", "p02"]), ("d2", &["p01"])]);
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert_eq!(ticked_ids(&m, "d1"), ["p02", "p03"], "still as they were clicked");
        assert_eq!(
            sent_ticks(m.save_due_ticks()),
            ("d1".into(), vec!["p02".into(), "p03".into()])
        );
        let r = answer(&m, &[("d1", &["p02", "p03"]), ("d2", &["p01"])]);
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert_eq!(
            sent_ticks(m.save_due_ticks()),
            ("d2".into(), vec!["p01".into(), "p04".into()])
        );
    }

    #[test]
    fn changing_a_tick_back_is_not_a_change() {
        let (mut m, now) = with_ticks(2, &[("d1", "Kitchen", vec!["p01".into()])]);
        m.busy = Some(Busy::Refreshing);
        m.toggle_tick("d1", "p02");
        m.toggle_tick("d1", "p02");
        assert!(m.tick_changes.is_empty());
        m.busy = None;
        // While a save is under way, "back" is back to what is being sent, not to what the hub had.
        m.toggle_tick("d1", "p02");
        m.save_due_ticks().unwrap();
        m.toggle_tick("d1", "p02");
        let r = answer(&m, &[("d1", &["p01", "p02"])]);
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert_eq!(sent_ticks(m.save_due_ticks()).1, ["p01"]);
    }

    #[test]
    fn at_most_ten_can_be_ticked() {
        let (mut m, _) = with_ticks(12, &[("d1", "Kitchen", names(9))]);
        assert!(!m.tick_view("d1").unwrap().full);
        m.toggle_tick("d1", "p10");
        let v = m.tick_view("d1").unwrap();
        assert!(v.full);
        assert_eq!(v.count_text(), "10 of 10");
        let too_many = TickView {
            ticked: 11,
            ..v.clone()
        };
        assert_eq!(too_many.count_text(), "11 ticked, 10 shown");
        assert_eq!(
            v.note().as_deref(),
            Some("A display shows at most 10 pages. Untick one to choose another.")
        );
        // The rest can't be ticked, and trying does nothing; ticked ones can still be unticked.
        assert!(v.rows.iter().filter(|r| !r.ticked).all(|r| !r.can_change));
        assert!(v.rows.iter().filter(|r| r.ticked).all(|r| r.can_change));
        m.toggle_tick("d1", "p11");
        assert_eq!(ticked_ids(&m, "d1").len(), 10);
        m.toggle_tick("d1", "p01");
        m.toggle_tick("d1", "p11");
        assert_eq!(ticked_ids(&m, "d1").len(), 10);
        assert!(!ticked_ids(&m, "d1").contains(&"p01".to_string()));
    }

    #[test]
    fn no_note_when_every_page_fits() {
        let (m, _) = with_ticks(10, &[("d1", "Kitchen", names(10))]);
        let v = m.tick_view("d1").unwrap();
        assert!(v.full);
        assert_eq!(v.note(), None, "nothing is left to choose");
    }

    #[test]
    fn a_display_with_more_than_ten_ticked_says_so_and_can_be_unticked() {
        // The hub ticks a new page everywhere, so a full display can end up with eleven.
        let (mut m, _) = with_ticks(11, &[("d1", "Kitchen", names(11))]);
        let v = m.tick_view("d1").unwrap();
        assert_eq!(v.ticked, 11);
        assert!(v.rows[10].waiting && !v.rows[9].waiting);
        assert!(v.note().unwrap().contains("has 11 ticked"), "{:?}", v.note());
        m.toggle_tick("d1", "p11");
        assert_eq!(sent_ticks(m.save_due_ticks()).1.len(), 10);
    }

    #[test]
    fn a_display_with_more_than_ten_ticked_comes_down_one_at_a_time_and_says_so_until_ten() {
        let (mut m, now) = with_ticks(12, &[("d1", "Kitchen", names(12))]);
        m.toggle_tick("d1", "p12");
        // The hub takes eleven, so this is saved as it is made too.
        assert_eq!(sent_ticks(m.save_due_ticks()).1, names(11));
        let mut r = answer(&m, &[("d1", &[])]);
        r.ticks.insert("d1".into(), names(11));
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(m.notice.is_none());
        let v = m.tick_view("d1").unwrap();
        assert_eq!(v.count_text(), "11 ticked, 10 shown");
        assert!(v
            .note()
            .unwrap()
            .contains("has 11 ticked, so it shows only the first 10"));
        assert!(v.rows[10].waiting, "ticked, but not on the display");
        m.toggle_tick("d1", "p01");
        let v = m.tick_view("d1").unwrap();
        assert_eq!(v.count_text(), "10 of 10");
        assert!(v.rows.iter().all(|r| !r.waiting));
    }

    #[test]
    fn a_tick_that_isnt_saved_goes_back_and_isnt_tried_again() {
        let (mut m, now) = with_ticks(
            3,
            &[
                ("d1", "Kitchen", vec!["p01".into()]),
                ("d2", "Desk", vec!["p01".into()]),
            ],
        );
        m.toggle_tick("d1", "p02");
        m.save_due_ticks().unwrap();
        m.toggle_tick("d1", "p03");
        m.toggle_tick("d2", "p02");
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        let n = m.notice.clone().unwrap();
        assert_eq!(n.title, "The pages on Kitchen and Desk weren't saved");
        assert_eq!(
            n.detail,
            "Can't reach the hub. The boxes show what the hub had when it last answered."
        );
        assert_eq!(ticked_ids(&m, "d1"), ["p01"]);
        assert_eq!(ticked_ids(&m, "d2"), ["p01"]);
        assert!(m.save_due_ticks().is_none());
        // It is still there to read after the next check that works.
        m.refresh_due(now).unwrap();
        let r = answer(&m, &[("d1", &["p01"]), ("d2", &["p01"])]);
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert_eq!(m.notice, Some(n));
    }

    #[test]
    fn a_tick_that_is_saved_at_the_second_try_takes_back_that_it_wasnt() {
        let (mut m, now) = with_ticks(3, &[("d1", "Kitchen", vec!["p01".into()])]);
        m.toggle_tick("d1", "p02");
        m.save_due_ticks().unwrap();
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        // Ticked again while the hub is being checked: not saved yet, so still said.
        m.refresh_due(now).unwrap();
        m.toggle_tick("d1", "p02");
        let r = answer(&m, &[("d1", &["p01"])]);
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert!(m.notice.as_ref().is_some_and(|n| n.title.ends_with(NOT_SAVED)));
        m.save_due_ticks().unwrap();
        let r = answer(&m, &[("d1", &["p01", "p02"])]);
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert_eq!(m.notice, None);
    }

    #[test]
    fn ticks_that_werent_saved_are_said_to_be_until_the_last_is_settled() {
        let lost = |m: &Model| {
            let said = m.notice.as_ref().is_some_and(|n| n.title.ends_with(NOT_SAVED));
            assert_eq!(m.tick_view("d1").unwrap().lost, said);
            said
        };
        // Two ticks fail together, and one of them is ticked again and saved.
        let half = || {
            let (mut m, now) = with_ticks(3, &[("d1", "Kitchen", vec!["p01".into()])]);
            m.toggle_tick("d1", "p02");
            m.toggle_tick("d1", "p03");
            m.save_due_ticks().unwrap();
            m.finish(Err(Failure::Client(ClientError::TooLarge(1))), now);
            m.toggle_tick("d1", "p02");
            m.save_due_ticks().unwrap();
            let r = answer(&m, &[("d1", &["p01", "p02"])]);
            m.finish(Ok(Outcome::Refreshed(Some(r))), now);
            assert!(lost(&m), "p03 never was");
            m.toggle_tick("d1", "p03");
            (m, now)
        };
        let (mut m, now) = half();
        m.save_due_ticks().unwrap();
        m.finish(Ok(Outcome::Refreshed(None)), now);
        assert!(!lost(&m), "the hub has them all");
        // Or it is put back to what the hub has.
        let (mut m, _) = half();
        m.toggle_tick("d1", "p03");
        assert!(!lost(&m) && m.save_due_ticks().is_none());
    }

    #[test]
    fn a_tick_the_hub_refuses_leaves_the_other_displays_ticks_to_be_sent() {
        let (mut m, now) = with_ticks(
            2,
            &[
                ("d1", "Kitchen", vec!["p01".into()]),
                ("d2", "Desk", vec!["p01".into()]),
            ],
        );
        m.toggle_tick("d1", "p02");
        m.save_due_ticks().unwrap();
        m.toggle_tick("d2", "p02");
        m.finish(Err(Failure::Client(ClientError::TooLarge(1))), now);
        assert_eq!(
            m.notice.as_ref().unwrap().title,
            "The pages on Kitchen weren't saved"
        );
        assert_eq!(sent_ticks(m.save_due_ticks()).0, "d2");
    }

    #[test]
    fn ticks_refused_by_a_hub_that_isnt_the_paired_one_keep_its_warning() {
        let (mut m, now) = with_ticks(2, &[("d1", "Kitchen", vec!["p01".into()])]);
        m.toggle_tick("d1", "p02");
        m.save_due_ticks().unwrap();
        m.finish(Err(Failure::Client(ClientError::IdentityMismatch)), now);
        let detail = &m.notice.as_ref().unwrap().detail;
        assert!(detail.contains("answered with a different key"), "{detail}");
        assert_eq!(ticked_ids(&m, "d1"), ["p01"]);
    }

    #[test]
    fn a_saved_tick_stays_when_the_lists_cant_be_read_again() {
        let (mut m, now) = with_ticks(2, &[("d1", "Kitchen", vec!["p01".into()])]);
        m.toggle_tick("d1", "p02");
        m.save_due_ticks().unwrap();
        m.finish(Ok(Outcome::Refreshed(None)), now);
        assert_eq!(ticked_ids(&m, "d1"), ["p01", "p02"]);
        assert!(m.save_due_ticks().is_none());
    }

    #[test]
    fn a_displays_preview_has_the_pages_it_is_sent() {
        let shown = |m: &Model, now| -> Vec<String> {
            let pages = m.display_pages("d1", now).unwrap();
            pages.into_iter().map(|p| p.id).collect()
        };
        let (mut m, now) = with_ticks(12, &[("d1", "Kitchen", vec!["p12".into(), "p02".into()])]);
        assert_eq!(
            shown(&m, now),
            ["p02", "p12"],
            "in the shared order, past the tenth"
        );
        m.toggle_tick("d1", "p02");
        assert_eq!(shown(&m, now), ["p12"], "as it will be once it is saved");
        let (m, now) = with_ticks(11, &[("d1", "Kitchen", names(11))]);
        assert_eq!(shown(&m, now), names(10));
        assert!(m.display_pages("gone", now).is_none());
    }

    #[test]
    fn a_refresh_keeps_changes_for_pages_still_there_and_drops_the_rest() {
        let (mut m, now) = with_ticks(
            3,
            &[
                ("d1", "Kitchen", vec!["p01".into()]),
                ("d2", "Desk", vec!["p01".into()]),
            ],
        );
        m.toggle_tick("d1", "p02");
        m.toggle_tick("d1", "p03");
        m.toggle_tick("d2", "p02");
        // p03 is removed, and d2 is gone; a new page, p04, arrives ticked on d1.
        let mut r = refresh(vec![
            page("p01", Source::Manual),
            page("p02", Source::Manual),
            page("p04", Source::Manual),
        ]);
        r.displays.push(display("d1", "Kitchen"));
        r.ticks.insert("d1".into(), vec!["p01".into(), "p04".into()]);
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        assert_eq!(m.tick_changes.len(), 1);
        assert_eq!(m.tick_changes["d1"].len(), 1);
        assert_eq!(
            ticked_ids(&m, "d1"),
            ["p01", "p02", "p04"],
            "the new page follows the hub"
        );
        assert!(m.tick_view("d2").is_none());
    }

    #[test]
    fn a_display_with_no_ticks_answer_has_no_list() {
        let (mut m, _) = with_ticks(2, &[]);
        m.last.as_mut().unwrap().displays.push(display("d9", "Hall"));
        assert!(m.tick_view("d9").is_none());
        m.toggle_tick("d9", "p01");
        assert!(m.tick_changes.is_empty());
        assert!(m.save_due_ticks().is_none());
        // With no display saying what it shows, the Pages list doesn't claim "Not on any display".
        assert_eq!(m.on_displays_text("p01"), None);
    }

    #[test]
    fn each_page_says_which_displays_show_it() {
        let (m, now) = with_ticks(
            3,
            &[
                ("d1", "Kitchen", vec!["p01".into(), "p02".into()]),
                ("d2", "Desk", vec!["p01".into()]),
            ],
        );
        let rows = m.page_rows(now);
        assert_eq!(rows[0].on_displays.as_deref(), Some("On: Kitchen, Desk"));
        assert_eq!(rows[1].on_displays.as_deref(), Some("On: Kitchen"));
        assert_eq!(rows[2].on_displays.as_deref(), Some("Not on any display"));

        let (m, now) = with_ticks(1, &[]);
        assert_eq!(
            m.page_rows(now)[0].on_displays,
            None,
            "no displays, nothing to say"
        );
    }

    #[test]
    fn a_ticked_page_past_the_first_ten_is_not_on_the_display() {
        let (m, now) = with_ticks(11, &[("d1", "Kitchen", names(11))]);
        let rows = m.page_rows(now);
        assert_eq!(rows[9].on_displays.as_deref(), Some("On: Kitchen"));
        assert_eq!(rows[10].on_displays.as_deref(), Some("Not on any display"));
    }

    #[test]
    fn adding_a_page_says_which_displays_are_already_full() {
        let (mut m, now) = with_ticks(10, &[("d1", "Kitchen", names(10)), ("d2", "Desk", names(3))]);
        let mut r = refresh(names(11).iter().map(|n| page(n, Source::Manual)).collect());
        r.displays.push(display("d1", "Kitchen"));
        r.displays.push(display("d2", "Desk"));
        // The hub ticks the new page on every display.
        r.ticks.insert("d1".into(), names(11));
        let mut desk = names(3);
        desk.push("p11".into());
        r.ticks.insert("d2".into(), desk);
        m.busy = Some(Busy::Adding {
            done: "Added Page. Displays show it soon.".into(),
            setup: None,
            feed: Vec::new(),
        });
        m.finish(
            Ok(Outcome::Added {
                refresh: Some(r),
                failed: None,
            }),
            now,
        );
        let n = m.notice.as_ref().unwrap();
        assert_eq!(n.detail, "Not shown on Kitchen yet: it already shows 10 pages.");
    }

    #[test]
    fn adding_a_page_says_nothing_when_no_display_is_full() {
        let (mut m, now) = with_ticks(2, &[("d1", "Kitchen", names(2))]);
        let mut r = refresh(names(3).iter().map(|n| page(n, Source::Manual)).collect());
        r.displays.push(display("d1", "Kitchen"));
        r.ticks.insert("d1".into(), names(3));
        m.busy = Some(Busy::Adding {
            done: "Added Page.".into(),
            setup: None,
            feed: Vec::new(),
        });
        m.finish(
            Ok(Outcome::Added {
                refresh: Some(r),
                failed: None,
            }),
            now,
        );
        assert_eq!(m.notice.as_ref().unwrap().detail, "");
    }

    fn done_flags(m: &Model) -> Vec<bool> {
        m.guide_items()
            .expect("the checklist shows")
            .iter()
            .map(|i| i.done)
            .collect()
    }

    #[test]
    fn with_no_hub_the_first_run_guide_shows_and_there_is_no_checklist() {
        let m = Model::new(None, "PC");
        assert!(m.first_run() && m.guide_items().is_none());
        // A hub whose credential stopped working is not a first run: it just needs pairing again.
        let (mut m, _) = connected(vec![]);
        m.needs_pairing = true;
        assert!(!m.first_run() && m.guide_items().is_none());
    }

    #[test]
    fn the_checklist_ticks_itself_from_the_hubs_state() {
        // Nothing yet.
        let (m, _) = with_ticks(0, &[]);
        assert_eq!(done_flags(&m), [false, false, false]);
        assert_eq!(m.guide_next(), Some(0));
        // A page but no display.
        let (m, _) = with_ticks(2, &[]);
        assert_eq!(done_flags(&m), [false, true, false]);
        assert_eq!(m.guide_next(), Some(0));
        // A display that shows nothing.
        let (m, _) = with_ticks(2, &[("d1", "Desk", vec![])]);
        assert_eq!(done_flags(&m), [true, true, false]);
        assert_eq!(m.guide_next(), Some(2));
        // A display with no pages made yet can't be showing one.
        let (m, _) = with_ticks(0, &[("d1", "Desk", vec![])]);
        assert_eq!(done_flags(&m), [true, false, false]);
        assert_eq!(m.guide_next(), Some(1));
        // A display showing a page: all done.
        let (m, _) = with_ticks(2, &[("d1", "Desk", vec!["p01".into()])]);
        assert_eq!(done_flags(&m), [true, true, true]);
        assert_eq!(m.guide_next(), None);
        // A tick for a page that no longer exists doesn't count.
        let (m, _) = with_ticks(1, &[("d1", "Desk", vec!["gone".into()])]);
        assert_eq!(done_flags(&m), [true, true, false]);
    }

    #[test]
    fn the_checklist_waits_for_the_hub_and_never_shows_when_closed() {
        let hub = SavedHub::new(
            "192.168.1.20",
            8443,
            &[0xab; 32],
            "Desk PC",
            ts("2026-11-10T19:00:00Z"),
        );
        let m = Model::new(Some(hub), "Desk PC");
        assert!(m.guide_items().is_none(), "no answer from the hub yet");
        let (mut m, _) = with_ticks(1, &[]);
        assert!(m.guide_items().is_some());
        m.guide_dismissed = true;
        assert!(m.guide_items().is_none());
    }

    #[test]
    fn closing_the_checklist_saves_it_and_settings_brings_it_back() {
        let (mut m, now) = with_ticks(0, &[]);
        let Some(Op::SaveGuide { dismissed: true }) = m.dismiss_guide() else {
            panic!("saves the choice")
        };
        assert!(m.guide_dismissed && m.guide_items().is_none());
        m.finish(Ok(Outcome::GuideSaved), now);
        assert!(m.busy.is_none() && m.notice.is_none());
        m.section = Section::Settings;
        let Some(Op::SaveGuide { dismissed: false }) = m.show_guide_again() else {
            panic!("saves the choice")
        };
        assert!(!m.guide_dismissed && m.section == Section::Displays && m.guide_items().is_some());
    }

    #[test]
    fn closing_the_checklist_while_something_runs_applies_at_once_and_saves_afterwards() {
        let (mut m, now) = with_ticks(0, &[]);
        m.busy = Some(Busy::Refreshing);
        assert!(m.dismiss_guide().is_none(), "one operation at a time");
        assert!(
            m.guide_dismissed && m.guide_items().is_none(),
            "hidden straight away"
        );
        assert!(m.save_guide_if_pending().is_none(), "still busy");
        m.finish(Ok(Outcome::Refreshed(Some(refresh(vec![])))), now);
        let Some(Op::SaveGuide { dismissed: true }) = m.save_guide_if_pending() else {
            panic!("the choice is saved once the refresh is done")
        };
        m.finish(Ok(Outcome::GuideSaved), now);
        assert!(m.save_guide_if_pending().is_none(), "saved once");
        // Changing your mind while busy saves only the last choice.
        m.busy = Some(Busy::Refreshing);
        m.dismiss_guide();
        m.show_guide_again();
        m.busy = None;
        assert!(matches!(
            m.save_guide_if_pending(),
            Some(Op::SaveGuide { dismissed: false })
        ));
    }

    #[test]
    fn a_failed_save_of_the_choice_says_so() {
        let (mut m, now) = with_ticks(0, &[]);
        m.dismiss_guide();
        m.finish(Err(Failure::Settings("disk full".into())), now);
        assert!(m.notice.as_ref().is_some_and(|n| n.detail.contains("disk full")));
    }

    #[test]
    fn forgetting_the_hub_brings_the_whole_guide_back() {
        let (mut m, now) = with_ticks(0, &[]);
        m.guide_dismissed = true;
        m.finish(Ok(Outcome::Forgotten), now);
        assert!(m.first_run() && !m.guide_dismissed);
    }

    #[test]
    fn the_addresses_shown_are_this_projects_own() {
        let install = include_str!("../../../docs/install.md");
        assert!(install.contains(&format!("https://{RELEASES_ADDRESS})")));
        assert!(install.contains(&format!("https://{RELEASES_ADDRESS}/download/")));
        // The release's notes have the line filled in, which the guides can't.
        assert!(include_str!("../../../.github/release-notes.md").contains("{{PI_SHA256}}  {{PI_TARBALL}}"));
        let project = RELEASES_ADDRESS.strip_suffix("/releases").unwrap();
        let path = PI_GUIDE_ADDRESS.strip_prefix(project).unwrap();
        assert_eq!(path, "/blob/main/docs/deploy-raspberry-pi.md");
        let guide = include_str!("../../../docs/deploy-raspberry-pi.md");
        for shown in [
            ADDRESS_COMMAND,
            "hubd pair-admin --host",
            "ssh_host_ed25519_key.pub",
        ] {
            assert!(guide.contains(shown), "{shown}");
        }
    }

    #[test]
    fn the_install_command_is_the_one_in_the_pi_guide() {
        let docs = include_str!("../../../docs/deploy-raspberry-pi.md");
        assert!(docs.contains(INSTALL_COMMAND) && docs.contains(NEW_PAIRING_COMMAND));
        let m = Model::new(None, "PC");
        match option_env!("DISPLAY_HUB_PI_SHA256") {
            // A developer build, as every CI test run is: copy the folder over, then this command.
            None => {
                assert!(!m.install_downloads());
                assert_eq!(m.install_command(), INSTALL_COMMAND);
            }
            // Built with the release's variables: the line that fetches and checks the files.
            Some(sha256) => {
                assert!(m.install_downloads());
                let line = m.install_command();
                assert!(line.starts_with("d=$(mktemp -d) && ") && line.contains(sha256));
                assert!(line.ends_with(INSTALL_COMMAND));
            }
        }
    }
}

#[cfg(test)]
mod helper_tests {
    use super::*;

    #[test]
    fn a_helper_needs_a_service() {
        let mut m = Model::new(None, "PC");
        m.helper.claude = false;
        m.helper.chatgpt = false;
        assert!(m.create_helper().is_none());
        m.helper.chatgpt = true;
        let Some(Op::NewHelper(n)) = m.create_helper() else {
            panic!("helper")
        };
        assert_eq!(
            (n.label.as_str(), n.feeds),
            ("PC", vec!["chatgpt-plus".to_string()])
        );
    }
}

#[cfg(test)]
mod helper_string_tests {
    use super::*;
    use hub_core::api::HubIdentity;

    #[test]
    fn the_helper_string_names_this_hub_and_carries_the_invite() {
        let t = Timestamp::parse("2026-11-11T01:00:00Z").unwrap();
        let hub = SavedHub::new("raspberrypi.local", 8443, &[7; 32], "PC", t);
        let mut m = Model::new(Some(hub), "PC");
        let op = m.create_helper();
        assert!(matches!(op, Some(Op::NewHelper(_))));
        use base64::Engine;
        let secret = [9u8; 16];
        let invite = HelperInvite {
            secret: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret),
            expires_at: t.plus_seconds(600),
            identity: HubIdentity {
                certificate_pem: String::new(),
                spki_sha256: String::new(),
                server_name: String::new(),
            },
        };
        let refresh = Refresh {
            status: HubStatus {
                version: "0".into(),
                started_at: t,
                now: t,
                clock_synchronised: None,
                identity: invite.identity.clone(),
                hosts: vec![],
                port: 8443,
                pages: 0,
                displays: 0,
                admins: 1,
            },
            pages: vec![],
            displays: vec![],
            preview: Snapshot {
                protocol_version: 1,
                message_type: "dashboard.snapshot".into(),
                generated_at: t,
                refresh_after_seconds: 300,
                pages: vec![],
                firmware_update: None,
            },
            helpers: vec![],
            ticks: Default::default(),
            firmware: None,
            firmware_error: None,
            used: HashMap::new(),
        };
        m.finish(
            Ok(Outcome::HelperInvite {
                invite,
                refresh: Some(refresh),
            }),
            Instant::now(),
        );
        let s = m.helper.string.clone().expect("a string");
        // As shown: grouped with spaces, which the decoder ignores.
        let shown: String = s
            .as_bytes()
            .chunks(24)
            .map(|c| String::from_utf8_lossy(c).into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        let p = PairingString::decode(&shown).unwrap();
        assert_eq!(
            (p.host.as_str(), p.port, p.spki_sha256, p.secret),
            ("raspberrypi.local", 8443, [7; 32], secret)
        );
        assert!(
            m.notice.is_none(),
            "no message for a new string; the panel shows it"
        );
    }
}

#[cfg(test)]
mod own_helper_tests {
    //! Pages for a maker's own helper, and helper invites for any feed.

    use super::tests::{connected, refresh};
    use super::*;

    fn helper_page(id: &str, feed: &str, title: &str) -> PageView {
        PageView {
            id: id.into(),
            title: title.into(),
            kind: "text".into(),
            source: Source::Helper,
            feed: Some(feed.into()),
            stale_after_seconds: Source::Helper.stale_after_seconds(),
            content: None,
            template: None,
            settings: None,
            design: None,
        }
    }

    /// Opens the form and fills it in: a shape's kind, or a kind of the maker's own.
    fn fill(m: &mut Model, title: &str, kind: Result<&'static str, &str>, feed: &str) {
        m.open_helper_page();
        let f = m.add.helper_page.as_mut().expect("the form");
        f.title.set(title);
        match kind {
            Ok(shape) => f.choose_kind(Some(shape)),
            Err(custom) => {
                f.choose_kind(None);
                f.custom_kind.set(custom);
            }
        }
        f.feed.set(feed);
    }

    fn error_after_submit(m: &mut Model) -> String {
        assert!(m.submit_helper_page().is_none(), "nothing is sent");
        assert!(m.busy.is_none());
        assert!(m.notice.is_none(), "it belongs to the form");
        m.add
            .helper_page
            .as_ref()
            .unwrap()
            .error
            .clone()
            .expect("a message")
            .words
    }

    #[test]
    fn a_page_for_your_own_helper_is_added_with_its_feed_and_then_says_how_to_feed_it() {
        let (mut m, now) = connected(vec![]);
        fill(&mut m, "  Bus times ", Ok("list"), " bus-times ");
        let Some(Op::AddPages { pages }) = m.submit_helper_page() else {
            panic!("add")
        };
        let p = &pages[0];
        assert_eq!(
            (p.title.as_str(), p.kind.as_str(), p.source, p.feed.as_deref()),
            ("Bus times", "list", Source::Helper, Some("bus-times"))
        );
        assert!(p.template.is_none() && p.settings.is_none() && p.id.is_none());
        assert!(m.submit_helper_page().is_none(), "one operation at a time");
        m.finish(
            Ok(Outcome::Added {
                refresh: Some(refresh(vec![helper_page("bus-times", "bus-times", "Bus times")])),
                failed: None,
            }),
            now,
        );
        assert!(m.add.helper_page.is_none(), "the form closes");
        let n = m.notice.clone().unwrap();
        assert_eq!(n.tone, Tone::Done);
        assert_eq!(
            n.title,
            "Added Bus times. It stays empty until a helper sends to the feed bus-times."
        );
        let steps = m.add.feed.first().cloned().expect("how to feed it");
        assert_eq!(
            steps.pi_command,
            r#"sudo display-hub-helper add bus-times --run "$PWD/bus-times""#
        );
        assert_eq!(steps.send_command, "hub-send page bus-times --kind list --data -");
        assert!(steps.example.is_some());
        m.finish_setup();
        assert!(m.add.feed.is_empty(), "back to the list");
    }

    #[test]
    fn each_field_is_checked_by_the_hubs_rules_before_anything_is_sent() {
        let (mut m, _) = connected(vec![]);
        fill(&mut m, "", Ok("text"), "bus-times");
        assert!(error_after_submit(&mut m).contains("title"));
        fill(&mut m, &"w".repeat(MAX_TITLE_LEN + 1), Ok("text"), "bus-times");
        assert!(error_after_submit(&mut m).contains("at most 48 characters"));
        fill(&mut m, "\u{200b}", Ok("text"), "bus-times");
        assert!(error_after_submit(&mut m).contains("printable"));
        for bad in ["Bus-Times", "bus_times", "bus--times", "-bus", &"a".repeat(49)] {
            fill(&mut m, "Bus times", Ok("text"), bad);
            assert!(
                error_after_submit(&mut m).contains("lower-case letters and digits"),
                "{bad}"
            );
        }
        fill(&mut m, "Bus times", Ok("text"), "");
        assert!(error_after_submit(&mut m).contains("Name the feed"));
        // The message clears once someone types again.
        m.typing();
        assert!(m.add.helper_page.as_ref().unwrap().error.is_none());
        m.leave_form();
        assert!(m.add.helper_page.is_none());
    }

    #[test]
    fn a_kind_of_your_own_is_typed_in_and_checked() {
        let (mut m, _) = connected(vec![]);
        fill(&mut m, "Flights", Err(""), "nearby-flights");
        assert!(error_after_submit(&mut m).contains("Type the kind"));
        for bad in [
            "Flights",
            "nearby-flights",
            "nearby-flights/0",
            "nearby flights/1",
            "a/12345",
        ] {
            fill(&mut m, "Flights", Err(bad), "nearby-flights");
            assert!(error_after_submit(&mut m).contains("name, a slash"), "{bad}");
        }
        fill(&mut m, "Flights", Err(" nearby-flights/1 "), "nearby-flights");
        let Some(Op::AddPages { pages }) = m.submit_helper_page() else {
            panic!("add")
        };
        assert_eq!(pages[0].kind, "nearby-flights/1");
        // Choosing a shape again uses it, whatever is still in the box.
        let mut f = HelperPageForm::default();
        f.choose_kind(None);
        f.custom_kind.set("nearby-flights/1");
        f.choose_kind(Some("meter"));
        assert_eq!(f.kind(), "meter");
        let steps = FeedSteps::new("nearby-flights", "nearby-flights/1");
        assert_eq!(steps.example, None, "only the four shapes have an example");
        assert_eq!(
            steps.send_command,
            "hub-send page nearby-flights --kind nearby-flights/1 --data -"
        );
    }

    #[test]
    fn a_full_hub_refuses_a_page_for_your_own_helper() {
        let (mut full, _) = connected(
            (0..HUB_PAGE_LIMIT)
                .map(|i| helper_page(&format!("p{i}"), "x", &format!("P{i}")))
                .collect(),
        );
        full.open_helper_page();
        assert!(full.add.helper_page.is_none());
        assert!(full.notice.as_ref().unwrap().title.contains("at most 50"));

        // Filled while the hub had room, then the hub filled up from another PC.
        let (mut m, now) = connected(vec![]);
        fill(&mut m, "Bus times", Ok("text"), "bus-times");
        let pages = (0..HUB_PAGE_LIMIT)
            .map(|i| helper_page(&format!("p{i}"), "x", &format!("P{i}")))
            .collect();
        m.finish(Ok(Outcome::Refreshed(Some(refresh(pages)))), now);
        assert!(m.submit_helper_page().is_none());
        assert!(m.notice.as_ref().unwrap().title.contains("at most 50"));
    }

    #[test]
    fn a_taken_title_gets_a_number_and_a_long_feed_gets_a_shorter_name_on_the_pi() {
        let (mut m, _) = connected(vec![helper_page("bus", "bus", "Bus times")]);
        fill(&mut m, "Bus times", Ok("text"), "the-number-eleven-bus-to-town");
        let Some(Op::AddPages { pages }) = m.submit_helper_page() else {
            panic!("add")
        };
        assert_eq!(pages[0].title, "Bus times 2");
        let steps = FeedSteps::new("the-number-eleven-bus-to-town", "text");
        assert!(steps.pi_name.starts_with("the-number-") && steps.pi_name.len() <= PI_HELPER_NAME_LEN);
        assert!(steps.pi_command.contains(" --feed the-number-eleven-bus-to-town"));
        assert_eq!(FeedSteps::new("short-feed", "text").pi_name, "short-feed");
    }

    #[test]
    fn long_feeds_sharing_a_start_get_different_valid_pi_names() {
        let a = FeedSteps::new("garden-weather-station-north", "text").pi_name;
        let b = FeedSteps::new("garden-weather-station-south", "text").pi_name;
        assert_ne!(a, b);
        assert_eq!(
            a,
            FeedSteps::new("garden-weather-station-north", "text").pi_name,
            "stable"
        );
        for name in [
            a,
            b,
            FeedSteps::new("abcdefghijklmnopqrs-tuv-wxyz", "text").pi_name,
        ] {
            assert!(name.len() <= PI_HELPER_NAME_LEN, "{name}");
            assert!(valid_feed(&name), "{name}");
        }
    }

    #[test]
    fn only_what_is_on_the_clipboard_says_copied() {
        let (mut m, _) = connected(vec![]);
        m.section = Section::Hub;
        let copied = |m: &Model| {
            let ids = ["helper-copy", "usage-login", "publisher-copy", "setup-copy"];
            ids.into_iter().filter(|id| m.was_copied(id)).collect::<Vec<_>>()
        };
        m.open_helper();
        m.helper.string = Some(Zeroizing::new("dh1.x".into()));
        m.note_copied(Some("helper-copy"));
        assert_eq!(copied(&m), ["helper-copy"]);
        // The command beside it: the string isn't on the clipboard any more.
        m.note_copied(Some("usage-login"));
        assert_eq!(copied(&m), ["usage-login"]);
        // Something without a button of its own, such as the diagnostics.
        m.note_copied(None);
        assert!(copied(&m).is_empty());

        // It goes with its dialog, whichever that is, and with a string made again.
        m.note_copied(Some("helper-copy"));
        m.escape();
        assert!(!m.helper.open && copied(&m).is_empty());
        m.open_publisher();
        m.section = Section::Settings;
        m.note_copied(Some("publisher-copy"));
        m.fw.publisher_label.set("Kea");
        assert!(m.create_publisher().is_some());
        assert!(copied(&m).is_empty());
        m.busy = None;
        m.note_copied(Some("publisher-copy"));
        m.escape();
        assert!(!m.fw.publisher_open && copied(&m).is_empty());
        m.section = Section::Pages;
        m.add.open = true;
        m.note_copied(Some("setup-copy"));
        m.escape();
        assert!(!m.add.open && copied(&m).is_empty());
        m.forget();
        m.note_copied(Some("setup-copy"));
        m.escape();
        assert!(m.confirm.is_none() && copied(&m).is_empty());
    }

    #[test]
    fn the_connect_a_helper_dialog_starts_afresh_and_takes_its_string_and_problem_with_it() {
        let (mut m, _) = connected(vec![helper_page("garden", "garden-weather", "Garden")]);
        m.section = Section::Settings;
        m.open_helper();
        assert!(m.helper.open && m.section == Section::Hub);
        assert!(m.helper.claude && m.helper.chatgpt);
        (m.helper.claude, m.helper.chatgpt) = (false, false);
        assert!(m.create_helper().is_none());
        assert!(m.notice.is_some());
        m.escape();
        assert!(
            !m.helper.open && m.notice.is_none(),
            "the form's problem goes with it"
        );
        m.open_helper();
        m.helper.string = Some(Zeroizing::new("dh1.x".into()));
        m.busy = Some(Busy::Saving { done: String::new() });
        m.escape();
        assert!(m.helper.open, "not while something it started is running");
        m.busy = None;
        m.escape();
        assert!(m.helper.string.is_none(), "shown once");
        // Not the form's: the hub still can't be reached once it has closed.
        m.open_helper();
        m.create_helper();
        m.finish(Err(Failure::Client(ClientError::Timeout)), Instant::now());
        m.escape();
        assert_eq!(m.notice.as_ref().unwrap().next, Next::Retry);
    }

    #[test]
    fn a_helper_says_which_pages_it_fills_and_which_feeds_none_take() {
        let (mut m, _) = connected(vec![
            helper_page("usage", "claude-max", "Claude usage"),
            helper_page("a", "garden-weather", "Garden"),
            helper_page("b", "garden-weather", "Shed"),
        ]);
        let helper = |id: &str, revoked: bool, feeds: &[&str]| HelperView {
            id: id.into(),
            label: "Study PC".into(),
            created_at: super::tests::ts("2026-11-10T19:00:00Z"),
            revoked,
            feeds: feeds.iter().map(|f| f.to_string()).collect(),
        };
        m.last.as_mut().unwrap().helpers = vec![
            helper("1", false, &["claude-max", "garden-weather"]),
            helper("2", true, &["chatgpt-plus", "bins"]),
        ];
        let rows = m.helper_rows();
        assert_eq!(rows[0].fills, ["Claude usage", "Garden", "Shed"]);
        assert!(rows[0].unused.is_empty() && !rows[0].removed);
        assert!(rows[1].fills.is_empty() && rows[1].removed);
        assert_eq!(rows[1].unused[1], "bins", "by its name");
        assert_ne!(rows[1].unused[0], "chatgpt-plus", "a service by its title");
    }

    #[test]
    fn a_usage_feed_invite_sets_its_box_and_an_unlisted_tick_is_kept() {
        let (mut m, _) = connected(vec![helper_page("garden", "garden-weather", "Garden")]);
        m.invite_for_feed("claude-max");
        assert!(m.helper.claude && !m.helper.chatgpt && m.helper.feeds.is_empty());
        let Some(Op::NewHelper(n)) = m.create_helper() else {
            panic!("helper")
        };
        assert_eq!(n.feeds, ["claude-max"]);
        m.busy = None;

        // The page isn't listed yet (the refresh failed), but its feed is still sent and shown.
        m.invite_for_feed("new-feed");
        let choices = m.helper_feed_choices();
        assert!(choices
            .iter()
            .any(|c| c.feed == "new-feed" && c.ticked && c.pages.is_empty()));
        let Some(Op::NewHelper(n)) = m.create_helper() else {
            panic!("helper")
        };
        assert_eq!(n.feeds, ["new-feed"]);
        m.busy = None;
        m.toggle_helper_feed("new-feed");
        assert!(m.helper_feed_choices().iter().all(|c| c.feed != "new-feed"));
    }

    #[test]
    fn a_tick_for_a_page_that_has_gone_is_dropped_at_the_next_refresh() {
        let (mut m, _) = connected(vec![helper_page("garden", "garden-weather", "Garden")]);
        m.toggle_helper_feed("garden-weather");
        m.helper.feeds.push("gone".into());
        let r = m.last.clone().expect("a refresh");
        assert!(!m.take_refresh(r, Instant::now()), "the lists were readable");
        assert_eq!(m.helper.feeds, ["garden-weather"]);
    }

    #[test]
    fn a_new_helper_string_starts_with_the_forms_problem_gone() {
        let (mut m, _) = connected(vec![]);
        (m.helper.claude, m.helper.chatgpt) = (false, false);
        assert!(m.create_helper().is_none());
        assert_eq!(
            m.notice.as_ref().unwrap().title,
            "Choose what the helper sends to"
        );
        m.helper.claude = true;
        // Refused while something else runs, it is still there.
        m.busy = Some(Busy::Refreshing);
        assert!(m.create_helper().is_none() && m.notice.is_some());
        m.busy = None;
        assert!(m.create_helper().is_some() && m.notice.is_none());
        // What is said meanwhile stays once the string arrives.
        m.notice = Some(Guidance::done("Something else", ""));
        m.finish(
            Ok(Outcome::HelperInvite {
                invite: HelperInvite {
                    secret: "CQkJCQkJCQkJCQkJCQkJCQ".into(),
                    expires_at: Timestamp::parse("2026-11-10T20:10:00Z").unwrap(),
                    identity: hub_core::api::HubIdentity {
                        certificate_pem: String::new(),
                        spki_sha256: String::new(),
                        server_name: String::new(),
                    },
                },
                refresh: None,
            }),
            Instant::now(),
        );
        assert!(m.helper.string.is_some() && m.notice.is_some());
    }

    #[test]
    fn an_over_long_paste_in_other_feeds_is_refused_not_cut() {
        let (mut m, _) = connected(vec![]);
        m.helper.claude = false;
        m.helper.chatgpt = false;
        let legal: Vec<String> = (0..HUB_PAGE_LIMIT)
            .map(|i| format!("{:0>48}", format!("f{i}")))
            .collect();
        m.helper.other.insert(&legal.join(" "));
        assert_eq!(
            m.helper.other.text,
            legal.join(" "),
            "the largest legal list fits whole"
        );
        m.helper.other.set("");
        m.helper.other.insert(&"a".repeat(HELPER_OTHER_MAX + 50));
        assert!(m.create_helper().is_none());
        let wrong = m.form_error().unwrap();
        assert!(wrong.words.contains("too long") && wrong.at == Some(FieldId::HelperOther));
    }

    #[test]
    fn escape_acts_only_on_what_the_section_shows() {
        let (mut m, _) = connected(vec![helper_page("bus", "bus", "Bus times")]);
        m.add.feed = vec![FeedSteps::new("bus", "text")];
        m.invite_for_feed("bus");
        assert!(m.helper.open && m.section == Section::Hub);
        m.escape();
        assert!(!m.helper.open, "Connect a helper closes first");
        m.notice = Some(Guidance::done("Hi", "there"));
        m.escape();
        assert!(
            m.notice.is_none() && !m.add.feed.is_empty(),
            "notice goes; the add flow stays"
        );
        m.section = Section::Pages;
        m.add.open = true;
        m.begin_edit("bus", Instant::now());
        m.edit.as_mut().unwrap().title.set("Buses");
        m.escape();
        assert!(
            m.add.feed.is_empty() && !m.add.open,
            "on Pages it closes the add flow"
        );
        m.escape();
        assert_eq!(
            m.edit.as_ref().unwrap().title.text,
            "Buses",
            "never what was typed in the editor"
        );
        m.section = Section::Displays;
        m.enrol.open = true;
        m.escape();
        assert!(!m.enrol.open);
        m.rename = Some(Rename {
            id: "d".into(),
            name: Field::default(),
        });
        m.escape();
        assert!(m.rename.is_none());
    }

    #[test]
    fn the_examples_pass_the_hubs_own_checks() {
        use hub_protocol::shapes::{KIND_LAYOUT, SHAPES};
        // A layout page's figures depend on its design, so there is no one example.
        assert_eq!(example_data(KIND_LAYOUT), None);
        for kind in SHAPES.into_iter().filter(|k| *k != KIND_LAYOUT) {
            let data: serde_json::Value = serde_json::from_str(example_data(kind).unwrap()).unwrap();
            let page = hub_protocol::Page {
                id: "p".into(),
                title: "P".into(),
                kind: kind.into(),
                data_quality: DataQuality::ProviderReported,
                updated_at: Some(tests::ts("2026-11-10T20:00:00Z")),
                stale_after_seconds: 3600,
                note: None,
                data: Some(data),
            };
            assert!(page.check().is_ok(), "{kind}: {:?}", page.check());
        }
    }

    #[test]
    fn an_invite_can_name_the_hubs_helper_feeds_and_typed_ones() {
        let mut usage = helper_page("claude-max", "claude-max", "Claude Max");
        usage.kind = "meter".into();
        let mut typed_in = helper_page("note", "notes", "Note");
        typed_in.source = Source::Manual;
        let (mut m, _) = connected(vec![
            usage,
            helper_page("bus-times", "bus-times", "Bus times"),
            typed_in,
            helper_page("bus-times-2", "bus-times", "Bus times later"),
            helper_page("garden", "garden-weather", "Garden"),
        ]);
        let choices = m.helper_feed_choices();
        assert_eq!(
            choices.iter().map(|c| c.feed.as_str()).collect::<Vec<_>>(),
            ["bus-times", "garden-weather"],
            "helper pages' feeds, once each, without the usage feeds or a typed-in page's"
        );
        assert_eq!(choices[0].pages, ["Bus times", "Bus times later"]);
        assert!(choices.iter().all(|c| !c.ticked));

        // The usage boxes still work as before.
        m.helper.claude = false;
        let Some(Op::NewHelper(n)) = m.create_helper() else {
            panic!("helper")
        };
        assert_eq!(n.feeds, ["chatgpt-plus"]);
        assert_eq!(m.invite_programs(), (true, false));
        m.busy = None;

        m.helper.chatgpt = false;
        m.toggle_helper_feed("garden-weather");
        m.toggle_helper_feed("bus-times");
        m.toggle_helper_feed("bus-times");
        assert!(m.helper_feed_choices()[1].ticked);
        m.helper.other.set(" sauna-temp, garden-weather  bins ");
        let Some(Op::NewHelper(n)) = m.create_helper() else {
            panic!("helper")
        };
        assert_eq!(n.feeds, ["garden-weather", "sauna-temp", "bins"], "each once");
        assert_eq!(m.invite_programs(), (false, true));
        m.busy = None;

        m.helper.claude = true;
        let Some(Op::NewHelper(n)) = m.create_helper() else {
            panic!("helper")
        };
        assert_eq!(n.feeds[0], "claude-max");
        assert_eq!(m.invite_programs(), (true, true));
        m.busy = None;
    }

    #[test]
    fn a_bad_or_missing_feed_is_refused_before_anything_is_sent() {
        let (mut m, _) = connected(vec![helper_page("garden", "garden-weather", "Garden")]);
        m.helper.claude = false;
        m.helper.chatgpt = false;
        assert!(m.create_helper().is_none());
        assert!(m
            .notice
            .as_ref()
            .unwrap()
            .title
            .contains("Choose what the helper sends to"));
        m.helper.other.set("Sauna_Temp");
        assert!(m.create_helper().is_none());
        let wrong = m.form_error().unwrap();
        assert!(
            wrong.words.contains("Sauna_Temp") && wrong.words.contains("lower-case"),
            "{wrong:?}"
        );
        assert_eq!(wrong.at, Some(FieldId::HelperOther));
        assert!(m.notice.is_none(), "the earlier problem gives way to it");
        assert!(m.busy.is_none());
        let many: Vec<String> = (0..=HUB_PAGE_LIMIT).map(|i| format!("f{i}")).collect();
        m.helper.other.set(&many.join(" "));
        assert!(m.create_helper().is_none());
        assert!(m.notice.as_ref().unwrap().title.contains("at most 50 feeds"));

        // A tick for a page that has since gone is dropped at the next refresh, not sent.
        m.helper.other.clear();
        m.toggle_helper_feed("garden-weather");
        let now = Instant::now();
        m.finish(Ok(Outcome::Refreshed(Some(refresh(vec![])))), now);
        assert!(m.helper.feeds.is_empty());
        assert!(m.create_helper().is_none());
        assert!(m
            .notice
            .as_ref()
            .unwrap()
            .title
            .contains("Choose what the helper sends to"));
    }

    #[test]
    fn inviting_from_the_new_page_readies_the_form_for_just_its_feed() {
        let (mut m, _) = connected(vec![helper_page("bus-times", "bus-times", "Bus times")]);
        m.helper.other.set("old");
        m.invite_for_feed("bus-times");
        assert_eq!(m.section, Section::Hub);
        assert!(m.helper.open);
        assert!(!m.helper.claude && !m.helper.chatgpt && m.helper.other.text.is_empty());
        assert!(m.helper_feed_choices()[0].ticked);
        let Some(Op::NewHelper(n)) = m.create_helper() else {
            panic!("helper")
        };
        assert_eq!(n.feeds, ["bus-times"]);
    }
}
