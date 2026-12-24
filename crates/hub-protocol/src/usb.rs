//! Provisioning over USB serial: the messages and their line framing (`docs/protocol-v1.md`, "Over
//! USB").
//!
//! One UTF-8 JSON object per line, ending in `\n`, at most [`MAX_LINE_BYTES`]. Lines that don't start
//! with `{` are ignored by both sides, so boot logs on the same port are harmless.

use serde::{Deserialize, Serialize};

use crate::device::DeviceInfo;
use crate::provisioning::Bundle;

pub const BAUD_RATE: u32 = 115_200;
/// The longest line either side sends or accepts, `\n` included.
pub const MAX_LINE_BYTES: usize = 16 * 1024;
/// How long either side waits for each answer.
pub const ANSWER_TIMEOUT_SECONDS: u64 = 10;
/// Characters in a display's `chip_id`.
pub const CHIP_ID_HEX_LEN: usize = 16;

/// What the manager sends. A bundle is large next to a `hello`, but only a few messages are ever
/// sent, so it isn't boxed.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToDisplay {
    Hello { protocol_version: u32 },
    Provision { bundle: Bundle },
}

impl std::fmt::Debug for ToDisplay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ToDisplay::Hello { protocol_version } => f
                .debug_struct("Hello")
                .field("protocol_version", protocol_version)
                .finish(),
            // Bundle's own Debug leaves out the secret and the Wi-Fi password.
            ToDisplay::Provision { bundle } => f.debug_struct("Provision").field("bundle", bundle).finish(),
        }
    }
}

/// What the display answers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromDisplay {
    Hello {
        #[serde(flatten)]
        device: DeviceInfo,
        /// Whether it already holds a bundle. If so, it refuses another until factory-reset.
        provisioned: bool,
        /// A short code worked out from the chip, to tell one display from another over USB:
        /// [`CHIP_ID_HEX_LEN`] lower-case hexadecimal characters. Firmware before 0.2.0 doesn't send
        /// it. It is never sent to a hub, so it isn't part of [`DeviceInfo`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chip_id: Option<String>,
    },
    Provisioned,
    Error {
        code: UsbErrorCode,
        message: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsbErrorCode {
    /// The bundle broke a rule, or isn't for this protocol version.
    InvalidBundle,
    /// The display is already set up. It must be factory-reset on the device itself first.
    AlreadyProvisioned,
    /// The display couldn't save the bundle.
    StorageFailed,
    /// The display already trusts a different set of firmware keys, and only a first install over
    /// USB (**Install firmware**, which erases it) can change them.
    FirmwareKeysLocked,
    /// A code from a newer revision.
    #[serde(other)]
    Unrecognised,
}

/// One message as a line, ready to write.
pub fn encode<T: Serialize>(msg: &T) -> Vec<u8> {
    let mut line = serde_json::to_vec(msg).expect("protocol messages always serialise");
    line.push(b'\n');
    line
}

/// One framed line.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// A line starting with `{`, without its line ending. Not yet parsed.
    Json(String),
    /// A line longer than [`MAX_LINE_BYTES`] was dropped.
    Overlong,
}

/// Splits a byte stream into lines, skipping anything that isn't JSON and dropping overlong lines
/// without ever holding more than [`MAX_LINE_BYTES`].
#[derive(Debug, Default)]
pub struct LineReader {
    buf: Vec<u8>,
    discarding: bool,
}

impl LineReader {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Line> {
        let mut out = Vec::new();
        for &b in bytes {
            if b == b'\n' {
                if self.discarding {
                    self.discarding = false;
                } else {
                    let mut line = std::mem::take(&mut self.buf);
                    if line.last() == Some(&b'\r') {
                        line.pop();
                    }
                    if line.first() == Some(&b'{') {
                        // Invalid UTF-8 can't be JSON; keep it so the parser reports it.
                        out.push(Line::Json(String::from_utf8_lossy(&line).into_owned()));
                    }
                }
            } else if !self.discarding {
                self.buf.push(b);
                if self.buf.len() >= MAX_LINE_BYTES {
                    self.buf.clear();
                    self.discarding = true;
                    out.push(Line::Overlong);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_skip_logs_and_split_anywhere() {
        let mut r = LineReader::default();
        assert!(r
            .push(b"I (312) boot: ESP-IDF v5.3\r\n{\"type\":\"pro")
            .is_empty());
        let lines = r.push(b"visioned\"}\r\n\n  {\"not\":\"first\"}\n");
        assert_eq!(lines, vec![Line::Json(r#"{"type":"provisioned"}"#.into())]);
        let msg: FromDisplay = match &lines[0] {
            Line::Json(s) => serde_json::from_str(s).unwrap(),
            Line::Overlong => unreachable!(),
        };
        assert_eq!(msg, FromDisplay::Provisioned);
    }

    #[test]
    fn overlong_lines_are_dropped_and_the_next_one_is_read() {
        let mut r = LineReader::default();
        let mut lines = r.push(&vec![b'{'; MAX_LINE_BYTES + 100]);
        lines.extend(r.push(b"tail\n{\"type\":\"provisioned\"}\n"));
        assert_eq!(
            lines,
            vec![Line::Overlong, Line::Json(r#"{"type":"provisioned"}"#.into())]
        );
        assert!(r.buf.capacity() <= MAX_LINE_BYTES * 2);
    }

    /// The chip's code goes over USB only: what a display tells the hub about itself never holds it.
    #[test]
    fn hello_keeps_the_chip_id_out_of_device_info() {
        let text = r#"{"type":"hello","device_type":"d","firmware_version":"0.2.0","hardware_revision":"h",
            "protocol_version":1,"provisioned":true,"chip_id":"0123456789abcdef"}"#;
        let FromDisplay::Hello { device, chip_id, .. } = serde_json::from_str(text).unwrap() else {
            panic!("hello")
        };
        assert_eq!(chip_id.as_deref().map(str::len), Some(CHIP_ID_HEX_LEN));
        let sent = serde_json::to_string(&device).unwrap();
        assert!(
            !sent.contains("chip") && !sent.contains("0123456789abcdef"),
            "{sent}"
        );
        // Even if a display's heartbeat held one, the hub's reader would drop it.
        let device: DeviceInfo = serde_json::from_str(text).unwrap();
        assert!(!serde_json::to_string(&device).unwrap().contains("chip"));
        // Without one, nothing is written in its place.
        let hello = FromDisplay::Hello {
            device,
            provisioned: true,
            chip_id: None,
        };
        assert!(!String::from_utf8(encode(&hello)).unwrap().contains("chip"));
    }

    #[test]
    fn messages_match_the_documented_shapes() {
        assert_eq!(
            encode(&ToDisplay::Hello { protocol_version: 1 }),
            b"{\"type\":\"hello\",\"protocol_version\":1}\n"
        );
        let hello: FromDisplay = serde_json::from_str(
            r#"{"type":"hello","device_type":"llm-usage-display","firmware_version":"1.0.0",
                "hardware_revision":"waveshare-amoled-1.8-v2","protocol_version":1,"provisioned":false,
                "extra":"ignored"}"#,
        )
        .unwrap();
        let FromDisplay::Hello {
            device,
            provisioned,
            chip_id,
        } = hello
        else {
            panic!("hello")
        };
        assert_eq!(
            (device.device_type.as_str(), provisioned, chip_id),
            ("llm-usage-display", false, None)
        );
        let err: FromDisplay =
            serde_json::from_str(r#"{"type":"error","code":"from_the_future","message":"x"}"#).unwrap();
        assert_eq!(
            err,
            FromDisplay::Error {
                code: UsbErrorCode::Unrecognised,
                message: "x".into()
            }
        );
    }
}
