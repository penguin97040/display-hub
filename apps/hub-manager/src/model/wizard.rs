//! Add a display: one wizard, from finding the display on its USB port to its first check-in. What it
//! holds, the watch on the ports, and which step follows which. Making the setup details and sending them
//! are in `model.rs`, and installing firmware is in `updates.rs`.
//!
//! Looking at ports goes on beside [`Model::busy`], since asking what is on a port can take ten seconds:
//! [`Model::port_work`] says what to do next, and the answer comes back through [`Model::port_news`].

use std::collections::HashMap;
use std::time::{Duration, Instant};

use hub_client::usb::{ChipCode, UsbDisplay, UsbError};
use hub_core::api::DisplayView;
use hub_protocol::device::DeviceInfo;
use hub_protocol::provisioning::{Bundle, Wifi};
use hub_protocol::Timestamp;

use super::{
    checked_in_since, same_port, Busy, Model, Moment, Op, PortInfo, Section, Watch, DISPLAYS_HUB, RESTARTS_IN,
};
use crate::field::Field;
use crate::firmware::{self, BoardGuard, BoardIs, InstallError, Loaded, ProgressCell};
use crate::guidance::{self, Guidance};
use crate::settings;

/// How often the ports are listed while the person may be plugging a display in.
pub const LIST_EVERY: Duration = Duration::from_secs(2);
/// How often a port is asked by itself while the wizard is open.
const ASKS: u8 = 3;
/// How long a display gets for its first check-in before the wizard says what to look at.
pub const LATE_AFTER: Duration = Duration::from_secs(3 * 60);
/// How much longer the hub gets to say whether the display has, before the app says it can't tell.
const HUB_GRACE: Duration = Duration::from_secs(30);
/// How long the hub's one-time codes last, in seconds, for one that the worker made and used itself.
const CODE_LASTS: i64 = 600;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnrolStage {
    /// Which port the display is on, and what answers there.
    Find,
    /// Which firmware to install.
    Choose,
    /// The display's name and Wi-Fi, and with [`Enrol::loaded`] the firmware going on it.
    Form,
    /// Firmware is being installed. Nothing closes the wizard meanwhile.
    Installing { port: String },
    /// Setup details are made, and are being sent or can be sent again.
    Ready,
    /// Sent over USB or saved; waiting for the display to check in.
    Waiting { how: String },
    /// This very display has checked in.
    Joined { name: String },
}

/// What the wizard does for the display found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// It runs this firmware already: only its setup details go to it.
    Send,
    /// Firmware first, which erases it.
    Install,
    /// The setup details go in a file: no longer the wizard, whose password goes over USB only.
    File,
}

pub struct Enrol {
    /// The network's name and password as typed, while an install runs: put back if the hub turns out to have
    /// gone before anything was erased, else forgotten when it ends.
    pub(super) wifi_kept: Option<(Field, Field)>,
    pub open: bool,
    /// Tells this dialog from any opened before or after it, for `Picked::Package` and answers from ports.
    pub opened: u32,
    pub stage: EnrolStage,
    pub route: Route,
    /// The display whose "…" menu a reinstall was started from, by id.
    pub display: Option<String>,
    pub name: Field,
    pub ssid: Field,
    pub password: Field,

    pub ports: Vec<PortInfo>,
    pub other_port: Field,
    /// Ports typed in that aren't listed.
    typed: Vec<String>,
    /// The port chosen, by the person or for them.
    pub port: Option<String>,
    /// The person chose it.
    chose: bool,
    /// What each port asked so far answered.
    answers: HashMap<String, Answer>,
    /// How often each port has been asked, and how it was listed then. One that restarts whenever it is asked
    /// would otherwise be asked for ever.
    asked: Vec<(String, u8, Option<PortInfo>)>,
    listed_at: Option<Instant>,
    /// What was on the port chosen when it was chosen, to tell if that changes before it is used.
    board: Option<OnPort>,
    /// When the app last let go of a port, which may restart what is on it.
    used_at: Option<Instant>,

    /// The firmware to install.
    pub loaded: Option<Loaded>,
    /// The owner's name for an unknown signer, optional.
    pub maker: Field,
    pub progress: ProgressCell,
    /// When the install started, by the hub's clock.
    pub(super) began: Option<Timestamp>,
    /// Whether the board installed on has been in sight since.
    pub watch: Watch,

    pub bundle: Option<Bundle>,
    /// Send the setup details to the chosen port as soon as they are made.
    pub(super) send_next: bool,
    /// Sending them has been tried.
    pub tried: bool,
    /// Why the wizard is back at the details step, for the top of that step.
    pub why: Option<Guidance>,
    /// The displays there were before this one could join, to notice the new one.
    pub known: Vec<String>,
    /// The Wi-Fi details that were checked, while the hub makes the setup details they go in. The boxes
    /// can be changed meanwhile.
    pub(super) checked_wifi: Option<Wifi>,
    /// The name in the setup details, which is what the hub calls the display once it joins.
    pub(super) called: Option<String>,
    /// What the display that took the setup details said it is.
    pub(super) device: Option<DeviceInfo>,
    pub(super) waiting_since: Option<Instant>,
    /// What this one was before its firmware was installed again: the hub gives it a new id, and keeps the
    /// old one's card unless the new one takes its place.
    pub(crate) replaces: Option<Replaced>,
    /// What this one is to have from it, if the hub is asked to give it that.
    pub(super) place: Option<Place>,
    /// What the question before an install said it would take over. An install takes nothing else.
    pub(super) asked_place: Option<Place>,
    /// The hub's id for the code in the latest setup details, if it gives one: what to ask it about them by.
    pub(super) grant: Option<String>,
    /// The code of the board just installed on, until it is known to have its setup details.
    pub(super) chip_code: Option<ChipCode>,
    /// The display this one was to take the place of, by name, once it turned out to be still in use.
    pub beside: Option<String>,
    /// The install that the wrong board stopped, until that board is checked again or gone.
    stopped: Option<Stopped>,
    /// Tells these setup details from any others, for `Picked::SetupFile`.
    pub details: u32,
}

/// An install that found the wrong board on its port. What that board says of itself doesn't change it.
struct Stopped {
    port: String,
    /// Which board it is, as the install found.
    error: InstallError,
    /// The port as it was listed then, if it was.
    listed: Option<PortInfo>,
    /// The person chose the port, so once it has gone no other is chosen for them.
    chose: bool,
}

/// What a port answered.
struct Answer {
    said: Result<UsbDisplay, UsbError>,
    at: Instant,
    /// How the port was listed when it was asked, if it was.
    listed: Option<PortInfo>,
}

/// A port chosen, and what was on it then.
struct OnPort {
    port: String,
    /// `None` for one that isn't listed.
    listed: Option<PortInfo>,
    /// It has been away since for longer than a restart takes, so it may have come back as something else.
    lost: bool,
}

/// A port being asked what is on it.
pub(super) struct Probing {
    port: String,
    /// The dialog it is for.
    opened: u32,
    listed: Option<PortInfo>,
}

/// A name in setup details that a display has, or may have though no answer said so, and that the wizard
/// hasn't seen to join.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NameOut {
    name: String,
    /// The displays that aren't it: there before its details went, or known since to be another.
    known: Vec<String>,
    /// Tells its one-time code from any other, as [`Enrol::details`] does. Never the code itself.
    code: u32,
    /// The hub's ids for its codes, the latest last: details made again under the same name have a code of
    /// their own, and the first may have been used after all.
    grants: Vec<String>,
    /// The display that used one of those, by its id: the hub said so, so nothing is left to work out.
    used_by: Option<String>,
    /// When that runs out, by the hub's clock. Nothing can join with it after that.
    until: Option<Timestamp>,
    /// The port its details went to, unless they went to a file, and how that was listed.
    port: Option<String>,
    device: Option<PortInfo>,
    /// It is for the display the wizard is setting up now. Any other makes a display that joins under the same
    /// name one that can't be told apart.
    ours: bool,
}

impl NameOut {
    /// Whether this display has joined with these details: for certain if the hub said which has, or else as
    /// far as its name can say.
    fn may_be(&self, d: &DisplayView) -> bool {
        if let Some(id) = &self.used_by {
            return d.id == *id;
        }
        d.name == self.name && !self.known.contains(&d.id)
    }
}

/// A display left without all it needs, until it has it or the person dismisses this.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Left {
    pub says: Guidance,
    pub name: String,
    /// The one-time codes that may have reached it after all, as in [`NameOut`]: it is done if it joins with one.
    pub codes: Vec<u32>,
    /// How it was listed, with its new firmware on it.
    pub device: Option<PortInfo>,
}

/// A setup code that went to a board, until the hub says which display used it or it runs out. It outlives the
/// wizard, which can be closed meanwhile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BoardOut {
    /// The hub's id for it.
    grant: String,
    /// `None` once it may have gone to more than one board, or to one that isn't known.
    board: Option<ChipCode>,
    /// The board said that it took it.
    taken: bool,
    /// When it runs out, by the hub's clock.
    until: Option<Timestamp>,
}

impl BoardOut {
    /// The board that whichever display used this is on, if that is certain.
    fn known(&self) -> Option<&ChipCode> {
        self.board.as_ref().filter(|_| self.taken)
    }
}

/// The board a display is on, to save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Learnt {
    /// The hub's key.
    hub: String,
    /// The display's id.
    display: String,
    code: ChipCode,
}

/// The code a display gave, if its firmware is for the board the official firmware is for.
fn own_code(display: &UsbDisplay) -> Option<ChipCode> {
    let d = &display.device;
    firmware::known_board(&d.device_type, &d.hardware_revision)?;
    display.chip_code.clone()
}

/// Whether these are one device for certain: they have its serial number.
fn same_device(a: Option<&PortInfo>, b: Option<&PortInfo>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.has_serial() && a.device == b.device,
        _ => false,
    }
}

/// The display that a reinstall was started from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Replaced {
    pub id: String,
    /// When the install began, by the hub's clock. The install may have gone to another board, so if this
    /// display has checked in since, it is still in use.
    pub since: Option<Timestamp>,
}

/// What a display installed on again takes over from the one it was, as the hub had it then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub id: String,
    pub name: String,
    /// The pages ticked on it, by id.
    pub pages: Vec<String>,
}

impl Place {
    /// The same for a board known to be that display.
    pub(super) fn kept_words(&self) -> String {
        format!("This is {}. It keeps its name and pages.", self.name)
    }

    /// What taking it means, and for whom if `which` is another display.
    pub(super) fn words(&self, which: &str) -> String {
        let name = &self.name;
        format!(
            "It {}. If {which} isn't {name}, cancel, and use Add a display instead: {name} would lose access to the hub.",
            self.taken()
        )
    }

    /// What is said wherever it is to be taken.
    fn taken(&self) -> String {
        format!(
            "takes {}'s place on the hub, with the same name and pages",
            self.name
        )
    }
}

impl Default for Enrol {
    fn default() -> Self {
        let mut name = Field::new(48);
        name.set("Desk");
        Self {
            wifi_kept: None,
            open: false,
            opened: 0,
            stage: EnrolStage::Find,
            route: Route::Send,
            display: None,
            name,
            ssid: Field::new(32),
            password: Field::secret(63),
            ports: Vec::new(),
            other_port: Field::new(256),
            typed: Vec::new(),
            port: None,
            chose: false,
            answers: HashMap::new(),
            asked: Vec::new(),
            listed_at: None,
            board: None,
            used_at: None,
            loaded: None,
            maker: Field::new(48),
            progress: ProgressCell::default(),
            began: None,
            watch: Watch::default(),
            bundle: None,
            send_next: false,
            tried: false,
            why: None,
            known: Vec::new(),
            checked_wifi: None,
            called: None,
            device: None,
            waiting_since: None,
            replaces: None,
            place: None,
            asked_place: None,
            grant: None,
            chip_code: None,
            beside: None,
            stopped: None,
            details: 0,
        }
    }
}

/// Something to do with the serial ports, beside whatever else is running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PortOp {
    List,
    /// Ask what is on this port.
    Probe(String),
}

impl PortOp {
    /// The answer when the worker stopped before giving one.
    pub fn failed(self) -> PortNews {
        match self {
            PortOp::List => PortNews::List(Vec::new()),
            PortOp::Probe(port) => PortNews::Probe {
                port,
                said: Err(UsbError::Port("The app stopped checking it".into())),
            },
        }
    }
}

#[derive(Debug)]
pub enum PortNews {
    List(Vec<PortInfo>),
    Probe {
        port: String,
        said: Result<UsbDisplay, UsbError>,
    },
}

/// What is known about a port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PortState {
    /// It hasn't answered yet, nor failed to.
    Checking,
    /// A display with this firmware, waiting to be set up.
    New(DeviceInfo),
    /// A display with this firmware that already holds setup details.
    SetUp(DeviceInfo),
    /// Nothing there speaks this app's language. `answered` if something did speak.
    Silent { answered: bool },
    /// The port couldn't be used, and why.
    Failed(String),
    /// It goes away each time it is asked, so the app has stopped asking.
    Unsteady,
    /// It isn't there now, but a restart takes a moment.
    Away,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortRow {
    pub name: String,
    pub description: String,
    pub state: PortState,
    pub chosen: bool,
}

/// What the main button of the first step does for the port chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindNext {
    /// Nothing is chosen, or it hasn't answered yet.
    Nothing,
    /// Straight to its details.
    Details,
    /// Firmware, then its details.
    Install,
    /// It can't go on as it is.
    CheckAgain,
    /// A port is typed in: it goes on the list, chosen, and is asked first.
    TakeTyped,
}

impl Model {
    // ---- opening and moving about -------------------------------------------------------------------

    /// Opens Add a display, on its first step.
    pub fn open_enrol(&mut self) {
        if matches!(self.enrol.stage, EnrolStage::Installing { .. }) {
            return;
        }
        self.note_outstanding();
        self.pending_firmware = None;
        // Its form says what is wrong with it in the notice's place, so nothing older may be there but what
        // the last display still needs.
        self.clear_said();
        self.notice = self.whats_left();
        self.enrol = Enrol {
            open: true,
            opened: self.next_number(),
            ..Enrol::default()
        };
        self.section = Section::Displays;
        // This is it, if it was offered.
        self.first_display_later();
    }

    /// The same for installing firmware again on a display that is already set up: it keeps its name, and
    /// the packages for its hardware can be told apart.
    pub fn open_reinstall(&mut self, display: &str) {
        if matches!(self.enrol.stage, EnrolStage::Installing { .. }) {
            return;
        }
        self.open_enrol();
        self.enrol.route = Route::Install;
        self.enrol.display = Some(display.to_string());
        let name = self.display_name(display);
        self.enrol.name.set(&name);
    }

    /// Straight to choosing firmware, as from a port that gave no answer.
    #[cfg(test)]
    pub fn open_install(&mut self) {
        if matches!(self.enrol.stage, EnrolStage::Installing { .. }) {
            return;
        }
        self.open_enrol();
        self.enrol.route = Route::Install;
        self.enrol.stage = EnrolStage::Choose;
    }

    /// Leaves the wizard to save setup details in a file instead.
    pub fn save_as_file(&mut self) {
        let name = std::mem::take(&mut self.enrol.name);
        let (replaces, place) = (self.enrol.replaces.take(), self.enrol.place.take());
        self.open_enrol();
        self.enrol.name = name;
        (self.enrol.replaces, self.enrol.place) = (replaces, place);
        self.enrol.route = Route::File;
        self.enrol.stage = EnrolStage::Form;
    }

    /// Finds the display again after it didn't check in. It keeps its name, and the card from before a
    /// reinstall can still be removed once it is back. Its new details take the place of the old ones, so
    /// it isn't another display under the same name.
    pub fn set_up_again(&mut self) {
        let made = self.ours(None).find_map(|o| o.used_by.clone());
        // The old details can't be used once it has new ones.
        self.names_out.retain(|o| !o.ours);
        let name = std::mem::take(&mut self.enrol.name);
        let (mut replaces, mut place) = (self.enrol.replaces.take(), self.enrol.place.take());
        // The hub may have made a display of it already, though it hasn't checked in: that is the one it is now, with
        // the old one's place if it took that.
        if let (Some(hub), Some(id), Some(old)) = (&self.last, made, &mut replaces) {
            let on_hub = |id: &str| hub.displays.iter().any(|d| d.id == id);
            if on_hub(&id) {
                place = place
                    .filter(|_| !on_hub(&old.id))
                    .map(|p| Place { id: id.clone(), ..p });
                (old.id, old.since) = (id, Some(hub.status.now));
            }
        }
        self.open_enrol();
        self.enrol.name = name;
        (self.enrol.replaces, self.enrol.place) = (replaces, place);
    }

    /// Whether the details step ends in an install, not in sending setup details.
    pub fn installs(&self) -> bool {
        self.enrol.route == Route::Install && self.pending_firmware.is_none()
    }

    /// Whether there is a step to go back to.
    pub fn can_go_back(&self) -> bool {
        match self.enrol.stage {
            EnrolStage::Choose => true,
            // One just installed on has nothing before this.
            EnrolStage::Form => self.enrol.route != Route::File && self.pending_firmware.is_none(),
            _ => false,
        }
    }

    pub fn go_back(&mut self) {
        if !self.can_go_back() || self.working() {
            return;
        }
        self.clear_said();
        self.enrol.why = None;
        self.enrol.stage = match self.enrol.stage {
            EnrolStage::Choose if self.enrol.loaded.is_some() => EnrolStage::Form,
            _ => {
                // An install that stopped part way may have changed what is on its port.
                if self.enrol.began.take().is_some() {
                    self.ask_all_again();
                }
                self.enrol.board = None;
                EnrolStage::Find
            }
        };
    }

    /// What the first step's main button does.
    pub fn find_next(&self) -> FindNext {
        let Some(state) = self.enrol.port.as_ref().map(|p| self.port_state(p)) else {
            return FindNext::Nothing;
        };
        if self.stopped_here().is_some() {
            return FindNext::CheckAgain;
        }
        match state {
            PortState::Checking | PortState::Away => FindNext::Nothing,
            PortState::Unsteady => FindNext::CheckAgain,
            _ if self.wrong_board().is_some() => FindNext::CheckAgain,
            _ if self.enrol.display.is_some() => FindNext::Install,
            PortState::New(_) => FindNext::Details,
            PortState::Silent { .. } => FindNext::Install,
            PortState::SetUp(_) | PortState::Failed(_) => FindNext::CheckAgain,
        }
    }

    /// What that button does now: for a port typed in, if there is one, as that is the one meant. It is off
    /// when that is nothing.
    pub fn find_main(&self) -> FindNext {
        if self.working() {
            FindNext::Nothing
        } else if !self.enrol.other_port.trimmed().is_empty() {
            FindNext::TakeTyped
        } else {
            self.find_next()
        }
    }

    pub fn find_go_on(&mut self) {
        match self.find_main() {
            FindNext::Nothing => {}
            FindNext::TakeTyped => self.use_typed_port(),
            FindNext::CheckAgain => self.check_again(),
            FindNext::Install => self.find_install(),
            FindNext::Details => {
                self.clear_said();
                self.note_board();
                self.enrol.route = Route::Send;
                self.enrol.loaded = None;
                self.enrol.maker.clear();
                self.enrol.stage = EnrolStage::Form;
            }
        }
    }

    /// Goes on to install firmware on the port chosen, whatever answered there. The official firmware is
    /// chosen to start with, unless it is known not to be for this display.
    // Later: if the hub holds newer official firmware than the app came with (another computer with a newer app
    // put it there), this chooses the older one and doesn't say so. It should stay on the choosing page then, or
    // say so there.
    pub fn find_install(&mut self) {
        match self.find_main() {
            FindNext::Nothing => return,
            FindNext::TakeTyped => return self.use_typed_port(),
            _ if self.wrong_board().is_some() => return,
            _ => {}
        }
        self.clear_said();
        self.note_board();
        self.enrol.route = Route::Install;
        self.enrol.stage = EnrolStage::Choose;
        if self.enrol.loaded.is_some() {
            self.enrol.stage = EnrolStage::Form;
        } else if let Some(b) = self.bundled() {
            let m = &b.loaded.checked.manifest;
            if self.fits_here(&m.device_type, &m.hardware_revisions) != Some(false) {
                self.take_loaded(b.loaded.clone());
            }
        }
    }

    /// The details step's main button.
    pub fn submit_details(&mut self) -> Option<Op> {
        if self.enrol.stage != EnrolStage::Form {
            return None;
        }
        // One just installed on has its firmware, so only sending to its port matters, and that looks again.
        if self.enrol.route != Route::File && self.pending_firmware.is_none() && self.board_changed() {
            self.back_to_find();
            return None;
        }
        if self.installs() {
            let port = self.enrol.port.clone()?;
            return self.ask_install(&port);
        }
        self.create_setup()
    }

    /// Sends the setup details just made to the port chosen for them.
    pub fn first_send(&mut self) -> Option<Op> {
        if self.enrol.stage != EnrolStage::Ready || self.busy.is_some() {
            return None;
        }
        if !std::mem::take(&mut self.enrol.send_next) {
            return None;
        }
        // Without the keys that wait it isn't by itself, but once the person has read why.
        let port = self.enrol.port.as_deref().unwrap_or_default();
        if self.pending_firmware.is_some() && !self.keys_may_go(port) {
            return None;
        }
        self.send_to_chosen()
    }

    /// Whether the last display still needs something, which the wizard is saying now.
    pub fn says_whats_left(&self) -> bool {
        self.notice.is_some() && self.notice == self.whats_left()
    }

    /// Whether there is a port to send the setup details to.
    pub fn can_send(&self) -> bool {
        !self.enrol.other_port.trimmed().is_empty() || self.port_rows().iter().any(|r| r.chosen)
    }

    /// The port chosen for the setup details, when it isn't there any more.
    pub fn port_gone(&self) -> Option<&str> {
        let port = self.enrol.port.as_deref()?;
        let here = self.port_names().iter().any(|p| same_port(p, port));
        (self.ports_listed() && !here).then_some(port)
    }

    /// Sends the setup details to the port chosen or typed in.
    pub fn send_chosen(&mut self) -> Option<Op> {
        if !self.enrol.other_port.trimmed().is_empty() {
            self.use_typed_port();
        }
        if !self.can_send() {
            return None;
        }
        self.send_to_chosen()
    }

    /// Sends the setup details to the port chosen, if it still has on it what it had when it was chosen. If
    /// not, the port is the person's to choose again. The details are kept, as they can't be made again
    /// without the Wi-Fi password.
    fn send_to_chosen(&mut self) -> Option<Op> {
        let port = self.enrol.port.clone()?;
        let here = self.port_names().iter().any(|p| same_port(p, &port));
        let moved = self.enrol.board.as_ref().is_some_and(|b| !self.still_on(b));
        if moved || (self.ports_listed() && !here) {
            self.unchoose_port();
            self.problem(guidance::port_changed(&port, guidance::Kept::Details));
            return None;
        }
        self.send_usb(&port)
    }

    /// Which port to send to is the person's to choose again.
    pub(super) fn unchoose_port(&mut self) {
        self.enrol.port = None;
        self.enrol.board = None;
    }

    /// Whether maker's keys waiting from an install may go with setup details sent to `port`: only to the board
    /// installed on, there and in sight ever since. The one place that says so.
    pub fn keys_may_go(&self, port: &str) -> bool {
        let p = self.pending_firmware.as_ref();
        p.is_some_and(|p| same_port(&p.port, port)) && self.enrol.watch.same_board()
    }

    /// Whether a port that was typed in isn't in the computer's list, and wasn't since an install on it: the app
    /// can't watch it.
    pub fn port_unlisted(&self, port: &str) -> bool {
        let typed = self.enrol.typed.iter().any(|t| same_port(t, port));
        let watched = self.enrol.watch.listed();
        typed && self.listed(port).is_none() && !watched.is_some_and(|p| same_port(&p.name, port))
    }

    // ---- what is on the port chosen -----------------------------------------------------------------

    fn listed(&self, port: &str) -> Option<&PortInfo> {
        self.enrol.ports.iter().find(|p| same_port(&p.name, port))
    }

    /// Notes what is on the port chosen, to tell if it changes.
    fn note_board(&mut self) {
        self.enrol.board = self.enrol.port.clone().map(|port| OnPort {
            listed: self.listed(&port).cloned(),
            port,
            lost: false,
        });
    }

    fn still_on(&self, b: &OnPort) -> bool {
        self.listed(&b.port) == b.listed.as_ref()
    }

    /// Whether what was on the port chosen may have gone, or been swapped for something else.
    pub(super) fn board_changed(&self) -> bool {
        let b = self.enrol.board.as_ref();
        b.is_some_and(|b| b.lost || !self.still_on(b))
    }

    /// Before asking to install on `port`: what is on it from now on is what the answer is about.
    pub(super) fn note_board_on(&mut self, port: &str) {
        if !self
            .enrol
            .board
            .as_ref()
            .is_some_and(|b| same_port(&b.port, port))
        {
            self.enrol.board = Some(OnPort {
                port: port.to_string(),
                listed: self.listed(port).cloned(),
                lost: false,
            });
        }
    }

    /// How `port` was listed when it was chosen, for the worker to look again before using it.
    pub(super) fn board_listed(&self, port: &str) -> Option<PortInfo> {
        match self.enrol.board.as_ref().filter(|b| same_port(&b.port, port)) {
            Some(b) => b.listed.clone(),
            None => self.listed(port).cloned(),
        }
    }

    /// Back to finding the display, as what was on its port isn't there now. What was typed stays, and
    /// which port to use is the person's to say.
    pub(super) fn back_to_find(&mut self) {
        let board = self.enrol.board.take();
        let port = board
            .map(|b| b.port)
            .or(self.enrol.port.take())
            .unwrap_or_default();
        self.enrol.port = None;
        self.enrol.chose = true;
        self.enrol.stage = EnrolStage::Find;
        self.enrol.began = None;
        self.enrol.why = None;
        self.ask_all_again();
        self.problem(guidance::port_changed(&port, guidance::Kept::Typed));
    }

    /// Forgets what the ports answered, so each is asked again.
    fn ask_all_again(&mut self) {
        self.enrol.answers.clear();
        self.enrol.asked.clear();
    }

    /// The app has let go of a port, after sending to it or installing on it.
    pub(super) fn port_used(&mut self, now: Instant) {
        self.enrol.used_at = Some(now);
    }

    /// Firmware has just been installed on `port`: what follows is for that one, and nothing said about it
    /// before is so any more.
    pub(super) fn installed_on(&mut self, port: &str, now: Instant) {
        self.ask_all_again();
        self.enrol.port = Some(port.to_string());
        self.enrol.chose = true;
        // It may be listed otherwise with its new firmware.
        self.enrol.board = None;
        self.port_used(now);
    }

    // ---- the ports ----------------------------------------------------------------------------------

    /// Whether to keep looking at the ports: one is being chosen, or has been and isn't used yet, and
    /// nothing is using one. After an install, whatever else is going on for as long as its keys wait, or
    /// another display could take its place unseen.
    pub fn watching_ports(&self) -> bool {
        let e = &self.enrol;
        let installing = matches!(e.stage, EnrolStage::Installing { .. });
        if e.open && (installing || self.pending_firmware.is_some()) {
            return true;
        }
        e.open
            && self.connected()
            && e.route != Route::File
            && matches!(
                e.stage,
                EnrolStage::Find | EnrolStage::Choose | EnrolStage::Form | EnrolStage::Ready
            )
            && !matches!(self.busy, Some(Busy::Sending { .. } | Busy::Installing { .. }))
    }

    /// The next thing to do with the ports, if any. Ask until there is none: a list and a question can be
    /// under way together, but never two questions.
    pub fn port_work(&mut self, now: Instant) -> Option<PortOp> {
        // Until the firmware is in, there is nothing to look for.
        let writing = matches!(self.enrol.stage, EnrolStage::Installing { .. }) && !self.enrol.watch.begun();
        if !self.watching_ports() || writing {
            return None;
        }
        let due = |t: Instant| now.saturating_duration_since(t) >= LIST_EVERY;
        if self.listing.is_none() && self.enrol.listed_at.is_none_or(due) {
            self.listing = Some(Moment::of(now));
            return Some(PortOp::List);
        }
        if self.probing.is_some() || self.enrol.stage != EnrolStage::Find {
            return None;
        }
        let due = |p: &String| self.answer(p).is_none() && self.asks(p) < ASKS;
        let next = self.port_names().into_iter().find(due)?;
        let asks = self.asks(&next) + 1;
        self.set_asks(&next, asks);
        self.probing = Some(Probing {
            port: next.clone(),
            opened: self.enrol.opened,
            listed: self.listed(&next).cloned(),
        });
        Some(PortOp::Probe(next))
    }

    /// How often this port has been asked.
    fn asks(&self, port: &str) -> u8 {
        let mut asked = self.enrol.asked.iter();
        asked.find(|(p, ..)| same_port(p, port)).map_or(0, |(_, n, _)| *n)
    }

    fn set_asks(&mut self, port: &str, n: u8) {
        let listed = self.listed(port).cloned();
        self.enrol.asked.retain(|(p, ..)| !same_port(p, port));
        self.enrol.asked.push((port.to_string(), n, listed));
    }

    /// Takes an answer about the ports. True if what shows may have changed.
    pub fn port_news(&mut self, news: PortNews, now: Instant) -> bool {
        match news {
            PortNews::List(ports) => {
                // What it says was so when it was asked for.
                let asked = self.listing.take().unwrap_or_else(|| Moment::of(now));
                if !self.enrol.open {
                    return false;
                }
                // The first list is news even if it is empty: until then the app is still looking.
                let first = self.enrol.listed_at.replace(now).is_none();
                let shown = |m: &Self| {
                    let e = &m.enrol;
                    let stopped = e.stopped.is_some();
                    (e.answers.len(), e.port.clone(), e.watch.same_board(), stopped)
                };
                let before = shown(self);
                let changed = self.enrol.ports != ports;
                self.enrol.ports = ports;
                self.enrol.watch.see(&self.enrol.ports, asked);
                self.drop_old_answers(now);
                self.watch_board(now);
                self.watch_stopped(now);
                self.choose_for_them();
                first || changed || before != shown(self)
            }
            PortNews::Probe { port, said } => {
                // Asked for a dialog that has closed since: this one asks for itself.
                let Some(asked) = self.probing.take().filter(|p| p.opened == self.enrol.opened) else {
                    return true;
                };
                if !self.enrol.open {
                    return true;
                }
                self.port_used(now);
                let listed = asked.listed;
                // Swapped for something else meanwhile, so the answer isn't about what is there now.
                if self.listed(&port).is_none_or(|p| listed.as_ref() == Some(p)) {
                    self.enrol.answers.insert(
                        port,
                        Answer {
                            said,
                            at: now,
                            listed,
                        },
                    );
                }
                // Swapped too quickly to be seen to go, but this one says that it is the display itself.
                if self
                    .enrol
                    .stopped
                    .as_ref()
                    .is_some_and(|s| self.is_the_one(&s.port))
                {
                    self.forget_stopped();
                }
                self.choose_for_them();
                true
            }
        }
    }

    /// Forgets answers that are no longer about what is on their port. One that has gone is asked again if it
    /// comes back, but not if it only restarted.
    fn drop_old_answers(&mut self, now: Instant) {
        let e = &mut self.enrol;
        let (ports, typed) = (&e.ports, &e.typed);
        e.answers.retain(|port, a| {
            let Some(p) = ports.iter().find(|p| same_port(&p.name, port)) else {
                let never_listed = a.listed.is_none() && typed.iter().any(|t| same_port(t, port));
                return never_listed || now.saturating_duration_since(a.at) < RESTARTS_IN;
            };
            a.listed.as_ref() == Some(p)
        });
        // Nor does how often one was asked count against another that is there now.
        e.asked.retain(|(port, _, listed)| {
            let here = e.ports.iter().find(|p| same_port(&p.name, port));
            here.is_none() || here == listed.as_ref()
        });
    }

    /// The wrong board stopped an install on the port in use.
    pub(super) fn stopped_by(&mut self, error: &InstallError) {
        let Some(port) = self.enrol.port.clone() else {
            return;
        };
        self.enrol.stopped = Some(Stopped {
            listed: self.board_listed(&port),
            error: error.clone(),
            chose: self.enrol.chose,
            port,
        });
    }

    /// The wrong board that stopped the last install, if it is on the port chosen as far as is known.
    pub fn stopped_here(&self) -> Option<&InstallError> {
        let port = self.enrol.port.as_deref()?;
        let stopped = self.enrol.stopped.as_ref().filter(|s| same_port(&s.port, port))?;
        Some(&stopped.error)
    }

    /// That board is to be looked at afresh, or another may be there now, so what was said of it goes too.
    fn forget_stopped(&mut self) {
        let Some(s) = self.enrol.stopped.take() else {
            return;
        };
        let said = guidance::from_install(&s.error, &s.port);
        if self.notice.as_ref().is_some_and(|n| n.title == said.title) {
            self.notice = None;
        }
    }

    /// Notes whether the board that stopped an install has gone since, or another is there instead.
    fn watch_stopped(&mut self, now: Instant) {
        let Some(s) = &self.enrol.stopped else {
            return;
        };
        let used = self.enrol.used_at;
        let restarting = used.is_some_and(|t| now.saturating_duration_since(t) < RESTARTS_IN);
        let over = match (self.listed(&s.port), &s.listed) {
            (None, Some(_)) => !restarting,
            (Some(here), Some(then)) => here != then && !same_device(Some(here), Some(then)),
            (_, None) => false,
        };
        if over {
            self.enrol.chose = s.chose;
            self.forget_stopped();
        }
    }

    /// Notes whether what is on the port chosen has gone since.
    fn watch_board(&mut self, now: Instant) {
        if matches!(self.enrol.stage, EnrolStage::Find) {
            return;
        }
        let Some(b) = &self.enrol.board else {
            // After an install, what is there with its new firmware.
            if self.enrol.port.as_ref().is_some_and(|p| self.listed(p).is_some()) {
                self.note_board();
            }
            return;
        };
        let used = self.enrol.used_at;
        let restarting = used.is_some_and(|t| now.saturating_duration_since(t) < RESTARTS_IN);
        let here = self.listed(&b.port);
        let gone = b.listed.is_some() && here.is_none() && !restarting;
        // One known by its serial number can't be anything else.
        let back = same_device(here, b.listed.as_ref()) && here == b.listed.as_ref();
        if let Some(b) = self.enrol.board.as_mut() {
            b.lost = (b.lost || gone) && !back;
        }
    }

    /// The ports a display may be on: USB ones, and any typed in.
    fn port_names(&self) -> Vec<String> {
        let e = &self.enrol;
        let mut names: Vec<String> = Vec::new();
        let usb = e.ports.iter().filter(|p| p.usb).map(|p| &p.name);
        for name in usb.chain(&e.typed) {
            // One typed in may have been plugged in since.
            if !names.iter().any(|n| same_port(n, name)) {
                names.push(name.clone());
            }
        }
        names
    }

    fn answer(&self, port: &str) -> Option<&Result<UsbDisplay, UsbError>> {
        let mut said = self.enrol.answers.iter();
        said.find(|(p, _)| same_port(p, port)).map(|(_, a)| &a.said)
    }

    /// Whether what is on this port is being asked about now, so that nothing else may use it.
    pub(super) fn port_in_use(&self, port: &str) -> bool {
        self.probing.as_ref().is_some_and(|p| same_port(&p.port, port))
    }

    pub fn port_state(&self, port: &str) -> PortState {
        if self.port_in_use(port) {
            return PortState::Checking;
        }
        if !self.port_names().iter().any(|p| same_port(p, port)) {
            return PortState::Away;
        }
        match self.answer(port) {
            None if self.asks(port) >= ASKS => PortState::Unsteady,
            None => PortState::Checking,
            Some(Ok(d)) if d.provisioned => PortState::SetUp(d.device.clone()),
            Some(Ok(d)) => PortState::New(d.device.clone()),
            Some(Err(UsbError::Port(why))) => PortState::Failed(why.clone()),
            Some(Err(UsbError::NoAnswer)) => PortState::Silent { answered: false },
            Some(Err(_)) => PortState::Silent { answered: true },
        }
    }

    /// The ports to choose from.
    pub fn port_rows(&self) -> Vec<PortRow> {
        let e = &self.enrol;
        let row = |name: String| PortRow {
            description: match e.ports.iter().find(|p| same_port(&p.name, &name)) {
                Some(p) => p.description.clone(),
                None => "Typed in".into(),
            },
            state: self.port_state(&name),
            chosen: e.port.as_ref().is_some_and(|p| same_port(p, &name)),
            name,
        };
        self.port_names().into_iter().map(row).collect()
    }

    /// Ports that aren't USB, where a display isn't expected. They aren't asked anything.
    pub fn other_ports(&self) -> Vec<String> {
        let other = self.enrol.ports.iter().filter(|p| !p.usb);
        other
            .filter(|p| !self.enrol.typed.iter().any(|t| same_port(t, &p.name)))
            .map(|p| p.name.clone())
            .collect()
    }

    /// Whether the ports have been listed since the wizard opened.
    pub fn ports_listed(&self) -> bool {
        self.enrol.listed_at.is_some()
    }

    pub fn choose_port(&mut self, port: &str) {
        if self.working() {
            return;
        }
        self.clear_said();
        self.enrol.port = Some(port.to_string());
        self.enrol.chose = true;
        if let Some(s) = &mut self.enrol.stopped {
            s.chose = true;
        }
        if self.enrol.stage == EnrolStage::Ready {
            self.note_board();
        }
    }

    /// Whether to say what to try when a display isn't found: a port gave no answer, or none is chosen.
    pub fn needs_port_tips(&self) -> bool {
        // The board was found, and isn't the one.
        if self.stopped_here().is_some() {
            return false;
        }
        let quiet = |r: &PortRow| matches!(r.state, PortState::Silent { .. } | PortState::Unsteady);
        self.ports_listed() && (self.enrol.port.is_none() || self.port_rows().iter().any(quiet))
    }

    /// Chooses a port until the person has: a display that answers, or whatever is on the only port.
    /// Anything else could be someone's printer, so that is theirs to choose. Once they have chosen one, no
    /// other is ever chosen for them. A port that is only restarting stays chosen.
    fn choose_for_them(&mut self) {
        if self.enrol.stage != EnrolStage::Find {
            return;
        }
        let rows = self.port_rows();
        let away = |p: &String| !rows.iter().any(|r| same_port(&r.name, p));
        let restarting = |p: &String| away(p) && (self.answer(p).is_some() || self.port_in_use(p));
        if self.enrol.port.as_ref().is_some_and(restarting) {
            return;
        }
        let only = rows.len() == 1 && !self.enrol.answers.keys().any(restarting);
        if self.enrol.port.as_ref().is_some_and(away) {
            self.enrol.port = None;
        }
        if self.enrol.chose {
            return;
        }
        // Which of several is to be reinstalled is the person's to say.
        let several = !only && self.enrol.display.is_some();
        let new = rows.iter().find(|r| matches!(r.state, PortState::New(_)));
        let set_up = rows.iter().find(|r| matches!(r.state, PortState::SetUp(_)));
        let best = new
            .or(set_up)
            .filter(|_| !several)
            .or(rows.first().filter(|_| only));
        self.enrol.port = best.map(|r| r.name.clone());
    }

    /// Asks again what is on the port chosen.
    pub fn check_again(&mut self) {
        let Some(port) = self.enrol.port.clone() else {
            return;
        };
        self.clear_said();
        if self.stopped_here().is_some() {
            self.forget_stopped();
        }
        self.enrol.answers.retain(|p, _| !same_port(p, &port));
        // However often it was asked before, it is asked once more.
        let asks = self.asks(&port).min(ASKS - 1);
        self.set_asks(&port, asks);
    }

    /// Puts the port typed in on the list, and chooses it.
    pub fn use_typed_port(&mut self) {
        let port = self.listed_port(&self.enrol.other_port.text);
        if port.is_empty() || self.working() {
            return;
        }
        if !self.port_names().iter().any(|p| same_port(p, &port)) {
            self.enrol.typed.push(port.clone());
        }
        self.enrol.other_port.clear();
        self.choose_port(&port);
    }

    /// What the display being set up last said it is: at the port, or else on its card.
    fn hardware_here(&self) -> Option<&DeviceInfo> {
        let answered = self.enrol.port.as_ref().and_then(|p| self.answer(p));
        match answered {
            Some(Ok(d)) => Some(&d.device),
            _ => {
                let id = self.enrol.display.as_ref()?;
                self.displays().iter().find(|d| d.id == *id)?.device.as_ref()
            }
        }
    }

    /// The port chosen, if a display with this firmware answered there.
    pub(super) fn answered_port(&self) -> Option<&str> {
        let port = self.enrol.port.as_deref()?;
        matches!(self.answer(port), Some(Ok(_))).then_some(port)
    }

    /// Whether firmware is for the hardware of the display being set up. `None` when that isn't known.
    pub fn fits_here(&self, device_type: &str, revisions: &[String]) -> Option<bool> {
        let info = self.hardware_here()?;
        Some(info.device_type == device_type && revisions.contains(&info.hardware_revision))
    }

    // ---- waiting ------------------------------------------------------------------------------------

    /// Setup details have gone to a display on this port, or to a file: it is the one to wait for.
    pub(super) fn wait_for_it(
        &mut self,
        port: Option<&str>,
        how: String,
        device: Option<DeviceInfo>,
        now: Instant,
    ) {
        self.details_out(port);
        // The worker made the code for these, no later than now.
        let until = self.hub_now(now).map(|n| n.plus_seconds(CODE_LASTS));
        for o in self.names_out.iter_mut().filter(|o| o.until.is_none()) {
            o.until = until;
        }
        // It took these, so any other name that may have arrived is another display's.
        let called = self.called();
        self.let_go(|o| o.name != called);
        self.enrol.stage = EnrolStage::Waiting { how };
        self.enrol.why = None;
        self.enrol.device = device;
        self.enrol.waiting_since = Some(now);
    }

    /// Whether to look for the display among those that join: its details went to it, or may have.
    /// One just installed on that isn't finished is told of by [`Model::joined_meanwhile`].
    pub(super) fn awaiting(&self) -> bool {
        match self.enrol.stage {
            EnrolStage::Waiting { .. } => true,
            EnrolStage::Ready | EnrolStage::Form => {
                self.names_out.iter().any(|o| o.ours) && self.pending_firmware.is_none()
            }
            _ => false,
        }
    }

    /// The name in the setup details, which is what the hub calls the display once it joins.
    fn called(&self) -> String {
        let typed = || self.enrol.name.trimmed().to_string();
        self.enrol.called.clone().unwrap_or_else(typed)
    }

    /// Setup details have just gone out, or may have arrived though no answer said so.
    pub(super) fn details_out(&mut self, port: Option<&str>) {
        let name = self.called();
        let until = self.enrol.bundle.as_ref().map(|b| b.enrolment.expires_at);
        let code = match until {
            Some(_) => self.enrol.details,
            None => self.next_number(),
        };
        let grant = self.enrol.grant.clone();
        let same = |o: &&mut NameOut| o.ours && o.name == name && o.port.as_deref() == port;
        if let Some(o) = self.names_out.iter_mut().find(same) {
            // New details under the same name: a display that joined since the first ones may still be it.
            (o.code, o.until) = (code, until);
            if let Some(grant) = grant.filter(|g| !o.grants.contains(g)) {
                o.grants.push(grant);
            }
            return;
        }
        self.names_out.push(NameOut {
            known: self.enrol.known.clone(),
            code,
            grants: grant.into_iter().collect(),
            used_by: None,
            until,
            device: port.and_then(|p| self.board_listed(p)),
            port: port.map(str::to_string),
            ours: true,
            name,
        });
    }

    /// The names out for the display being set up, sent to this port or to any: what to look for.
    fn ours<'a>(&'a self, port: Option<&'a str>) -> impl Iterator<Item = &'a NameOut> {
        let there = move |o: &&NameOut| match (port, &o.port) {
            (None, _) => true,
            (Some(port), Some(p)) => same_port(p, port),
            _ => false,
        };
        self.names_out.iter().filter(|o| o.ours).filter(there)
    }

    /// The codes sent to this port for it.
    pub(super) fn codes_sent(&self, port: &str) -> Vec<u32> {
        self.ours(Some(port)).map(|o| o.code).collect()
    }

    /// Those names in words, if there are any: "Desk or Hall".
    pub fn names_sent(&self, port: Option<&str>) -> Option<String> {
        let mut names: Vec<&str> = Vec::new();
        for o in self.ours(port) {
            if !names.contains(&o.name.as_str()) {
                names.push(&o.name);
            }
        }
        (!names.is_empty()).then(|| names.join(" or "))
    }

    /// The codes to ask the hub about, by its ids: those that a display may have, and that nothing is known to
    /// have used.
    pub(super) fn codes_to_ask(&self) -> Vec<String> {
        let joined = matches!(self.enrol.stage, EnrolStage::Joined { .. });
        let mut ask: Vec<String> = Vec::new();
        let unused = |o: &&NameOut| o.used_by.is_none() && !(o.ours && joined);
        for grant in self.names_out.iter().filter(unused).flat_map(|o| &o.grants) {
            if !ask.contains(grant) {
                ask.push(grant.clone());
            }
        }
        // Its board is remembered only once the hub has named the display, however else that was worked out.
        for out in self.boards_out.iter().filter(|b| b.known().is_some()) {
            if !ask.contains(&out.grant) {
                ask.push(out.grant.clone());
            }
        }
        ask
    }

    /// Takes what the hub said of those: the display that used each, by the code's id. One it doesn't name
    /// may not have been used, or couldn't be asked about, so nothing is made of that.
    pub(super) fn note_used(&mut self, used: &HashMap<String, String>) {
        for i in 0..self.names_out.len() {
            let Some(id) = self.names_out[i].grants.iter().find_map(|g| used.get(g)) else {
                continue;
            };
            for o in &mut self.names_out {
                if o.grants.iter().any(|g| used.get(g) == Some(id)) {
                    o.used_by = Some(id.clone());
                } else if !o.known.contains(id) {
                    // So it is no other that is waited for, whatever its name.
                    o.known.push(id.clone());
                }
            }
        }
    }

    /// Whether the hub has said which display the wizard is waiting for.
    fn told_which(&self) -> bool {
        self.ours(None).any(|o| o.used_by.is_some())
    }

    /// The displays that may have joined with details sent to this port.
    pub(super) fn joined_from<'a>(&'a self, port: &'a str) -> impl Iterator<Item = &'a DisplayView> {
        let displays = self.displays().iter();
        displays.filter(move |d| self.ours(Some(port)).any(|o| o.may_be(d)))
    }

    /// Whether another display was given this name before, and is still to join.
    fn name_is_shared(&self, name: &str) -> bool {
        self.names_out.iter().any(|o| !o.ours && o.name == name)
    }

    /// The wizard is about to let go of a display, or of these names for it: one that joins later under such
    /// a name isn't the next one set up.
    fn let_go(&mut self, which: impl Fn(&NameOut) -> bool) {
        for o in self.names_out.iter_mut().filter(|o| o.ours) {
            o.ours = !which(o);
        }
    }

    /// The wizard is about to close, or to start on another display.
    pub(super) fn note_outstanding(&mut self) {
        if matches!(self.enrol.stage, EnrolStage::Joined { .. }) {
            self.names_out.retain(|o| !o.ours);
        }
        self.let_go(|_| true);
        // It may have joined already, and couldn't be told from another then.
        if let Some(last) = &self.last {
            let (displays, now) = (last.displays.clone(), last.status.now);
            self.settle_names(&displays, now);
        }
    }

    /// Forgets the names of displays the wizard has let go of, once each has joined or can't any more.
    fn settle_names(&mut self, displays: &[DisplayView], now: Timestamp) {
        let mut i = 0;
        while i < self.names_out.len() {
            let o = &mut self.names_out[i];
            let until = *o.until.get_or_insert_with(|| now.plus_seconds(CODE_LASTS));
            let joined = displays.iter().find(|d| o.may_be(d));
            // One with the name being waited for may be that one, so it settles nothing yet.
            let certain = o.used_by.is_some();
            let settles = !o.ours && {
                let name = &self.names_out[i].name;
                certain || !self.ours(None).any(|o| o.name == *name)
            };
            match joined {
                Some(d) if settles => {
                    let o = self.names_out.remove(i);
                    // A code works once, wherever else its details were sent.
                    self.names_out
                        .retain(|other| other.name != o.name || other.code != o.code);
                    for o in &mut self.names_out {
                        if !o.known.contains(&d.id) {
                            o.known.push(d.id.clone());
                        }
                    }
                    self.enrol.known.push(d.id.clone());
                    self.code_used(&o);
                    i = 0;
                }
                None if !self.names_out[i].ours && until.seconds_until(now) > 0 => {
                    let o = self.names_out.remove(i);
                    self.code_ran_out(o.code);
                }
                _ => i += 1,
            }
        }
    }

    /// A display joined with this code, or with another that is still out under the same name: then which one isn't
    /// known, and those left with either are done only once the rest of them have joined too. It is known if the
    /// hub said which display used it.
    fn code_used(&mut self, used: &NameOut) {
        let others = self
            .names_out
            .iter()
            .filter(|o| used.used_by.is_none() && o.name == used.name);
        let mut either: Vec<u32> = others.map(|o| o.code).collect();
        if either.is_empty() {
            self.change_left(|left| left.retain(|l| !l.codes.contains(&used.code)));
            return;
        }
        either.push(used.code);
        for l in &mut self.left {
            if l.codes.iter().any(|c| either.contains(c)) {
                l.codes.retain(|c| !either.contains(c));
                l.codes.extend(&either);
            }
        }
    }

    /// Nothing can join with this code any more. A display left with no other surely isn't set up.
    fn code_ran_out(&mut self, code: u32) {
        self.change_left(|left| {
            for l in left.iter_mut().filter(|l| l.codes.contains(&code)) {
                l.codes.retain(|c| *c != code);
                if l.codes.is_empty() {
                    l.says = guidance::left_unfinished(&l.name, false);
                }
            }
        });
    }

    /// Firmware has just gone on this device, which erased any details and gave it all it was left without.
    pub(super) fn erased(&mut self, device: Option<&PortInfo>) {
        self.names_out.retain(|o| !same_device(o.device.as_ref(), device));
        self.change_left(|left| left.retain(|l| !same_device(l.device.as_ref(), device)));
    }

    /// Looks for the display waited for among those the hub now has, and at which left earlier have joined.
    pub(super) fn look_for_joined(&mut self, displays: &[DisplayView], now: Timestamp) {
        let had = self.may_have_joined();
        self.settle_names(displays, now);
        let sending = matches!(self.enrol.stage, EnrolStage::Ready | EnrolStage::Form);
        if sending && !had && self.joined_among(displays) {
            // Most likely it has its details, so what went wrong with sending them is over.
            self.notice = self.whats_left();
        }
        if !self.awaiting() {
            return;
        }
        // With more than one that could be it, or another that is still to join under that name, the app
        // can't say that any of them is.
        let name = match self.may_be_it(displays)[..] {
            [d] if self.told_which() || !self.name_is_shared(&d.name) => d.name.clone(),
            _ => return,
        };
        if !matches!(self.enrol.stage, EnrolStage::Waiting { .. }) {
            // What went wrong with sending is over, and what was being typed isn't needed.
            self.clear_said();
            self.notice = self.whats_left();
            self.enrol.ssid.clear();
            self.enrol.password.clear();
        }
        self.enrol.stage = EnrolStage::Joined { name };
        self.enrol.bundle = None;
        self.enrol.why = None;
        self.pending_firmware = None;
    }

    // ---- what is left undone ------------------------------------------------------------------------

    /// Notes that the display just installed on is left without all it needs, beside any noted before, and
    /// says so. `codes` are those that may have reached it.
    pub(super) fn leave_undone(&mut self, says: Guidance, name: &str, codes: Vec<u32>) {
        let device = self.enrol.watch.listed();
        self.left
            .retain(|l| !same_device(l.device.as_ref(), device.as_ref()));
        self.left.push(Left {
            says,
            name: name.to_string(),
            codes,
            device,
        });
        self.notice = self.whats_left();
    }

    /// Says what is left undone, after anything that is still to be read.
    pub(super) fn say_whats_left_too(&mut self) {
        let Some(left) = self.whats_left() else { return };
        match &mut self.notice {
            Some(n) if n.title == left.title || n.detail.contains(&left.title) => {}
            Some(n) => n.detail = format!("{}\n\n{}. {}", n.detail, left.title, left.detail.trim_start()),
            None => self.notice = Some(left),
        }
    }

    /// What every display left undone still needs, the latest first.
    pub(super) fn whats_left(&self) -> Option<Guidance> {
        let mut left = self.left.iter().rev().map(|l| &l.says);
        let mut says = left.next()?.clone();
        for older in left {
            says.detail = format!(
                "{}\n\n{}. {}",
                says.detail,
                older.title,
                older.detail.trim_start()
            );
        }
        Some(says)
    }

    /// Changes what is left undone, in what is being said too.
    fn change_left(&mut self, change: impl FnOnce(&mut Vec<Left>)) {
        let told = self.says_whats_left();
        change(&mut self.left);
        if told {
            self.notice = self.whats_left();
        }
    }

    /// The person has read the notice. What it said is left undone needn't be said again.
    pub fn dismiss_notice(&mut self) {
        let Some(n) = self.notice.take() else { return };
        self.left
            .retain(|l| n.title != l.says.title && !n.detail.contains(&l.says.title));
    }

    // ---- which one it is ----------------------------------------------------------------------------

    /// The displays among these that may be the one being waited for, once checked in: the one that the hub says
    /// used its code, or else those new since its details went, with the name in them, of the kind that took them.
    pub(super) fn may_be_it<'a>(&self, displays: &'a [DisplayView]) -> Vec<&'a DisplayView> {
        let same_kind = |d: &DisplayView| match (&d.device, &self.enrol.device) {
            (Some(has), Some(sent)) => {
                has.device_type == sent.device_type && has.hardware_revision == sent.hardware_revision
            }
            _ => true,
        };
        let told = self.told_which();
        let is_it = |d: &&DisplayView| {
            let mut out = self.ours(None).filter(|o| !told || o.used_by.is_some());
            out.any(|o| o.may_be(d)) && d.last_seen_at.is_some() && (told || same_kind(d))
        };
        displays.iter().filter(is_it).collect()
    }

    /// How many displays that joined since could be the one being waited for, when the app can't tell: more
    /// than one, or one whose name also went to another display that is still to join.
    pub fn several_joined(&self) -> Option<usize> {
        self.several_among(self.displays())
    }

    /// Whether one or more displays have joined that may be the one being set up, though the app can't say
    /// that it is: then there is most likely nothing left to send.
    pub fn may_have_joined(&self) -> bool {
        self.joined_among(self.displays())
    }

    fn joined_among(&self, displays: &[DisplayView]) -> bool {
        let installed = self.pending_firmware.as_ref().is_some_and(|p| {
            let sent = |d: &DisplayView| self.ours(Some(&p.port)).any(|o| o.may_be(d));
            displays.iter().any(sent)
        });
        installed || self.several_among(displays).is_some()
    }

    fn several_among(&self, displays: &[DisplayView]) -> Option<usize> {
        if !self.awaiting() {
            return None;
        }
        let may = self.may_be_it(displays);
        let doubt = may.len() > 1 || (!self.told_which() && may.iter().any(|d| self.name_is_shared(&d.name)));
        doubt.then_some(may.len())
    }

    // ---- taking the place of the one it was --------------------------------------------------------

    /// What an install on this port would take over: from the display whose menu it was started from, or, once
    /// it is being set up again, from the one it was to replace before. The question before an install and the
    /// install itself both go by this.
    pub(super) fn place_to_take(&self, port: &str) -> Option<Place> {
        // It is known to be still in use, so what is on the port is another.
        if self.enrol.beside.is_some() {
            return None;
        }
        if self.enrol.display.is_some() {
            return self.place_on(port);
        }
        self.place_still_to_take(Some(port)).cloned()
    }

    /// The first step's words for a reinstall started from a display's menu. The board may be changed after
    /// they are read, so taking its place is said only of that display itself, while it is still set up.
    pub fn reinstall_words(&self) -> Option<String> {
        let id = self.enrol.display.as_ref()?;
        let port = self.enrol.port.as_deref().unwrap_or_default();
        let here = self.displays().iter().find(|d| d.id == *id);
        let plug = here.map_or("the display", |d| d.name.as_str());
        let after = match (self.place_to_take(port), here) {
            (Some(place), _) => format!(
                "If the display you plug in is {0} and it is still set up, it {1}.",
                place.name,
                place.taken()
            ),
            (None, Some(d)) => format!(
                "{} comes back as a new card with every page ticked, and you can then remove the old card.",
                d.name
            ),
            // Its old card has gone already.
            (None, None) => "It comes back as a new card with every page ticked.".into(),
        };
        Some(format!(
            "Plug {plug} into this computer with a USB cable. This installs its Display firmware again from the \
             start, with its maker's trusted firmware keys, so it can update over Wi-Fi. {after}"
        ))
    }

    /// What the display on this port would take over, for a reinstall started from a display's menu: the hub
    /// gives the new one the old one's name and pages, and removes the old one. Not when what answered on the
    /// port can't be that display: another board, or one that isn't set up. A port that gave no answer says
    /// nothing either way, so the question before the install says what happens if it isn't.
    fn place_on(&self, port: &str) -> Option<Place> {
        let id = self.enrol.display.as_ref()?;
        if !self.hub_at_least(DISPLAYS_HUB) {
            return None;
        }
        let d = self.displays().iter().find(|d| d.id == *id)?;
        let set_up = !matches!(self.answer(port), Some(Ok(on_usb)) if !on_usb.provisioned);
        if !(set_up && self.may_be_board_of(d, port)) {
            return None;
        }
        let pages = self.last.as_ref()?.ticks.get(id).cloned()?;
        Some(Place {
            id: id.clone(),
            name: d.name.clone(),
            pages,
        })
    }

    /// The name the display keeps, while its old place on the hub is taken: the hub gives it that name, whatever
    /// is typed.
    pub fn name_kept(&self) -> Option<&str> {
        let port = self.enrol.port.as_deref();
        let place = if self.installs() {
            self.place_to_take(port.unwrap_or_default())
        } else {
            self.place_still_to_take(port).cloned()
        };
        let id = place?.id;
        Some(&self.displays().iter().find(|d| d.id == id)?.name)
    }

    /// The display that was to be replaced is still in use: it keeps its place, and this one is another.
    pub(super) fn keep_both(&mut self, old: Option<String>) {
        let e = &mut self.enrol;
        (e.place, e.replaces, e.beside) = (None, None, old);
    }

    /// Once this display has checked in: the name of the one whose place it was to take, if that is still in use, so
    /// that this one was added beside it.
    pub fn added_beside(&self) -> Option<&str> {
        let e = &self.enrol;
        if !matches!(e.stage, EnrolStage::Joined { .. }) {
            return None;
        }
        if let Some(old) = &e.beside {
            return Some(old);
        }
        // The hub leaves it alone too, if it checked in only after the setup details were made.
        let (place, old) = (e.place.as_ref()?, e.replaces.as_ref()?);
        let d = self.displays().iter().find(|d| d.id == place.id)?;
        (old.since.is_some() && checked_in_since(d, old.since)).then_some(d.name.as_str())
    }

    // ---- which board it is, by the codes remembered on this computer -------------------------------

    /// What the board is checked against, for a reinstall started from a display's card, or for setting that
    /// display up again after one: the codes remembered for the displays on this hub.
    /// `None` for Add a display. The one place that reads the record.
    pub(super) fn board_guard(&self) -> Option<BoardGuard> {
        let codes = self.chip_codes.get(&self.hub.as_ref()?.spki_sha256);
        let e = &self.enrol;
        let again = e.replaces.as_ref();
        let id = e.display.as_ref().or(again.map(|r| &r.id))?;
        // What it was called, should its card go from the hub meanwhile.
        let place = e.place.as_ref().or(e.asked_place.as_ref());
        let name = place
            .filter(|p| p.id == *id)
            .map_or(e.name.trimmed(), |p| &p.name);
        let name = if name.is_empty() { "that display" } else { name };
        // Set up again, the board may be on the hub already with the code it was given before: as one that joined
        // since that install began, or that the hub says used it.
        let may_be_it = |d: &DisplayView| {
            let since = |r: &Replaced| r.since.is_none_or(|t| t.seconds_until(d.enrolled_at) >= 0);
            again.is_some_and(since) || self.ours(None).any(|o| o.used_by.as_ref() == Some(&d.id))
        };
        Some(BoardGuard::new(id, name, self.displays(), codes, may_be_it))
    }

    /// The code that what is on this port gave.
    fn code_on(&self, port: &str) -> Option<&ChipCode> {
        self.answer(port)?.as_ref().ok()?.chip_code.as_ref()
    }

    /// Why a reinstall can't go on with the board on the port chosen, if it has said that it is another one, or an
    /// install has just found so. An install checks again, whatever the board said.
    pub fn wrong_board(&self) -> Option<InstallError> {
        if let Some(e) = self.stopped_here() {
            return Some(e.clone());
        }
        let port = self.enrol.port.as_deref()?;
        self.board_guard()?.stops(self.code_on(port))
    }

    /// Whether the board on this port has said that it is the display being reinstalled.
    pub(super) fn is_the_one(&self, port: &str) -> bool {
        let guard = self.board_guard();
        guard.is_some_and(|g| g.which(self.code_on(port)) == BoardIs::Same)
    }

    /// What to say of the board on the port chosen, if it is known to be the display being reinstalled: its name and
    /// pages stay only if it takes its old place.
    pub fn the_one_words(&self) -> Option<String> {
        let port = self.enrol.port.as_deref()?;
        if !self.is_the_one(port) {
            return None;
        }
        Some(match self.place_to_take(port) {
            Some(place) => place.kept_words(),
            None => format!("This is {}.", self.display_name(self.enrol.display.as_ref()?)),
        })
    }

    /// The code that the display on this port gave of itself, if that can be compared with one worked out from the
    /// chip: another maker's firmware may work it out in a way of its own.
    pub(super) fn board_by_itself(&self, port: &str) -> Option<ChipCode> {
        own_code(self.answer(port)?.as_ref().ok()?)
    }

    /// The code of the board that has just taken its setup details on this port, if it can be known.
    pub(super) fn board_that_took(&mut self, port: &str, display: &UsbDisplay) -> Option<ChipCode> {
        // Only the board installed on, in sight ever since, has the code worked out then.
        if self.keys_may_go(port) {
            return firmware::code_to_keep(self.enrol.chip_code.take(), display);
        }
        own_code(display)
    }

    /// The latest setup details went to this board, or may have if it hasn't `taken` them. If they went to more than
    /// one, or to one that isn't known, the hub's answer won't say which board the display is.
    pub(super) fn details_on(&mut self, board: Option<ChipCode>, taken: bool, now: Instant) {
        let Some(grant) = self.enrol.grant.clone() else {
            return;
        };
        if let Some(out) = self.boards_out.iter_mut().find(|b| b.grant == grant) {
            out.taken |= taken;
            if out.board != board {
                out.board = None;
            }
            return;
        }
        let made = self.enrol.bundle.as_ref().map(|b| b.enrolment.expires_at);
        self.boards_out.push(BoardOut {
            until: made.or_else(|| self.hub_now(now).map(|n| n.plus_seconds(CODE_LASTS))),
            grant,
            board,
            taken,
        });
    }

    /// Remembers the board of each display that the hub says used a setup code, and forgets the codes that have run
    /// out. The one place that adds to the record.
    pub(super) fn note_boards(&mut self, used: &HashMap<String, String>, now: Timestamp) {
        let Some(hub) = self.hub.as_ref().map(|h| h.spki_sha256.clone()) else {
            return;
        };
        for out in std::mem::take(&mut self.boards_out) {
            if let Some(display) = used.get(&out.grant) {
                let Some(code) = out.known().cloned() else {
                    continue;
                };
                // What it was before this is over.
                self.boards_out.retain(|b| b.board.as_ref() != Some(&code));
                settings::note_chip_code(&mut self.chip_codes, &hub, display, &code);
                self.chip_codes_unsaved.push(Learnt {
                    hub: hub.clone(),
                    display: display.clone(),
                    code,
                });
            } else {
                let until = out.until.unwrap_or_else(|| now.plus_seconds(CODE_LASTS));
                if until.seconds_until(now) <= 0 {
                    let until = Some(until);
                    self.boards_out.push(BoardOut { until, ..out });
                }
            }
        }
    }

    /// Saves what was learnt, once nothing else is running.
    pub fn save_chip_code_due(&mut self) -> Option<Op> {
        if self.busy.is_some() || self.chip_codes_unsaved.is_empty() {
            return None;
        }
        let Learnt { hub, display, code } = self.chip_codes_unsaved.remove(0);
        self.start(Busy::SavingChipCode, Op::SaveChipCode { hub, display, code })
    }

    /// Whether what answered on this port, if anything did, is the same kind of board as this display.
    fn may_be_board_of(&self, d: &DisplayView, port: &str) -> bool {
        match (self.answer(port), &d.device) {
            (Some(Ok(on_usb)), Some(had)) => {
                had.device_type == on_usb.device.device_type
                    && had.hardware_revision == on_usb.device.hardware_revision
            }
            _ => true,
        }
    }

    /// The place of the display that was installed on again, while it hasn't been taken. Not if that display has
    /// checked in since, as another board was on the port then, nor for another kind of board.
    fn place_still_to_take(&self, port: Option<&str>) -> Option<&Place> {
        let (place, old) = (self.enrol.place.as_ref()?, self.enrol.replaces.as_ref()?);
        let d = self.displays().iter().find(|d| d.id == place.id)?;
        let can = place.id == old.id
            && self.hub_at_least(DISPLAYS_HUB)
            && !checked_in_since(d, old.since)
            && port.is_none_or(|port| self.may_be_board_of(d, port));
        can.then_some(place)
    }

    /// The display whose place the next setup details take, by its id. [`Model::place_warning`] says so before
    /// they are made.
    pub(super) fn takes_place_of(&self) -> Option<String> {
        let place = self.place_still_to_take(self.enrol.port.as_deref())?;
        Some(place.id.clone())
    }

    /// What to say beside the setup details, while making them takes another display's place on the hub. Before
    /// an install, the question says it.
    pub fn place_warning(&self) -> Option<String> {
        let place = self.place_still_to_take(self.enrol.port.as_deref())?;
        (!self.installs()).then(|| place.words("this display"))
    }

    /// The name of the display that has checked in, if it has the name and the pages it had before its firmware
    /// was installed again. Only what the hub now has counts, not what it was asked for.
    pub fn kept_its_place(&self) -> Option<&str> {
        let place = self.enrol.place.as_ref()?;
        if !matches!(self.enrol.stage, EnrolStage::Joined { .. }) {
            return None;
        }
        let id = self.ours(None).find_map(|o| o.used_by.as_ref())?;
        let old_gone = !self.displays().iter().any(|d| d.id == place.id);
        let d = self.displays().iter().find(|d| d.id == *id)?;
        let ticked = self.last.as_ref()?.ticks.get(id)?;
        let same_pages = ticked.len() == place.pages.len() && ticked.iter().all(|p| place.pages.contains(p));
        (old_gone && d.name == place.name && same_pages).then_some(d.name.as_str())
    }

    /// A display back from a reinstall, with its old place, for the gallery.
    #[cfg(feature = "dev-gallery")]
    pub fn back_in_its_place(&mut self, old: &str, new: &str) {
        self.open_reinstall(old);
        self.enrol.place = self.place_on("");
        self.enrol.grant = Some("code".into());
        self.details_out(None);
        self.note_used(&[("code".to_string(), new.to_string())].into());
        let name = self.display_name(old);
        if let Some(hub) = &mut self.last {
            for d in hub.displays.iter_mut().filter(|d| d.id == old) {
                d.id = new.to_string();
            }
            let ticks = hub.ticks.remove(old);
            hub.ticks.extend(ticks.map(|t| (new.to_string(), t)));
        }
        self.enrol.stage = EnrolStage::Joined { name };
    }

    /// Whether the steps of an install are what to show, not those of a display that keeps its firmware:
    /// only while the port in use is the one installed on.
    pub fn shows_install(&self) -> bool {
        let e = &self.enrol;
        if matches!(e.stage, EnrolStage::Installing { .. }) {
            return true;
        }
        let Some(p) = &self.pending_firmware else {
            return e.route == Route::Install;
        };
        let port = match &self.busy {
            Some(Busy::Sending { port, .. }) => Some(port),
            _ => e.port.as_ref(),
        };
        port.is_none_or(|port| same_port(port, &p.port))
    }

    /// How long the display has had for its first check-in, once that is long enough. One set up from a
    /// file may not have been given it yet, so that is never late.
    fn overdue(&self, now: Instant) -> Option<(Instant, Duration)> {
        let waiting = matches!(self.enrol.stage, EnrolStage::Waiting { .. })
            && self.enrol.route != Route::File
            && self.several_joined().is_none();
        let due = self.enrol.waiting_since.filter(|_| waiting)? + LATE_AFTER;
        (now >= due).then(|| (due, now.saturating_duration_since(due)))
    }

    /// Whether the display hasn't checked in though it has had long enough. The hub has to have said so
    /// since then.
    pub fn check_in_late(&self, now: Instant) -> bool {
        let answered = |due| self.answered_at.is_some_and(|t| t >= due);
        self.overdue(now)
            .is_some_and(|(due, _)| self.online != Some(false) && answered(due))
    }

    /// Whether the display has had long enough, but the hub hasn't answered since, so that the app can't
    /// tell whether it has checked in.
    pub fn check_in_unknown(&self, now: Instant) -> bool {
        self.overdue(now).is_some_and(|(_, over)| {
            !self.check_in_late(now) && (self.online == Some(false) || over >= HUB_GRACE)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{connected, display, ts};
    use super::*;
    use crate::field::FieldId;
    use crate::firmware::tests::usb_package;
    use crate::firmware::{Bundled, OFFICIAL_BOARD};
    use crate::guidance::Next;
    use crate::model::{Confirm, Failure, Outcome, Refresh};
    use hub_client::ClientError;
    use hub_core::api::EnrolmentGrant;

    fn port(name: &str) -> PortInfo {
        PortInfo {
            name: name.into(),
            description: "USB, Kea".into(),
            usb: true,
            device: None,
        }
    }

    fn info() -> DeviceInfo {
        DeviceInfo {
            device_type: "desk".into(),
            firmware_version: "1.0.0".into(),
            hardware_revision: "simulated".into(),
            protocol_version: 1,
            firmware: None,
        }
    }

    fn new_display() -> Result<UsbDisplay, UsbError> {
        Ok(UsbDisplay {
            device: info(),
            provisioned: false,
            chip_code: None,
        })
    }

    fn set_up() -> Result<UsbDisplay, UsbError> {
        Ok(UsbDisplay {
            device: info(),
            provisioned: true,
            chip_code: None,
        })
    }

    /// The app's timer, with these ports plugged in and `said` on each. Gives the ports that were asked.
    fn look(
        m: &mut Model,
        now: Instant,
        ports: &[&str],
        said: impl Fn(&str) -> Result<UsbDisplay, UsbError>,
    ) -> Vec<String> {
        let mut asked = Vec::new();
        while let Some(op) = m.port_work(now) {
            let news = match op {
                PortOp::List => PortNews::List(ports.iter().map(|p| port(p)).collect()),
                PortOp::Probe(port) => {
                    asked.push(port.clone());
                    PortNews::Probe {
                        said: said(&port),
                        port,
                    }
                }
            };
            m.port_news(news, now);
        }
        asked
    }

    fn silent(_: &str) -> Result<UsbDisplay, UsbError> {
        Err(UsbError::NoAnswer)
    }

    fn opened() -> (Model, Instant) {
        let (mut m, now) = connected(vec![]);
        m.open_enrol();
        (m, now)
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn grant() -> EnrolmentGrant {
        EnrolmentGrant {
            secret: "s".repeat(22),
            expires_at: ts("2026-11-10T20:10:00Z"),
            identity: hub_core::api::HubIdentity {
                certificate_pem: "-----BEGIN CERTIFICATE-----\nx\n-----END CERTIFICATE-----\n".into(),
                spki_sha256: "ab".repeat(32),
                server_name: hub_protocol::provisioning::HUB_SERVER_NAME.into(),
            },
            id: None,
        }
    }

    #[test]
    fn a_port_is_asked_once_and_again_only_when_it_comes_back() {
        let (mut m, now) = opened();
        assert_eq!(look(&mut m, now, &["COM5", "COM6"], silent), ["COM5", "COM6"]);
        for i in 1..20 {
            assert!(look(&mut m, now + secs(2 * i), &["COM5", "COM6"], silent).is_empty());
        }
        // Unplugged for a while, then back, and another with it.
        let later = now + secs(60);
        assert!(look(&mut m, later, &["COM6"], silent).is_empty());
        assert_eq!(m.port_rows().len(), 1, "it has left the list");
        assert_eq!(
            look(&mut m, later + secs(2), &["COM5", "COM6", "COM7"], silent),
            ["COM5", "COM7"]
        );
        // Only the person has a quiet one asked again.
        m.choose_port("COM5");
        m.check_again();
        assert_eq!(look(&mut m, later + secs(2), &["COM5"], silent), ["COM5"]);
    }

    #[test]
    fn a_board_that_restarts_when_its_port_opens_isnt_asked_for_ever() {
        let (mut m, now) = opened();
        let (mut asked, mut away) = (0, 0);
        // It goes each time it is asked, and is back some seconds after.
        for i in 0..60 {
            let here: &[&str] = if away == 0 { &["COM5"] } else { &[] };
            away = u64::saturating_sub(away, 1);
            if !look(&mut m, now + secs(2 * i), here, silent).is_empty() {
                asked += 1;
                away = 3;
            }
        }
        assert_eq!(asked, 1);
    }

    #[test]
    fn ports_are_looked_at_only_while_one_is_being_chosen_and_nothing_uses_one() {
        let (mut m, now) = connected(vec![]);
        assert!(m.port_work(now).is_none(), "the wizard isn't open");
        m.open_enrol();
        assert_eq!(m.port_work(now), Some(PortOp::List));
        assert_eq!(m.port_work(now), None, "one list at a time");
        m.port_news(PortNews::List(vec![port("COM5"), port("COM6")]), now);
        assert_eq!(m.port_work(now), Some(PortOp::Probe("COM5".into())));
        // The list goes on while that takes its time, but no second port is asked.
        assert_eq!(m.port_work(now + LIST_EVERY), Some(PortOp::List));
        assert_eq!(m.port_work(now + LIST_EVERY), None);
        m.port_news(PortNews::List(vec![port("COM5"), port("COM6")]), now);

        // Closed: the question goes on, so another dialog waits for it, and doesn't take its answer.
        m.close_enrol();
        assert!(m.port_work(now + secs(9)).is_none());
        m.open_enrol();
        look(&mut m, now + secs(9), &["COM5"], silent);
        assert_eq!(m.port_state("COM5"), PortState::Checking);
        m.port_news(
            PortNews::Probe {
                port: "COM5".into(),
                said: new_display(),
            },
            now,
        );
        assert_eq!(m.port_work(now + secs(9)), Some(PortOp::Probe("COM5".into())));
        m.port_news(
            PortNews::Probe {
                port: "COM5".into(),
                said: new_display(),
            },
            now,
        );

        // The next step, then something using a port.
        m.find_go_on();
        assert_eq!(m.enrol.stage, EnrolStage::Form);
        let list = || PortNews::List(vec![port("COM5"), port("COM6")]);
        assert_eq!(m.port_work(now + secs(50)), Some(PortOp::List), "in case it goes");
        m.port_news(list(), now + secs(50));
        assert_eq!(m.port_work(now + secs(50)), None, "nothing is asked there");
        m.enrol.stage = EnrolStage::Ready;
        assert_eq!(m.port_work(now + secs(60)), Some(PortOp::List), "to send again");
        m.port_news(list(), now + secs(60));
        assert_eq!(m.port_work(now + secs(60)), None, "nothing is asked there");
        for busy in [
            Busy::Sending {
                port: "COM5".into(),
                keys: None,
            },
            Busy::Installing { port: "COM5".into() },
        ] {
            m.busy = Some(busy);
            assert!(m.port_work(now + secs(90)).is_none());
        }
        // Nor for a file, which no port is chosen for.
        m.busy = None;
        m.save_as_file();
        m.enrol.stage = EnrolStage::Ready;
        assert!(m.port_work(now + secs(90)).is_none());
    }

    #[test]
    fn a_port_being_asked_is_never_used_by_anything_else() {
        let (mut m, now) = opened();
        m.port_work(now);
        m.port_news(PortNews::List(vec![port("COM5")]), now);
        assert!(matches!(m.port_work(now), Some(PortOp::Probe(_))));
        m.enrol.bundle = Some(
            serde_json::from_str(include_str!(
                "../../../../protocol/v1/examples/device/provisioning-bundle.json"
            ))
            .unwrap(),
        );
        m.enrol.stage = EnrolStage::Ready;
        assert!(m.send_usb("COM5").is_none());
        assert!(m.notice.as_ref().unwrap().title.contains("still checking COM5"));
        m.take_loaded(usb_package("esp32s3", false).0);
        m.enrol.ssid.set("Home");
        m.ask_install("COM5");
        assert!(m.confirm.is_none());
        m.ask_install("COM6");
        assert!(matches!(m.confirm, Some(Confirm::Install { .. })));
        m.confirm_no();
        // Disconnecting doesn't stop the question either.
        m.finish(Ok(Outcome::Forgotten), now);
        assert!(m.port_in_use("COM5"));
        m.port_news(
            PortNews::Probe {
                port: "COM5".into(),
                said: new_display(),
            },
            now,
        );
        assert!(!m.port_in_use("COM5"));
    }

    #[test]
    fn what_answers_decides_the_next_step() {
        let next = |said: fn(&str) -> Result<UsbDisplay, UsbError>| {
            let (mut m, now) = opened();
            assert_eq!(m.find_next(), FindNext::Nothing);
            look(&mut m, now, &["COM5"], said);
            assert_eq!(m.enrol.port.as_deref(), Some("COM5"), "the only one");
            m
        };
        // It runs this firmware: straight to its details.
        let mut m = next(|_| new_display());
        assert_eq!(m.find_next(), FindNext::Details);
        m.find_go_on();
        assert!(m.enrol.stage == EnrolStage::Form && !m.installs());
        // No answer, or none this app understands: firmware first.
        for said in [
            silent,
            |_: &str| Err(UsbError::Incompatible(9)),
            |_: &str| Err(UsbError::Unexpected),
        ] {
            let mut m = next(said);
            assert_eq!(m.find_next(), FindNext::Install);
            m.find_go_on();
            assert_eq!(m.enrol.stage, EnrolStage::Choose, "no firmware came with the app");
        }
        // It would refuse new details, or can't be opened. Firmware may still go on it.
        for said in [|_: &str| set_up(), |_: &str| Err(UsbError::Port("in use".into()))] {
            let mut m = next(said);
            assert_eq!(m.find_next(), FindNext::CheckAgain);
            m.find_go_on();
            assert_eq!(m.find_next(), FindNext::Nothing, "being asked again");
            assert_eq!(m.enrol.stage, EnrolStage::Find);
            look(&mut m, Instant::now(), &["COM5"], said);
            m.find_install();
            assert!(m.enrol.stage == EnrolStage::Choose && m.installs());
        }
    }

    #[test]
    fn the_official_firmware_is_chosen_to_start_with_unless_it_is_for_other_hardware() {
        let go = |hardware: &'static str| {
            let (m, now) = connected(vec![]);
            let (loaded, _) = usb_package("esp32s3", false);
            let mut m = m.with_bundled(Some(Bundled {
                loaded,
                board: OFFICIAL_BOARD,
            }));
            m.open_enrol();
            m.port_work(now);
            m.port_news(PortNews::List(vec![port("COM5")]), now);
            m.port_work(now);
            let mut said = set_up().unwrap();
            said.device.hardware_revision = hardware.into();
            m.port_news(
                PortNews::Probe {
                    port: "COM5".into(),
                    said: Ok(said),
                },
                now,
            );
            m.find_install();
            m
        };
        let mut m = go("simulated");
        assert!(m.enrol.stage == EnrolStage::Form && m.enrol.loaded.is_some());
        // Another can still be chosen, or not after all.
        m.choose_again();
        assert_eq!(m.enrol.stage, EnrolStage::Choose);
        m.go_back();
        assert!(m.enrol.stage == EnrolStage::Form && m.enrol.loaded.is_some());

        let mut m = go("some-other-board");
        assert!(m.enrol.stage == EnrolStage::Choose && m.enrol.loaded.is_none());
        m.use_bundled();
        let words = m.wrong_hardware().unwrap();
        assert!(words.contains("the hardware of the display on COM5"), "{words}");
    }

    #[test]
    fn what_a_port_said_before_a_stopped_install_isnt_believed_after_it() {
        use crate::firmware::{BoardError, InstallError};
        let (mut m, now) = opened();
        look(&mut m, now, &["COM5"], |_| new_display());
        m.find_install();
        m.take_loaded(usb_package("esp32s3", false).0);
        m.enrol.ssid.set("Home");
        m.submit_details();
        assert!(matches!(m.confirm_yes(), Some(Op::Install(_))));
        assert!(m.port_work(now + secs(60)).is_none());
        let lost = InstallError::Board {
            error: BoardError::Lost("cable".into()),
            erased: true,
        };
        m.finish(Err(Failure::Install(lost)), now);
        assert_eq!(m.enrol.stage, EnrolStage::Form, "to try again");
        m.go_back();
        assert_eq!(m.find_next(), FindNext::Nothing);
        assert_eq!(look(&mut m, now, &["COM5"], silent), ["COM5"]);
        assert_eq!(m.find_next(), FindNext::Install);
    }

    #[test]
    fn a_port_is_chosen_for_them_only_when_it_can_only_be_that_one() {
        // A display among other things.
        let (mut m, now) = opened();
        let said = |p: &str| if p == "COM6" { new_display() } else { silent(p) };
        look(&mut m, now, &["COM5", "COM6"], said);
        assert_eq!(m.enrol.port.as_deref(), Some("COM6"));
        // Nothing answered: one may be a printer, and installing would erase it.
        let (mut m, now) = opened();
        look(&mut m, now, &["COM5", "COM6"], silent);
        assert_eq!(m.enrol.port, None);
        // The person's choice stays, and once that port goes no other is chosen for them.
        m.choose_port("COM5");
        look(&mut m, now + secs(60), &["COM5", "COM7"], |_| new_display());
        assert_eq!(m.enrol.port.as_deref(), Some("COM5"));
        look(&mut m, now + secs(90), &["COM7"], |_| new_display());
        assert_eq!(m.enrol.port, None);
        // Which of two displays is to be reinstalled can't be told.
        m.open_reinstall("d");
        look(&mut m, now, &["COM5", "COM6"], |_| new_display());
        assert_eq!(m.enrol.port, None);
        m.choose_port("COM6");
        assert_eq!(m.find_next(), FindNext::Install, "whatever answers");
    }

    #[test]
    fn a_port_typed_in_is_listed_and_asked_and_only_usb_ones_are_asked_unbidden() {
        let (mut m, now) = opened();
        m.port_work(now);
        let mut built_in = port("COM1");
        built_in.usb = false;
        m.port_news(PortNews::List(vec![built_in]), now);
        assert!(m.port_work(now).is_none(), "it isn't USB");
        assert_eq!(m.other_ports(), ["COM1"]);
        m.enrol.other_port.set(" COM1 ");
        m.find_go_on();
        assert!(m.enrol.other_port.text.is_empty());
        assert!(m.other_ports().is_empty() && m.port_rows()[0].chosen);
        assert_eq!(m.port_work(now), Some(PortOp::Probe("COM1".into())));
        m.port_news(
            PortNews::Probe {
                port: "COM1".into(),
                said: new_display(),
            },
            now,
        );
        assert_eq!(m.find_next(), FindNext::Details);
        // Typed again, it is the same one.
        m.enrol.other_port.set("COM1");
        m.use_typed_port();
        assert_eq!(m.port_rows().len(), 1);
    }

    /// A display that answered on COM5, with its details typed in and sent there.
    fn sent() -> (Model, Instant) {
        let (mut m, now) = opened();
        look(&mut m, now, &["COM5"], |_| new_display());
        m.find_go_on();
        assert!(m.submit_details().is_none(), "a network is always needed");
        assert_eq!(m.form_error().unwrap().at, Some(FieldId::Ssid));
        m.enrol.ssid.set("Home");
        assert!(matches!(m.submit_details(), Some(Op::NewEnrolment { .. })));
        m.finish(
            Ok(Outcome::Enrolment {
                grant: grant(),
                refresh: None,
            }),
            now,
        );
        let Some(Op::SendUsb { port, bundle, .. }) = m.first_send() else {
            panic!("sent by itself")
        };
        assert!(port == "COM5" && bundle.wifi.unwrap().ssid == "Home");
        m.finish(Ok(Outcome::Sent(new_display().unwrap())), now);
        assert!(matches!(m.enrol.stage, EnrolStage::Waiting { .. }));
        (m, now)
    }

    /// What the hub answers with these displays, by id and name, checked in, on this hardware.
    fn hub_has(m: &Model, displays: &[(&str, &str, &str)]) -> Refresh {
        let mut r = m.last.clone().unwrap();
        for (id, name, hardware) in displays {
            let mut d = display(id, name);
            d.last_seen_at = Some(r.status.now);
            d.device = Some(DeviceInfo {
                hardware_revision: (*hardware).into(),
                ..info()
            });
            r.displays.push(d);
        }
        r
    }

    #[test]
    fn details_that_got_no_answer_can_be_sent_again() {
        let (mut m, now) = opened();
        look(&mut m, now, &["COM5"], |_| new_display());
        m.find_go_on();
        m.enrol.ssid.set("Home");
        m.submit_details().unwrap();
        m.finish(
            Ok(Outcome::Enrolment {
                grant: grant(),
                refresh: None,
            }),
            now,
        );
        m.first_send().unwrap();
        m.finish(Err(Failure::Usb(UsbError::NoAnswer)), now);
        assert!(m.enrol.stage == EnrolStage::Ready && m.notice.is_some());
        assert!(m.first_send().is_none(), "not by itself");
        // It is said when its port has gone, and the choice waits for it.
        look(&mut m, now + secs(10), &["COM6"], silent);
        assert_eq!(m.port_gone(), Some("COM5"));
        assert!(!m.can_send() && m.send_chosen().is_none());
        look(&mut m, now + secs(20), &["COM5", "COM6"], silent);
        assert!(m.port_gone().is_none());
        assert!(matches!(m.send_chosen(), Some(Op::SendUsb { port, .. }) if port == "COM5"));
    }

    #[test]
    fn only_the_display_itself_checking_in_finishes_the_wizard() {
        let (mut m, now) = sent();
        let refreshed = |m: &mut Model, r| {
            m.refresh().unwrap();
            m.finish(Ok(Outcome::Refreshed(Some(r))), now);
        };
        // Another name, another kind of board with the same name, and one that hasn't checked in.
        let mut r = hub_has(&m, &[("a", "Kitchen", "simulated"), ("b", "Desk", "other-board")]);
        r.displays.push(display("c", "Desk"));
        refreshed(&mut m, r);
        assert!(matches!(m.enrol.stage, EnrolStage::Waiting { .. }));
        assert_eq!(m.several_joined(), None);
        // Two that could be it: the app can't say which, so it doesn't say either is.
        let (mut m, _) = sent();
        let r = hub_has(&m, &[("d", "Desk", "simulated"), ("e", "Desk", "simulated")]);
        refreshed(&mut m, r);
        assert!(matches!(m.enrol.stage, EnrolStage::Waiting { .. }));
        assert_eq!(m.several_joined(), Some(2));
        assert!(!m.check_in_late(now + LATE_AFTER));
        // The one.
        let (mut m, _) = sent();
        let r = hub_has(&m, &[("d", "Desk", "simulated")]);
        refreshed(&mut m, r);
        assert_eq!(m.enrol.stage, EnrolStage::Joined { name: "Desk".into() });
        // One there before its details went isn't it.
        let r = hub_has(&m, &[]);
        let (mut m, _) = sent();
        m.names_out[0].known = vec!["d".into()];
        refreshed(&mut m, r);
        assert!(matches!(m.enrol.stage, EnrolStage::Waiting { .. }));
    }

    /// Waiting for a display whose setup code the hub calls "g", on a hub that can say who used it.
    fn sent_with_id() -> (Model, Instant) {
        let (mut m, now) = sent();
        m.last.as_mut().unwrap().status.version = DISPLAYS_HUB.into();
        m.names_out[0].grants = vec!["g".into()];
        (m, now)
    }

    /// The hub's answer, once it has said which displays used which codes.
    fn told(m: &mut Model, used: &[(&str, &str)], r: Refresh, now: Instant) {
        let used = used.iter().map(|(g, d)| (g.to_string(), d.to_string()));
        m.note_used(&used.collect());
        refreshed(m, r, now);
    }

    #[test]
    fn the_hub_saying_which_display_used_the_code_settles_it() {
        // Of two alike, which the app couldn't tell apart by itself.
        let (mut m, now) = sent_with_id();
        assert_eq!(m.codes_to_ask(), ["g"]);
        let r = hub_has(&m, &[("d", "Desk", "simulated"), ("e", "Desk", "simulated")]);
        told(&mut m, &[("g", "e")], r, now);
        assert_eq!(m.enrol.stage, EnrolStage::Joined { name: "Desk".into() });
        assert!(m.codes_to_ask().is_empty(), "nothing is left to ask");
        // Whatever it is called by now, and not before it has checked in.
        let (mut m, now) = sent_with_id();
        let mut r = hub_has(&m, &[("e", "Study", "simulated")]);
        r.displays.last_mut().unwrap().last_seen_at = None;
        told(&mut m, &[("g", "e")], r, now);
        assert!(matches!(m.enrol.stage, EnrolStage::Waiting { .. }));
        let r = hub_has(&m, &[]);
        let mut r = r;
        r.displays.last_mut().unwrap().last_seen_at = Some(r.status.now);
        refreshed(&mut m, r, now);
        assert_eq!(m.enrol.stage, EnrolStage::Joined { name: "Study".into() });
    }

    #[test]
    fn a_display_that_used_another_code_isnt_taken_for_the_one_waited_for() {
        let (mut m, now) = sent_with_id();
        let mut other = m.names_out[0].clone();
        (other.ours, other.code, other.grants) = (false, 99, vec!["other".into()]);
        m.names_out.push(other);
        assert_eq!(m.codes_to_ask(), ["g", "other"]);
        let r = hub_has(&m, &[("e", "Desk", "simulated")]);
        told(&mut m, &[("other", "e")], r, now);
        assert!(matches!(m.enrol.stage, EnrolStage::Waiting { .. }));
        assert_eq!(m.several_joined(), None);
        // The other has joined, so only this one is asked about, and it is known when it comes.
        assert_eq!(m.codes_to_ask(), ["g"]);
        let r = hub_has(&m, &[("d", "Desk", "simulated")]);
        told(&mut m, &[("g", "d")], r, now);
        assert_eq!(m.enrol.stage, EnrolStage::Joined { name: "Desk".into() });
    }

    #[test]
    fn a_hub_that_cant_say_leaves_it_to_be_worked_out_as_before() {
        let (mut m, now) = sent_with_id();
        let r = hub_has(&m, &[("d", "Desk", "simulated")]);
        told(&mut m, &[], r, now);
        assert_eq!(m.enrol.stage, EnrolStage::Joined { name: "Desk".into() });
        assert_eq!(m.kept_its_place(), None);
    }

    #[test]
    fn details_made_again_leave_the_first_code_worth_asking_about() {
        let (mut m, now) = sent_with_id();
        m.enrol.grant = Some("h".into());
        m.details_out(Some("COM5"));
        m.details_out(Some("COM5"));
        assert_eq!(m.codes_to_ask(), ["g", "h"]);
        let r = hub_has(&m, &[("d", "Desk", "simulated")]);
        told(&mut m, &[("g", "d")], r, now);
        assert_eq!(m.enrol.stage, EnrolStage::Joined { name: "Desk".into() });
    }

    #[test]
    fn a_display_that_doesnt_check_in_can_be_found_again_without_erasing_it() {
        let (mut m, now) = sent();
        let r = hub_has(&m, &[]);
        refreshed(&mut m, r, now + LATE_AFTER);
        assert!(!m.check_in_late(now + LATE_AFTER - secs(1)));
        assert!(m.check_in_late(now + LATE_AFTER));
        m.enrol.replaces = Some(Replaced {
            id: "old".into(),
            since: None,
        });
        m.enrol.name.set("Hall");
        m.set_up_again();
        assert!(m.enrol.open && m.enrol.stage == EnrolStage::Find);
        assert_eq!(m.enrol.name.text, "Hall");
        assert_eq!(m.enrol.replaces.as_ref().unwrap().id, "old");
        assert!(m.enrol.bundle.is_none() && !m.installs());
        // A display set up from a file may not have it yet.
        let (mut m, now) = sent();
        m.enrol.route = Route::File;
        assert!(!m.check_in_late(now + LATE_AFTER));
    }

    #[test]
    fn a_reinstalls_first_step_says_what_the_erase_question_will() {
        let start = |version: &str, said: fn(&str) -> Result<UsbDisplay, UsbError>| {
            let (mut m, now) = opened();
            let mut r = hub_has(&m, &[("d", "Kitchen", "simulated")]);
            r.status.version = version.into();
            r.ticks.insert("d".into(), vec!["bus".into()]);
            m.last = Some(r);
            m.open_reinstall("d");
            (m, now, said)
        };
        // Its place is spoken of only when the question would name it, and a new card only when not.
        let keeps = |m: &Model| {
            let words = m.reinstall_words().expect("a reinstall");
            let port = m.enrol.port.as_deref().unwrap_or_default();
            let takes = m.place_to_take(port).is_some();
            assert_eq!(words.contains("comes back as a new card"), !takes, "{words}");
            assert_eq!(
                words.contains("it takes Kitchen's place on the hub, with the same name and pages"),
                takes,
                "{words}"
            );
            takes
        };
        // Before any board is there, then with one that may be it.
        let (mut m, now, said) = start(DISPLAYS_HUB, |_| set_up());
        assert!(keeps(&m));
        let words = m.reinstall_words().unwrap();
        assert!(words.contains("If the display you plug in is Kitchen and it is still set up"));
        look(&mut m, now, &["COM5"], said);
        m.choose_port("COM5");
        assert!(keeps(&m));
        // One whose settings were cleared, and another kind of board.
        let other = |_: &str| {
            set_up().map(|mut d| {
                d.device.device_type = "wall".into();
                d
            })
        };
        for said in [(|_| new_display()) as fn(&str) -> _, other] {
            let (mut m, now, said) = start(DISPLAYS_HUB, said);
            look(&mut m, now, &["COM5"], said);
            m.choose_port("COM5");
            assert!(!keeps(&m));
        }
        // An older hub can't do it.
        let (mut m, ..) = start("0.1.1", silent);
        assert!(!keeps(&m));
        assert!(m.reinstall_words().unwrap().contains("remove the old card"));
        // Removed from the hub meanwhile, it leaves no old card.
        m.last.as_mut().unwrap().status.version = DISPLAYS_HUB.into();
        m.last.as_mut().unwrap().displays.clear();
        assert!(!keeps(&m));
        assert!(!m.reinstall_words().unwrap().contains("old card"));
        // Nor are they for a display being added.
        m.open_enrol();
        assert_eq!(m.reinstall_words(), None);
    }

    #[test]
    fn installing_again_after_no_check_in_still_leaves_the_old_card_to_remove() {
        let (mut m, now) = sent();
        let old = Replaced {
            id: "old".into(),
            since: None,
        };
        m.enrol.replaces = Some(old.clone());
        m.set_up_again();
        look(&mut m, now, &["COM5"], silent);
        m.find_install();
        m.take_loaded(usb_package("esp32s3", false).0);
        m.enrol.ssid.set("Home");
        m.submit_details();
        assert!(matches!(m.confirm_yes(), Some(Op::Install(_))));
        assert_eq!(m.enrol.replaces, Some(old));
    }

    #[test]
    fn a_port_typed_in_before_it_was_plugged_in_is_listed_once() {
        let (mut m, now) = opened();
        m.enrol.other_port.set("COM5");
        m.use_typed_port();
        look(&mut m, now, &["COM5"], silent);
        assert_eq!(m.port_rows().len(), 1);
    }

    #[test]
    fn saving_a_file_leaves_the_wizard() {
        let (mut m, now) = opened();
        look(&mut m, now, &["COM5"], |_| new_display());
        m.enrol.name.set("Hall");
        m.save_as_file();
        assert!(m.enrol.open && m.enrol.route == Route::File && m.enrol.stage == EnrolStage::Form);
        assert!(m.enrol.name.text == "Hall" && !m.can_go_back());
        m.enrol.ssid.set("Home");
        m.submit_details().unwrap();
        m.finish(
            Ok(Outcome::Enrolment {
                grant: grant(),
                refresh: None,
            }),
            now,
        );
        assert!(m.first_send().is_none(), "nothing goes over USB");
        assert_eq!(m.enrol.stage, EnrolStage::Ready);
        m.save_bundle("setup.json".into()).unwrap();
        m.finish(Ok(Outcome::Saved("setup.json".into())), now);
        assert!(matches!(m.enrol.stage, EnrolStage::Waiting { .. }));
    }

    #[test]
    fn going_back_keeps_what_was_typed_and_closing_keeps_nothing() {
        let (mut m, now) = opened();
        look(&mut m, now, &["COM5"], |_| new_display());
        assert!(!m.can_go_back());
        m.find_go_on();
        m.enrol.password.set("correct horse");
        m.submit_details();
        assert!(m.form_error().is_some());
        m.go_back();
        assert!(m.enrol.stage == EnrolStage::Find && m.form_error().is_none());
        m.find_go_on();
        assert_eq!(m.enrol.password.text, "correct horse");
        // Not while the hub is making the details.
        m.enrol.ssid.set("Home");
        m.submit_details().unwrap();
        m.go_back();
        assert_eq!(m.enrol.stage, EnrolStage::Form);
        m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        assert_eq!(m.notice.as_ref().unwrap().next, Next::Retry);
        m.escape();
        assert!(!m.enrol.open && m.enrol.password.text.is_empty());
    }

    // ---- the first fix round ------------------------------------------------------------------------

    fn refreshed(m: &mut Model, r: Refresh, now: Instant) {
        m.refresh().unwrap();
        m.finish(Ok(Outcome::Refreshed(Some(r))), now);
    }

    fn enrolment(m: &mut Model, now: Instant) {
        let outcome = Outcome::Enrolment {
            grant: grant(),
            refresh: None,
        };
        m.finish(Ok(outcome), now);
    }

    /// A display that keeps its firmware, whose details were sent on COM5 and that ended like this.
    fn send_ended(e: UsbError) -> (Model, Instant) {
        let (mut m, now) = opened();
        look(&mut m, now, &["COM5"], |_| new_display());
        m.find_go_on();
        m.enrol.ssid.set("Home");
        m.submit_details().unwrap();
        enrolment(&mut m, now);
        m.first_send().unwrap();
        m.finish(Err(Failure::Usb(e)), now);
        (m, now)
    }

    /// An install on COM5 that worked, and its details weren't sent.
    fn keys_for_com5() -> (Model, Instant) {
        use crate::model::{AfterFlash, MakerName};
        let (mut m, now) = opened();
        look(&mut m, now, &["COM5"], silent);
        m.find_install();
        m.take_loaded(usb_package("esp32s3", false).0);
        m.enrol.ssid.set("Home");
        m.submit_details();
        assert!(matches!(m.confirm_yes(), Some(Op::Install(_))));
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
        assert!(m.pending_keys().is_some());
        (m, now)
    }

    #[test]
    fn a_match_on_a_name_that_went_out_before_cant_be_told_apart() {
        // The first Desk is still to join when the wizard closes, and another is set up under that name.
        let (mut m, now) = sent();
        m.escape();
        assert!(!m.enrol.open);
        let go = |m: &mut Model| {
            m.open_enrol();
            look(m, now, &["COM5"], |_| new_display());
            m.find_go_on();
            m.enrol.ssid.set("Home");
            m.submit_details().unwrap();
            enrolment(m, now);
            m.first_send().unwrap();
            m.finish(Ok(Outcome::Sent(new_display().unwrap())), now);
        };
        go(&mut m);
        let r = hub_has(&m, &[("a", "Desk", "simulated")]);
        refreshed(&mut m, r, now);
        assert!(
            matches!(m.enrol.stage, EnrolStage::Waiting { .. }),
            "it may be either"
        );
        assert_eq!(m.several_joined(), Some(1));
        // One has joined and one hasn't, so a third is in doubt too.
        m.escape();
        go(&mut m);
        let r = hub_has(&m, &[("b", "Desk", "simulated")]);
        refreshed(&mut m, r, now);
        assert!(matches!(m.enrol.stage, EnrolStage::Waiting { .. }));

        // Seen to join with no wizard waiting for it, the first is settled, and the next is told.
        let (mut m, _) = sent();
        m.escape();
        let r = hub_has(&m, &[("a", "Desk", "simulated")]);
        refreshed(&mut m, r, now);
        go(&mut m);
        let r = hub_has(&m, &[("b", "Desk", "simulated")]);
        refreshed(&mut m, r, now);
        assert_eq!(m.enrol.stage, EnrolStage::Joined { name: "Desk".into() });
    }

    #[test]
    fn what_was_left_undone_is_still_said_by_the_next_wizard_and_after_it() {
        let left = |m: &Model| m.notice.as_ref().is_some_and(|n| n.title.contains("COM9"));
        let elsewhere = || {
            let (mut m, now) = keys_for_com5();
            m.enrol.ssid.set("Home");
            m.submit_details().unwrap();
            enrolment(&mut m, now);
            m.enrol.other_port.set("COM9");
            m.send_chosen().unwrap();
            m.finish(Ok(Outcome::Sent(new_display().unwrap())), now);
            assert!(left(&m));
            (m, now)
        };
        // "Set it up again".
        let (mut m, _) = elsewhere();
        m.set_up_again();
        assert!(m.enrol.stage == EnrolStage::Find && left(&m));
        m.escape();
        assert!(!m.enrol.open && left(&m));
        // "Add another", which clears what it said by going on, but closing says it again.
        let (mut m, now) = elsewhere();
        m.open_enrol();
        assert!(left(&m));
        look(&mut m, now, &["COM5"], |_| new_display());
        m.find_go_on();
        assert!(m.enrol.stage == EnrolStage::Form && !left(&m));
        m.escape();
        assert!(left(&m));
    }

    #[test]
    fn details_that_may_have_arrived_are_never_said_not_to_have_been_sent() {
        for e in [UsbError::NoAnswer, UsbError::Stopped] {
            let (mut m, now) = send_ended(e);
            let said = m.notice.clone().unwrap().detail;
            assert!(said.contains("may have reached"), "{said}");
            // Nor by a refusal after that.
            m.send_chosen().unwrap();
            m.finish(Err(Failure::Usb(UsbError::AlreadyProvisioned)), now);
            assert!(m.notice.as_ref().unwrap().detail.contains("may have reached"));
            m.enrol.bundle.as_mut().unwrap().enrolment.expires_at = ts("2020-01-01T00:00:00Z");
            assert!(m.expire_setup(now));
            let n = m.notice.as_ref().unwrap();
            assert!(!n.title.contains("before they were sent"), "{}", n.title);
            assert!(n.detail.contains("may have reached"), "{}", n.detail);
        }
        // One that refused them has none.
        let (mut m, now) = send_ended(UsbError::StorageFailed("x".into()));
        assert!(!m.notice.as_ref().unwrap().detail.contains("may have reached"));
        m.enrol.bundle.as_mut().unwrap().enrolment.expires_at = ts("2020-01-01T00:00:00Z");
        assert!(m.expire_setup(now));
        assert!(m.notice.as_ref().unwrap().title.contains("before they were sent"));
    }

    #[test]
    fn a_display_that_may_have_its_details_is_watched_for() {
        for expired in [false, true] {
            let (mut m, now) = send_ended(UsbError::Stopped);
            if expired {
                m.enrol.bundle.as_mut().unwrap().enrolment.expires_at = ts("2020-01-01T00:00:00Z");
                assert!(m.expire_setup(now));
            }
            let r = hub_has(&m, &[("d", "Desk", "simulated")]);
            refreshed(&mut m, r, now);
            assert_eq!(m.enrol.stage, EnrolStage::Joined { name: "Desk".into() });
            assert!(m.notice.is_none(), "what went wrong is over");
        }
        let (mut m, now) = send_ended(UsbError::StorageFailed("x".into()));
        let r = hub_has(&m, &[("d", "Desk", "simulated")]);
        refreshed(&mut m, r, now);
        assert_eq!(m.enrol.stage, EnrolStage::Ready, "it has none");
    }

    #[test]
    fn a_port_that_blinks_keeps_the_owners_choice_and_no_other_is_made_for_them() {
        let (mut m, now) = opened();
        look(&mut m, now, &["COM5", "COM7"], silent);
        m.choose_port("COM5");
        // Asking it restarted the board, and one listing misses it.
        look(&mut m, now + secs(2), &["COM7"], silent);
        assert_eq!(m.enrol.port.as_deref(), Some("COM5"));
        assert_eq!(m.find_next(), FindNext::Nothing, "not while it is away");
        m.find_go_on();
        m.find_install();
        assert_eq!(m.enrol.stage, EnrolStage::Find);
        look(&mut m, now + secs(4), &["COM5", "COM7"], silent);
        assert_eq!(m.find_next(), FindNext::Install);
        // Gone for good: nothing is chosen, rather than whatever is left.
        for i in 0..20 {
            look(&mut m, now + secs(6 + 2 * i), &["COM7"], |_| new_display());
            assert_ne!(m.enrol.port.as_deref(), Some("COM7"));
        }
        assert_eq!(m.enrol.port, None);

        // One chosen for them doesn't give way to another while it blinks either.
        let (mut m, now) = opened();
        look(&mut m, now, &["COM5"], silent);
        look(&mut m, now + secs(2), &["COM7"], silent);
        assert_eq!(m.enrol.port.as_deref(), Some("COM5"));
        look(&mut m, now + secs(20), &["COM7"], silent);
        assert_eq!(
            m.enrol.port.as_deref(),
            Some("COM7"),
            "it has gone, and they chose nothing"
        );
    }

    /// The same ports, with this device on COM5.
    fn with_device(device: &str) -> PortNews {
        let mut p = port("COM5");
        p.device = Some(device.into());
        PortNews::List(vec![p])
    }

    #[test]
    fn what_a_port_said_goes_with_the_device_that_said_it() {
        let (mut m, now) = opened();
        m.port_work(now);
        m.port_news(with_device("board"), now);
        assert_eq!(m.port_work(now), Some(PortOp::Probe("COM5".into())));
        let said = || PortNews::Probe {
            port: "COM5".into(),
            said: new_display(),
        };
        m.port_news(said(), now);
        assert_eq!(m.find_next(), FindNext::Details);
        // Swapped between two listings.
        m.port_work(now + secs(2));
        m.port_news(with_device("printer"), now + secs(2));
        assert_eq!(m.port_state("COM5"), PortState::Checking);
        assert_eq!(m.port_work(now + secs(2)), Some(PortOp::Probe("COM5".into())));
        // And swapped while it was being asked.
        m.port_work(now + secs(4));
        m.port_news(with_device("board"), now + secs(4));
        m.port_news(said(), now + secs(4));
        assert_eq!(m.port_state("COM5"), PortState::Checking);
    }

    #[test]
    fn nothing_is_erased_or_sent_on_a_port_that_isnt_what_was_chosen() {
        type Gone = fn() -> PortNews;
        let gone: [Gone; 2] = [|| PortNews::List(Vec::new()), || with_device("printer")];
        for then in gone {
            // Up to the details, with the ports still listed there.
            let details = |install: bool| {
                let (mut m, now) = opened();
                m.port_work(now);
                m.port_news(with_device("board"), now);
                m.port_work(now);
                let said = new_display();
                m.port_news(
                    PortNews::Probe {
                        port: "COM5".into(),
                        said,
                    },
                    now,
                );
                if install {
                    m.find_install();
                    m.take_loaded(usb_package("esp32s3", false).0);
                } else {
                    m.find_go_on();
                }
                m.enrol.ssid.set("Home");
                assert_eq!(m.port_work(now + secs(2)), Some(PortOp::List));
                (m, now + secs(2))
            };
            let back = |m: &Model| {
                assert_eq!(m.enrol.stage, EnrolStage::Find);
                assert!(
                    m.notice.as_ref().unwrap().title.contains("COM5"),
                    "{:?}",
                    m.notice
                );
                assert_ne!(m.find_next(), FindNext::Install);
                assert_ne!(m.find_next(), FindNext::Details);
                assert_eq!(m.enrol.ssid.text, "Home", "what was typed stays");
            };
            for install in [true, false] {
                let (mut m, now) = details(install);
                m.port_news(then(), now);
                assert!(m.submit_details().is_none() && m.confirm.is_none());
                back(&m);
            }
            // While the question is open.
            let (mut m, now) = details(true);
            m.submit_details();
            assert!(m.confirm.is_some());
            m.port_news(then(), now);
            assert!(m.confirm_yes().is_none() && m.confirm.is_none());
            back(&m);
            // While the hub makes the details: they aren't sent by themselves, and aren't lost.
            let (mut m, now) = details(false);
            m.submit_details().unwrap();
            m.port_news(then(), now);
            enrolment(&mut m, now);
            assert!(m.first_send().is_none());
            assert!(m.enrol.stage == EnrolStage::Ready && m.enrol.bundle.is_some());
            assert!(m.notice.as_ref().unwrap().title.contains("COM5"));
            assert!(!m.can_send(), "a port is for the owner to choose");
        }
    }

    #[test]
    fn a_missing_check_in_is_only_said_once_the_hub_has_answered_since() {
        let refused = || {
            Err(Failure::Client(ClientError::Status {
                status: 500,
                body: None,
            }))
        };
        let (mut m, now) = sent();
        let late = now + LATE_AFTER + secs(60);
        m.refresh().unwrap();
        m.finish(refused(), late);
        assert_ne!(m.online, Some(false), "it did answer something");
        assert!(!m.check_in_late(late) && m.check_in_unknown(late));
        // It answers, and the display isn't there.
        let r = hub_has(&m, &[]);
        refreshed(&mut m, r, late);
        assert!(m.check_in_late(late) && !m.check_in_unknown(late));
        // An answer from before then says nothing about now.
        let (mut m, now) = sent();
        let r = hub_has(&m, &[]);
        refreshed(&mut m, r, now + secs(10));
        assert!(!m.check_in_late(late) && m.check_in_unknown(late));
        assert!(!m.check_in_unknown(now + secs(60)), "it has had no time yet");
        let just = now + LATE_AFTER + secs(5);
        assert!(
            !m.check_in_unknown(just) && !m.check_in_late(just),
            "the next answer is on its way"
        );
    }

    #[test]
    fn both_ways_on_from_a_port_are_for_the_one_typed_in() {
        for install in [false, true] {
            let (mut m, now) = opened();
            look(&mut m, now, &["COM5"], |_| new_display());
            m.enrol.other_port.set("COM9");
            if install {
                m.find_install();
            } else {
                m.find_go_on();
            }
            assert_eq!(m.enrol.stage, EnrolStage::Find, "COM9 hasn't been asked");
            assert_eq!(m.enrol.port.as_deref(), Some("COM9"));
            assert!(m.enrol.other_port.text.is_empty(), "it has been taken");
        }
    }

    #[test]
    fn a_board_that_keeps_restarting_is_asked_three_times_by_itself() {
        let (mut m, now) = opened();
        let mut asked = 0;
        // Away for longer than it takes to settle, each time.
        for i in 0..40 {
            let here: &[&str] = if i % 10 == 0 { &["COM5"] } else { &[] };
            asked += look(&mut m, now + secs(2 * i), here, silent).len();
        }
        assert_eq!(asked, 3);
        let later = now + secs(200);
        assert!(look(&mut m, later, &["COM5"], silent).is_empty());
        m.choose_port("COM5");
        assert_eq!(m.find_next(), FindNext::CheckAgain);
        m.find_go_on();
        assert_eq!(look(&mut m, later, &["COM5"], silent), ["COM5"]);
        assert_eq!(m.find_next(), FindNext::Install);
        // A new wizard starts afresh.
        m.open_enrol();
        assert_eq!(look(&mut m, later, &["COM5"], silent), ["COM5"]);
    }

    #[test]
    fn a_setup_file_after_a_reinstall_still_leaves_the_old_card_to_remove() {
        let (mut m, _) = sent();
        let old = Replaced {
            id: "old".into(),
            since: None,
        };
        m.enrol.replaces = Some(old.clone());
        m.set_up_again();
        m.save_as_file();
        assert_eq!(m.enrol.replaces, Some(old));
    }

    #[test]
    fn the_first_list_of_ports_is_news_even_when_it_is_empty() {
        let (mut m, now) = opened();
        assert!(m.port_news(PortNews::List(Vec::new()), now));
        assert!(
            !m.port_news(PortNews::List(Vec::new()), now),
            "the same again isn't"
        );
    }

    #[test]
    fn a_port_cant_be_chosen_while_something_is_running() {
        let (mut m, now) = opened();
        look(&mut m, now, &["COM5", "COM6"], silent);
        m.choose_port("COM5");
        m.busy = Some(Busy::Enrolling);
        m.choose_port("COM6");
        assert_eq!(m.enrol.port.as_deref(), Some("COM5"));
    }

    #[test]
    fn the_steps_of_an_install_are_only_for_the_port_installed_on() {
        let (mut m, now) = keys_for_com5();
        assert!(m.shows_install());
        m.enrol.ssid.set("Home");
        m.submit_details().unwrap();
        enrolment(&mut m, now);
        m.send_usb("COM9").unwrap();
        assert!(!m.shows_install(), "nothing was erased on that one");
        m.finish(Err(Failure::Usb(UsbError::NoAnswer)), now);
        m.send_usb("COM5").unwrap();
        assert!(m.shows_install());
        m.finish(Ok(Outcome::Sent(new_display().unwrap())), now);
        assert!(m.shows_install());
    }

    #[test]
    fn only_the_dialog_for_a_file_can_save_one() {
        let (mut m, _) = send_ended(UsbError::NoAnswer);
        assert!(m.enrol.bundle.is_some());
        assert!(
            m.save_bundle("setup.json".into()).is_none(),
            "it was said to go over USB only"
        );
        let details = m.enrol.details;
        assert!(m
            .pick(crate::model::Picked::SetupFile("setup.json".into(), details))
            .is_none());
    }

    #[test]
    fn a_display_swapped_for_the_same_kind_while_nobody_looked_isnt_erased() {
        let (mut m, now) = opened();
        look(&mut m, now, &["COM5"], silent);
        m.find_install();
        m.take_loaded(usb_package("esp32s3", false).0);
        m.enrol.ssid.set("Home");
        // Away for a moment, as asking it may restart it: that is still the one chosen.
        look(&mut m, now + secs(2), &[], silent);
        look(&mut m, now + secs(4), &["COM5"], silent);
        m.submit_details();
        assert!(m.confirm.is_some());
        m.confirm_no();
        // Away again long after, and one listed just the same is there now.
        look(&mut m, now + secs(60), &[], silent);
        look(&mut m, now + secs(62), &["COM5"], silent);
        m.submit_details();
        assert!(m.confirm.is_none() && m.enrol.stage == EnrolStage::Find);
        assert_eq!(look(&mut m, now + secs(62), &["COM5"], silent), ["COM5"]);
        assert_eq!(m.enrol.port, None, "which to erase is for the owner to say again");
        m.choose_port("COM5");
        m.find_install();
        assert_eq!(m.enrol.stage, EnrolStage::Form);
        m.submit_details();
        assert!(m.confirm.is_some(), "with what was typed");
    }

    #[test]
    fn every_display_left_undone_is_told_of_until_it_is_finished() {
        let (mut m, now) = keys_for_com5();
        m.set_up_another();
        let said = |m: &Model| format!("{:?}", m.notice);
        assert!(said(&m).contains("Desk isn't set up yet"));
        look(&mut m, now, &["COM9"], silent);
        m.choose_port("COM9");
        m.find_install();
        m.take_loaded(usb_package("esp32s3", false).0);
        m.enrol.name.set("Hall");
        m.enrol.ssid.set("Home");
        m.online = Some(true);
        m.submit_details();
        assert!(matches!(m.confirm_yes(), Some(Op::Install(_))));
        let after = crate::model::AfterFlash::Hub(ClientError::Timeout);
        let installed = |after| Outcome::Installed {
            after,
            refresh: None,
            label: crate::model::MakerName::Done,
            grant: None,
            still_in_use: None,
            chip_code: None,
        };
        m.finish(Ok(installed(after)), now);
        m.set_up_another();
        for name in ["Desk isn't set up yet", "Hall isn't set up yet"] {
            assert!(said(&m).contains(name), "{}", said(&m));
        }
        m.escape();
        assert!(said(&m).contains("Desk isn't set up yet"));
        // Nor does an install on the same port end it, where nothing says that it is the same display.
        let (mut m, now) = keys_for_com5();
        m.set_up_another();
        look(&mut m, now, &["COM5"], silent);
        m.find_install();
        m.take_loaded(usb_package("esp32s3", false).0);
        m.enrol.ssid.set("Home");
        m.online = Some(true);
        m.submit_details();
        assert!(matches!(m.confirm_yes(), Some(Op::Install(_))));
        let sent = crate::model::AfterFlash::Sent(new_display().unwrap());
        m.finish(Ok(installed(sent)), now);
        m.escape();
        assert!(said(&m).contains("Desk isn't set up yet"));
        // The person's word does.
        m.dismiss_notice();
        assert!(m.notice.is_none());
        m.open_enrol();
        assert!(m.notice.is_none(), "{}", said(&m));
    }

    // ---- the second fix round -----------------------------------------------------------------------

    const KEA: &str = "303a:1001:F4:12:FA:00:00:01";
    const TUI: &str = "303a:1001:F4:12:FA:00:00:02";
    /// Two of these are listed alike.
    const NO_SERIAL: &str = "1a86:7523:";

    /// A list of ports, with these devices on them.
    fn plugged(m: &mut Model, now: Instant, on: &[(&str, &str)]) {
        let list = on.iter().map(|(name, device)| PortInfo {
            device: Some((*device).into()),
            ..port(name)
        });
        m.port_news(PortNews::List(list.collect()), now);
    }

    fn typed(m: &mut Model, name: &str) {
        m.enrol.name.set(name);
        m.enrol.ssid.set("Home");
    }

    fn installed(after: crate::model::AfterFlash, refresh: Option<Refresh>) -> Result<Outcome, Failure> {
        Ok(Outcome::Installed {
            after,
            refresh,
            label: crate::model::MakerName::Done,
            grant: None,
            still_in_use: None,
            chip_code: None,
        })
    }

    fn no_details() -> crate::model::AfterFlash {
        crate::model::AfterFlash::Hub(ClientError::Timeout)
    }

    fn took_them() -> crate::model::AfterFlash {
        crate::model::AfterFlash::Sent(new_display().unwrap())
    }

    /// Up to an install under way on a port with this device on it.
    fn installing(m: &mut Model, now: Instant, on: (&str, &str), name: &str) {
        plugged(m, now, &[on]);
        m.choose_port(on.0);
        m.enrol.answers.insert(
            on.0.into(),
            Answer {
                said: Err(UsbError::NoAnswer),
                at: now,
                listed: m.listed(on.0).cloned(),
            },
        );
        m.find_install();
        m.take_loaded(usb_package("esp32s3", false).0);
        // The hub has answered since any install before this one.
        m.online = Some(true);
        typed(m, name);
        m.online = Some(true);
        m.submit_details();
        assert!(matches!(m.confirm_yes(), Some(Op::Install(_))), "{:?}", m.notice);
    }

    /// Desk's firmware is on the board on COM5, and its details got no further than the app.
    fn desk_installed(device: &str) -> (Model, Instant) {
        let (mut m, now) = opened();
        installing(&mut m, now, ("COM5", device), "Desk");
        m.finish(installed(no_details(), None), now);
        plugged(&mut m, now + secs(2), &[("COM5", device)]);
        typed(&mut m, "Desk");
        m.submit_details().unwrap();
        enrolment(&mut m, now + secs(2));
        (m, now + secs(2))
    }

    /// Whether maker's keys go with the details sent to the port chosen.
    fn keys_go(m: &mut Model) -> bool {
        match m.send_chosen() {
            Some(Op::SendUsb { bundle, .. }) => bundle.firmware.is_some(),
            other => panic!("{other:?} {:?}", m.notice),
        }
    }

    fn said(m: &Model) -> String {
        format!("{:?}", m.notice)
    }

    /// Sent without the keys, the display they were for is said to be unfinished.
    fn ends_unfinished(mut m: Model, now: Instant) {
        assert!(!keys_go(&mut m), "another display may be there");
        m.finish(Ok(Outcome::Sent(new_display().unwrap())), now);
        for part in [
            "without its maker's trusted firmware keys",
            "Desk",
            "COM5",
            "over USB again",
        ] {
            assert!(said(&m).contains(part), "{part}: {}", said(&m));
        }
        m.escape();
        assert!(said(&m).contains("without its maker's trusted firmware keys"));
    }

    #[test]
    fn keys_dont_go_to_another_display_that_came_to_the_port_later() {
        for (first, then) in [(KEA, TUI), (NO_SERIAL, NO_SERIAL)] {
            let (mut m, now) = desk_installed(first);
            assert!(keys_go(&mut m));
            m.finish(Err(Failure::Usb(UsbError::StorageFailed("full".into()))), now);
            for i in 1..60 {
                plugged(&mut m, now + secs(2 * i), &[]);
            }
            let now = now + secs(120);
            plugged(&mut m, now, &[("COM5", then)]);
            // One listed otherwise is for the owner to choose again.
            if m.send_chosen().is_none() {
                m.choose_port("COM5");
            } else {
                m.finish(Err(Failure::Usb(UsbError::StorageFailed("full".into()))), now);
            }
            ends_unfinished(m, now);
        }
    }

    #[test]
    fn choosing_the_port_again_after_it_changed_doesnt_bring_the_keys_back() {
        let (mut m, now) = desk_installed(KEA);
        plugged(&mut m, now + secs(2), &[("COM5", TUI)]);
        assert!(m.send_chosen().is_none());
        assert!(said(&m).contains("unplugged or changed"));
        m.choose_port("COM5");
        ends_unfinished(m, now + secs(2));
        // Nor does the first one, once it has been away: what happened to it meanwhile isn't known.
        let (mut m, now) = desk_installed(KEA);
        plugged(&mut m, now + secs(2), &[("COM5", TUI)]);
        plugged(&mut m, now + secs(4), &[("COM5", KEA)]);
        ends_unfinished(m, now + secs(4));
    }

    #[test]
    fn a_display_listed_just_the_same_after_an_absence_doesnt_get_the_keys() {
        let (mut m, now) = desk_installed(NO_SERIAL);
        for i in 1..8 {
            plugged(&mut m, now + secs(2 * i), &[]);
        }
        plugged(&mut m, now + secs(16), &[("COM5", NO_SERIAL)]);
        ends_unfinished(m, now + secs(16));
        // Nor if nobody looked for as long, as when the computer slept.
        let (mut m, now) = desk_installed(NO_SERIAL);
        plugged(&mut m, now + secs(3600), &[("COM5", NO_SERIAL)]);
        ends_unfinished(m, now + secs(3600));
    }

    #[test]
    fn a_board_that_only_blinks_still_gets_its_keys() {
        for device in [KEA, NO_SERIAL] {
            let (mut m, now) = desk_installed(device);
            for i in 1..30 {
                let here: &[(&str, &str)] = if i % 4 == 0 { &[] } else { &[("COM5", device)] };
                plugged(&mut m, now + secs(2 * i), here);
            }
            plugged(&mut m, now + secs(60), &[("COM5", device)]);
            assert!(keys_go(&mut m));
        }
    }

    #[test]
    fn the_ports_are_watched_for_as_long_as_keys_wait() {
        let (mut m, now) = desk_installed(KEA);
        assert!(keys_go(&mut m));
        assert_eq!(
            m.port_work(now + secs(9)),
            Some(PortOp::List),
            "while they are sent"
        );
        plugged(&mut m, now + secs(9), &[("COM5", KEA)]);
        m.finish(Err(Failure::Usb(UsbError::StorageFailed("full".into()))), now);
        m.needs_pairing = true;
        assert_eq!(m.port_work(now + secs(12)), Some(PortOp::List), "with no hub");
    }

    // ---- names that are out

    /// Refreshes at this time, by the app's clock and the hub's.
    fn hub_says(m: &mut Model, now: Instant, displays: &[(&str, &str)]) {
        let list: Vec<(&str, &str, &str)> = displays.iter().map(|(i, n)| (*i, *n, "simulated")).collect();
        let mut r = hub_has(m, &list);
        r.status.now = m.hub_now(now).unwrap();
        refreshed(m, r, now);
    }

    /// Sets up the display on COM5, which keeps its firmware, up to how the send ends.
    fn set_up_as(m: &mut Model, now: Instant, name: &str, end: Result<(), UsbError>) {
        m.open_enrol();
        look(m, now, &["COM5"], |_| new_display());
        m.find_go_on();
        typed(m, name);
        m.submit_details().unwrap();
        let mut grant = grant();
        grant.expires_at = m.hub_now(now).unwrap().plus_seconds(600);
        m.finish(Ok(Outcome::Enrolment { grant, refresh: None }), now);
        m.first_send().unwrap();
        let end = end.map(|()| Outcome::Sent(new_display().unwrap()));
        m.finish(end.map_err(Failure::Usb), now);
    }

    fn checked_in(m: &Model) -> Option<&str> {
        match &m.enrol.stage {
            EnrolStage::Joined { name } => Some(name),
            _ => None,
        }
    }

    #[test]
    fn a_name_whose_code_has_run_out_is_forgotten() {
        for (after, told) in [(500, false), (700, true)] {
            let (mut m, now) = connected(vec![]);
            set_up_as(&mut m, now, "Desk", Ok(()));
            m.escape();
            hub_says(&mut m, now + secs(after), &[]);
            let now = now + secs(after + 5);
            set_up_as(&mut m, now, "Desk", Ok(()));
            hub_says(&mut m, now + secs(5), &[("b", "Desk")]);
            assert_eq!(checked_in(&m).is_some(), told, "{after}");
        }
        // One seen to join just before then has joined.
        let (mut m, now) = connected(vec![]);
        set_up_as(&mut m, now, "Desk", Ok(()));
        m.escape();
        hub_says(&mut m, now + secs(700), &[("a", "Desk")]);
        set_up_as(&mut m, now + secs(701), "Desk", Ok(()));
        hub_says(&mut m, now + secs(705), &[]);
        assert_eq!(checked_in(&m), None);
        hub_says(&mut m, now + secs(710), &[("b", "Desk")]);
        assert_eq!(checked_in(&m), Some("Desk"));
        // An install's code is made by the worker, and runs out all the same.
        let (mut m, now) = opened();
        installing(&mut m, now, ("COM5", KEA), "Desk");
        m.finish(installed(took_them(), None), now);
        m.escape();
        hub_says(&mut m, now + secs(5), &[]);
        hub_says(&mut m, now + secs(700), &[]);
        set_up_as(&mut m, now + secs(701), "Desk", Ok(()));
        hub_says(&mut m, now + secs(705), &[("b", "Desk")]);
        assert_eq!(checked_in(&m), Some("Desk"));
    }

    #[test]
    fn a_display_that_settles_an_earlier_name_isnt_taken_for_the_one_being_set_up() {
        let (mut m, now) = connected(vec![]);
        set_up_as(&mut m, now, "Desk", Ok(()));
        m.escape();
        m.open_enrol();
        installing(&mut m, now, ("COM6", TUI), "Desk");
        // The first joins while the second is being installed on.
        let mut r = hub_has(&m, &[("a", "Desk", "simulated")]);
        r.status.now = m.hub_now(now).unwrap();
        m.finish(installed(took_them(), Some(r)), now);
        hub_says(&mut m, now + secs(5), &[]);
        assert_eq!(checked_in(&m), None, "that was the first one");
        assert_eq!(m.several_joined(), None);
        hub_says(&mut m, now + secs(10), &[("b", "Desk")]);
        assert_eq!(checked_in(&m), Some("Desk"));
    }

    #[test]
    fn a_name_that_may_have_arrived_isnt_waited_for_on_another_display() {
        // By an install on another port.
        let (mut m, now) = connected(vec![]);
        set_up_as(&mut m, now, "Desk", Err(UsbError::NoAnswer));
        assert!(m.expire_setup(now + secs(601)));
        m.go_back();
        installing(&mut m, now, ("COM6", TUI), "Hall");
        m.finish(installed(took_them(), None), now);
        hub_says(&mut m, now + secs(5), &[("a", "Desk")]);
        assert_eq!(checked_in(&m), None);
        hub_says(&mut m, now + secs(10), &[("b", "Hall")]);
        assert_eq!(checked_in(&m), Some("Hall"));

        // By sending another name, to one that took it.
        let (mut m, now) = connected(vec![]);
        set_up_as(&mut m, now, "Desk", Err(UsbError::NoAnswer));
        assert!(m.expire_setup(now + secs(601)));
        typed(&mut m, "Hall");
        m.submit_details().unwrap();
        enrolment(&mut m, now);
        m.first_send().unwrap();
        m.finish(Ok(Outcome::Sent(new_display().unwrap())), now);
        hub_says(&mut m, now + secs(5), &[("a", "Desk")]);
        assert_eq!(checked_in(&m), None);
        hub_says(&mut m, now + secs(10), &[("b", "Hall")]);
        assert_eq!(checked_in(&m), Some("Hall"));
    }

    #[test]
    fn once_the_display_may_have_joined_how_to_send_again_isnt_said_any_more() {
        let (mut m, now) = desk_installed(KEA);
        m.send_chosen().unwrap();
        m.finish(Err(Failure::Usb(UsbError::NoAnswer)), now);
        let failed = m.notice.clone().expect("what went wrong");
        assert!(!m.may_have_joined());
        // Another display joining changes nothing.
        hub_says(&mut m, now + secs(5), &[("a", "Kitchen")]);
        assert!(!m.may_have_joined());
        assert_eq!(m.notice.as_ref(), Some(&failed));
        // One with the name sent does.
        hub_says(&mut m, now + secs(10), &[("b", "Desk")]);
        assert_eq!(m.enrol.stage, EnrolStage::Ready, "which one it is isn't known");
        assert!(m.may_have_joined());
        assert_eq!(m.notice, None);
        // Sending again after that has an answer of its own, which stays.
        m.send_chosen().unwrap();
        m.finish(Err(Failure::Usb(UsbError::AlreadyProvisioned)), now + secs(12));
        let failed = m.notice.clone().expect("what went wrong this time");
        hub_says(&mut m, now + secs(15), &[]);
        assert_eq!(m.notice, Some(failed));
    }

    #[test]
    fn a_name_that_was_on_a_board_erased_since_cant_join() {
        let (mut m, now) = connected(vec![]);
        m.open_enrol();
        installing(&mut m, now, ("COM5", KEA), "Desk");
        m.finish(installed(took_them(), None), now);
        m.open_enrol();
        installing(&mut m, now, ("COM5", KEA), "Desk");
        m.finish(installed(took_them(), None), now);
        hub_says(&mut m, now + secs(5), &[("b", "Desk")]);
        assert_eq!(checked_in(&m), Some("Desk"), "only this one has details");
    }

    #[test]
    fn what_to_look_for_is_the_name_that_may_have_its_details() {
        let (mut m, now) = connected(vec![]);
        set_up_as(&mut m, now, "Desk", Err(UsbError::NoAnswer));
        assert!(m.expire_setup(now + secs(601)));
        typed(&mut m, "Hall");
        m.submit_details().unwrap();
        enrolment(&mut m, now);
        m.first_send().unwrap();
        m.finish(Err(Failure::Usb(UsbError::StorageFailed("full".into()))), now);
        assert!(said(&m).contains("with the name Desk."), "{}", said(&m));
        m.send_chosen().unwrap();
        m.finish(Err(Failure::Usb(UsbError::Stopped)), now);
        assert!(said(&m).contains("with the name Desk or Hall."), "{}", said(&m));
    }

    // ---- what was left undone

    #[test]
    fn a_display_left_undone_is_told_of_by_every_wizard_after_it() {
        let (mut m, _) = keys_for_com5();
        m.escape();
        m.confirm_yes();
        for _ in 0..2 {
            assert!(!m.enrol.open && said(&m).contains("Desk isn't set up yet"));
            m.open_enrol();
            assert!(said(&m).contains("Desk isn't set up yet"));
            m.escape();
        }
    }

    #[test]
    fn a_display_left_undone_is_done_once_it_is_installed_on_again() {
        const LEFT: &str = "Desk isn't set up yet";
        let start = |device: &str| {
            let (mut m, now) = desk_installed(device);
            m.set_up_another();
            assert!(said(&m).contains(LEFT));
            (m, now)
        };
        // Its own board: only when that has worked.
        let (mut m, now) = start(KEA);
        installing(&mut m, now, ("COM5", KEA), "Desk");
        let changed = crate::firmware::InstallError::PortChanged;
        m.finish(Err(Failure::Install(changed)), now);
        m.escape();
        assert!(said(&m).contains(LEFT), "nothing was erased");
        m.open_enrol();
        installing(&mut m, now, ("COM9", KEA), "Desk");
        m.finish(installed(took_them(), None), now);
        m.escape();
        assert!(!said(&m).contains(LEFT), "whichever port it is on");
        // Another board on the same cable, and one that can't be told from it.
        for (first, then) in [
            (KEA, TUI),
            (NO_SERIAL, NO_SERIAL),
            ("10c4:ea60:0001", "10c4:ea60:0001"),
        ] {
            let (mut m, now) = start(first);
            installing(&mut m, now, ("COM5", then), "Hall");
            m.finish(installed(took_them(), None), now);
            m.escape();
            assert!(said(&m).contains(LEFT), "{then}");
        }
    }

    #[test]
    fn a_display_left_in_doubt_is_done_once_it_joins() {
        let (mut m, now) = desk_installed(KEA);
        keys_go(&mut m);
        m.finish(Err(Failure::Usb(UsbError::NoAnswer)), now);
        m.escape();
        m.confirm_yes();
        assert!(said(&m).contains("Desk may not be set up"));
        hub_says(&mut m, now, &[("k", "Kitchen")]);
        assert!(said(&m).contains("Desk may not be set up"));
        hub_says(&mut m, now, &[("a", "Desk")]);
        assert!(!said(&m).contains("Desk may not"), "{}", said(&m));
        m.open_enrol();
        assert!(!said(&m).contains("Desk may not"));
    }

    // ---- smaller

    #[test]
    fn a_board_known_by_its_serial_number_can_come_back() {
        for (device, asks) in [(KEA, true), (NO_SERIAL, false)] {
            let (mut m, now) = opened();
            plugged(&mut m, now, &[("COM5", device)]);
            m.choose_port("COM5");
            m.enrol.stage = EnrolStage::Form;
            m.enrol.route = Route::Install;
            m.note_board();
            plugged(&mut m, now + secs(60), &[]);
            plugged(&mut m, now + secs(62), &[("COM5", device)]);
            m.take_loaded(usb_package("esp32s3", false).0);
            typed(&mut m, "Desk");
            m.submit_details();
            assert_eq!(m.confirm.is_some(), asks, "{device}");
        }
    }

    #[test]
    fn another_device_on_a_port_is_asked_afresh() {
        let (mut m, now) = opened();
        plugged(&mut m, now, &[("COM5", KEA)]);
        m.set_asks("COM5", ASKS);
        plugged(&mut m, now + secs(20), &[]);
        plugged(&mut m, now + secs(40), &[("COM5", KEA)]);
        assert_eq!(m.asks("COM5"), ASKS, "the same one keeps going away");
        plugged(&mut m, now + secs(42), &[("COM5", TUI)]);
        assert_eq!(m.asks("COM5"), 0);
    }

    #[test]
    fn details_without_their_keys_arent_sent_before_the_person_has_been_told() {
        let (mut m, now) = opened();
        installing(&mut m, now, ("COM5", KEA), "Desk");
        m.finish(installed(no_details(), None), now);
        plugged(&mut m, now + secs(1), &[("COM5", KEA)]);
        typed(&mut m, "Desk");
        m.submit_details().unwrap();
        // Nobody looked for a minute, and it is listed as it was.
        let news = m.enrol.ports.clone();
        assert!(m.port_news(PortNews::List(news), now + secs(60)), "it shows");
        enrolment(&mut m, now + secs(60));
        assert!(m.first_send().is_none());
        assert!(m.enrol.stage == EnrolStage::Ready && m.can_send());
        ends_unfinished(m, now + secs(60));
    }

    #[test]
    fn the_board_is_watched_from_the_moment_its_firmware_is_in() {
        let away_for = |gap: u64| {
            let (mut m, now) = opened();
            installing(&mut m, now, ("COM5", KEA), "Desk");
            assert!(m.watching_ports() && m.port_work(now + secs(60)).is_none());
            // The worker says so, then asks the hub, which takes its time. It is listed otherwise by now.
            m.enrol.watch.begin(Moment::of(now + secs(60)));
            for i in (gap..60).step_by(2) {
                assert_eq!(m.port_work(now + secs(60 + i)), Some(PortOp::List));
                plugged(&mut m, now + secs(60 + i), &[("COM5", TUI)]);
            }
            m.finish(installed(no_details(), None), now + secs(120));
            plugged(&mut m, now + secs(121), &[("COM5", TUI)]);
            m.keys_may_go("COM5")
        };
        assert!(away_for(4) && !away_for(20));
    }

    #[test]
    fn a_code_that_went_to_two_ports_is_used_once() {
        let (mut m, now) = connected(vec![]);
        set_up_as(&mut m, now, "Desk", Err(UsbError::NoAnswer));
        look(&mut m, now + secs(5), &["COM5", "COM6"], silent);
        m.choose_port("COM6");
        m.send_chosen().unwrap();
        m.finish(Ok(Outcome::Sent(new_display().unwrap())), now);
        m.escape();
        hub_says(&mut m, now + secs(5), &[("a", "Desk")]);
        assert!(m.names_out.is_empty());
    }

    #[test]
    fn a_name_in_a_setup_file_is_out_too_until_its_code_runs_out() {
        for after in [500, 700] {
            let (mut m, now) = opened();
            m.save_as_file();
            typed(&mut m, "Desk");
            m.submit_details().unwrap();
            enrolment(&mut m, now);
            m.enrol.bundle.as_mut().unwrap().enrolment.expires_at = m.hub_now(now).unwrap().plus_seconds(600);
            m.save_bundle("setup.json".into()).unwrap();
            m.finish(Ok(Outcome::Saved("setup.json".into())), now);
            m.escape();
            hub_says(&mut m, now + secs(after), &[]);
            assert_eq!(m.names_out.is_empty(), after > 600);
        }
    }

    #[test]
    fn what_is_left_undone_outlives_the_pairing_and_goes_when_dismissed() {
        let (mut m, now) = desk_installed(KEA);
        m.refresh().unwrap();
        let revoked = ClientError::Status {
            status: 401,
            body: Some(hub_protocol::ErrorBody::new(
                hub_protocol::ErrorCode::TokenRevoked,
                "revoked",
            )),
        };
        m.finish(Err(Failure::Client(revoked)), now);
        assert!(m.needs_pairing && !m.enrol.open);
        assert_eq!(m.left.len(), 1);
        assert!(said(&m).contains("Desk isn't set up yet"), "{}", said(&m));
        // Another notice in between isn't what is dismissed.
        m.notice = Some(Guidance::done("Saved", ""));
        m.dismiss_notice();
        assert_eq!(m.left.len(), 1);
        m.notice = m.whats_left();
        m.dismiss_notice();
        assert!(m.left.is_empty());
    }

    #[test]
    fn what_is_left_undone_comes_back_after_the_hub_was_away() {
        let (mut m, now) = desk_installed(KEA);
        m.escape();
        m.confirm_yes();
        assert!(said(&m).contains("Desk isn't set up yet"), "{}", said(&m));
        let away = |m: &mut Model| {
            m.refresh().unwrap();
            m.finish(Err(Failure::Client(ClientError::Timeout)), now);
        };
        // The check that fails next says both, and the hub's return leaves what is still undone.
        away(&mut m);
        assert!(said(&m).contains("Can't reach the hub"), "{}", said(&m));
        assert!(said(&m).contains("Desk isn't set up yet"), "{}", said(&m));
        away(&mut m);
        hub_says(&mut m, now + secs(3), &[]);
        assert!(m.notice.is_some() && m.notice == m.whats_left(), "{}", said(&m));
        // Once dismissed it stays gone.
        m.dismiss_notice();
        away(&mut m);
        assert!(!said(&m).contains("Desk"), "{}", said(&m));
        hub_says(&mut m, now + secs(6), &[]);
        assert!(m.notice.is_none(), "{}", said(&m));
    }

    #[test]
    fn the_wizard_can_be_left_while_the_app_copies_its_firmware() {
        let (mut m, _) = opened();
        m.busy = Some(Busy::CopyingOfficial);
        assert!(m.can_leave());
        assert_eq!(m.find_main(), FindNext::Nothing, "going on waits");
        m.escape();
        assert!(!m.enrol.open);
        assert_eq!(m.busy, Some(Busy::CopyingOfficial), "it goes on");
        // So can one with a display left to finish, which asks first.
        let (mut m, _) = desk_installed(KEA);
        m.busy = Some(Busy::CopyingOfficial);
        m.escape();
        assert!(matches!(m.confirm, Some(Confirm::StopSetup { .. })));
        assert!(m.confirm_yes().is_none() && !m.enrol.open);
        // Anything else running still holds it.
        let (mut m, _) = opened();
        m.busy = Some(Busy::Uploading);
        assert!(!m.can_leave());
        m.escape();
        assert!(m.enrol.open);
    }

    /// Two displays left in doubt, both called Desk. The code of the second runs out `later` seconds after the
    /// first's.
    fn two_desks_in_doubt(later: u64) -> (Model, Instant) {
        let (mut m, start) = connected(vec![]);
        for (i, device) in [KEA, TUI].into_iter().enumerate() {
            let now = start + secs(later * i as u64);
            hub_says(&mut m, now, &[]);
            m.open_enrol();
            installing(&mut m, now, ("COM5", device), "Desk");
            m.finish(installed(no_details(), None), now);
            plugged(&mut m, now + secs(1), &[("COM5", device)]);
            typed(&mut m, "Desk");
            m.submit_details().unwrap();
            let mut grant = grant();
            grant.expires_at = m.hub_now(now).unwrap().plus_seconds(600);
            m.finish(Ok(Outcome::Enrolment { grant, refresh: None }), now);
            keys_go(&mut m);
            m.finish(Err(Failure::Usb(UsbError::NoAnswer)), now);
            m.set_up_another();
        }
        m.escape();
        assert_eq!(m.left.len(), 2);
        (m, start)
    }

    /// How many of the displays left are in doubt, and how many surely aren't set up.
    fn left_as(m: &Model) -> (usize, usize) {
        let titled = |t: &str| m.left.iter().filter(|l| l.says.title == t).count();
        (titled("Desk may not be set up"), titled("Desk isn't set up yet"))
    }

    #[test]
    fn a_display_that_joins_ends_nothing_while_it_could_be_either_of_two() {
        let (mut m, now) = two_desks_in_doubt(0);
        hub_says(&mut m, now + secs(5), &[("a", "Desk")]);
        assert_eq!(left_as(&m), (2, 0));
        hub_says(&mut m, now + secs(9), &[("a", "Desk"), ("b", "Desk")]);
        assert!(m.left.is_empty() && m.notice.is_none(), "{}", said(&m));
        assert!(m.names_out.is_empty());
        // Which it was is never known, if no other joins. The names go all the same.
        let (mut m, now) = two_desks_in_doubt(300);
        hub_says(&mut m, now + secs(305), &[("a", "Desk")]);
        hub_says(&mut m, now + secs(700), &[("a", "Desk")]);
        assert_eq!(left_as(&m), (2, 0));
        hub_says(&mut m, now + secs(1000), &[("a", "Desk")]);
        assert_eq!(left_as(&m), (2, 0));
        assert!(m.names_out.is_empty());
    }

    #[test]
    fn a_display_whose_code_has_run_out_isnt_set_up_whoever_joins_later() {
        let (mut m, now) = two_desks_in_doubt(300);
        hub_says(&mut m, now + secs(700), &[]);
        assert_eq!(left_as(&m), (1, 1));
        assert!(said(&m).contains("Desk isn't set up yet"), "{}", said(&m));
        // This can only be the second.
        hub_says(&mut m, now + secs(710), &[("b", "Desk")]);
        assert_eq!(left_as(&m), (0, 1));
        // One that isn't left at all, under the same name.
        set_up_as(&mut m, now + secs(720), "Desk", Ok(()));
        m.escape();
        hub_says(&mut m, now + secs(730), &[("b", "Desk"), ("c", "Desk")]);
        assert_eq!(left_as(&m), (0, 1));
    }

    #[test]
    fn what_is_left_undone_outlives_disconnecting_from_the_hub() {
        let (mut m, now) = desk_installed(KEA);
        m.set_up_another();
        m.escape();
        m.finish(Ok(Outcome::Forgotten), now);
        let n = m.notice.clone().unwrap();
        assert!(
            n.title.contains("Disconnected") && n.detail.contains("Desk isn't set up yet"),
            "{n:?}"
        );
        assert_eq!(m.left.len(), 1);
        m.dismiss_notice();
        assert!(m.left.is_empty());
    }

    #[test]
    fn a_name_lasts_from_when_the_install_ended() {
        let (mut m, now) = opened();
        installing(&mut m, now, ("COM5", KEA), "Desk");
        // The hub last answered before it began.
        m.finish(installed(took_them(), None), now + secs(400));
        m.escape();
        hub_says(&mut m, now + secs(700), &[]);
        assert_eq!(m.names_out.len(), 1);
        hub_says(&mut m, now + secs(1100), &[]);
        assert!(m.names_out.is_empty());
    }

    #[test]
    fn closing_the_wizard_adds_what_is_left_to_what_is_still_to_be_read() {
        let (mut m, now) = desk_installed(KEA);
        m.set_up_another();
        installing(&mut m, now, ("COM6", TUI), "Hall");
        m.finish(installed(took_them(), None), now);
        let kept = m.notice.clone().unwrap();
        for _ in 0..2 {
            m.enrol_closed();
            let n = m.notice.clone().unwrap();
            assert_eq!(n.title, kept.title);
            assert!(n.detail.starts_with(&kept.detail));
            assert_eq!(n.detail.matches("Desk isn't set up yet").count(), 1, "{n:?}");
        }
    }

    #[test]
    fn what_is_left_is_still_said_once_the_hub_is_back() {
        let (mut m, now) = desk_installed(KEA);
        m.set_up_another();
        m.notice = Some(Guidance {
            tone: crate::guidance::Tone::Problem,
            title: "The hub didn't answer".into(),
            detail: "Try again.".into(),
            next: crate::guidance::Next::Retry,
        });
        m.enrol_closed();
        assert!(said(&m).contains("The hub didn't answer") && said(&m).contains("Desk isn't set up yet"));
        let r = hub_has(&m, &[]);
        refreshed(&mut m, r, now);
        assert!(!said(&m).contains("The hub didn't answer"), "{}", said(&m));
        assert!(said(&m).contains("Desk isn't set up yet"), "{}", said(&m));
    }

    #[test]
    fn escape_dismisses_a_notice_as_its_button_does() {
        let (mut m, _) = desk_installed(KEA);
        m.set_up_another();
        m.escape();
        assert!(said(&m).contains("Desk isn't set up yet"));
        m.escape();
        assert!(m.notice.is_none());
        m.open_enrol();
        assert!(m.notice.is_none(), "{}", said(&m));
    }

    #[test]
    fn nobody_is_told_to_unplug_a_display_that_still_waits_for_its_keys() {
        for e in [
            || UsbError::Stopped,
            || UsbError::Unexpected,
            || UsbError::NoAnswer,
        ] {
            let sent = |m: &mut Model, now| {
                keys_go(m);
                m.finish(Err(Failure::Usb(e())), now);
                said(m)
            };
            let (mut m, now) = desk_installed(KEA);
            let words = sent(&mut m, now);
            assert!(m.keys_may_go("COM5") && !words.contains("nplug"), "{words}");
            // As the install itself ends.
            let (mut m, now) = opened();
            installing(&mut m, now, ("COM5", KEA), "Desk");
            let after = crate::model::AfterFlash::Usb {
                error: Some(e()),
                bundle: Box::new(
                    serde_json::from_str(include_str!(
                        "../../../../protocol/v1/examples/device/provisioning-bundle.json"
                    ))
                    .unwrap(),
                ),
            };
            m.finish(installed(after, None), now);
            assert!(
                m.keys_may_go("COM5") && !said(&m).contains("nplug"),
                "{}",
                said(&m)
            );
        }
        // With nothing to lose, it may help.
        let (mut m, now) = connected(vec![]);
        set_up_as(&mut m, now, "Desk", Err(UsbError::Stopped));
        assert!(said(&m).contains("Unplug it"), "{}", said(&m));
    }

    #[test]
    fn a_port_that_isnt_listed_cant_be_watched() {
        let (mut m, now) = opened();
        plugged(&mut m, now, &[("COM5", KEA)]);
        m.enrol.other_port.set("/dev/serial/by-id/kea");
        m.use_typed_port();
        assert!(m.port_unlisted("/dev/serial/by-id/kea"));
        assert!(!m.port_unlisted("COM5"));
        // One typed that is listed is only another way to choose it.
        m.enrol.other_port.set(" COM5 ");
        m.use_typed_port();
        assert!(!m.port_unlisted("COM5"));
    }

    #[test]
    fn a_late_list_is_about_when_it_was_asked_for() {
        let (mut m, now) = opened();
        installing(&mut m, now, ("COM5", KEA), "Desk");
        m.enrol.watch.begin(Moment::of(now + secs(60)));
        // Asked for while the board was still its loader, and delivered after it had gone.
        assert_eq!(m.port_work(now + secs(61)), Some(PortOp::List));
        plugged(&mut m, now + secs(64), &[("COM5", KEA)]);
        plugged(&mut m, now + secs(66), &[("COM5", TUI)]);
        m.finish(installed(no_details(), None), now + secs(67));
        assert!(m.keys_may_go("COM5"));
    }

    #[test]
    fn a_board_may_be_listed_otherwise_once_it_has_restarted_but_only_once() {
        let (mut m, now) = opened();
        installing(&mut m, now, ("COM5", KEA), "Desk");
        let at = |tenths: u64| now + Duration::from_millis(100 * tenths);
        m.enrol.watch.begin(Moment::of(now));
        // Still there as its loader, then gone, then back with its new firmware.
        plugged(&mut m, at(5), &[("COM5", KEA)]);
        plugged(&mut m, at(25), &[]);
        plugged(&mut m, at(45), &[("COM5", TUI)]);
        m.finish(installed(no_details(), None), at(50));
        assert!(m.keys_may_go("COM5"));
        plugged(&mut m, at(65), &[("COM5", KEA)]);
        assert!(!m.keys_may_go("COM5"));
    }

    // ---- which board it is

    const DESKS: &str = "00000000000000d1";
    const KITCHENS: &str = "00000000000000c2";
    const ANOTHER: &str = "00000000000000a3";

    fn code(digits: &str) -> ChipCode {
        ChipCode::parse(digits).unwrap()
    }

    fn hub_key(m: &Model) -> String {
        m.hub.as_ref().unwrap().spki_sha256.clone()
    }

    fn remembered(m: &Model, id: &str) -> Option<ChipCode> {
        m.chip_codes.get(&hub_key(m))?.get(id).cloned()
    }

    fn remember(m: &mut Model, known: &[(&str, &str)]) {
        let hub = hub_key(m);
        for (id, digits) in known {
            settings::note_chip_code(&mut m.chip_codes, &hub, id, &code(digits));
        }
    }

    /// A display with the official firmware that gives this code, if any.
    fn gives(digits: Option<&str>, provisioned: bool) -> UsbDisplay {
        UsbDisplay {
            device: DeviceInfo {
                device_type: OFFICIAL_BOARD.device_type.into(),
                hardware_revision: OFFICIAL_BOARD.hardware_revision.into(),
                ..info()
            },
            provisioned,
            chip_code: digits.map(code),
        }
    }

    /// Desk and Kitchen on a hub that can say which display used a code and give back a place, with the boards
    /// this computer remembers for them.
    fn desk_and_kitchen(known: &[(&str, &str)]) -> (Model, Instant) {
        let (mut m, now) = connected(vec![]);
        let hub = m.last.as_mut().unwrap();
        hub.status.version = DISPLAYS_HUB.into();
        for (id, name) in [("desk", "Desk"), ("kitchen", "Kitchen")] {
            let mut d = display(id, name);
            d.last_seen_at = Some(hub.status.now);
            d.device = Some(gives(None, true).device);
            hub.displays.push(d);
            hub.ticks.insert(id.into(), vec!["bus".into()]);
        }
        m.online = Some(true);
        remember(&mut m, known);
        (m, now)
    }

    /// Reinstalling Desk, with a display that is set up and gives this code on COM5.
    fn reinstalling(known: &[(&str, &str)], digits: Option<&str>) -> (Model, Instant) {
        let (mut m, now) = desk_and_kitchen(known);
        m.open_reinstall("desk");
        look(&mut m, now, &["COM5"], |_| Ok(gives(digits, true)));
        (m, now)
    }

    /// Desk's reinstall under way, on a board that the app was told nothing against.
    fn reinstall_running(known: &[(&str, &str)], digits: Option<&str>) -> (Model, Instant) {
        let (mut m, now) = reinstalling(known, digits);
        m.find_go_on();
        m.take_loaded(usb_package("esp32s3", false).0);
        m.enrol.ssid.set("Home");
        m.enrol.password.set("made up words");
        m.submit_details();
        assert!(matches!(m.confirm_yes(), Some(Op::Install(_))), "{:?}", m.notice);
        (m, now)
    }

    /// How an install ends on a board with this code, whose setup details have the grant "g".
    fn done(after: crate::model::AfterFlash, digits: Option<&str>, in_use: Option<&str>) -> Outcome {
        Outcome::Installed {
            after,
            refresh: None,
            label: crate::model::MakerName::Done,
            grant: Some("g".into()),
            still_in_use: in_use.map(Into::into),
            chip_code: digits.map(code),
        }
    }

    /// The hub's answer at this time: the display that used "g", if one has, and the names of any new displays.
    fn answers(m: &mut Model, now: Instant, used: Option<&str>, new: &[(&str, &str)]) {
        let mut r = m.last.clone().unwrap();
        r.status.now = m.hub_now(now).unwrap();
        for (id, name) in new {
            let mut d = display(id, name);
            d.last_seen_at = Some(r.status.now);
            d.device = Some(info());
            r.displays.push(d);
        }
        r.used = used
            .map(|id| ("g".to_string(), id.to_string()))
            .into_iter()
            .collect();
        refreshed(m, r, now);
    }

    fn sent_to_board() -> crate::model::AfterFlash {
        crate::model::AfterFlash::Sent(gives(None, false))
    }

    #[test]
    fn a_reinstall_says_which_board_it_found_and_goes_on_only_with_one_that_may_be_it() {
        let both = [("desk", DESKS), ("kitchen", KITCHENS)];
        // Itself.
        let (mut m, _) = reinstalling(&both, Some(DESKS));
        let same = "This is Desk. It keeps its name and pages.";
        assert_eq!(m.the_one_words().as_deref(), Some(same));
        assert_eq!(m.find_next(), FindNext::Install);
        // It is said only where the hub can do it.
        m.last.as_mut().unwrap().status.version = "0.1.1".into();
        assert_eq!(m.the_one_words().as_deref(), Some("This is Desk."));

        // Another display on the hub, whether or not Desk's own board is known. Then one nothing is known of.
        let kitchen = guidance::wrong_board("Desk", Some(&kitchens()), false);
        let other = guidance::wrong_board("Desk", None, false);
        for (known, digits, words) in [
            (&both[..], KITCHENS, &kitchen),
            (&both[1..], KITCHENS, &kitchen),
            (&both[..], ANOTHER, &other),
        ] {
            let (mut m, now) = reinstalling(known, Some(digits));
            let Some(InstallError::WrongBoard { wanted, is }) = m.wrong_board() else {
                panic!("{digits}")
            };
            assert_eq!(&guidance::wrong_board(&wanted, is.as_ref(), false), words);
            assert_eq!(m.the_one_words(), None);
            // The only way on is to check again.
            assert_eq!(m.find_next(), FindNext::CheckAgain);
            m.find_install();
            assert_eq!(m.enrol.stage, EnrolStage::Find);
            m.find_go_on();
            assert_eq!(m.enrol.stage, EnrolStage::Find);
            // And with Desk itself there, it goes on.
            look(&mut m, now + secs(10), &["COM5"], |_| {
                Ok(gives(Some(DESKS), true))
            });
            assert_eq!(m.find_next(), FindNext::Install, "{digits}");
        }

        // Nothing to go by: as it was before.
        for (known, digits) in [
            (&both[..], None),
            (&[][..], Some(DESKS)),
            // A display that has gone from the hub doesn't count.
            (&[("gone", ANOTHER)][..], Some(ANOTHER)),
        ] {
            let (m, _) = reinstalling(known, digits);
            assert!(m.wrong_board().is_none() && m.the_one_words().is_none());
            assert_eq!(m.find_next(), FindNext::Install);
        }
    }

    fn kitchens() -> crate::firmware::KnownDisplay {
        crate::firmware::KnownDisplay {
            id: "kitchen".into(),
            name: "Kitchen".into(),
        }
    }

    #[test]
    fn the_words_for_a_wrong_board_say_what_it_is_and_what_to_do() {
        let (title, detail) = guidance::wrong_board("Desk", Some(&kitchens()), true);
        assert_eq!(title, "This board was set up as Kitchen, not Desk.");
        assert_eq!(
            detail,
            "Nothing was erased. If it isn't Kitchen any more, remove Kitchen under Displays, then try again."
        );
        let (title, detail) = guidance::wrong_board("Desk", None, true);
        assert_eq!(title, "This isn't the board that was set up as Desk.");
        assert_eq!(
            detail,
            "Nothing was erased. To add it as a new display, use Add a display."
        );
        // Two displays may have one name.
        let twin = guidance::wrong_board("Kitchen", Some(&kitchens()), true).0;
        assert_eq!(
            twin,
            "This board was set up as another display that is also called Kitchen."
        );
        // Before an install, nothing has been stopped yet.
        for is in [Some(kitchens()), None] {
            let early = guidance::wrong_board("Desk", is.as_ref(), false).1;
            assert!(early.starts_with("Nothing has been erased. "), "{early}");
        }
    }

    #[test]
    fn adding_a_display_is_never_stopped_by_what_is_remembered() {
        for provisioned in [false, true] {
            let (mut m, now) = desk_and_kitchen(&[("desk", DESKS), ("kitchen", KITCHENS)]);
            m.open_enrol();
            look(&mut m, now, &["COM5"], |_| Ok(gives(Some(KITCHENS), provisioned)));
            assert!(m.wrong_board().is_none() && m.board_guard().is_none());
            m.find_install();
            assert_eq!(m.enrol.stage, EnrolStage::Choose);
        }
    }

    #[test]
    fn the_erase_question_warns_unless_the_board_has_said_it_is_the_one() {
        for (known, digits, sure) in [
            (&[("desk", DESKS)][..], Some(DESKS), true),
            (&[("desk", DESKS)][..], None, false),
            (&[][..], Some(DESKS), false),
        ] {
            let (mut m, _) = reinstalling(known, digits);
            m.find_go_on();
            m.take_loaded(usb_package("esp32s3", false).0);
            m.enrol.ssid.set("Home");
            m.submit_details();
            let asks = m.confirm.as_ref().expect("a question").question().1;
            assert_eq!(asks.contains("This is Desk. It keeps its name and pages."), sure);
            assert_eq!(asks.contains("Desk would lose access"), !sure, "{asks}");
        }
    }

    #[test]
    fn an_install_stopped_by_the_wrong_board_goes_back_with_everything_typed_and_can_check_again() {
        for is in [Some(kitchens()), None] {
            let (mut m, now) = reinstall_running(&[("desk", DESKS)], None);
            let stopped = InstallError::WrongBoard {
                wanted: "Desk".into(),
                is: is.clone(),
            };
            m.finish(Err(Failure::Install(stopped)), now);
            let n = m.notice.clone().unwrap();
            let (title, detail) = guidance::wrong_board("Desk", is.as_ref(), true);
            assert_eq!((n.title, n.detail), (title, detail));
            assert_eq!(m.enrol.stage, EnrolStage::Find);
            assert_eq!(m.enrol.port.as_deref(), Some("COM5"));
            assert_eq!(
                (m.enrol.ssid.text.as_str(), m.enrol.password.text.as_str()),
                ("Home", "made up words")
            );
            assert!(m.pending_keys().is_none() && m.left.is_empty());
            assert!(m.boards_out.is_empty() && m.names_out.is_empty());
            // It is asked again what it is. That one can only be checked again, and Desk itself goes on.
            let asked = look(&mut m, now + secs(10), &["COM5"], |_| {
                Ok(gives(Some(ANOTHER), true))
            });
            assert_eq!(asked, ["COM5"]);
            for later in [20, 30] {
                assert_eq!(m.find_next(), FindNext::CheckAgain);
                m.find_go_on();
                assert!(m.notice.is_none());
                look(&mut m, now + secs(later), &["COM5"], |_| {
                    Ok(gives(Some(if later == 20 { ANOTHER } else { DESKS }), true))
                });
            }
            assert_eq!(m.find_next(), FindNext::Install);
        }
    }

    /// Desk's reinstall, just stopped by a board that isn't Desk's, listed as this device.
    fn stopped_on(device: &str) -> (Model, Instant) {
        let (mut m, now) = desk_and_kitchen(&[("desk", DESKS)]);
        m.open_reinstall("desk");
        on_port(&mut m, now, device, None);
        m.find_go_on();
        m.take_loaded(usb_package("esp32s3", false).0);
        m.enrol.ssid.set("Home");
        m.submit_details();
        assert!(matches!(m.confirm_yes(), Some(Op::Install(_))), "{:?}", m.notice);
        let wrong = InstallError::WrongBoard {
            wanted: "Desk".into(),
            is: None,
        };
        m.finish(Err(Failure::Install(wrong)), now);
        (m, now)
    }

    /// The app's timer, with this device on COM5, which is set up and gives this code, if any.
    fn on_port(m: &mut Model, now: Instant, device: &str, digits: Option<&str>) {
        while let Some(op) = m.port_work(now) {
            match op {
                PortOp::List => plugged(m, now, &[("COM5", device)]),
                PortOp::Probe(port) => {
                    let said = Ok(gives(digits, true));
                    m.port_news(PortNews::Probe { port, said }, now);
                }
            }
        }
    }

    const NOT_DESKS: &str = "This isn't the board that was set up as Desk.";

    fn no_way_on(m: &mut Model) {
        assert!(m.stopped_here().is_some() && m.wrong_board().is_some());
        assert_eq!(m.find_next(), FindNext::CheckAgain);
        m.find_install();
        assert_eq!(m.enrol.stage, EnrolStage::Find);
        assert!(said(m).contains(NOT_DESKS));
    }

    fn goes_on(m: &mut Model) {
        assert!(m.stopped_here().is_none() && m.wrong_board().is_none());
        assert!(m.notice.is_none(), "{}", said(m));
        assert_eq!(m.find_next(), FindNext::Install);
        m.find_go_on();
        assert_eq!(
            m.enrol.stage,
            EnrolStage::Form,
            "the firmware chosen before stays"
        );
    }

    #[test]
    fn the_wrong_board_that_stopped_an_install_has_no_way_on_until_it_is_checked_again() {
        for device in [KEA, NO_SERIAL] {
            let (mut m, now) = stopped_on(device);
            no_way_on(&mut m);
            // Nor once it has answered without a code, or has only restarted.
            on_port(&mut m, now + secs(3), device, None);
            no_way_on(&mut m);
            plugged(&mut m, now + secs(4), &[]);
            on_port(&mut m, now + secs(7), device, None);
            no_way_on(&mut m);
            assert!(!m.needs_port_tips());
            // The main button looks afresh. The install checks the board again whatever it says now.
            m.find_go_on();
            assert!(m.stopped_here().is_none() && m.notice.is_none());
            assert_eq!(m.enrol.stage, EnrolStage::Find);
            on_port(&mut m, now + secs(10), device, None);
            goes_on(&mut m);
        }
    }

    #[test]
    fn another_board_after_a_stop_is_judged_by_what_it_says_itself() {
        for digits in [Some(DESKS), None] {
            // Known by its serial number as another at once, or by the port having been empty for a while.
            let (mut m, now) = stopped_on(KEA);
            on_port(&mut m, now + secs(3), KEA, None);
            on_port(&mut m, now + secs(6), TUI, digits);
            assert_eq!(m.the_one_words().is_some(), digits.is_some());
            goes_on(&mut m);

            let (mut m, now) = stopped_on(NO_SERIAL);
            on_port(&mut m, now + secs(3), NO_SERIAL, None);
            plugged(&mut m, now + secs(60), &[]);
            assert!(m.stopped_here().is_none() && m.notice.is_none());
            on_port(&mut m, now + secs(63), NO_SERIAL, digits);
            goes_on(&mut m);
        }
        // Swapped quickly for one that is listed alike, but says that it is Desk.
        let (mut m, now) = stopped_on(NO_SERIAL);
        on_port(&mut m, now + secs(3), NO_SERIAL, Some(DESKS));
        goes_on(&mut m);
        // Another wrong one is told by its code.
        let (mut m, now) = stopped_on(KEA);
        on_port(&mut m, now + secs(3), TUI, Some(ANOTHER));
        assert!(m.stopped_here().is_none() && m.notice.is_none());
        assert_eq!(m.find_next(), FindNext::CheckAgain);
    }

    #[test]
    fn another_notice_isnt_taken_away_with_the_words_of_a_stop() {
        let (mut m, now) = stopped_on(KEA);
        m.notice = Some(guidance::port_changed("COM5", guidance::Kept::Typed));
        plugged(&mut m, now + secs(60), &[]);
        assert!(m.stopped_here().is_none() && m.notice.is_some());
    }

    #[test]
    fn a_board_is_remembered_only_once_the_hub_names_the_display_on_it() {
        let (mut m, now) = reinstall_running(&[("desk", DESKS)], Some(DESKS));
        m.finish(Ok(done(sent_to_board(), Some(DESKS), None)), now);
        assert!(remembered(&m, "new").is_none() && m.save_chip_code_due().is_none());
        // Its name isn't enough, even for the wizard to be done, and the hub is asked on.
        answers(&mut m, now + secs(5), None, &[("new", "Desk")]);
        assert!(remembered(&m, "new").is_none() && m.save_chip_code_due().is_none());
        assert_eq!(m.codes_to_ask(), ["g"]);
        answers(&mut m, now + secs(10), Some("new"), &[]);
        assert_eq!(remembered(&m, "new"), Some(code(DESKS)));
        assert_eq!(remembered(&m, "desk"), None, "a board is one display");
        let Some(Op::SaveChipCode {
            hub,
            display,
            code: saved,
        }) = m.save_chip_code_due()
        else {
            panic!("a save")
        };
        assert_eq!((hub, display, saved), (hub_key(&m), "new".into(), code(DESKS)));
        // Once, and quietly even if it fails: it holds until the app closes.
        let before = m.notice.clone();
        m.finish(Err(Failure::Settings("made up".into())), now + secs(11));
        assert_eq!(m.notice, before);
        assert!(m.save_chip_code_due().is_none() && m.busy.is_none());
        assert_eq!(remembered(&m, "new"), Some(code(DESKS)));
        assert!(m.codes_to_ask().is_empty());
    }

    #[test]
    fn a_display_that_keeps_its_firmware_is_remembered_by_the_code_it_gives() {
        let other_makers = |digits: &str| UsbDisplay {
            device: info(),
            ..gives(Some(digits), false)
        };
        for (on_port, kept) in [
            (gives(Some(ANOTHER), false), true),
            (gives(None, false), false),
            // Another maker's may work it out in a way of its own.
            (other_makers(ANOTHER), false),
        ] {
            let (mut m, now) = desk_and_kitchen(&[]);
            m.open_enrol();
            look(&mut m, now, &["COM5"], |_| Ok(on_port.clone()));
            m.find_go_on();
            typed(&mut m, "Hall");
            m.submit_details().unwrap();
            enrolment(&mut m, now);
            m.enrol.grant = Some("g".into());
            m.first_send().unwrap();
            m.finish(Ok(Outcome::Sent(on_port)), now);
            answers(&mut m, now + secs(5), Some("new"), &[("new", "Hall")]);
            assert_eq!(remembered(&m, "new").is_some(), kept);
            assert_eq!(m.save_chip_code_due().is_some(), kept);
        }
    }

    #[test]
    fn details_that_may_have_gone_to_two_boards_say_nothing_of_either() {
        for (first, taken, then, kept) in [
            (Some(DESKS), true, None, true),
            (Some(DESKS), false, None, false),
            (Some(DESKS), false, Some(Some(DESKS)), true),
            (Some(DESKS), false, Some(Some(ANOTHER)), false),
            (Some(DESKS), true, Some(None), false),
            (None, false, Some(Some(DESKS)), false),
        ] {
            let (mut m, now) = desk_and_kitchen(&[]);
            m.enrol.grant = Some("g".into());
            m.details_on(first.map(code), taken, now);
            if let Some(then) = then {
                m.details_on(then.map(code), true, now);
            }
            answers(&mut m, now, Some("kitchen"), &[]);
            assert_eq!(remembered(&m, "kitchen").is_some(), kept, "{taken} {then:?}");
        }
    }

    #[test]
    fn the_installs_code_waits_for_the_display_that_takes_the_details_later() {
        // What it says itself is as good, or it says nothing. Another code means it works them out differently.
        for (says, kept) in [(Some(DESKS), true), (None, true), (Some(ANOTHER), false)] {
            let (mut m, now) = reinstall_running(&[], None);
            m.finish(Ok(done(no_details(), Some(DESKS), None)), now);
            assert!(m.boards_out.is_empty(), "no display has them yet");
            look(&mut m, now + secs(2), &["COM5"], |_| Ok(gives(says, false)));
            m.enrol.ssid.set("Home");
            m.submit_details().unwrap();
            enrolment(&mut m, now + secs(2));
            m.enrol.grant = Some("g".into());
            assert!(m.first_send().or_else(|| m.send_chosen()).is_some());
            m.finish(Ok(Outcome::Sent(gives(says, false))), now + secs(3));
            answers(&mut m, now + secs(5), Some("new"), &[("new", "Desk")]);
            assert_eq!(remembered(&m, "new").is_some(), kept, "{says:?}");
        }
    }

    #[test]
    fn closing_the_wizard_keeps_only_a_board_that_has_its_details_until_they_run_out() {
        // Before any display has them, what the install learnt goes with the wizard.
        let (mut m, now) = reinstall_running(&[], None);
        m.finish(Ok(done(no_details(), Some(DESKS), None)), now);
        m.escape();
        m.confirm_yes();
        assert!(!m.enrol.open && m.enrol.chip_code.is_none() && m.boards_out.is_empty());

        // While it waits for the first check-in, the code stays.
        for (after, kept) in [(300, true), (700, false)] {
            let (mut m, now) = reinstall_running(&[], None);
            m.finish(Ok(done(sent_to_board(), Some(DESKS), None)), now);
            m.escape();
            assert!(!m.enrol.open && m.enrol.chip_code.is_none());
            assert_eq!(m.codes_to_ask(), ["g"]);
            answers(&mut m, now + secs(after), None, &[]);
            assert_eq!(!m.boards_out.is_empty(), kept, "{after}");
            answers(&mut m, now + secs(after + 5), Some("new"), &[("new", "Desk")]);
            assert_eq!(remembered(&m, "new").is_some(), kept, "{after}");
        }
    }

    #[test]
    fn disconnecting_forgets_the_boards_of_that_hub_and_any_being_waited_for() {
        let (mut m, now) = reinstall_running(&[("desk", DESKS)], Some(DESKS));
        settings::note_chip_code(&mut m.chip_codes, "another hub", "hall", &code(KITCHENS));
        let hub = hub_key(&m);
        m.finish(Ok(done(sent_to_board(), Some(DESKS), None)), now);
        answers(&mut m, now + secs(5), Some("new"), &[("new", "Desk")]);
        assert!(!m.chip_codes_unsaved.is_empty());
        m.finish(Ok(Outcome::Forgotten), now + secs(6));
        assert!(!m.chip_codes.contains_key(&hub));
        assert!(m.chip_codes.contains_key("another hub"));
        assert!(m.boards_out.is_empty() && m.save_chip_code_due().is_none());
    }

    #[test]
    fn a_display_set_up_again_is_checked_as_the_one_the_hub_made_of_it() {
        let (mut m, now) = reinstall_running(&[("desk", DESKS)], Some(DESKS));
        m.finish(Ok(done(sent_to_board(), Some(DESKS), None)), now);
        m.set_up_again();
        look(&mut m, now + secs(10), &["COM5"], |_| {
            Ok(gives(Some(DESKS), false))
        });
        assert!(m.is_the_one("COM5"));
        // Another board is still the wrong one.
        look(&mut m, now + secs(20), &[], silent);
        look(&mut m, now + secs(30), &["COM5"], |_| {
            Ok(gives(Some(ANOTHER), false))
        });
        assert_eq!(m.find_next(), FindNext::CheckAgain);
        m.find_install();
        assert_eq!(m.enrol.stage, EnrolStage::Find);

        // Desk's old card may still be there beside the new one, which now has the board.
        let (mut m, now) = reinstall_running(&[("desk", DESKS)], Some(DESKS));
        m.finish(Ok(done(sent_to_board(), Some(DESKS), None)), now);
        let mut r = m.last.clone().unwrap();
        let mut d = display("new", "Desk");
        d.device = Some(gives(None, true).device);
        r.displays.push(d);
        r.used = [("g".to_string(), "new".to_string())].into();
        refreshed(&mut m, r, now + secs(5));
        assert_eq!(remembered(&m, "new"), Some(code(DESKS)));
        m.set_up_again();
        look(&mut m, now + secs(10), &["COM5"], |_| {
            Ok(gives(Some(DESKS), true))
        });
        assert!(m.is_the_one("COM5") && m.wrong_board().is_none());
        assert_eq!(m.takes_place_of(), None, "Desk's place was never its own");

        // Or it took Desk's place, which it then keeps.
        let (mut m, now) = reinstall_running(&[("desk", DESKS)], Some(DESKS));
        m.finish(Ok(done(sent_to_board(), Some(DESKS), None)), now);
        let mut r = m.last.clone().unwrap();
        let d = r.displays.iter_mut().find(|d| d.id == "desk").unwrap();
        (d.id, d.last_seen_at) = ("new".into(), None);
        r.used = [("g".to_string(), "new".to_string())].into();
        refreshed(&mut m, r, now + secs(5));
        m.set_up_again();
        look(&mut m, now + secs(10), &["COM5"], |_| {
            Ok(gives(Some(DESKS), false))
        });
        assert!(m.is_the_one("COM5"));
        assert_eq!(m.takes_place_of().as_deref(), Some("new"));
        assert_eq!(m.name_kept(), Some("Desk"));
    }

    #[test]
    fn a_display_that_takes_its_old_place_keeps_its_name_whatever_is_typed() {
        let (mut m, now) = reinstalling(&[], None);
        m.find_go_on();
        m.take_loaded(usb_package("esp32s3", false).0);
        assert_eq!(m.name_kept(), Some("Desk"));
        typed(&mut m, "Hall");
        m.submit_details();
        let Some(Op::Install(job)) = m.confirm_yes() else {
            panic!("an install")
        };
        assert_eq!(
            (job.name.as_str(), job.replaces.as_deref()),
            ("Desk", Some("desk"))
        );
        // Its later details too, until the old one turns out to be in use.
        m.finish(Ok(done(no_details(), None, None)), now);
        assert_eq!(m.name_kept(), Some("Desk"));
        m.enrol.name.set("Hall");
        m.enrol.ssid.set("Home");
        assert!(matches!(m.submit_details(), Some(Op::NewEnrolment { name, .. }) if name == "Desk"));

        // Where it can't take its place, its name is for the person to choose.
        let (mut m, _) = reinstalling(&[], None);
        m.last.as_mut().unwrap().status.version = "0.1.1".into();
        assert_eq!(m.name_kept(), None);
        let (mut m, now) = desk_and_kitchen(&[]);
        m.open_enrol();
        look(&mut m, now, &["COM5"], |_| Ok(gives(None, false)));
        assert_eq!(m.name_kept(), None);
    }

    #[test]
    fn an_old_display_still_in_use_keeps_its_place_and_the_new_one_is_said_to_be_another() {
        let words = "Desk is still in use, so this was added as another display.";
        assert_eq!(guidance::still_in_use("Desk", true), words);
        // The worker found out, as the install ended.
        let (mut m, now) = reinstall_running(&[], None);
        m.finish(Ok(done(sent_to_board(), None, Some("Desk"))), now);
        assert_eq!(m.added_beside(), None, "it hasn't been added yet");
        assert!(m.takes_place_of().is_none() && m.name_kept().is_none());
        answers(&mut m, now + secs(5), Some("new"), &[("new", "Desk")]);
        assert_eq!(m.added_beside(), Some("Desk"));
        assert!(m.kept_its_place().is_none() && m.old_card().is_none());

        // Its details are still to be sent, or to be sent again: that is said, and they take no place.
        let not_taken = crate::model::AfterFlash::Usb {
            error: Some(UsbError::StorageFailed("full".into())),
            bundle: Box::new(sent().0.enrol.bundle.unwrap()),
        };
        for after in [no_details(), not_taken] {
            let (mut m, now) = reinstall_running(&[], None);
            m.finish(Ok(done(after, None, Some("Desk"))), now);
            assert!(said(&m).contains("Desk is still in use, so this is being added as another display."));
            assert!(m.takes_place_of().is_none() && m.place_warning().is_none());
            assert!(m.name_kept().is_none() && m.old_card().is_none());
        }

        // The hub kept it, as it checked in after the details were made.
        let (mut m, now) = reinstall_running(&[], None);
        m.finish(Ok(done(sent_to_board(), None, None)), now);
        let hub = m.last.as_mut().unwrap();
        hub.displays[0].last_seen_at = Some(hub.status.now.plus_seconds(60));
        answers(&mut m, now + secs(90), Some("new"), &[("new", "Desk")]);
        assert_eq!(m.added_beside(), Some("Desk"));

        // It took the place.
        let (mut m, now) = reinstall_running(&[], None);
        m.finish(Ok(done(sent_to_board(), None, None)), now);
        m.last.as_mut().unwrap().displays.remove(0);
        answers(&mut m, now + secs(5), Some("new"), &[("new", "Desk")]);
        assert!(checked_in(&m).is_some() && m.added_beside().is_none());
    }

    #[test]
    fn a_boards_code_is_never_shown() {
        let (mut m, now) = reinstalling(&[("desk", DESKS), ("kitchen", KITCHENS)], Some(KITCHENS));
        let wrong = m.wrong_board().unwrap();
        let shown = format!("{wrong:?} {:?}", guidance::from_install(&wrong, "COM5"));
        m.enrol.grant = Some("g".into());
        m.details_on(Some(code(DESKS)), true, now);
        let shown = format!("{shown} {:?}", m.boards_out);
        assert!(!shown.contains(DESKS) && !shown.contains(KITCHENS), "{shown}");
    }
}
