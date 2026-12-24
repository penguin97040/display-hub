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
use crate::guidance::Guidance;

/// How often the ports are listed while the person may be plugging a display in.
pub const LIST_EVERY: Duration = Duration::from_secs(2);
/// Opening a port can restart the board on it, which then goes and comes back. For this long after its
/// answer that isn't a new arrival, or it would be asked again for ever.
const SETTLES_IN: Duration = Duration::from_secs(10);
/// How long a display gets for its first check-in before the wizard says what to look at.
pub const LATE_AFTER: Duration = Duration::from_secs(3 * 60);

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
    /// What each port asked so far answered, and when.
    answers: HashMap<String, (Result<UsbDisplay, UsbError>, Instant)>,
    listed_at: Option<Instant>,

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
    /// What this leaves undone, for the window to say once the dialog has closed.
    pub(super) left: Option<Guidance>,
    /// Tells these setup details from any others, for `Picked::SetupFile`.
    pub details: u32,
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
            listed_at: None,
            loaded: None,
            maker: Field::new(48),
            progress: ProgressCell::default(),
            began: None,
            bundle: None,
            send_next: false,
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
}

impl Model {
    // ---- opening and moving about -------------------------------------------------------------------

    /// Opens Add a display, on its first step.
    pub fn open_enrol(&mut self) {
        if matches!(self.enrol.stage, EnrolStage::Installing { .. }) {
            return;
        }
        self.pending_firmware = None;
        self.enrol = Enrol {
            open: true,
            opened: self.next_number(),
            ..Enrol::default()
        };
        // Its form says what is wrong with it in the notice's place, so nothing older may be there.
        self.clear_said();
        self.section = Section::Displays;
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
    #[cfg(any(test, feature = "dev-gallery"))]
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
        self.open_enrol();
        self.enrol.name = name;
        self.enrol.route = Route::File;
        self.enrol.stage = EnrolStage::Form;
    }

    /// Finds the display again after it didn't check in. It keeps its name, and the card from before a
    /// reinstall can still be removed once it is back.
    pub fn set_up_again(&mut self) {
        let old = std::mem::take(&mut self.enrol);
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
        self.enrol.stage = match self.enrol.stage {
            EnrolStage::Choose if self.enrol.loaded.is_some() => EnrolStage::Form,
            _ => {
                // An install that stopped part way may have changed what is on its port.
                if self.enrol.began.take().is_some() {
                    self.enrol.answers.clear();
                }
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
            PortState::Checking => FindNext::Nothing,
            _ if self.enrol.display.is_some() => FindNext::Install,
            PortState::New(_) => FindNext::Details,
            PortState::Silent { .. } => FindNext::Install,
            PortState::SetUp(_) | PortState::Failed(_) => FindNext::CheckAgain,
        }
    }

    pub fn find_go_on(&mut self) {
        if self.working() {
            return;
        }
        // One typed in but not yet on the list is the one meant.
        if !self.enrol.other_port.trimmed().is_empty() {
            return self.use_typed_port();
        }
        match self.find_next() {
            FindNext::Nothing => {}
            FindNext::CheckAgain => self.check_again(),
            FindNext::Install => self.find_install(),
            FindNext::Details => {
                self.clear_said();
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
        if self.find_next() == FindNext::Nothing || self.working() {
            return;
        }
        self.clear_said();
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
        let port = self.enrol.port.clone()?;
        self.send_usb(&port)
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
        let port = self.enrol.port.clone().filter(|_| self.can_send())?;
        self.send_usb(&port)
    }

    // ---- the ports ----------------------------------------------------------------------------------

    /// Whether to keep looking at the ports: a step that chooses one is showing, and nothing is using one.
    pub fn watching_ports(&self) -> bool {
        let e = &self.enrol;
        e.open
            && self.connected()
            && e.route != Route::File
            && matches!(e.stage, EnrolStage::Find | EnrolStage::Ready)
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
        let next = self.port_names().into_iter().find(|p| self.answer(p).is_none())?;
        self.probing = Some((next.clone(), self.enrol.opened));
        Some(PortOp::Probe(next))
    }

    /// Takes an answer about the ports. True if what shows may have changed.
    pub fn port_news(&mut self, news: PortNews, now: Instant) -> bool {
        match news {
            PortNews::List(ports) => {
                self.listing = false;
                self.enrol.listed_at = Some(now);
                if !self.enrol.open {
                    return false;
                }
                let changed = self.enrol.ports != ports;
                self.enrol.ports = ports;
                // One that has gone is asked again if it comes back.
                let here = self.port_names();
                self.enrol.answers.retain(|port, (_, at)| {
                    here.iter().any(|p| same_port(p, port)) || now.saturating_duration_since(*at) < SETTLES_IN
                });
                self.choose_for_them();
                changed
            }
            PortNews::Probe { port, said } => {
                let asked = self.probing.take();
                // Asked for a dialog that has closed since: this one asks for itself.
                if !self.enrol.open || asked.is_none_or(|(_, opened)| opened != self.enrol.opened) {
                    return true;
                }
                self.enrol.answers.insert(port, (said, now));
                self.choose_for_them();
                true
            }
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
        said.find(|(p, _)| same_port(p, port)).map(|(_, (said, _))| said)
    }

    /// Whether what is on this port is being asked about now, so that nothing else may use it.
    pub(super) fn port_in_use(&self, port: &str) -> bool {
        self.probing.as_ref().is_some_and(|(p, _)| same_port(p, port))
    }

    pub fn port_state(&self, port: &str) -> PortState {
        if self.port_in_use(port) {
            return PortState::Checking;
        }
        match self.answer(port) {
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
        self.clear_said();
        self.enrol.port = Some(port.to_string());
        self.enrol.chose = true;
    }

    /// Chooses a port while the person hasn't: a display that answers, or whatever is on the only port.
    /// Anything else could be someone's printer, so that is theirs to choose.
    fn choose_for_them(&mut self) {
        if self.enrol.stage != EnrolStage::Find {
            return;
        }
        let rows = self.port_rows();
        if !rows.iter().any(|r| r.chosen) {
            self.enrol.chose = false;
        }
        if self.enrol.chose {
            return;
        }
        let only = rows.len() == 1;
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
    }

    /// Puts the port typed in on the list, and chooses it.
    pub fn use_typed_port(&mut self) {
        let port = self.listed_port(&self.enrol.other_port.text);
        if port.is_empty() {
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
        self.enrol.device = device;
        self.enrol.waiting_since = Some(now);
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
            !e.known.contains(&d.id)
                && e.called.as_ref().is_none_or(|name| d.name == *name)
                && d.last_seen_at.is_some()
                && same_kind(d)
        };
        displays.iter().filter(is_it).collect()
    }

    /// How many displays that joined since could be the one being waited for, when that is more than one.
    pub fn several_joined(&self) -> Option<usize> {
        if !matches!(self.enrol.stage, EnrolStage::Waiting { .. }) {
            return None;
        }
        Some(self.may_be_it(self.displays()).len()).filter(|n| *n > 1)
    }

    /// Whether the display has had long enough for its first check-in. One set up from a file may not have
    /// been given it yet, so that is never late.
    pub fn check_in_late(&self, now: Instant) -> bool {
        matches!(self.enrol.stage, EnrolStage::Waiting { .. })
            && self.enrol.route != Route::File
            && self.several_joined().is_none()
            && self
                .enrol
                .waiting_since
                .is_some_and(|t| now.saturating_duration_since(t) >= LATE_AFTER)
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
        assert!(m.port_work(now + secs(60)).is_none());
        m.enrol.stage = EnrolStage::Ready;
        assert_eq!(m.port_work(now + secs(60)), Some(PortOp::List), "to send again");
        m.port_news(PortNews::List(vec![port("COM5"), port("COM6")]), now + secs(60));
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
        // The person's choice stays, until that port goes.
        m.choose_port("COM5");
        look(&mut m, now + secs(60), &["COM5", "COM7"], |_| new_display());
        assert_eq!(m.enrol.port.as_deref(), Some("COM5"));
        look(&mut m, now + secs(90), &["COM7"], |_| new_display());
        assert_eq!(m.enrol.port.as_deref(), Some("COM7"));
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
}
