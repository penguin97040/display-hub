//! The real [`Board`]: an ESP32 in its built-in loader, through the esp-rs project's `espflash`
//! library. Everything this does is decided in `firmware.rs`; this only carries it out, and sorts
//! espflash's errors into the kinds a person can act on.

use std::time::Duration;

use espflash::connection::{Connection, ResetAfterOperation, ResetBeforeOperation};
use espflash::flasher::Flasher;
use espflash::target::{Chip, ProgressCallbacks};
use hub_client::usb::{ChipCode, UsbError};
use serialport::{SerialPortType, UsbPortInfo};

use crate::firmware::{Board, BoardError, BoardInfo};

/// The speed the loader starts at. It is kept for the whole install: slower than espflash can go,
/// but it works with every USB serial chip and cable.
const BAUD: u32 = 115_200;

/// The USB product number of the chip's own USB port. espflash goes by the same number, and keeps it private.
const OWN_USB_PID: u16 = 0x1001;

pub struct EspBoard {
    port: String,
    flasher: Option<Flasher>,
}

impl EspBoard {
    pub fn new(port: &str) -> Self {
        EspBoard {
            port: port.to_string(),
            flasher: None,
        }
    }

    fn flasher(&mut self) -> Result<&mut Flasher, BoardError> {
        self.flasher
            .as_mut()
            .ok_or_else(|| BoardError::Other("not connected to the board".into()))
    }
}

/// The USB details of a port, which tell espflash how to reset the board (boards with the chip's
/// own USB reset differently from ones with a USB serial chip). Zeros when it isn't a USB port.
fn usb_info(port: &str) -> UsbPortInfo {
    serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .find(|p| p.port_name == port)
        .and_then(|p| match p.port_type {
            SerialPortType::UsbPort(u) => Some(u),
            _ => None,
        })
        .unwrap_or(UsbPortInfo {
            vid: 0,
            pid: 0,
            serial_number: None,
            manufacturer: None,
            product: None,
        })
}

/// The code of the chip with this MAC address, as espflash writes one: `02:00:00:00:00:01`. `None` for anything
/// else, and for the all-zeros or all-ones of a chip whose address couldn't be read, which many could share.
fn chip_code(mac: &str) -> Option<ChipCode> {
    let byte = |s: &str| {
        let hex = s.len() == 2 && s.bytes().all(|b| b.is_ascii_hexdigit());
        hex.then(|| u8::from_str_radix(s, 16).ok()).flatten()
    };
    let bytes = mac.split(':').map(byte).collect::<Option<Vec<u8>>>()?;
    let mac: [u8; 6] = bytes.try_into().ok()?;
    (mac != [0; 6] && mac != [0xff; 6]).then(|| ChipCode::of_mac(&mac))
}

/// Whether a board is restarted by the chip's own watchdog, a timer that resets the whole chip. On the
/// chip's own USB, a reset over the port's lines doesn't look at the BOOT button again, so a board that was put in
/// download mode by hand would stay in it. A USB serial chip's lines reset the board in full, so it needs none.
fn by_watchdog(chip: Chip, usb_pid: u16) -> bool {
    // The chips espflash does this for on that port.
    usb_pid == OWN_USB_PID && matches!(chip, Chip::Esp32c3 | Chip::Esp32c5 | Chip::Esp32s3)
}

/// Whether a port that wouldn't open is there all the same, on Windows, where the error for one in use can't be
/// told from the error for one that has gone. Elsewhere it can, so this is false.
pub fn still_listed(port: &str) -> bool {
    cfg!(windows)
        && serialport::available_ports()
            .unwrap_or_default()
            .iter()
            .any(|p| p.port_name.eq_ignore_ascii_case(port))
}

/// A port that wouldn't open. The one place that says why, for everything that opens one.
pub fn open_error(port: &str, e: &serialport::Error, still_listed: bool) -> BoardError {
    let text = e.to_string();
    let lower = text.to_lowercase();
    let says = |any: &[&str]| any.iter().any(|w| lower.contains(w));
    match e.kind() {
        serialport::ErrorKind::Io(std::io::ErrorKind::PermissionDenied) => BoardError::NotAllowed(text),
        serialport::ErrorKind::Io(std::io::ErrorKind::WouldBlock) => BoardError::Busy(text),
        // `NoDevice` is also how serialport gives a port that is open elsewhere.
        _ if says(&["denied", "busy", "in use"]) => BoardError::Busy(text),
        // On Windows the words are in the user's language, so a port that is there all the same is in use.
        serialport::ErrorKind::NoDevice
            if still_listed && !says(&["not found", "no such", "cannot find"]) =>
        {
            BoardError::Busy(text)
        }
        serialport::ErrorKind::NoDevice | serialport::ErrorKind::Io(std::io::ErrorKind::NotFound) => {
            BoardError::NoBoard(text)
        }
        _ if says(&["not found", "no such", "cannot find"]) => BoardError::NoBoard(format!("{port}: {text}")),
        _ => BoardError::Other(text),
    }
}

/// The same, for asking what is on a port and for sending to it.
pub fn port_error(port: &str, e: &serialport::Error, still_listed: bool) -> UsbError {
    UsbError::Port(crate::guidance::not_opened(&open_error(port, e, still_listed)))
}

/// An espflash error, sorted by what to do about it.
fn sort(e: espflash::Error) -> BoardError {
    use espflash::Error as E;
    let text = e.to_string();
    let detail = match std::error::Error::source(&e) {
        Some(s) => format!("{text}: {s}"),
        None => text.clone(),
    };
    let lower = detail.to_lowercase();
    match e {
        E::Connection(_) => {
            if lower.contains("serial port not found") {
                BoardError::NoBoard(detail)
            } else if lower.contains("denied") || lower.contains("busy") {
                BoardError::Busy(detail)
            } else if lower.contains("failed to connect")
                || lower.contains("boot mode")
                || lower.contains("sync")
                || lower.contains("timeout")
            {
                BoardError::NotInDownloadMode(detail)
            } else {
                BoardError::Lost(detail)
            }
        }
        E::SerialNotFound(_) | E::NoSerial => BoardError::NoBoard(detail),
        E::ChipDetectError(_) => BoardError::NotInDownloadMode(detail),
        E::Flashing(_) | E::RomError(_) | E::VerifyFailed | E::DigestMismatch(..) => BoardError::Lost(detail),
        _ => BoardError::Other(detail),
    }
}

/// Hands espflash's progress to the board's caller, in bytes of the part being written. espflash
/// 4.7 counts in blocks, not bytes: `init` gives the number of blocks and `update` the blocks sent
/// so far, so the count is scaled to the part's length.
struct Report<'a> {
    progress: &'a mut dyn FnMut(u64),
    /// The part's length in bytes.
    part_len: u64,
    /// The blocks espflash will send, once `init` has said.
    blocks: u64,
}

impl<'a> Report<'a> {
    fn new(part_len: usize, progress: &'a mut dyn FnMut(u64)) -> Self {
        Report {
            progress,
            part_len: part_len as u64,
            blocks: 0,
        }
    }

    /// The bytes written after `current` blocks, never more than the part.
    fn bytes(&self, current: usize) -> u64 {
        if self.blocks == 0 {
            return 0;
        }
        let done = (current as u128).min(self.blocks as u128);
        (done * self.part_len as u128 / self.blocks as u128) as u64
    }
}

impl ProgressCallbacks for Report<'_> {
    fn init(&mut self, _addr: u32, total: usize) {
        self.blocks = total as u64;
        (self.progress)(0)
    }
    fn update(&mut self, current: usize) {
        let n = self.bytes(current);
        (self.progress)(n)
    }
    fn verifying(&mut self) {}
    fn finish(&mut self, _skipped: bool) {
        (self.progress)(self.part_len)
    }
}

impl Board for EspBoard {
    fn connect(&mut self) -> Result<BoardInfo, BoardError> {
        let serial = serialport::new(&self.port, BAUD)
            .flow_control(serialport::FlowControl::None)
            .timeout(Duration::from_secs(3))
            .open_native()
            .map_err(|e| open_error(&self.port, &e, still_listed(&self.port)))?;
        // espflash runs its "after" reset at the end of every `write_bin_to_flash`. With a hard reset
        // there, the board would restart into half-written flash after the first part and stop
        // answering. So it stays in the loader stub between parts, and `restart` resets it once.
        let connection = Connection::new(
            serial,
            usb_info(&self.port),
            ResetAfterOperation::NoResetNoStub,
            ResetBeforeOperation::DefaultReset,
            BAUD,
        );
        // The loader stub is faster and checks each write; nothing is skipped, and every write is
        // read back and compared.
        let mut flasher = Flasher::connect(connection, true, true, false, None, None).map_err(sort)?;
        let secure_download = flasher.secure_download_mode();
        let info = flasher.device_info().map_err(sort)?;
        self.flasher = Some(flasher);
        Ok(BoardInfo {
            chip: info.chip.to_string().to_lowercase(),
            flash_bytes: u64::from(info.flash_size.size()),
            secure_download,
            chip_code: info.mac_address.as_deref().and_then(chip_code),
        })
    }

    fn erase_all(&mut self) -> Result<(), BoardError> {
        self.flasher()?.erase_flash().map_err(sort)
    }

    fn write(&mut self, offset: u32, bytes: &[u8], progress: &mut dyn FnMut(u64)) -> Result<(), BoardError> {
        let mut report = Report::new(bytes.len(), progress);
        self.flasher()?
            .write_bin_to_flash(offset, bytes, &mut report)
            .map_err(sort)
    }

    fn restart(mut self: Box<Self>) -> Result<(), BoardError> {
        let mut flasher = self
            .flasher
            .take()
            .ok_or_else(|| BoardError::Other("not connected to the board".into()))?;
        let chip = flasher.chip();
        let connection = flasher.connection();
        // The connection's "after" setting is to stay in the stub (see `connect`), so this resets
        // the board directly.
        let result = if by_watchdog(chip, connection.usb_pid()) {
            // The watchdog goes off about 30 ms after it is set, and the port goes with it. That can be before
            // its last reply is read, so an error here doesn't mean the board didn't restart. After an install,
            // every part has been checked by now, and if the board has gone, sending its setup details says so.
            if chip.rtc_wdt_reset(connection).is_err() {
                let _ = connection.reset();
            }
            Ok(())
        } else {
            // The way espflash's own hard reset does (USB-Serial-JTAG aware).
            connection.reset().map_err(sort)
        };
        // Dropping the flasher closes the port, so provisioning can open it.
        drop(flasher);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guidance;

    #[test]
    fn ports_that_wont_open_are_sorted_into_what_to_do() {
        let e = |kind, text: &str| serialport::Error::new(kind, text);
        assert!(matches!(
            open_error("COM9", &e(serialport::ErrorKind::NoDevice, "gone"), false),
            BoardError::NoBoard(_)
        ));
        assert!(matches!(
            open_error(
                "COM5",
                &e(
                    serialport::ErrorKind::Io(std::io::ErrorKind::PermissionDenied),
                    "x"
                ),
                false
            ),
            BoardError::NotAllowed(_)
        ));
        assert!(matches!(
            open_error(
                "COM5",
                &e(serialport::ErrorKind::Unknown, "Access is denied."),
                false
            ),
            BoardError::Busy(_)
        ));
        // What Windows and Linux say of a port that is open elsewhere.
        for (kind, text) in [
            (serialport::ErrorKind::NoDevice, "Access is denied."),
            (serialport::ErrorKind::NoDevice, "Device or resource busy"),
            (
                serialport::ErrorKind::Io(std::io::ErrorKind::WouldBlock),
                "Resource temporarily unavailable",
            ),
        ] {
            let e = open_error("COM5", &e(kind, text), false);
            assert!(matches!(e, BoardError::Busy(_)), "{text}: {e:?}");
        }
        assert!(matches!(
            open_error(
                "COM5",
                &e(
                    serialport::ErrorKind::Unknown,
                    "The system cannot find the file specified."
                ),
                false
            ),
            BoardError::NoBoard(_)
        ));
        assert!(matches!(
            sort(espflash::Error::SerialNotFound("COM5".into())),
            BoardError::NoBoard(_)
        ));
        assert!(matches!(sort(espflash::Error::VerifyFailed), BoardError::Lost(_)));
    }

    #[test]
    fn a_port_still_listed_is_in_use_whatever_language_the_error_is_in() {
        // Windows says both of these in the user's language, and serialport gives both as `NoDevice`.
        let e = serialport::Error::new(serialport::ErrorKind::NoDevice, "Zugriff verweigert");
        assert!(matches!(open_error("COM5", &e, true), BoardError::Busy(_)));
        assert!(matches!(open_error("COM5", &e, false), BoardError::NoBoard(_)));
        // One that says it is gone is believed, though the list hasn't caught up.
        let gone = "The system cannot find the file specified.";
        let e = serialport::Error::new(serialport::ErrorKind::NoDevice, gone);
        assert!(matches!(open_error("COM5", &e, true), BoardError::NoBoard(_)));
    }

    /// What asking a port, sending to it and installing on it each say when it wouldn't open.
    fn said_of(kind: serialport::ErrorKind, text: &str) -> [String; 3] {
        let e = serialport::Error::new(kind, text);
        let UsbError::Port(why) = port_error("COM5", &e, false) else {
            panic!("about the port")
        };
        let install = crate::firmware::InstallError::Board {
            error: open_error("COM5", &e, false),
            erased: false,
        };
        [
            guidance::port_failed(&why, false),
            guidance::from_usb(&port_error("COM5", &e, false), false).detail,
            guidance::from_install(&install, "COM5").detail,
        ]
    }

    #[test]
    fn a_port_that_wont_open_is_explained_alike_wherever_it_is_opened() {
        use serialport::ErrorKind::{Io, NoDevice};
        use std::io::ErrorKind::PermissionDenied;
        for said in said_of(Io(PermissionDenied), "Permission denied") {
            for part in [
                "This user may not be allowed to use serial ports",
                "sudo usermod -aG dialout \"$USER\"",
                "then log out and in again",
            ] {
                assert!(said.contains(part), "{part}: {said}");
            }
            assert!(!said.contains("program"), "{said}");
        }
        for said in said_of(NoDevice, "Access is denied.") {
            assert!(said.contains("Another program has the port open"), "{said}");
        }
        for said in said_of(NoDevice, "The system cannot find the file specified.") {
            assert!(
                said.contains("Check the cable") && !said.contains("program"),
                "{said}"
            );
        }
    }

    #[test]
    fn espflash_block_counts_become_bytes_of_the_part() {
        let mut seen = Vec::new();
        let mut record = |n: u64| seen.push(n);
        {
            // A 10,000-byte part sent in 4 blocks, as espflash reports it.
            let mut r = Report::new(10_000, &mut record);
            r.update(1); // before init: nothing known yet
            r.init(0x10000, 4);
            for i in 1..=4 {
                r.update(i);
            }
            r.update(9); // more blocks than it said: clamped to the part
            r.finish(false);
        }
        assert_eq!(seen, [0, 0, 2_500, 5_000, 7_500, 10_000, 10_000, 10_000]);

        // A part larger than a u64 product of blocks and bytes would overflow in a naive sum.
        let mut last = 0;
        let mut keep = |n: u64| last = n;
        let mut r = Report::new(8 << 20, &mut keep);
        r.init(0, usize::MAX);
        r.update(usize::MAX / 2);
        assert!(last > 0 && last < 8 << 20, "{last}");
    }

    #[test]
    fn only_a_chip_on_its_own_usb_is_restarted_by_its_watchdog() {
        // An ESP32-S3's own port, then its USB serial chips: CP210x, CH343 and CH340.
        for (usb_pid, watchdog) in [(0x1001, true), (0xEA60, false), (0x55D3, false), (0x7523, false)] {
            assert_eq!(by_watchdog(Chip::Esp32s3, usb_pid), watchdog, "{usb_pid:#x}");
        }
        // A port that isn't USB, or whose details couldn't be read.
        assert!(!by_watchdog(Chip::Esp32s3, 0));
        // espflash can't set this one's watchdog.
        assert!(!by_watchdog(Chip::Esp32c6, 0x1001));
    }

    #[test]
    fn a_chip_is_known_by_its_address_and_one_that_cant_be_read_has_no_code() {
        // Worked out apart from the app: the start of SHA-256("display-hub chip id\0" + the address).
        let code = ChipCode::parse("b57a0520211e51e5");
        assert!(code.is_some());
        assert_eq!(chip_code("02:00:00:00:00:01"), code);
        for unreadable in [
            "",
            "00:00:00:00:00:00",
            "ff:ff:ff:ff:ff:ff",
            "02:00:00:00:00",
            "02:00:00:00:00:01:02",
            "02:00:00:00:00:+1",
            "020000000001",
        ] {
            assert_eq!(chip_code(unreadable), None, "{unreadable:?}");
        }
    }

    #[test]
    fn a_port_with_nothing_on_it_is_no_board() {
        let mut b = EspBoard::new("/dev/display-hub-no-such-port");
        assert!(matches!(b.connect(), Err(BoardError::NoBoard(_))));
        assert!(matches!(b.erase_all(), Err(BoardError::Other(_))));
    }
}
