//! Add a display: one wizard, from finding the display on its USB port to its first check-in. What it
//! holds, the watch on the ports, and which step follows which. Making the setup details and sending them
//! are in `model.rs`, and installing firmware is in `updates.rs`.
//!
//! Looking at ports goes on beside [`Model::busy`], since asking what is on a port can take ten seconds:
//! [`Model::port_work`] says what to do next, and the answer comes back through [`Model::port_news`].

use std::collections::HashMap;
use std::time::{Duration, Instant};

use hub_client::usb::{UsbDisplay, UsbError};
use hub_core::api::DisplayView;
use hub_protocol::device::DeviceInfo;
use hub_protocol::provisioning::{Bundle, Wifi};
use hub_protocol::Timestamp;

use super::{same_port, Busy, Model, Op, PortInfo, Section};
use crate::field::Field;
use crate::firmware::{Loaded, ProgressCell};
use crate::guidance::{self, Guidance};

/// How often the ports are listed while the person may be plugging a display in.
pub const LIST_EVERY: Duration = Duration::from_secs(2);
/// Opening a port can restart the board on it, which then goes and comes back. For this long after its
/// answer that isn't a new arrival, or it would be asked again for ever.
const SETTLES_IN: Duration = Duration::from_secs(10);
/// How often a port is asked by itself while the wizard is open.
const ASKS: u8 = 3;
/// How long a display gets for its first check-in before the wizard says what to look at.
pub const LATE_AFTER: Duration = Duration::from_secs(3 * 60);
/// How much longer the hub gets to say whether the display has, before the app says it can't tell.
const HUB_GRACE: Duration = Duration::from_secs(30);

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
    /// How often each port has been asked. One that restarts whenever it is asked would otherwise be asked
    /// for ever.
    asked: Vec<(String, u8)>,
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

    pub bundle: Option<Bundle>,
    /// Send the setup details to the chosen port as soon as they are made.
    pub(super) send_next: bool,
    /// Setup details were sent, and may have reached a display though no answer said so.
    pub(super) maybe: Option<MaybeSent>,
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
    /// old one's card.
    pub(crate) replaces: Option<Replaced>,
    /// What was left undone, here or by the wizard before this one, for the window to say once the dialog
    /// has closed.
    pub(super) left: Option<Left>,
    /// Tells these setup details from any others, for `Picked::SetupFile`.
    pub details: u32,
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

/// Setup details that may have reached a display.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct MaybeSent {
    /// The displays there were before the first of them went.
    known: Vec<String>,
    /// The names in them.
    names: Vec<String>,
}

/// A display left without all it needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Left {
    pub says: Guidance,
    /// The port it is on. An install there puts it right.
    pub port: String,
}

/// The display that a reinstall was started from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Replaced {
    pub id: String,
    /// When the install began, by the hub's clock. The install may have gone to another board, so if this
    /// display has checked in since, it is still in use.
    pub since: Option<Timestamp>,
}

impl Default for Enrol {
    fn default() -> Self {
        let mut name = Field::new(48);
        name.set("Desk");
        Self {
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
            bundle: None,
            send_next: false,
            maybe: None,
            tried: false,
            why: None,
            known: Vec::new(),
            checked_wifi: None,
            called: None,
            device: None,
            waiting_since: None,
            replaces: None,
            left: None,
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
        let left = self.enrol.left.take();
        // Its form says what is wrong with it in the notice's place, so nothing older may be there but what
        // the last display still needs.
        self.clear_said();
        self.notice = left.as_ref().map(|l| l.says.clone());
        self.enrol = Enrol {
            open: true,
            opened: self.next_number(),
            left,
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
        let replaces = self.enrol.replaces.take();
        self.open_enrol();
        self.enrol.name = name;
        self.enrol.replaces = replaces;
        self.enrol.route = Route::File;
        self.enrol.stage = EnrolStage::Form;
    }

    /// Finds the display again after it didn't check in. It keeps its name, and the card from before a
    /// reinstall can still be removed once it is back. Its new details take the place of the old ones, so
    /// it isn't another display under the same name.
    pub fn set_up_again(&mut self) {
        let mut old = std::mem::take(&mut self.enrol);
        self.enrol.left = old.left.take();
        self.open_enrol();
        self.enrol.name = old.name;
        self.enrol.replaces = old.replaces;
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
        match state {
            PortState::Checking | PortState::Away => FindNext::Nothing,
            PortState::Unsteady => FindNext::CheckAgain,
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
    pub fn find_install(&mut self) {
        match self.find_main() {
            FindNext::Nothing => return,
            FindNext::TakeTyped => return self.use_typed_port(),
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
        self.send_to_chosen()
    }

    /// Whether the last display still needs something, which the wizard is saying now.
    pub fn says_whats_left(&self) -> bool {
        let left = self.enrol.left.as_ref().map(|l| &l.says);
        left.is_some() && left == self.notice.as_ref()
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
            self.enrol.port = None;
            self.enrol.board = None;
            self.problem(guidance::port_changed(&port, guidance::Kept::Details));
            return None;
        }
        self.send_usb(&port)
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

    /// How the port an install is for was listed when it was chosen, for the worker to look again.
    pub(super) fn board_listed(&self) -> Option<PortInfo> {
        self.enrol.board.as_ref()?.listed.clone()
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
    /// nothing is using one.
    pub fn watching_ports(&self) -> bool {
        let e = &self.enrol;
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
        if !self.watching_ports() {
            return None;
        }
        let due = |t: Instant| now.saturating_duration_since(t) >= LIST_EVERY;
        if !self.listing && self.enrol.listed_at.is_none_or(due) {
            self.listing = true;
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
        asked.find(|(p, _)| same_port(p, port)).map_or(0, |(_, n)| *n)
    }

    fn set_asks(&mut self, port: &str, n: u8) {
        self.enrol.asked.retain(|(p, _)| !same_port(p, port));
        self.enrol.asked.push((port.to_string(), n));
    }

    /// Takes an answer about the ports. True if what shows may have changed.
    pub fn port_news(&mut self, news: PortNews, now: Instant) -> bool {
        match news {
            PortNews::List(ports) => {
                self.listing = false;
                if !self.enrol.open {
                    return false;
                }
                // The first list is news even if it is empty: until then the app is still looking.
                let first = self.enrol.listed_at.replace(now).is_none();
                let before = (self.enrol.answers.len(), self.enrol.port.clone());
                let changed = self.enrol.ports != ports;
                self.enrol.ports = ports;
                self.drop_old_answers(now);
                self.watch_board(now);
                self.choose_for_them();
                first || changed || before != (self.enrol.answers.len(), self.enrol.port.clone())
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
                return never_listed || now.saturating_duration_since(a.at) < SETTLES_IN;
            };
            a.listed.as_ref() == Some(p)
        });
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
        let restarting = used.is_some_and(|t| now.saturating_duration_since(t) < SETTLES_IN);
        let gone = b.listed.is_some() && self.listed(&b.port).is_none() && !restarting;
        if let Some(b) = self.enrol.board.as_mut().filter(|_| gone) {
            b.lost = true;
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
        if self.enrol.stage == EnrolStage::Ready {
            self.note_board();
        }
    }

    /// Whether to say what to try when a display isn't found: a port gave no answer, or none is chosen.
    pub fn needs_port_tips(&self) -> bool {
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
        // Which of several is to be reinstalled, the app can't tell.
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

    pub(super) fn wait_for_it(&mut self, how: String, device: Option<DeviceInfo>, now: Instant) {
        self.enrol.stage = EnrolStage::Waiting { how };
        self.enrol.why = None;
        self.enrol.device = device;
        self.enrol.waiting_since = Some(now);
    }

    /// Whether to look for the display among those that join: its details went to it, or may have.
    /// One just installed on that isn't finished is told of by [`Model::joined_meanwhile`].
    pub(super) fn awaiting(&self) -> bool {
        let e = &self.enrol;
        match e.stage {
            EnrolStage::Waiting { .. } => true,
            EnrolStage::Ready | EnrolStage::Form => e.maybe.is_some() && self.pending_firmware.is_none(),
            _ => false,
        }
    }

    /// Setup details have just gone out like this, and may have arrived though no answer said so.
    pub(super) fn may_have_them(&mut self) {
        let e = &mut self.enrol;
        let maybe = e.maybe.get_or_insert_with(|| MaybeSent {
            known: e.known.clone(),
            names: Vec::new(),
        });
        maybe.names.extend(e.called.clone());
    }

    /// The displays that weren't there before the details went out.
    fn known_before(&self) -> &[String] {
        self.enrol.maybe.as_ref().map_or(&self.enrol.known, |m| &m.known)
    }

    /// Whether a display is called what the details said, in any that may have arrived.
    fn is_called(&self, name: &str) -> bool {
        let e = &self.enrol;
        let maybe = e
            .maybe
            .as_ref()
            .is_some_and(|m| m.names.iter().any(|n| n == name));
        maybe || e.called.as_ref().is_none_or(|n| n == name)
    }

    /// The wizard is about to let go of a display that hasn't been seen to join: one that does later under
    /// this name may be it, and not the next one set up.
    pub(super) fn note_outstanding(&mut self) {
        let e = &self.enrol;
        let mut names: Vec<String> = Vec::new();
        if matches!(e.stage, EnrolStage::Waiting { .. }) {
            names.extend(e.called.clone());
        }
        if !matches!(e.stage, EnrolStage::Joined { .. }) {
            names.extend(e.maybe.iter().flat_map(|m| m.names.clone()));
        }
        names.sort();
        names.dedup();
        for name in names {
            let known = self.known_before();
            let new = |d: &&DisplayView| d.name == name && !known.contains(&d.id);
            let joined = self.displays().iter().filter(new).count();
            self.outstanding.push(name.clone());
            for _ in 0..joined {
                self.settle_outstanding(&name);
            }
        }
    }

    /// A display with this name has joined, so one fewer is still to.
    fn settle_outstanding(&mut self, name: &str) {
        if let Some(i) = self.outstanding.iter().position(|n| n == name) {
            self.outstanding.remove(i);
        }
    }

    /// Looks for the display waited for among those the hub now has, and at which left earlier have joined.
    pub(super) fn look_for_joined(&mut self, displays: &[DisplayView]) {
        let awaiting = self.awaiting();
        if let Some(last) = &self.last {
            let new = |d: &&DisplayView| !last.displays.iter().any(|l| l.id == d.id);
            // One with the name being waited for may be this one, so it settles nothing yet.
            let names: Vec<String> = displays
                .iter()
                .filter(new)
                .map(|d| d.name.clone())
                .filter(|n| !awaiting || !self.is_called(n))
                .collect();
            for name in names {
                self.settle_outstanding(&name);
            }
        }
        if !awaiting {
            return;
        }
        // With more than one that could be it, or another that is still to join under that name, the app
        // can't say that any of them is.
        let name = match self.may_be_it(displays)[..] {
            [d] if !self.outstanding.contains(&d.name) => d.name.clone(),
            _ => return,
        };
        if !matches!(self.enrol.stage, EnrolStage::Waiting { .. }) {
            // What went wrong with sending is over, and what was being typed isn't needed.
            self.clear_said();
            self.notice = self.enrol.left.as_ref().map(|l| l.says.clone());
            self.enrol.ssid.clear();
            self.enrol.password.clear();
        }
        self.enrol.stage = EnrolStage::Joined { name };
        self.enrol.bundle = None;
        self.enrol.why = None;
        self.pending_firmware = None;
    }

    /// Notes that a display is left without all it needs, beside any noted before.
    pub(super) fn leave_undone(&mut self, mut says: Guidance, port: &str) {
        if let Some(old) = self.enrol.left.take().filter(|l| !same_port(&l.port, port)) {
            says.detail = format!(
                "{}\n\n{}. {}",
                says.detail,
                old.says.title,
                old.says.detail.trim_start()
            );
        }
        self.enrol.left = Some(Left {
            says,
            port: port.to_string(),
        });
    }

    /// The displays among these that may be the one being waited for: new since its details went, with the
    /// name in them, of the kind that took them, and checked in.
    // Later: the hub could say which display used a one-time code (`EnrolmentGrant` has no id for that, and
    // nor does `DisplayView`). It would then be known, not worked out.
    pub(super) fn may_be_it<'a>(&self, displays: &'a [DisplayView]) -> Vec<&'a DisplayView> {
        let e = &self.enrol;
        let same_kind = |d: &DisplayView| match (&d.device, &e.device) {
            (Some(has), Some(sent)) => {
                has.device_type == sent.device_type && has.hardware_revision == sent.hardware_revision
            }
            _ => true,
        };
        let is_it = |d: &&DisplayView| {
            !self.known_before().contains(&d.id)
                && self.is_called(&d.name)
                && d.last_seen_at.is_some()
                && same_kind(d)
        };
        displays.iter().filter(is_it).collect()
    }

    /// How many displays that joined since could be the one being waited for, when the app can't tell: more
    /// than one, or one whose name also went to another display that is still to join.
    pub fn several_joined(&self) -> Option<usize> {
        if !self.awaiting() {
            return None;
        }
        let may = self.may_be_it(self.displays());
        let doubt = may.len() > 1 || may.iter().any(|d| self.outstanding.contains(&d.name));
        doubt.then_some(may.len())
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
        })
    }

    fn set_up() -> Result<UsbDisplay, UsbError> {
        Ok(UsbDisplay {
            device: info(),
            provisioned: true,
        })
    }

    /// The app's timer, with these ports plugged in and `said` on each. Gives the ports that were asked.
    fn look(
        m: &mut Model,
        now: Instant,
        ports: &[&str],
        said: fn(&str) -> Result<UsbDisplay, UsbError>,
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
        let Some(Op::SendUsb { port, bundle }) = m.first_send() else {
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
        m.enrol.known = vec!["d".into()];
        refreshed(&mut m, r);
        assert!(matches!(m.enrol.stage, EnrolStage::Waiting { .. }));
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
    fn every_display_left_undone_is_told_of_until_its_port_is_installed_on() {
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
        m.submit_details();
        assert!(matches!(m.confirm_yes(), Some(Op::Install(_))));
        let after = crate::model::AfterFlash::Hub(ClientError::Timeout);
        let installed = |after| Outcome::Installed {
            after,
            refresh: None,
            label: crate::model::MakerName::Done,
        };
        m.finish(Ok(installed(after)), now);
        m.set_up_another();
        for name in ["Desk isn't set up yet", "Hall isn't set up yet"] {
            assert!(said(&m).contains(name), "{}", said(&m));
        }
        m.escape();
        assert!(said(&m).contains("Desk isn't set up yet"));
        // Nothing is said twice, nor of a display that has since been installed on again.
        let (mut m, now) = keys_for_com5();
        m.set_up_another();
        look(&mut m, now, &["COM5"], silent);
        m.find_install();
        m.take_loaded(usb_package("esp32s3", false).0);
        m.enrol.ssid.set("Home");
        m.submit_details();
        assert!(matches!(m.confirm_yes(), Some(Op::Install(_))));
        m.finish(
            Ok(installed(crate::model::AfterFlash::Sent(new_display().unwrap()))),
            now,
        );
        m.escape();
        assert!(!said(&m).contains("isn't set up"), "{}", said(&m));
    }
}
