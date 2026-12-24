//! Copying the official firmware that came with the app to the hub without being asked. It happens once
//! for each version, and never puts back one that was taken off. To make room it may replace an older
//! official package that no display is being offered, and nothing else: the rest is left to the button in
//! Settings, Advanced. Copying a package installs nothing on any display.
// Later: what has been copied belongs on the hub, for every computer to go by. Each PC keeps its own record,
// so a second one may put back a package removed from the first. Nor can this app know of a package that was
// removed before the first version of it that keeps a record ran here: it copies that one once.

use std::cmp::Ordering;
use std::time::Instant;

use hub_client::ClientError;
use hub_core::api::{EvictedPackage, FirmwarePackageView};

use super::{Busy, Confirm, EnrolStage, Failure, Model, Op};
use crate::firmware::{self, SignerKind};
use crate::guidance::{self, Doing, Guidance};
use crate::settings::OfficialCopied;

/// How many packages the hub keeps for each device type. An upload past that removes the lowest version
/// that isn't on offer (`plan_room` in hubd).
pub const SHELF_KEEPS: usize = 3;
/// How often the app tries by itself in one run: once, and once more if that fails.
const TRIES: u8 = 2;

/// What the app remembers about copying its official firmware.
#[derive(Default)]
pub struct Official {
    /// The packages that have been on each hub, by the hub's key: the app copies none of these by itself.
    copied: OfficialCopied,
    /// One was added to those, and isn't saved on this PC yet.
    unsaved: bool,
    /// The last thing the hub was asked worked, and the firmware lists were read since.
    shelf_read: bool,
    failures: u8,
    /// Why the last try failed.
    trouble: Option<Guidance>,
    /// What the hub held as the app's own copy set off, to see what went to make room.
    before: Vec<FirmwarePackageView>,
    /// Said once nothing else needs the notice's place.
    to_say: Option<Guidance>,
}

/// Where the official firmware that came with the app stands with the hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OfficialState {
    /// There is none, the hub keeps no firmware, or it has this version or a newer one.
    Settled,
    /// It has been on this hub and isn't now, so only a person puts it back.
    CopiedBefore,
    /// Making room for it isn't the app's to decide: see [`OfficialRoom`].
    NoRoom,
    /// Trying failed too often in this run.
    GaveUp,
    /// The app is copying it now.
    Copying,
    /// The app copies it once nothing else is going on.
    Waiting,
    /// The app may copy it now.
    Now,
}

/// What copying the official firmware does to the packages on the hub, by the hub's own rule and what it
/// last listed. The packages are named as in a sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OfficialRoom {
    Free,
    /// The hub removes this older official one, which no display is being offered: the app may do that.
    Replaces(String),
    /// The hub removes this one, which only a person may decide on.
    PushesOut(String),
    /// The hub refuses it, as everything it could remove is on offer.
    AllOnOffer,
}

impl Model {
    /// Starts with what `manager.json` says has been copied before.
    pub fn with_official_copied(mut self, copied: OfficialCopied) -> Self {
        self.fw.official.copied = copied;
        self
    }

    pub(super) fn official_copies(&mut self) -> OfficialCopied {
        std::mem::take(&mut self.fw.official.copied)
    }

    /// The one place that decides whether the app may copy its official firmware to the hub by itself, and
    /// if not, why.
    pub fn official_state(&self) -> OfficialState {
        let o = &self.fw.official;
        if self.bundled().is_none() || self.shelf().is_none() || !self.connected() {
            return OfficialState::Settled;
        }
        if self.bundled_on_hub() {
            return OfficialState::Settled;
        }
        if self.official_copied_before() {
            return OfficialState::CopiedBefore;
        }
        if self.busy == Some(Busy::CopyingOfficial) {
            return OfficialState::Copying;
        }
        if matches!(
            self.official_room(),
            OfficialRoom::PushesOut(_) | OfficialRoom::AllOnOffer
        ) {
            return OfficialState::NoRoom;
        }
        if o.failures >= TRIES {
            return OfficialState::GaveUp;
        }
        if o.shelf_read && self.online == Some(true) && self.busy.is_none() && self.nothing_open() {
            OfficialState::Now
        } else {
            OfficialState::Waiting
        }
    }

    /// Whether this hub has had the package that came with the app, now or before.
    pub(super) fn official_copied_before(&self) -> bool {
        let (Some(b), Some(hub)) = (self.bundled(), &self.hub) else {
            return false;
        };
        let had = self.fw.official.copied.get(&hub.spki_sha256);
        had.is_some_and(|ids| ids.contains(&b.package_id()))
    }

    /// The one place that works out what copying it would remove, and whether the app may do that unasked.
    pub fn official_room(&self) -> OfficialRoom {
        let Some(b) = self.bundled() else {
            return OfficialRoom::Free;
        };
        let device_type = &b.loaded.checked.manifest.device_type;
        let packages = self.firmware_packages();
        let same: Vec<_> = packages
            .iter()
            .filter(|p| &p.device_type == device_type)
            .collect();
        // The hub mends a copy it can't read in its place.
        if same.len() < SHELF_KEEPS || same.iter().any(|p| p.package_id == b.package_id()) {
            return OfficialRoom::Free;
        }
        let lowest = same
            .into_iter()
            .filter(|p| p.offered_to.is_empty())
            .min_by(|a, b| {
                firmware::order_versions(&a.firmware_version, &b.firmware_version)
                    .then(a.uploaded_at.cmp(&b.uploaded_at))
            });
        let Some(p) = lowest else {
            return OfficialRoom::AllOnOffer;
        };
        let official = self.signer(&p.signer_key_id).kind == SignerKind::Official;
        let older = firmware::compare_versions(&p.firmware_version, b.version()) == Some(Ordering::Less);
        if official && older {
            OfficialRoom::Replaces(self.named(p))
        } else {
            OfficialRoom::PushesOut(self.named(p))
        }
    }

    /// The packages there as the app's own copy set off that aren't there now, named as in a sentence.
    fn gone_since(&self) -> Vec<String> {
        let now = self.firmware_packages();
        let before = self.fw.official.before.iter();
        before
            .filter(|b| !now.iter().any(|p| p.package_id == b.package_id))
            .map(|b| self.named(b))
            .collect()
    }

    /// A package as a sentence about the official firmware names it.
    fn named(&self, p: &FirmwarePackageView) -> String {
        let signer = self.signer(&p.signer_key_id);
        let title = firmware::title_in_sentence(&signer, &p.device_type, &p.firmware_version);
        match signer.kind {
            SignerKind::Official => title,
            // Its maker picks the device type, which can look like the project's own.
            _ => format!("{title} (signed by {})", guidance::signer_words(&signer)),
        }
    }

    /// The same for one the hub has just removed, from the shelf as the app last saw it.
    pub(super) fn named_gone(&self, gone: &EvictedPackage) -> String {
        let shelf = self.firmware_packages();
        match shelf.iter().find(|p| p.package_id == gone.package_id) {
            Some(p) => self.named(p),
            None => firmware::package_title(&gone.device_type, &gone.firmware_version),
        }
    }

    /// Nothing is being set up, asked or filled in, so nothing the app does by itself gets in its way.
    fn nothing_open(&self) -> bool {
        self.setup_step().is_none()
            && self.confirm.is_none()
            && !self.form_in_dialog()
            && self.fw.label_edit.is_none()
            && self.changed_pages().is_empty()
            && self.pending_firmware.is_none()
            && !matches!(self.enrol.stage, EnrolStage::Installing { .. })
    }

    /// Why the last try to copy it failed.
    pub fn official_trouble(&self) -> Option<&Guidance> {
        self.fw.official.trouble.as_ref()
    }

    /// Copies the official firmware to the hub, if it is time to. Call it after every answer, last of all.
    pub fn copy_official_due(&mut self) -> Option<Op> {
        if self.official_state() != OfficialState::Now {
            return None;
        }
        let loaded = Box::new(self.bundled()?.loaded.clone());
        self.fw.official.before = self.firmware_packages().to_vec();
        self.start(Busy::CopyingOfficial, Op::UploadLoaded { loaded })
    }

    /// Saves that this hub has had it, once nothing else is running.
    pub fn save_official_due(&mut self) -> Option<Op> {
        if self.busy.is_some() || !self.fw.official.unsaved {
            return None;
        }
        let (package, hub) = (
            self.bundled()?.package_id(),
            self.hub.as_ref()?.spki_sha256.clone(),
        );
        self.fw.official.unsaved = false;
        self.start(Busy::SavingOfficial, Op::SaveOfficial { hub, package })
    }

    /// The button that copies it: asks first if the hub would remove something to make room.
    pub fn ask_copy_official(&mut self) -> Option<Op> {
        match self.official_room() {
            OfficialRoom::Free => self.upload_bundled(),
            OfficialRoom::Replaces(gone) | OfficialRoom::PushesOut(gone) => {
                let version = self.bundled()?.version().to_string();
                self.confirm = Some(Confirm::CopyOfficial { version, gone });
                None
            }
            // The hub would refuse it, and the words beside the button say why.
            OfficialRoom::AllOnOffer => None,
        }
    }

    /// The person is adding it: what the app's own tries came to is over.
    pub(super) fn adding_official(&mut self) {
        self.fw.official.trouble = None;
    }

    /// The firmware lists have just been read, or else what the app has of them may be out of date.
    pub(super) fn shelf_seen(&mut self, read: bool) {
        self.fw.official.shelf_read = read;
        if read && self.bundled_on_hub() {
            self.note_official();
            // A try whose answer was lost had worked, or someone else added it.
            if self.fw.official.trouble.take().is_some() {
                let gone = self.gone_since();
                self.fw.official.to_say = self
                    .bundled()
                    .map(|b| guidance::official_there(b.version(), &gone));
            }
        }
    }

    /// Remembers that this hub has the package that came with the app, or newer official firmware.
    fn note_official(&mut self) {
        if self.official_copied_before() {
            return;
        }
        let (Some(b), Some(hub)) = (self.bundled(), &self.hub) else {
            return;
        };
        let (key, id) = (hub.spki_sha256.clone(), b.package_id());
        let o = &mut self.fw.official;
        o.copied.entry(key).or_default().insert(id);
        o.unsaved = true;
    }

    /// The app's own copy is on the hub: `new` when that is what put it there.
    pub(super) fn official_copied(&mut self, p: &FirmwarePackageView, new: bool) {
        self.note_official();
        self.fw.official.trouble = None;
        if new {
            // What the hub says it removed, which needn't be what the app expected. Its shelf says it too, but
            // not whether that was to make room.
            let removed = p.evicted.as_ref().map(|gone| {
                let before = &self.fw.official.before;
                match before.iter().find(|b| b.package_id == gone.package_id) {
                    Some(b) => self.named(b),
                    None => firmware::package_title(&gone.device_type, &gone.firmware_version),
                }
            });
            let said = match removed {
                Some(removed) => guidance::official_copied(&p.firmware_version, &removed),
                None => guidance::official_added(&p.firmware_version, &self.gone_since()),
            };
            self.fw.official.to_say = Some(said);
        }
    }

    /// The app's own copy failed. Nobody asked for it, so that is said only beside its button. A hub that
    /// couldn't be reached counts as away until the next check, straight away, says how it is.
    pub(super) fn official_not_copied(&mut self, f: &Failure, now: Instant) {
        let o = &mut self.fw.official;
        o.failures += 1;
        if let Failure::Client(e) = f {
            self.note_unreachable(e, now);
        }
        self.refreshed_at = None;
        self.fw.official.trouble = Some(match f {
            // Whether the hub can be reached is the top bar's to say, and it may well answer again by now.
            Failure::Client(ClientError::Unreachable(_) | ClientError::Timeout) => guidance::copy_cut_short(),
            Failure::Client(e) => guidance::from_client(e, Doing::Uploading, &self.address()),
            Failure::Store(d) => guidance::from_store(d, Doing::Uploading),
            other => guidance::not_copied(words_of(other)),
        });
    }

    pub(super) fn official_not_saved(&mut self, f: &Failure) {
        self.fw.official.to_say = Some(guidance::official_not_saved(words_of(f)));
    }

    /// Another hub is taking the place of this one: what is left to say or do was about this one.
    pub(super) fn leave_official(&mut self) {
        let copied = self.official_copies();
        self.fw.official = Official {
            copied,
            ..Official::default()
        };
    }

    /// Says what the app has done by itself, once nothing needs the notice's place. That it hasn't, for want of
    /// room, is said only beside the button: nobody asked for it, and it would come back at every start.
    pub(super) fn tell_official(&mut self) {
        if self.notice.is_none() && self.nothing_open() {
            self.notice = self.fw.official.to_say.take();
        }
    }
}

/// A failure on this PC in its own words, if it has any.
fn words_of(f: &Failure) -> &str {
    match f {
        Failure::Settings(d) | Failure::File(d) | Failure::ReadFile(d) => d,
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use hub_core::model::Source;

    use super::super::tests::{connected, page};
    use super::super::updates::tests::{package, with_firmware};
    use super::*;
    use crate::firmware::tests::usb_package;
    use crate::firmware::{Bundled, OFFICIAL_BOARD, OFFICIAL_KEYS};
    use crate::model::{Outcome, Refresh};

    /// A hub holding these packages, and the app with its own 1.0.0, before any refresh since.
    fn app(packages: Vec<FirmwarePackageView>) -> (Model, Refresh) {
        let (m, _) = with_firmware();
        let mut m = m.with_bundled(Some(Bundled {
            loaded: usb_package("esp32s3", false).0,
            board: OFFICIAL_BOARD,
        }));
        let mut hub = m.last.clone().unwrap();
        hub.firmware.as_mut().unwrap().packages = packages;
        m.last = Some(hub.clone());
        m.fw.official.shelf_read = false;
        (m, hub)
    }

    /// The package that came with the app, as the hub lists it.
    fn official(m: &Model) -> FirmwarePackageView {
        let mut p = package("0", "1.0.0", "k");
        p.package_id = m.bundled().unwrap().package_id();
        p
    }

    fn see(m: &mut Model, hub: &Refresh) {
        assert!(m.refresh().is_some());
        m.finish(Ok(Outcome::Refreshed(Some(hub.clone()))), Instant::now());
    }

    fn holding(hub: &Refresh, p: FirmwarePackageView) -> Refresh {
        let mut hub = hub.clone();
        hub.firmware.as_mut().unwrap().packages.push(p);
        hub
    }

    fn copied(m: &mut Model, hub: &Refresh, evicted: Option<EvictedPackage>) {
        let mut p = official(m);
        p.evicted = evicted;
        let refresh = Some(holding(hub, official(m)));
        let package = Box::new(p);
        let new = true;
        m.finish(
            Ok(Outcome::Uploaded {
                package,
                new,
                refresh,
            }),
            Instant::now(),
        );
    }

    fn timed_out(m: &mut Model) {
        m.finish(Err(Failure::Client(ClientError::Timeout)), Instant::now());
    }

    #[test]
    fn the_official_firmware_is_copied_once_and_the_owner_told() {
        let (mut m, hub) = app(vec![package("a", "1.1.0", "k")]);
        assert_eq!(m.official_state(), OfficialState::Waiting);
        see(&mut m, &hub);
        assert_eq!(m.official_state(), OfficialState::Now);
        let sent = m.bundled().unwrap().loaded.bytes.clone();
        match m.copy_official_due() {
            Some(Op::UploadLoaded { loaded }) => assert_eq!(loaded.bytes, sent),
            other => panic!("{other:?}"),
        }
        assert!(m.copy_official_due().is_none(), "one at a time");
        assert_eq!(m.official_state(), OfficialState::Copying);
        let hint = guidance::official_hint(&m.official_state(), &m.official_room()).unwrap();
        assert!(hint.contains("is copying it to the hub now"), "{hint}");
        copied(&mut m, &hub, None);
        let n = m.notice.clone().unwrap();
        assert_eq!(n.title, "Copied official Display firmware 1.0.0 to the hub");
        assert!(n.detail.contains("installs nothing"), "{n:?}");
        assert_eq!(m.official_state(), OfficialState::Settled);
        // It is remembered for this hub.
        let id = m.bundled().unwrap().package_id();
        match m.save_official_due() {
            Some(Op::SaveOfficial { hub, package }) => {
                assert_eq!((hub, package), ("ab".repeat(32), id))
            }
            other => panic!("{other:?}"),
        }
        m.finish(Ok(Outcome::OfficialSaved), Instant::now());
        assert!(m.save_official_due().is_none() && m.copy_official_due().is_none());
        assert!(m.notice.is_some(), "saving says nothing");
    }

    #[test]
    fn one_the_owner_removed_is_not_put_back_even_after_a_restart() {
        // Put there by an older app, by hand, or from another computer: seeing it is enough.
        let (mut m, hub) = app(vec![]);
        let with = holding(&hub, official(&m));
        see(&mut m, &with);
        assert!(m.notice.is_none(), "this app copied nothing");
        let Some(Op::SaveOfficial { hub: key, package }) = m.save_official_due() else {
            panic!("it is remembered")
        };
        m.finish(Ok(Outcome::OfficialSaved), Instant::now());
        see(&mut m, &hub);
        assert_eq!(m.official_state(), OfficialState::CopiedBefore);
        assert!(m.copy_official_due().is_none());

        let (again, hub) = app(vec![]);
        let bundled = m.fw.bundled.clone();
        let saved = OfficialCopied::from([(key, [package].into())]);
        let mut again = again.with_bundled(bundled).with_official_copied(saved.clone());
        see(&mut again, &hub);
        assert_eq!(again.official_state(), OfficialState::CopiedBefore);
        // By hand it still goes.
        assert!(matches!(again.upload_bundled(), Some(Op::UploadLoaded { .. })));
        again.finish(Ok(Outcome::Refreshed(Some(hub.clone()))), Instant::now());
        // Another hub hasn't had it.
        again.hub.as_mut().unwrap().spki_sha256 = "cd".repeat(32);
        see(&mut again, &hub);
        assert_eq!(again.official_state(), OfficialState::Now);
        // Nor has this one had another version.
        let (mut newer, hub) = app(vec![]);
        newer = newer.with_official_copied(saved);
        see(&mut newer, &hub);
        assert_eq!(newer.official_state(), OfficialState::Now);
    }

    #[test]
    fn disconnecting_keeps_what_was_copied_to_each_hub() {
        let (mut m, hub) = app(vec![]);
        let with = holding(&hub, official(&m));
        see(&mut m, &with);
        let paired = m.hub.clone();
        m.finish(Ok(Outcome::Forgotten), Instant::now());
        assert_eq!(m.official_state(), OfficialState::Settled, "no hub to copy to");
        m.hub = paired;
        see(&mut m, &hub);
        assert_eq!(m.official_state(), OfficialState::CopiedBefore);
    }

    #[test]
    fn nothing_is_copied_on_a_guess_about_the_shelf() {
        // An older hub keeps no firmware.
        let (mut m, hub) = app(vec![]);
        let mut old = hub.clone();
        old.firmware = None;
        see(&mut m, &old);
        assert_eq!(m.official_state(), OfficialState::Settled);
        assert!(m.copy_official_due().is_none());

        // Its lists couldn't be read.
        let mut unread = hub.clone();
        unread.firmware = None;
        unread.firmware_error = Some(std::sync::Arc::new(ClientError::Timeout));
        see(&mut m, &unread);
        assert_eq!(m.official_state(), OfficialState::Waiting);
        assert!(m.copy_official_due().is_none());

        // They were read, but the check after it failed, or a change couldn't read them again.
        see(&mut m, &hub);
        assert_eq!(m.official_state(), OfficialState::Now);
        m.refresh();
        timed_out(&mut m);
        assert_eq!(m.official_state(), OfficialState::Waiting);
        see(&mut m, &hub);
        m.finish(Ok(Outcome::Refreshed(None)), Instant::now());
        assert_eq!(m.official_state(), OfficialState::Waiting);
    }

    #[test]
    fn nothing_is_copied_while_something_else_is_going_on() {
        let (mut m, hub) = app(vec![]);
        see(&mut m, &hub);
        let waits = |m: &mut Model, why: &str| {
            assert_eq!(m.official_state(), OfficialState::Waiting, "{why}");
            assert!(m.copy_official_due().is_none(), "{why}");
        };
        m.open_enrol();
        waits(&mut m, "Add a display");
        m.close_enrol();
        for busy in [
            Busy::Installing { port: "COM5".into() },
            Busy::Sending {
                port: "COM5".into(),
                keys: None,
            },
            Busy::Refreshing,
        ] {
            m.busy = Some(busy);
            waits(&mut m, "something running");
        }
        m.busy = None;
        m.enrol.stage = EnrolStage::Installing { port: "COM5".into() };
        waits(&mut m, "an install");
        m.enrol.stage = EnrolStage::Find;
        let paired = m.hub.take();
        m.setup_paired();
        m.hub = paired;
        waits(&mut m, "first-time setup");
        m.first_display_later();
        m.forget();
        waits(&mut m, "a question");
        m.confirm_no();
        m.open_publisher();
        waits(&mut m, "a form");
        m.close_publisher();
        m.begin_label(&"k".repeat(64));
        waits(&mut m, "a key's name being typed");
        m.cancel_label();
        m.needs_pairing = true;
        assert!(m.copy_official_due().is_none(), "pairing again");
        m.needs_pairing = false;
        assert_eq!(m.official_state(), OfficialState::Now);
    }

    #[test]
    fn nothing_is_copied_while_a_page_has_changes_that_arent_saved() {
        let (mut m, hub) = app(vec![]);
        let page = connected(vec![page("note", Source::Manual)]).0;
        let mut hub = hub;
        hub.pages = page.last.unwrap().pages;
        see(&mut m, &hub);
        m.begin_edit("note", Instant::now());
        assert_eq!(m.official_state(), OfficialState::Now, "nothing typed yet");
        m.edit.as_mut().unwrap().title.set("Half a new na");
        assert_eq!(m.official_state(), OfficialState::Waiting);
        assert!(m.copy_official_due().is_none());
    }

    #[test]
    fn copying_by_hand_asks_only_if_something_goes() {
        let (mut m, hub) = app(vec![]);
        see(&mut m, &hub);
        assert!(matches!(m.ask_copy_official(), Some(Op::UploadLoaded { .. })));
        assert!(m.confirm.is_none());
        // Even an older official one is named first.
        let (mut m, hub) = app(full(older_official("a", "0.7.0")));
        see(&mut m, &hub);
        assert!(m.ask_copy_official().is_none());
        let (_, detail, _) = m.confirm.as_ref().unwrap().question();
        assert!(
            detail.contains("removes official Display firmware 0.7.0"),
            "{detail}"
        );
    }

    /// Three packages for the display the official firmware is for, and one for another. `lowest` is the one
    /// the hub removes to make room, unless it is on offer.
    fn full(lowest: FirmwarePackageView) -> Vec<FirmwarePackageView> {
        let mut other = package("d", "0.1.0", "k");
        other.device_type = "clock".into();
        let next = package("c", "0.8.0", "k");
        vec![package("b", "0.9.0", "k"), lowest, next, other]
    }

    fn older_official(id: &str, version: &str) -> FirmwarePackageView {
        let mut p = package(id, version, "k");
        p.signer_key_id = OFFICIAL_KEYS[0].into();
        p
    }

    fn evicted(p: &FirmwarePackageView) -> Option<EvictedPackage> {
        Some(EvictedPackage {
            package_id: p.package_id.clone(),
            device_type: p.device_type.clone(),
            firmware_version: p.firmware_version.clone(),
        })
    }

    #[test]
    fn it_replaces_an_older_official_one_that_no_display_is_offered() {
        assert_eq!(SHELF_KEEPS, hubd::firmware::MAX_PACKAGES_PER_DEVICE_TYPE);
        let old = older_official("a", "0.7.0");
        let (mut m, mut hub) = app(full(old.clone()));
        see(&mut m, &hub);
        assert_eq!(
            m.official_room(),
            OfficialRoom::Replaces("official Display firmware 0.7.0".into())
        );
        assert_eq!(m.official_state(), OfficialState::Now);
        assert!(m.notice.is_none() && m.copy_official_due().is_some());
        hub.firmware.as_mut().unwrap().packages.remove(1);
        copied(&mut m, &hub, evicted(&old));
        let n = m.notice.unwrap();
        assert_eq!(n.title, "Copied official Display firmware 1.0.0 to the hub");
        assert!(
            n.detail
                .contains("It replaced official Display firmware 0.7.0, which no display was being offered."),
            "{n:?}"
        );
    }

    #[test]
    fn another_makers_package_is_never_pushed_out_by_itself() {
        let theirs = package("a", "0.7.0", "k");
        let (mut m, hub) = app(full(theirs.clone()));
        see(&mut m, &hub);
        let name = "\"desk\" 0.7.0 (signed by the key the hub calls \"Kea Displays\")";
        assert_eq!(m.official_room(), OfficialRoom::PushesOut(name.into()));
        assert_eq!(m.official_state(), OfficialState::NoRoom);
        assert!(m.copy_official_due().is_none());
        // Nobody asked for it, so only the words beside the button say so, at first and later.
        assert!(m.notice.is_none(), "{:?}", m.notice);
        see(&mut m, &hub);
        assert!(m.notice.is_none(), "{:?}", m.notice);
        let hint = guidance::official_hint(&m.official_state(), &m.official_room()).unwrap();
        assert!(
            hint.contains(name) && hint.contains("The app won't do that by itself"),
            "{hint}"
        );
        // By hand it goes, once the owner has agreed to what goes with it.
        assert!(m.ask_copy_official().is_none(), "asks first");
        let (title, detail, action) = m.confirm.as_ref().unwrap().question();
        assert_eq!(title, "Copy official Display firmware 1.0.0 to the hub?");
        assert!(detail.contains(&format!("removes {name}")), "{detail}");
        assert!(detail.contains("installs nothing"), "{detail}");
        assert_eq!(action, "Copy and remove");
        assert!(matches!(m.confirm_yes(), Some(Op::UploadLoaded { .. })));
        copied(&mut m, &hub, evicted(&theirs));
        assert!(m.notice.take().unwrap().detail.contains("removed \"desk\" 0.7.0"));

        // An older official one elsewhere on the shelf doesn't help: it isn't the one the hub removes.
        let mut packages = full(theirs);
        packages[2] = older_official("c", "0.8.0");
        let (mut m, hub) = app(packages);
        see(&mut m, &hub);
        assert_eq!(m.official_state(), OfficialState::NoRoom);
        // Nor is one it can't tell to be older the app's to replace.
        let (mut m, hub) = app(full(older_official("a", "")));
        see(&mut m, &hub);
        assert_eq!(
            m.official_room(),
            OfficialRoom::PushesOut("official Display firmware ".into())
        );
        assert!(m.copy_official_due().is_none());
    }

    #[test]
    fn nothing_on_offer_is_pushed_out() {
        let mut offered = older_official("a", "0.7.0");
        offered.offered_to = vec!["d".into()];
        // The hub removes the next lowest instead, which is another maker's.
        let (mut m, mut hub) = app(full(offered.clone()));
        see(&mut m, &hub);
        assert!(matches!(m.official_room(), OfficialRoom::PushesOut(p) if p.contains("0.8.0")));
        assert!(m.copy_official_due().is_none());
        // Or an official one, which may go.
        hub.firmware.as_mut().unwrap().packages[2] = older_official("c", "0.8.0");
        see(&mut m, &hub);
        assert_eq!(
            m.official_room(),
            OfficialRoom::Replaces("official Display firmware 0.8.0".into())
        );
        for p in &mut hub.firmware.as_mut().unwrap().packages {
            p.offered_to = vec!["d".into()];
        }
        see(&mut m, &hub);
        assert_eq!(m.official_room(), OfficialRoom::AllOnOffer);
        assert_eq!(m.official_state(), OfficialState::NoRoom);
        assert!(m.copy_official_due().is_none());
        // Room made, it goes.
        hub.firmware.as_mut().unwrap().packages.remove(0);
        see(&mut m, &hub);
        assert_eq!(m.official_state(), OfficialState::Now);
    }

    #[test]
    fn what_the_hub_really_removed_is_told_whatever_was_expected() {
        for (answered, words) in [
            (
                true,
                "It replaced \"desk\" 0.8.0 (signed by the key the hub calls \"Kea Displays\"), which no display was being offered.",
            ),
            // The hub's answer names nothing, but its shelf has one fewer.
            (false, "The hub no longer has \"desk\" 0.8.0 (signed by the key the hub calls \"Kea Displays\")."),
        ] {
            let (mut m, mut hub) = app(full(older_official("a", "0.7.0")));
            see(&mut m, &hub);
            assert!(m.copy_official_due().is_some());
            // Another computer started an update to 0.7.0 meanwhile.
            let gone = hub.firmware.as_mut().unwrap().packages.remove(2);
            copied(&mut m, &hub, evicted(&gone).filter(|_| answered));
            let n = m.notice.unwrap();
            assert!(n.detail.contains(words) && !n.detail.contains("0.7.0"), "{n:?}");
        }
        // One this app never saw there, as another computer had just added it.
        let (mut m, hub) = app(vec![]);
        see(&mut m, &hub);
        assert!(m.copy_official_due().is_some());
        copied(&mut m, &hub, evicted(&package("e", "0.6.0", "k")));
        let n = m.notice.unwrap();
        assert!(n.detail.contains("It replaced \"desk\" 0.6.0, which"), "{n:?}");
        // And after a try whose answer was lost.
        let (mut m, mut hub) = app(full(older_official("a", "0.7.0")));
        see(&mut m, &hub);
        assert!(m.copy_official_due().is_some());
        timed_out(&mut m);
        hub.firmware.as_mut().unwrap().packages.remove(1);
        let with = holding(&hub, official(&m));
        see(&mut m, &with);
        let n = m.notice.unwrap();
        assert!(
            n.detail
                .contains("The hub no longer has official Display firmware 0.7.0."),
            "{n:?}"
        );
    }

    #[test]
    fn the_button_says_what_it_replaces_even_for_one_that_was_removed() {
        let (mut m, hub) = app(vec![]);
        let with = holding(&hub, official(&m));
        see(&mut m, &with);
        let mut hub = hub;
        hub.firmware.as_mut().unwrap().packages = full(package("a", "0.7.0", "k"));
        see(&mut m, &hub);
        assert_eq!(m.official_state(), OfficialState::CopiedBefore);
        let hint = guidance::official_hint(&m.official_state(), &m.official_room()).unwrap();
        assert!(
            hint.contains("\"desk\" 0.7.0") && hint.contains("installs nothing"),
            "{hint}"
        );
    }

    #[test]
    fn a_failure_is_quiet_and_tried_once_more() {
        let (mut m, hub) = app(vec![]);
        for left in [1, 0] {
            see(&mut m, &hub);
            assert!(m.copy_official_due().is_some());
            timed_out(&mut m);
            assert!(m.notice.is_none(), "quiet");
            assert_eq!(m.online, Some(false), "as far as is known");
            assert!(m.refreshed_at.is_none(), "and that is checked straight away");
            let why = m.official_trouble().unwrap();
            assert!(!why.title.contains("reach"), "the hub is there: {why:?}");
            assert!(m.copy_official_due().is_none(), "never straight away");
            assert!(m.save_official_due().is_none(), "not recorded as done");
            assert_eq!(m.official_state() == OfficialState::GaveUp, left == 0);
        }
        for _ in 0..3 {
            see(&mut m, &hub);
            assert!(m.copy_official_due().is_none());
        }
        // The owner's own try clears it, and says its own failure.
        assert!(m.upload_bundled().is_some());
        assert!(m.official_trouble().is_none());
        timed_out(&mut m);
        assert!(m.notice.is_some());
    }

    #[test]
    fn another_try_is_promised_only_while_there_is_room_for_it() {
        let (mut m, mut hub) = app(vec![]);
        see(&mut m, &hub);
        assert!(m.copy_official_due().is_some());
        timed_out(&mut m);
        let words =
            |m: &Model| guidance::official_trouble(m.official_trouble().unwrap(), &m.official_state());
        assert!(words(&m).contains("once more by itself"));
        hub.firmware.as_mut().unwrap().packages = full(package("a", "0.7.0", "k"));
        see(&mut m, &hub);
        assert_eq!(m.official_state(), OfficialState::NoRoom);
        assert!(!words(&m).contains("once more by itself"));
    }

    #[test]
    fn a_copy_whose_answer_was_lost_is_told_when_it_is_seen() {
        let (mut m, hub) = app(vec![]);
        see(&mut m, &hub);
        assert!(m.copy_official_due().is_some());
        timed_out(&mut m);
        let with = holding(&hub, official(&m));
        see(&mut m, &with);
        assert!(m.official_trouble().is_none());
        assert_eq!(
            m.notice.as_ref().unwrap().title,
            "Official Display firmware 1.0.0 is on the hub"
        );
        assert!(m.save_official_due().is_some());
    }

    #[test]
    fn what_it_says_waits_for_the_notice_and_the_dialog_in_its_way() {
        let (mut m, hub) = app(vec![]);
        see(&mut m, &hub);
        assert!(m.copy_official_due().is_some());
        let needed = Guidance::done("Something the owner still needs", "");
        m.notice = Some(needed.clone());
        copied(&mut m, &hub, None);
        assert_eq!(m.notice, Some(needed));
        let with = holding(&hub, official(&m));
        m.notice = None;
        m.open_enrol();
        see(&mut m, &with);
        assert!(m.notice.is_none(), "a dialog is open");
        m.close_enrol();
        see(&mut m, &with);
        assert!(m.notice.as_ref().unwrap().title.starts_with("Copied official"));
        m.notice = None;
        see(&mut m, &with);
        assert!(m.notice.is_none(), "said once");
    }

    #[test]
    fn a_record_that_cant_be_saved_is_told_and_not_repeated() {
        let (mut m, hub) = app(vec![]);
        let with = holding(&hub, official(&m));
        see(&mut m, &with);
        assert!(m.save_official_due().is_some());
        m.finish(Err(Failure::Settings("disk full".into())), Instant::now());
        let n = m.notice.take().unwrap();
        assert!(
            n.detail.contains("disk full")
                && n.detail.contains("copy it again")
                && n.detail.contains("Nothing was installed on a display"),
            "{n:?}"
        );
        see(&mut m, &with);
        assert!(m.save_official_due().is_none());
        see(&mut m, &hub);
        assert_eq!(m.official_state(), OfficialState::CopiedBefore);
    }

    #[test]
    fn the_hubs_copy_of_what_came_with_the_app_is_marked() {
        let (mut m, hub) = app(vec![package("a", "1.0.0", "k")]);
        let with = holding(&hub, official(&m));
        see(&mut m, &with);
        let marked: Vec<bool> = m.package_rows().iter().map(|p| p.came_with_app).collect();
        assert_eq!(marked.iter().filter(|m| **m).count(), 1);
        let row = m.package_rows().into_iter().find(|p| p.came_with_app).unwrap();
        assert_eq!(row.id, m.bundled().unwrap().package_id());
        m.ask_remove_package(&row.id);
        let (_, detail, _) = m.confirm.as_ref().unwrap().question();
        assert!(detail.contains("won't copy it back by itself"), "{detail}");
    }
}
