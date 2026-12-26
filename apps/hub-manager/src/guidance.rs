//! Turns every failure into a message a person can act on: what happened, and what to do next.

use hub_client::usb::UsbError;
use hub_client::ClientError;
use hub_core::api::FirmwareOfferView;
use hub_protocol::firmware::ReportReason;
use hub_protocol::pairing::PairingError;
use hub_protocol::ErrorCode;

use crate::firmware::{
    official_title, BoardError, CheckingIn, DisplayFirmware, InstallError, KnownDisplay, Phase, Progress,
    Retry, Signer, SignerKind, Step, UnderWay, LONG_UPDATE_MINUTES,
};
use crate::model::{OfficialRoom, OfficialState, PairingHelp, SHELF_KEEPS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Something to know, such as a change that worked.
    Done,
    /// Something went wrong and can be fixed.
    Problem,
    /// Stop: possible impersonation, or a code someone else may have seen.
    Danger,
}

/// What the app offers next to the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// The message is that the hub couldn't be reached, or read: offers to check it again. A refresh that
    /// works shows that is over, and takes the message away, so nothing else may say this.
    Retry,
    PairAgain,
    None,
}

impl Next {
    /// For a message that says more than that the hub couldn't be reached, which must stay to be read.
    pub fn lasting(self) -> Self {
        match self {
            Next::Retry => Next::None,
            next => next,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guidance {
    pub tone: Tone,
    pub title: String,
    pub detail: String,
    pub next: Next,
}

impl Guidance {
    pub fn done(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            tone: Tone::Done,
            title: title.into(),
            detail: detail.into(),
            next: Next::None,
        }
    }

    /// What stopped a check of the hub, whatever it was, the next one that works has put right.
    pub fn stopped_a_check(mut self) -> Self {
        if self.tone == Tone::Problem && self.next == Next::None {
            self.next = Next::Retry;
        }
        self
    }

    fn problem(title: &str, detail: impl Into<String>, next: Next) -> Self {
        Self {
            tone: Tone::Problem,
            title: title.into(),
            detail: detail.into(),
            next,
        }
    }

    fn danger(title: &str, detail: impl Into<String>, next: Next) -> Self {
        Self {
            tone: Tone::Danger,
            title: title.into(),
            detail: detail.into(),
            next,
        }
    }
}

/// What was being attempted, which changes what some errors mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    Pairing,
    /// Adding a firmware file to the hub.
    Uploading,
    /// Offering an update to a display (the Update button).
    Offering,
    /// Saving a name for a signing key.
    Naming,
    Other,
}

/// "1.4 MB", "12 KB": sizes as people read them.
pub fn size_text(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 0.1 {
        format!("{mb:.1} MB")
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

/// A hub message with every "1482752 bytes" in it said as "1.4 MB".
fn sizes_in_words(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(at) = rest.find(" bytes") {
        let before = &rest[..at];
        let digits = before.len() - before.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let starts_word = before[..before.len() - digits]
            .chars()
            .last()
            .is_none_or(|c| !c.is_alphanumeric());
        match before[before.len() - digits..].parse::<u64>() {
            Ok(n) if digits > 0 && starts_word => {
                out.push_str(&before[..before.len() - digits]);
                out.push_str(&size_text(n));
            }
            _ => {
                out.push_str(before);
                out.push_str(" bytes");
            }
        }
        rest = &rest[at + " bytes".len()..];
    }
    out.push_str(rest);
    out
}

/// The hub's own message, kept short and plain for showing, with sizes in MB or KB.
fn hub_message(e: &ClientError) -> String {
    match e {
        ClientError::Status { body: Some(b), .. } => {
            let plain: String = b
                .error
                .message
                .chars()
                .filter(|c| !c.is_control())
                .take(300)
                .collect();
            sizes_in_words(&plain)
        }
        ClientError::Status { status, body: None } => format!("HTTP {status}"),
        _ => String::new(),
    }
}

/// The hub's message, or `fallback` when it gave none.
fn hub_message_or(e: &ClientError, fallback: &str) -> String {
    match e {
        ClientError::Status { body: Some(b), .. } if !b.error.message.trim().is_empty() => hub_message(e),
        _ => fallback.to_string(),
    }
}

/// The host part of a `host:port` address.
fn host_of(address: &str) -> &str {
    address.rsplit_once(':').map_or(address, |(h, _)| h)
}

/// Whether an address is a name that only the local network can look up.
fn by_local_name(address: &str) -> bool {
    host_of(address).to_ascii_lowercase().ends_with(".local")
}

/// Technical detail for showing: control characters dropped and length capped.
fn one_line(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(300).collect()
}

pub fn from_client(e: &ClientError, doing: Doing, address: &str) -> Guidance {
    use ErrorCode::*;
    match e {
        // Nothing is connected yet, or it is being replaced: the key is the pairing code's.
        ClientError::IdentityMismatch if doing == Doing::Pairing => Guidance::danger(
            "That isn't the hub in the pairing code",
            format!(
                "The server at {address} answered with a different key from the one in the pairing code. Something \
                 may be pretending to be your hub, so the app didn't connect to it. Make a new pairing code on the Pi and \
                 try again. If it happens again, check your network."
            ),
            Next::None,
        ),
        ClientError::IdentityMismatch => Guidance::danger(
            "This isn't your hub",
            format!(
                "The server at {address} answered with a different key from the hub you connected to. Something may \
                 be pretending to be your hub, so nothing was sent. If you reinstalled the hub without restoring its \
                 backup, use Disconnect from hub in Settings, then connect again. Otherwise, check your network."
            ),
            Next::None,
        ),
        ClientError::NameNotFound { host, .. } if doing != Doing::Pairing => Guidance::problem(
            "Can't reach the hub",
            format!(
                "This computer couldn't find {host}. Check the Raspberry Pi is switched on and on the same network \
                 as this computer. Any displays you have keep showing their last pages."
            ),
            Next::Retry,
        ),
        ClientError::NameNotFound { host, detail } => Guidance::problem(
            "This computer can't find the hub",
            format!(
                "The pairing code gives its name, {host}. Some Windows setups and VPNs can't look up .local names. \
                 Make a pairing code with the Pi's address in it instead: the steps are below. Details: {}",
                one_line(detail)
            ),
            Next::Retry,
        ),
        ClientError::Timeout
            if doing == Doing::Pairing && by_local_name(address) =>
        {
            Guidance::problem(
            "Can't reach the hub",
            format!(
                "Nothing answered at {address}. Check the Raspberry Pi is switched on and on the same network as this \
                 computer. If it is, this computer may be slow to look up .local names (some Windows setups and VPNs \
                 are). Make a pairing code with the Pi's address in it instead: the steps are below."
            ),
            Next::Retry,
        )
        }
        ClientError::Unreachable(_) | ClientError::Timeout => Guidance::problem(
            "Can't reach the hub",
            format!(
                "Nothing answered at {address}. Check the Raspberry Pi is switched on and on the same network as this \
                 computer. Any displays you have keep showing their last pages."
            ),
            Next::Retry,
        ),
        ClientError::AddressRefused(m) => {
            Guidance::problem("That address can't be used", m.clone(), Next::None)
        }
        ClientError::Invalid(m) => Guidance::problem("That can't be saved", one_line(m), Next::None),
        ClientError::TooLarge(_) | ClientError::Malformed(_) | ClientError::Snapshot(_) => Guidance::problem(
            "The hub's answer wasn't understood",
            "The hub and this app may be different versions. Update both to the same release.",
            Next::None,
        ),
        ClientError::Status { status: 408, .. } if doing == Doing::Uploading => Guidance::problem(
            "The upload stopped part way",
            hub_message_or(e, "The hub gave up waiting for the file. Try again."),
            Next::None,
        ),
        ClientError::Status { .. } => match (e.code(), doing) {
            (Some(EnrolmentExpired), Doing::Pairing) => Guidance::problem(
                "That pairing code has expired",
                "Each one works for 10 minutes. Make a new one on the Pi and paste it here.",
                Next::None,
            ),
            (Some(EnrolmentUsed), Doing::Pairing) => Guidance::danger(
                "That pairing code was already used",
                "Each one works once. Make a new one on the Pi and paste it here.",
                Next::None,
            ),
            (Some(Unauthorised | TokenRevoked | Forbidden), _) => Guidance::problem(
                "This computer isn't connected to the hub any more",
                "The hub no longer accepts this computer. Its access may have been removed on the hub. Connect again \
                 with a new pairing code.",
                Next::PairAgain,
            ),
            (Some(RateLimited), _) => Guidance::problem(
                "Too many attempts",
                "The hub is limiting attempts from this computer for a few minutes. Wait, then try again.",
                Next::None,
            ),
            (Some(IncompatibleVersion), _) => Guidance::problem(
                "The hub and this app don't match",
                "Update the hub and this app to the same release.",
                Next::None,
            ),
            (Some(Unavailable), _) => Guidance::problem(
                "The hub is busy",
                hub_message_or(e, "It couldn't do that just now. Try again in a moment."),
                Next::None,
            ),
            (Some(NotFound), _) => Guidance::problem(
                "That's no longer on the hub",
                "It may have been changed from another computer. The lists have been refreshed.",
                Next::None,
            ),
            (Some(Conflict), Doing::Uploading) => {
                Guidance::problem(
                    "The hub has no room for this Display firmware file",
                    hub_message(e),
                    Next::None,
                )
            }
            (Some(Conflict), Doing::Offering) => {
                Guidance::problem("The display would refuse this update", hub_message(e), Next::None)
            }
            (Some(BadRequest), Doing::Naming) => {
                Guidance::problem("The hub won't use that name", hub_message(e), Next::None)
            }
            _ => Guidance::problem("The hub refused that", hub_message(e), Next::None),
        },
    }
}

/// What is wrong with a pairing code before anything is sent, to say under it.
pub fn from_pairing(e: &PairingError) -> &'static str {
    match e {
        PairingError::NotPairing => {
            "That isn't a pairing code. Copy or type the whole line the Pi printed, with dh1 at its start."
        }
        PairingError::Damaged => {
            "Part of the pairing code is missing or mistyped. Copy or type the whole line again, with dh1 at its start."
        }
        PairingError::NoHost => {
            "That pairing code has no hub address in it. Make a new one on the Pi and paste it here."
        }
    }
}

/// What more there is to do about a pairing code that failed like this.
pub fn pairing_help(e: &ClientError, address: &str) -> Option<PairingHelp> {
    match e {
        ClientError::NameNotFound { .. } => Some(PairingHelp::ByAddress),
        ClientError::Timeout if by_local_name(address) => Some(PairingHelp::ByAddress),
        _ if e.code() == Some(ErrorCode::EnrolmentUsed) => Some(PairingHelp::Used),
        _ => None,
    }
}

/// The credential store didn't work. Pairing looks at it before asking the hub anything.
pub fn from_store(detail: &str, doing: Doing) -> Guidance {
    let string = if doing == Doing::Pairing {
        STRING_UNUSED
    } else {
        ""
    };
    Guidance::problem(
        "No safe place to keep this computer's access to the hub",
        format!(
            "This app keeps what lets it into your hub only in {STORE}, never in a plain file. That didn't work: {}. \
             {MEND_STORE}, then try again.{string}",
            detail.trim_end_matches('.')
        ),
        Next::None,
    )
}

/// This computer's credential store, as its owner may know it.
const STORE: &str = if cfg!(windows) {
    "Windows Credential Manager"
} else if cfg!(target_os = "macos") {
    "your macOS keychain"
} else {
    "this computer's keyring (the Secret Service)"
};

/// What may put it right.
const MEND_STORE: &str = if cfg!(windows) {
    "Sign out of Windows and in again"
} else if cfg!(target_os = "macos") {
    "Unlock it in Keychain Access"
} else {
    "Unlock it, or start one if none is running"
};

/// The pairing code after that. Signing out of Windows closes the app, and the window the code may be in.
const STRING_UNUSED: &str = if cfg!(windows) {
    " Your pairing code hasn't been used, but signing out closes this app and empties the box. After that, copy the \
     code again from where it was printed, or make a new one on the Pi if that window has gone or 10 minutes are up."
} else {
    " Your pairing code hasn't been used, so it still works if its 10 minutes aren't up."
};

/// The hub accepted this computer, but what it gave couldn't be saved here. It takes each code only once.
pub fn paired_not_kept(detail: &str) -> Guidance {
    Guidance::problem(
        "The hub accepted this computer, but the connection couldn't be saved",
        format!(
            "This computer said: {}. That pairing code is used up. Once this is put right, make a new one on the Pi \
             and connect again.",
            detail.trim_end_matches('.')
        ),
        Next::None,
    )
}

/// The credential store works, but the saved hub's credential isn't in it.
pub fn credential_missing() -> Guidance {
    Guidance::problem(
        "This computer has lost its access to the hub",
        "What let it into the hub is no longer saved on this computer. Connect again with a new pairing code.",
        Next::PairAgain,
    )
}

/// How to clear a display's settings. The app can say it for certain only of its own official firmware.
pub const CLEAR_SETTINGS: &str =
    "With official Display firmware, holding its BOOT button for 10 seconds clears them. With another maker's firmware, \
     follow the maker's instructions.";

/// Beside setting a display up from a file.
pub const OFFICIAL_NEEDS_USB: &str =
    "Official Display firmware can't load one: it takes its setup only over a USB cable, with Add a display.";

/// Why setup details didn't get to a display over USB. The heading says what happened, and the rest adds
/// the reason or what to do, never the same again. `stay` is for a display that maker's keys wait for: unplugging it
/// would lose them.
pub fn from_usb(e: &UsbError, stay: bool) -> Guidance {
    let said = |words: &str| match one_line(words).trim_end_matches('.') {
        "" => "It didn't say why.".to_string(),
        words => format!("It said: {words}."),
    };
    let again = if stay {
        "Leave it plugged in and try again."
    } else {
        "Unplug it, plug it back in and try again."
    };
    let (title, detail) = match e {
        UsbError::Port(why) => ("The USB port didn't work", port_failed(why, stay)),
        UsbError::NoAnswer => (
            "No display answered on that port",
            "Check that it's the display's port and that the display is switched on, then try again.".into(),
        ),
        UsbError::Stopped => (
            "The display stopped answering",
            format!("It answered at first. {again}"),
        ),
        UsbError::AlreadyProvisioned => (
            "That display is already set up",
            format!("To point it at this hub, clear its settings, then try again. {CLEAR_SETTINGS}"),
        ),
        UsbError::Incompatible(version) => (
            "That Display firmware doesn't match this app",
            format!(
                "It uses version {version} of the way the app and a display talk, which this app doesn't."
            ),
        ),
        UsbError::Unexpected => (
            "The display's answer wasn't understood",
            format!("Its Display firmware may be much older or newer than this app. {again}"),
        ),
        UsbError::FirmwareKeysLocked => (
            "This display trusts another maker's Display firmware",
            "So it refused these setup details. Only installing Display firmware over USB, which erases the \
             display, can change whose Display firmware it accepts."
                .into(),
        ),
        UsbError::StorageFailed(why) => ("The display couldn't save the setup details", said(why)),
        UsbError::InvalidBundle(why) | UsbError::Refused(why) => {
            ("The display refused the setup details", said(why))
        }
    };
    Guidance::problem(title, detail, Next::None)
}

/// How to tell that a display has all it needs. A card under Displays doesn't say so: after a reinstall, the one from
/// before is still there.
const SHOWS_PAGES: &str = "If its own screen shows your pages in a few minutes, nothing more is needed.";

/// What to look for once the display may have its setup details, though no answer said so.
pub fn look_for(name: &str) -> String {
    format!("The details may have reached the display all the same, with the name {name}. {SHOWS_PAGES}")
}

/// What is still there of what was typed, when the port chosen has changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// Setup details are made, and wait to be sent.
    Details,
    /// The same, just after an install.
    Installed,
    Typed,
    /// All but the Wi-Fi details, which went as the install began.
    ButWifi,
}

/// What was on a port when it was chosen isn't there now.
pub fn port_changed(port: &str, kept: Kept) -> Guidance {
    let on = if port.is_empty() { "the port" } else { port };
    let detail = match kept {
        Kept::Details => "So the setup details weren't sent. Plug it back in, choose its port, then send them.",
        Kept::Installed => "So nothing was sent to it. Plug it back in.",
        Kept::Typed => {
            "So nothing was erased or sent. Plug it back in, then choose its port. What you typed is still here."
        }
        Kept::ButWifi => {
            "So nothing was erased. Plug it back in, choose its port, then type your Wi-Fi details again: the app \
             doesn't keep them."
        }
    };
    Guidance::problem(
        &format!("The display on {on} was unplugged or changed"),
        detail.to_string(),
        Next::None,
    )
}

/// Displays that joined the hub after setup details that may have reached the one on `port`: that they
/// did, then what it means if one of them is that display.
pub fn joined_since(joined: &[String], port: &str) -> (String, String) {
    match joined {
        [one] => (
            format!("A new display, {one}, has joined the hub"),
            format!("If it is the one on {port}, it has its setup details"),
        ),
        _ => (
            format!("New displays have joined the hub: {}", all_of(joined)),
            format!("If one of them is the display on {port}, it has its setup details"),
        ),
    }
}

/// What is true of a display whose firmware was just installed, once it is left without its setup
/// details, or while they may or may not have reached it.
pub fn not_set_up(name: &str, unsure: bool) -> String {
    let again =
        "choose Add a display and install its Display firmware over USB again, which also gives it its \
                 maker's trusted firmware keys.";
    if unsure {
        return format!(
            "{name}'s Display firmware is installed, but it may not have received its Wi-Fi and hub details. \
             {SHOWS_PAGES} If it doesn't, {again}"
        );
    }
    format!(
        "{name}'s Display firmware is installed, but it has no Wi-Fi or hub details yet. To finish later, {again}"
    )
}

/// The same, for the window to say once the wizard is no longer about that display.
pub fn left_unfinished(name: &str, unsure: bool) -> Guidance {
    let title = if unsure {
        format!("{name} may not be set up")
    } else {
        format!("{name} isn't set up yet")
    };
    Guidance::problem(&title, not_set_up(name, unsure), Next::None)
}

/// Before setup details go to `port`, where firmware was just installed for `name`: that the keys won't go with
/// them, as another display may be there by now. If the port isn't `listed`, the app never knew what was there.
pub fn keys_withheld(name: &str, port: &str, listed: bool) -> (String, String) {
    let unsure = if listed {
        format!(
            "The app can't be sure the display on {port} is the one it installed Display firmware on, as it was away or \
             changed since."
        )
    } else {
        format!(
            "The app can't watch {port}, as this computer doesn't list it. So it can't be sure the display there is \
             the one it installed Display firmware on."
        )
    };
    (
        format!("{name}'s maker's trusted firmware keys won't be sent."),
        format!(
            "{unsure} Without those keys, {name} accepts no updates until its Display firmware is installed again."
        ),
    )
}

/// Before firmware is installed on a port that was typed in and isn't listed.
pub fn cant_watch(port: &str) -> (String, String) {
    (
        format!("The app can't watch {port}, as this computer doesn't list it."),
        "So it can't be sure for long that the display there is the same one. If the setup details don't reach it soon \
         after the install, its maker's trusted firmware keys are left out, and it accepts no updates until its \
         Display firmware is installed again. If your display is on the list of USB ports, go back and choose it there."
            .into(),
    )
}

/// What to do if a display doesn't take its setup details. `stay` as for [`from_usb`].
pub fn if_not_taken(stay: bool) -> &'static str {
    if stay {
        "If the display doesn't take them, leave it plugged in and send them again. If you unplug it, you will have to \
         install its Display firmware again."
    } else {
        "If the display doesn't take them, try another cable or USB port."
    }
}

/// Setup details with the name `called` went to `to`, without the keys from the firmware just installed on
/// `from` for `name`. The display there may be the same one, back on another port or on that one, or not: a
/// paragraph for each, with what to do.
pub fn sent_elsewhere(name: &str, from: &str, called: &str, to: &str, unsure: bool) -> Guidance {
    let (title, other) = if from == to {
        (
            format!("The setup details went to {to} without its maker's trusted firmware keys"),
            name.to_string(),
        )
    } else {
        (
            format!(
                "The setup details went to {to} instead of {from}, without its maker's trusted firmware keys"
            ),
            format!("the one on {from}"),
        )
    };
    let other = if unsure {
        format!(
            "{other} may not have its setup details. Wait a few minutes. If its own screen doesn't show your \
             pages, choose"
        )
    } else {
        format!("{other} still has no setup details. Choose")
    };
    Guidance::problem(
        &title,
        format!(
            "\n\nThe display on {to} should check in as {called} within a minute or so.\n\nIf it is the display \
             you just installed, plugged in again: it has no trusted firmware keys, so it can't accept updates yet. \
             Choose Reinstall firmware over USB in its … menu.\n\nIf it is a different display: {other} Add a display \
             and install its Display firmware over USB again."
        ),
        Next::None,
    )
}

/// The warning that firmware isn't made for the display it is to go on: `whose` says "Hall's hardware".
pub fn wrong_hardware(whose: &str) -> String {
    format!(
        "This Display firmware isn't made for {whose}. It may not start, or its screen may stay blank. Go on only \
         if its maker says it works on this display."
    )
}

/// A display that hasn't checked in after a few minutes: what is so, then what to do. The app only knows
/// that nothing came.
pub fn not_checked_in() -> (&'static str, String) {
    (
        "Not checked in yet.",
        format!(
            "Look at the display's own screen for how it is getting on. If it hasn't joined your Wi-Fi, the network's \
             name or password may be mistyped, or the network may be 5 GHz only. To type them again, clear the \
             display's settings, then set it up again. {CLEAR_SETTINGS} That doesn't install its Display firmware \
             again."
        ),
    )
}

// What is said of a port that wouldn't open, which also tells the kinds apart in a [`UsbError::Port`].
const NOT_ALLOWED: &str = "This user may not be allowed to use serial ports";
const PORT_BUSY: &str =
    "Another program has the port open, such as a serial monitor, the Arduino IDE or another copy of \
                         this app";
const PORT_GONE: &str = "Nothing is on that port now";

/// Why a port wouldn't open, for a [`UsbError::Port`].
pub fn not_opened(e: &BoardError) -> String {
    match e {
        BoardError::NotAllowed(_) => NOT_ALLOWED.into(),
        BoardError::Busy(_) => PORT_BUSY.into(),
        BoardError::NoBoard(_) => PORT_GONE.into(),
        BoardError::NotInDownloadMode(d) | BoardError::Lost(d) | BoardError::Other(d) => d.clone(),
    }
}

/// Why a port couldn't be used, and what to do. `stay` as for [`from_usb`].
pub fn port_failed(why: &str, stay: bool) -> String {
    let what_to_do = match why {
        NOT_ALLOWED => {
            "On Debian and Ubuntu, run sudo usermod -aG dialout \"$USER\" in a terminal, then log out and in again."
        }
        PORT_BUSY if stay => "Close it, then try again.",
        PORT_BUSY => "Close it, or unplug the cable and plug it back in, then try again.",
        PORT_GONE => {
            "Check the cable is plugged in and is a data cable (some cables only charge), then try again."
        }
        _ => "Close any other program using the port (such as a serial monitor) and try again.",
    };
    format!("{}. {what_to_do}", sentence(one_line(why).trim_end_matches('.')))
}

/// An error's words, to stand as a sentence of their own.
fn sentence(words: &str) -> String {
    match words.get(..1) {
        Some(first) => first.to_uppercase() + &words[1..],
        None => words.to_string(),
    }
}

/// A firmware package that failed this app's checks. Nothing was sent or written.
pub fn from_package(detail: &str) -> Guidance {
    let d = sentence(&one_line(detail));
    Guidance::problem(
        "This Display firmware file failed its checks",
        format!(
            "{d}. Nothing was sent or written. The file may be damaged or incomplete: get a fresh copy from its \
             maker."
        ),
        Next::None,
    )
}

/// Why firmware isn't installed while the hub can't be reached: what the display then needs comes from the hub, and
/// until it has that it shows nothing.
pub fn install_needs_hub() -> Guidance {
    Guidance::problem(
        "Can't reach the hub",
        "Nothing was erased. After an install the display needs new setup details from the hub, so it would stay blank \
         until the hub is back. Check the Raspberry Pi is switched on and on the same network as this computer. What \
         you typed is still here.",
        Next::Retry,
    )
}

/// The board isn't the display that a reinstall was started for: what it is, as far as this computer remembers, then
/// what to do. `stopped` is whether an install was stopped by it, or it was noticed before one was asked for.
pub fn wrong_board(wanted: &str, is: Option<&KnownDisplay>, stopped: bool) -> (String, String) {
    let nothing = if stopped {
        "Nothing was erased."
    } else {
        "Nothing has been erased."
    };
    match is {
        // Another computer may have set it up as something else since.
        Some(is) if is.name != wanted => (
            format!("This board was set up as {}, not {wanted}.", is.name),
            format!(
                "{nothing} If it isn't {0} any more, remove {0} under Displays, then try again.",
                is.name
            ),
        ),
        Some(_) => (
            format!("This board was set up as another display that is also called {wanted}."),
            format!("{nothing} If it isn't that display any more, remove that one under Displays, then try again."),
        ),
        None => (
            format!("This isn't the board that was set up as {wanted}."),
            format!("{nothing} To add it as a new display, use Add a display."),
        ),
    }
}

/// After a reinstall whose old display has checked in since it began, so another board was on the port: that both
/// are kept. `joined` is whether the new one has.
pub fn still_in_use(old: &str, joined: bool) -> String {
    let was = if joined { "was" } else { "is being" };
    format!("{old} is still in use, so this {was} added as another display.")
}

/// What to do when a first install over USB stops.
pub fn from_install(e: &InstallError, port: &str) -> Guidance {
    let on = if port.is_empty() {
        "that port".to_string()
    } else {
        port.to_string()
    };
    let after = if e.erased() {
        "The display had been erased, so it won't start properly until an install finishes. Nothing else is \
         affected: try again."
    } else {
        "Nothing was written, so the display is as it was."
    };
    let (title, what) = match e {
        InstallError::WrongChip { expected, found } => (
            "This Display firmware is for a different chip".to_string(),
            format!(
                "The Display firmware file is built for an {expected}, and the board on {on} is an {found}. Check this \
                 is the file for this display."
            ),
        ),
        InstallError::FlashTooSmall { needed, found } => (
            "This board's flash is too small".to_string(),
            format!(
                "The Display firmware file needs at least {} MB of flash, and the board on {on} has {} MB.",
                needed / (1024 * 1024),
                found / (1024 * 1024)
            ),
        ),
        InstallError::PortChanged => return port_changed(port, Kept::ButWifi),
        InstallError::WrongBoard { wanted, is } => {
            let (title, detail) = wrong_board(wanted, is.as_ref(), true);
            return Guidance::problem(&title, detail, Next::None);
        }
        InstallError::SecureDownload => (
            "This board is locked against USB installs".to_string(),
            "Its chip is in Secure Download Mode, so only its maker's own tools can install on it.".to_string(),
        ),
        InstallError::Board { error, .. } => match error {
            BoardError::NoBoard(_) => (
                format!("No board found on {on}"),
                "Check the cable is plugged in and is a data cable (some cables only charge), then try \
                 again. If its port has changed, go back and choose the new one."
                    .to_string(),
            ),
            BoardError::NotAllowed(_) => (
                format!("{on} couldn't be opened"),
                port_failed(NOT_ALLOWED, false),
            ),
            BoardError::Busy(_) => (
                format!("{on} is busy"),
                port_failed(PORT_BUSY, false),
            ),
            BoardError::NotInDownloadMode(_) => (
                "The board didn't get ready to be installed on".to_string(),
                "Put it in download mode by hand: unplug the cable, hold the BOOT button while you plug it back \
                 in, then let go. Then try again. (If your board has a RESET button, holding BOOT and pressing \
                 RESET does the same.)"
                    .to_string(),
            ),
            BoardError::Lost(d) => (
                "The connection to the board was lost".to_string(),
                format!(
                    "Check the cable is firmly in, try another USB port or cable, then try again. Details: {}",
                    one_line(d)
                ),
            ),
            BoardError::Other(d) => (
                "The install didn't work".to_string(),
                format!("Details: {}", one_line(d)),
            ),
        },
    };
    Guidance {
        tone: Tone::Problem,
        title,
        detail: format!("{what} {after}"),
        next: Next::None,
    }
}

/// "Desk", "Desk and Kitchen", "Desk, Kitchen and Hall".
pub fn all_of(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// How the app's sentences name a signing key: by the app's own name for an official key, by the
/// hub's name for a key the owner named (which is only as trustworthy as the hub), and always with
/// its fingerprint.
pub fn signer_phrase(s: &Signer) -> String {
    match &s.kind {
        SignerKind::Official => format!("{} (key fingerprint {})", s.name(), s.fingerprint),
        SignerKind::Labelled(l) => format!(
            "the key the hub calls \"{l}\" (key fingerprint {})",
            s.fingerprint
        ),
        SignerKind::Unknown => format!(
            "a maker this app doesn't know (key fingerprint {})",
            s.fingerprint
        ),
    }
}

/// Who signed something, in the app's words, for a place that gives the fingerprint a line of its own.
pub fn signer_words(s: &Signer) -> String {
    match &s.kind {
        SignerKind::Official => s.name().to_string(),
        SignerKind::Labelled(l) => format!("the key the hub calls \"{l}\""),
        SignerKind::Unknown => "a maker this app doesn't know".into(),
    }
}

/// What a display card says when the display has used up its update attempts for now.
pub fn paused_words(name: &str) -> String {
    format!(
        "{name} has tried 5 updates recently and is pausing to protect its memory. It will try again after \
         about 4 hours switched on. To update now, use Reinstall firmware over USB in its … \
         menu."
    )
}

/// What a display card says beside "Stop waiting" (`Model::update_overdue`).
pub fn overdue_words(name: &str, at: CheckingIn) -> String {
    let why = match at {
        CheckingIn::Silent => format!(
            "{name} may be off or out of Wi-Fi range. Check that it is switched on and in range of its Wi-Fi."
        ),
        _ => format!("{name} is still checking in, but hasn't said that it finished."),
    };
    format!(
        "This has taken more than {LONG_UPDATE_MINUTES} minutes. {why} If you stop waiting, the update may still \
         finish."
    )
}

/// A display card's quiet line while an update could be under way (`DisplayFirmware::under_way`) and the
/// amber "Don't unplug" isn't there to say so. `known` is whether the hub is answering.
pub fn leave_plugged_in(name: &str, fw: &DisplayFirmware, known: bool) -> Option<String> {
    let until = "leave it plugged in until it shows its pages again.";
    let phase = fw.offer.as_ref().map(|(_, phase)| phase)?;
    Some(match (phase, fw.under_way) {
        (_, UnderWay::No) | (Phase::Downloading | Phase::Sent, _) => return None,
        (Phase::Waiting, _) if !known => {
            format!("{name} may have started the update since then, so leave it plugged in.")
        }
        (Phase::Waiting, _) if fw.checks_in == CheckingIn::Silent => format!(
            "Check that {name} is switched on and in range of its Wi-Fi, and leave it plugged in. The hub calls \
             the update off if it isn't finished within 24 hours."
        ),
        (Phase::Waiting, _) if fw.paused => {
            format!("Leave {name} plugged in: the update starts by itself once it can try again.")
        }
        (Phase::Waiting, _) => format!("Leave {name} plugged in: the update starts at its next check-in."),
        (Phase::Going(_), _) => format!("{name} may be part way through, so {until}"),
        (_, UnderWay::Started) => {
            format!(
                "{name} had started the update, so it may still finish: {until} You can update it again after its \
                 next check-in."
            )
        }
        (_, UnderWay::Maybe) => {
            format!(
                "{name} may have started the update, and then it may still finish: {until} You can update it again \
                 after its next check-in."
            )
        }
    })
}

/// The first sentence of some words, and the rest, for where the first is set apart.
pub fn first_sentence(words: &str) -> (&str, &str) {
    let end = words.find(". ").map_or(words.len(), |i| i + 1);
    let (first, rest) = words.split_at(end);
    (first, rest.trim_start())
}

/// As [`offer_words`], for an update still open when the hub stopped answering: what it last said. `paused`
/// is whether the display was waiting until it can try again.
pub fn last_known(phase: &Phase, offer: &FirmwareOfferView, paused: bool) -> String {
    let v = &offer.firmware_version;
    match phase {
        Phase::Waiting if paused => "Was waiting until it could try again when the hub last answered".into(),
        Phase::Waiting => "Was waiting for its next check-in when the hub last answered".into(),
        Phase::Downloading => {
            format!("Was downloading and installing Display firmware {v} when the hub last answered")
        }
        Phase::Sent => {
            format!("Had been sent Display firmware {v} and was waiting for it to restart when the hub last answered")
        }
        _ => format!("Was updating to Display firmware {v} when the hub last answered"),
    }
}

/// How to try an offer's Display firmware file again, by the button the card shows for it.
fn try_again(retry: Option<&Retry>) -> String {
    match retry {
        Some(Retry::Update(v)) => format!("Press Update over Wi-Fi to try {v} again."),
        Some(Retry::Install(v)) => {
            format!("To try again, choose Install another version in its … menu, then {v}.")
        }
        None => "To try again, add its Display firmware file to the hub again.".into(),
    }
}

/// Why an update over Wi-Fi can't be started for now (`Model::can_start_update`).
pub const UPDATE_NEEDS_HUB: &str = "Updates over Wi-Fi need the hub, which can't be reached.";

/// The same, said when someone had already agreed to one.
pub fn update_needs_hub() -> Guidance {
    Guidance::problem(
        "The update wasn't started",
        format!("{UPDATE_NEEDS_HUB} Try again when it answers."),
        Next::None,
    )
}

/// The line on a display card for its open or last update, and a sentence under it. `poll` is how soon its
/// next check-in is due, for a display that is checking in, and `retry` the card's button for the same
/// package, if it shows one.
pub fn offer_words(
    phase: &Phase,
    offer: &FirmwareOfferView,
    running: Option<&str>,
    poll: Option<&str>,
    retry: Option<&Retry>,
) -> (String, String) {
    let v = &offer.firmware_version;
    let now_runs = running.unwrap_or("the version it had");
    let still = format!("It still runs {now_runs}.");
    match phase {
        Phase::Waiting => (
            match poll {
                Some(poll) => format!("Waiting for its next check-in, within {poll}"),
                None => "Waiting for its next check-in".into(),
            },
            format!("It will install Display firmware {v} at that check-in."),
        ),
        Phase::Downloading => (
            format!("Downloading and installing Display firmware {v}"),
            format!(
                "If it takes longer than {LONG_UPDATE_MINUTES} minutes, you can stop waiting for it here."
            ),
        ),
        Phase::Sent => (
            "Sent. Waiting for the display to restart".into(),
            format!(
                "If it takes longer than {LONG_UPDATE_MINUTES} minutes, you can stop waiting for it here."
            ),
        ),
        Phase::Installed => (format!("Updated to {v}"), String::new()),
        Phase::RolledBack => {
            let back = offer
                .reported_version
                .as_deref()
                .or(running)
                .unwrap_or("its previous version");
            (
                format!("Update didn't work. This display went back to {back}"),
                format!(
                    "Its pages and settings were kept. That happens when new Display firmware ({v}) doesn't start \
                     properly or can't reach the hub. {} Or leave it: it is working on {back}.",
                    try_again(retry)
                ),
            )
        }
        Phase::Refused(r) => {
            let why = match r {
                ReportReason::NoTrustedKeys => {
                    "It has no trusted firmware keys, so it refuses every update. To give it its maker's trusted \
                     firmware keys, choose Reinstall firmware over USB in its … menu. You only need to do that once."
                }
                ReportReason::TooLarge => "The Display firmware is too big for the display's spare space.",
                ReportReason::BadFormat => {
                    "The display couldn't read the Display firmware file. It may be damaged: add the maker's file \
                     to the hub again."
                }
                ReportReason::UntrustedKey => "It isn't signed by a key the display trusts.",
                ReportReason::BadSignature => {
                    "Its signature didn't check out, so it may have been altered. Don't use it: get a fresh copy \
                     from the maker."
                }
                ReportReason::WrongDeviceType => "It is Display firmware for a different kind of display.",
                ReportReason::WrongHardware => "It isn't built for this display's hardware.",
                ReportReason::Downgrade => {
                    "The display has already installed a security fix this release lacks, so it won't go back \
                     to it."
                }
                _ => "The display gave a reason this app doesn't know.",
            };
            (
                format!("The display refused {v}"),
                format!("{why} Nothing was written. {still}"),
            )
        }
        Phase::Failed(r) => {
            let again = try_again(retry);
            let why = match r {
                ReportReason::Download => {
                    format!("The download didn't finish: the hub may have been busy, or the display's Wi-Fi dropped. {again}")
                }
                ReportReason::ImageHash => {
                    format!("The Display firmware arrived damaged, so the display threw it away. {again}")
                }
                ReportReason::Flash => format!(
                    "The display couldn't write the Display firmware to its memory. {again} If it keeps failing, \
                     use Reinstall firmware over USB."
                ),
                _ => "The display reported a problem this app doesn't know.".into(),
            };
            (format!("Updating to {v} failed"), format!("{why} {still}"))
        }
        Phase::Cancelled(reason) => (
            format!("The update to {v} was cancelled"),
            match reason.as_str() {
                "replaced" => "A newer update replaced it.",
                "package_deleted" => "Its Display firmware file was removed from the hub.",
                "display_removed" => "The display was removed.",
                "package_missing" => "The hub no longer has its Display firmware file. Add the file again.",
                _ => "If the display had already started it, it may still finish.",
            }
            .into(),
        ),
        Phase::Expired => (
            format!("The update to {v} expired"),
            format!(
                "It wasn't finished within 24 hours, so the hub called it off. {}",
                try_again(retry)
            ),
        ),
        Phase::Going(_) => (
            format!("Updating to Display firmware {v}"),
            "The hub gives a step this app doesn't know. Update the app to see it here.".into(),
        ),
        Phase::Unknown(state) => (
            format!("Updating to {v} failed"),
            format!(
                "The display reported something this app doesn't know ({}). {still}",
                one_line(state)
            ),
        ),
    }
}

/// The stages of a USB install as the wizard lists them, and which one it is at, counted from 0. The last
/// is after the install itself: `waiting` for the display's first check-in.
pub fn install_stages(p: &Progress, waiting: bool) -> (Vec<String>, usize) {
    let now = match &p.step {
        _ if waiting => 4,
        Step::Connecting => 0,
        Step::Erasing => 1,
        Step::Writing { .. } => 2,
        Step::Restarting | Step::SettingUp => 3,
    };
    let installing = if now == 2 && p.total > 0 {
        format!(
            "Installing the Display firmware: {} of {}",
            size_text(p.written),
            size_text(p.total)
        )
    } else {
        "Installing the Display firmware".into()
    };
    let connecting = if now == 0 {
        "Connecting to the display (nothing is erased yet)"
    } else {
        "Connecting to the display"
    };
    let stages = vec![
        connecting.into(),
        "Erasing the display".into(),
        installing,
        "Restarting, and sending its setup details".into(),
        "Waiting for its first check-in".into(),
    ];
    (stages, now)
}

/// The same for a display that keeps its firmware.
pub fn setup_stages(waiting: bool) -> (Vec<String>, usize) {
    let stages = vec![
        "Sending its setup details".into(),
        "Waiting for its first check-in".into(),
    ];
    (stages, usize::from(waiting))
}

/// How much of the firmware is written, from 0 to 1.
pub fn install_done(p: &Progress) -> f32 {
    match p.step {
        Step::Connecting | Step::Erasing => 0.0,
        Step::Writing { .. } if p.total == 0 => 0.0,
        Step::Writing { .. } => (p.written as f64 / p.total as f64) as f32,
        Step::Restarting | Step::SettingUp => 1.0,
    }
}

// ----- official firmware the app copies to the hub by itself -----

/// Said wherever copying firmware to the hub is.
pub const INSTALLS_NOTHING: &str = "Copying it to the hub installs nothing on any display.";

/// The app has copied it, and the hub removed `gone` to make room.
pub fn official_copied(version: &str, gone: &str) -> Guidance {
    let more = format!(" It replaced {gone}, which no display was being offered.");
    official_done(copied_title(version), more)
}

/// The app has copied it. `gone` is what else has left the hub since, for whatever reason.
pub fn official_added(version: &str, gone: &[String]) -> Guidance {
    official_done(copied_title(version), no_longer(gone))
}

/// It is there after a try that seemed to fail.
pub fn official_there(version: &str, gone: &[String]) -> Guidance {
    let title = format!("Official Display firmware {version} is on the hub");
    official_done(title, no_longer(gone))
}

fn copied_title(version: &str) -> String {
    format!("Copied {} to the hub", official_title(version))
}

fn no_longer(gone: &[String]) -> String {
    if gone.is_empty() {
        return String::new();
    }
    format!(" The hub no longer has {}.", all_of(gone))
}

fn official_done(title: String, more: String) -> Guidance {
    let detail = format!(
        "It came with this app.{more} {INSTALLS_NOTHING} A display gets it when you start an update on the \
         Displays page."
    );
    Guidance::done(title, detail)
}

/// What copying it does to the other packages on the hub.
fn room_words(room: &OfficialRoom) -> String {
    match room {
        OfficialRoom::Free => String::new(),
        OfficialRoom::Replaces(gone) | OfficialRoom::PushesOut(gone) => format!(
            "The hub keeps {SHELF_KEEPS} versions for each kind of display, so copying this one would \
             remove {gone}."
        ),
        OfficialRoom::AllOnOffer => format!(
            "The hub keeps {SHELF_KEEPS} versions for each kind of display, and each of those is on offer to a \
             display, so it has no room for this one until one of those updates finishes, or you cancel one \
             on the Displays page."
        ),
    }
}

/// Under the button that copies it: what the app does about it by itself, and what the button does. `None`
/// when there is no button.
pub fn official_hint(state: &OfficialState, room: &OfficialRoom) -> Option<String> {
    let does = match state {
        OfficialState::Settled => return None,
        OfficialState::CopiedBefore => {
            "This version came with the app. Display firmware that has been removed from the hub stays off it, so \
             the app won't copy it back by itself. You can copy it with the Copy button above."
        }
        OfficialState::NoRoom => "This version came with the app.",
        OfficialState::Copying => {
            "This version came with the app, which is copying it to the hub now. The other buttons work again when \
             the copy ends."
        }
        OfficialState::GaveUp => {
            "This version came with the app, which tried twice to copy it and couldn't. You can copy it with the Copy \
             button above, or the app tries again after it is next started."
        }
        OfficialState::Waiting | OfficialState::Now => {
            "This version came with the app, which copies it to the hub by itself when nothing else is going on."
        }
    };
    let by_hand = match (state, room) {
        (OfficialState::NoRoom, OfficialRoom::PushesOut(_)) => {
            "The app won't do that by itself: use the Copy button above if you want it."
        }
        _ => "",
    };
    let words = [does, &room_words(room), by_hand, INSTALLS_NOTHING];
    let said: Vec<&str> = words.into_iter().filter(|w| !w.is_empty()).collect();
    Some(said.join(" "))
}

/// Why the app's own last try failed, and what it does next.
pub fn official_trouble(why: &Guidance, state: &OfficialState) -> String {
    let again = matches!(state, OfficialState::Waiting | OfficialState::Now);
    let next = if again {
        " The app tries once more by itself."
    } else {
        ""
    };
    // Once it has given up, the words before this say so.
    let first = if *state == OfficialState::GaveUp {
        ""
    } else {
        "The app's last try didn't work. "
    };
    format!("{first}{}. {}{next}", why.title, why.detail)
}

/// The hub went quiet while the app's own copy was being sent.
pub fn copy_cut_short() -> Guidance {
    Guidance::problem(
        "The hub stopped answering part way",
        "The connection may have dropped, or the hub may have been busy.",
        Next::None,
    )
}

/// A failure of the app's own that nothing else explains.
pub fn not_copied(why: &str) -> Guidance {
    Guidance::problem("Couldn't copy it to the hub", one_line(why), Next::None)
}

/// The app can't remember that it has copied official firmware to this hub.
pub fn official_not_saved(why: &str) -> Guidance {
    Guidance::problem(
        "Couldn't save on this computer",
        format!(
            "The app couldn't note that this hub has had its official Display firmware. If you remove that from the hub, \
             the app may copy it again after it is next started. Nothing was installed on a display. {why}"
        ),
        Next::None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_protocol::ErrorBody;

    #[test]
    fn a_credential_store_that_didnt_work_at_start_up_can_be_tried_again() {
        assert_eq!(
            from_store("locked", Doing::Other).next,
            Next::None,
            "after anything else"
        );
        assert_eq!(
            from_store("locked", Doing::Other).stopped_a_check().next,
            Next::Retry
        );
        // Being told to connect again, or that something worked, stays as it is.
        let done = Guidance::done("Connected", "").stopped_a_check();
        assert_eq!(done.next, Next::None);
    }

    #[test]
    fn an_install_shows_its_five_stages_and_only_the_firmware_has_a_figure() {
        let at = |step, written| Progress {
            step,
            written,
            total: 2 << 20,
        };
        let writing = Step::Writing {
            name: "app".into(),
            index: 3,
            count: 4,
        };
        let shown = |p: &Progress, waiting| {
            let (stages, now) = install_stages(p, waiting);
            assert_eq!(stages.len(), 5);
            (stages[now].clone(), install_done(p))
        };
        let (words, done) = shown(&at(Step::Connecting, 0), false);
        assert!(words.contains("nothing is erased yet") && done == 0.0, "{words}");
        assert_eq!(
            shown(&at(Step::Erasing, 0), false),
            ("Erasing the display".into(), 0.0)
        );
        let (words, done) = shown(&at(writing, 1 << 20), false);
        assert!(words.ends_with("1.0 MB of 2.0 MB") && done == 0.5, "{words}");
        for step in [Step::Restarting, Step::SettingUp] {
            let (words, done) = shown(&at(step, 2 << 20), false);
            assert!(words.starts_with("Restarting") && done == 1.0, "{words}");
        }
        let (words, _) = shown(&at(Step::SettingUp, 2 << 20), true);
        assert_eq!(words, "Waiting for its first check-in");
        // That nothing is erased stops being so.
        let (stages, _) = install_stages(&at(Step::Erasing, 0), false);
        assert_eq!(stages[0], "Connecting to the display");
        // The same last stage for a display that keeps its firmware.
        let (stages, now) = setup_stages(true);
        assert_eq!(stages[now], words);
    }

    #[test]
    fn a_failed_name_lookup_names_the_host_and_offers_the_address_instead() {
        let e = ClientError::NameNotFound {
            host: "raspberrypi.local".into(),
            detail: "dns error\u{1b}".into(),
        };
        let g = from_client(&e, Doing::Pairing, "raspberrypi.local:8443");
        assert_eq!(g.title, "This computer can't find the hub");
        assert!(g.detail.contains("its name, raspberrypi.local"));
        assert!(g.detail.contains("with the Pi's address in it"));
        assert_eq!(
            pairing_help(&e, "raspberrypi.local:8443"),
            Some(PairingHelp::ByAddress)
        );
        assert!(g.detail.contains("Details: dns error"));
        assert!(!g.detail.contains('\u{1b}'));
        assert_eq!(g.next, Next::Retry);
    }

    #[test]
    fn a_timeout_on_a_local_name_suggests_the_address_but_an_ip_does_not() {
        let local = from_client(&ClientError::Timeout, Doing::Pairing, "pi.local:8443");
        assert!(local.detail.contains("with the Pi's address in it"));
        let help = |address| pairing_help(&ClientError::Timeout, address);
        assert_eq!(help("pi.local:8443"), Some(PairingHelp::ByAddress));
        let ip = from_client(&ClientError::Timeout, Doing::Pairing, "192.168.1.20:8443");
        assert!(!ip.detail.contains("the Pi's address"));
        assert_eq!(help("192.168.1.20:8443"), None);
    }

    fn status(code: ErrorCode) -> ClientError {
        ClientError::Status {
            status: 401,
            body: Some(ErrorBody::new(code, "msg")),
        }
    }

    #[test]
    fn impersonation_is_a_stop_with_no_retry() {
        let g = from_client(&ClientError::IdentityMismatch, Doing::Other, "pi.local:8443");
        assert_eq!((g.tone, g.next), (Tone::Danger, Next::None));
        assert!(g.detail.contains("pi.local:8443"));
        // Before connecting there is no hub connected to, and no Settings to disconnect from it in.
        let g = from_client(&ClientError::IdentityMismatch, Doing::Pairing, "pi.local:8443");
        assert_eq!((g.tone, g.next), (Tone::Danger, Next::None));
        assert!(g.detail.contains("pi.local:8443") && g.detail.contains("pairing code"));
        assert!(
            !g.detail.contains("Settings") && !g.detail.contains("connected to"),
            "{}",
            g.detail
        );
    }

    #[test]
    fn pairing_codes_explain_what_to_do() {
        let used = from_client(&status(ErrorCode::EnrolmentUsed), Doing::Pairing, "x");
        assert_eq!(used.tone, Tone::Danger);
        // What to do about someone else having used it, with the commands for it.
        assert_eq!(
            pairing_help(&status(ErrorCode::EnrolmentUsed), "x"),
            Some(PairingHelp::Used)
        );
        assert_eq!(pairing_help(&status(ErrorCode::EnrolmentExpired), "x"), None);
        assert!(
            from_client(&status(ErrorCode::EnrolmentExpired), Doing::Pairing, "x")
                .title
                .contains("expired")
        );
        let revoked = from_client(&status(ErrorCode::TokenRevoked), Doing::Other, "x");
        assert_eq!(revoked.next, Next::PairAgain);
        let offline = from_client(&ClientError::Timeout, Doing::Other, "x");
        assert_eq!(
            (offline.title.as_str(), offline.next),
            ("Can't reach the hub", Next::Retry)
        );
    }

    #[test]
    fn sizes_in_hub_messages_are_said_in_mb_or_kb() {
        assert_eq!(
            sizes_in_words("This firmware is 1482752 bytes, too big for 1048576 bytes."),
            "This firmware is 1.4 MB, too big for 1.0 MB."
        );
        assert_eq!(sizes_in_words("2048 bytes"), "2 KB");
        // Not a number of bytes: left alone.
        assert_eq!(sizes_in_words("a1 bytes, some bytes"), "a1 bytes, some bytes");
    }

    #[test]
    fn a_busy_hub_says_why_when_it_can() {
        let e = ClientError::Status {
            status: 503,
            body: Some(ErrorBody::new(
                ErrorCode::Unavailable,
                "This display is already downloading firmware. Try again when that download ends.",
            )),
        };
        let g = from_client(&e, Doing::Other, "x");
        assert_eq!(g.title, "The hub is busy");
        assert!(g.detail.contains("already downloading"), "{}", g.detail);
        let bare = ClientError::Status {
            status: 503,
            body: Some(ErrorBody::new(ErrorCode::Unavailable, "")),
        };
        assert!(from_client(&bare, Doing::Other, "x")
            .detail
            .contains("Try again in a moment"));
        // A conflict elsewhere is the hub's own reason, under a plain title.
        let e = ClientError::Status {
            status: 409,
            body: Some(ErrorBody::new(ErrorCode::Conflict, "Something specific.")),
        };
        let g = from_client(&e, Doing::Other, "x");
        assert_eq!(
            (g.title.as_str(), g.detail.as_str()),
            ("The hub refused that", "Something specific.")
        );
    }

    #[test]
    fn hub_messages_are_shown_without_control_characters() {
        let e = ClientError::Status {
            status: 409,
            body: Some(ErrorBody::new(ErrorCode::Conflict, "a\u{1b}[31mb")),
        };
        assert_eq!(from_client(&e, Doing::Other, "x").detail, "a[31mb");
    }

    #[test]
    fn a_string_the_store_stopped_is_still_good_but_signing_out_loses_it() {
        let said = from_store("locked", Doing::Pairing).detail;
        assert!(said.contains("hasn't been used"));
        assert_eq!(
            said.contains("signing out closes this app"),
            cfg!(windows),
            "{said}"
        );
        assert_eq!(said.contains("still works"), !cfg!(windows), "{said}");
    }
}
