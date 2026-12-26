//! The paired hub's details, which aren't secret: where it is and which key it has. With them are what the
//! app remembers for each hub, such as which board each display is on. They live in
//! `manager.json` in the user's configuration folder (`%AppData%\display-hub\` on Windows). The admin
//! token is kept separately, in the OS credential store (`secrets`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use hub_client::usb::ChipCode;
use hub_protocol::pairing::{fingerprint, hex};
use hub_protocol::Timestamp;
use serde::{Deserialize, Serialize};

const FILE: &str = "manager.json";
const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedHub {
    pub host: String,
    pub port: u16,
    /// SHA-256 of the hub's public key, lower-case hex. The only key this app accepts from it.
    pub spki_sha256: String,
    /// The name this PC gave itself on the hub.
    pub label: String,
    pub paired_at: Timestamp,
}

impl SavedHub {
    pub fn pin(&self) -> Option<[u8; 32]> {
        let bytes: Vec<u8> = (0..self.spki_sha256.len())
            .step_by(2)
            .map(|i| {
                self.spki_sha256
                    .get(i..i + 2)
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
            })
            .collect::<Option<_>>()?;
        bytes.try_into().ok()
    }

    pub fn fingerprint(&self) -> String {
        self.pin().map(|p| fingerprint(&p)).unwrap_or_default()
    }

    pub fn new(host: &str, port: u16, pin: &[u8; 32], label: &str, paired_at: Timestamp) -> Self {
        Self {
            host: host.into(),
            port,
            spki_sha256: hex(pin),
            label: label.into(),
            paired_at,
        }
    }

    /// The credential store's account name for this hub's token.
    pub fn token_account(&self) -> String {
        format!(
            "admin-token-{}",
            &self.spki_sha256[..16.min(self.spki_sha256.len())]
        )
    }
}

/// The official firmware packages each hub has had, by the hub's key (`spki_sha256`) and then by package id.
/// The app copies none of them there by itself again.
pub type OfficialCopied = BTreeMap<String, BTreeSet<String>>;

/// The code of each display's board, by the hub's key (`spki_sha256`) and then by the display's id on that hub.
pub type ChipCodes = BTreeMap<String, BTreeMap<String, ChipCode>>;

/// Notes that this display is on the board with this code. A board is one display at most, so any other display
/// of the same hub that had the code loses it.
pub fn note_chip_code(codes: &mut ChipCodes, hub: &str, display: &str, code: &ChipCode) {
    let of_hub = codes.entry(hub.into()).or_default();
    of_hub.retain(|_, c| c != code);
    of_hub.insert(display.into(), code.clone());
}

/// How [`ChipCodes`] are kept in the file. One that isn't a code is left out, and spoils nothing else.
mod chip_codes {
    use super::*;

    pub fn serialize<S: serde::Serializer>(codes: &ChipCodes, s: S) -> Result<S::Ok, S::Error> {
        let kept: BTreeMap<String, BTreeMap<String, &str>> = codes
            .iter()
            .map(|(hub, of_hub)| {
                let of_hub = of_hub.iter().map(|(id, c)| (id.clone(), c.as_str()));
                (hub.clone(), of_hub.collect())
            })
            .collect();
        kept.serialize(s)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ChipCodes, D::Error> {
        let kept = serde_json::Value::deserialize(d)?;
        let hubs = kept.as_object().into_iter().flatten();
        Ok(hubs
            .map(|(hub, of_hub)| {
                let read = |(id, c): (&String, &serde_json::Value)| {
                    Some((id.clone(), ChipCode::parse(c.as_str()?)?))
                };
                let codes = of_hub.as_object().into_iter().flatten().filter_map(read);
                (hub.clone(), codes.collect())
            })
            .collect())
    }
}

#[derive(Serialize, Deserialize)]
struct FileV1 {
    version: u32,
    hub: Option<SavedHub>,
    /// The person closed the setup checklist on Displays. Older files don't have this.
    #[serde(default)]
    guide_dismissed: bool,
    /// Older files don't have this, and older versions of the app read past it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    official_copied: OfficialCopied,
    /// The same goes for this.
    #[serde(default, with = "chip_codes", skip_serializing_if = "BTreeMap::is_empty")]
    chip_codes: ChipCodes,
}

/// Where settings live: `dir` if given (for testing), else the user's configuration folder.
pub fn folder(dir: Option<&Path>) -> Option<PathBuf> {
    match dir {
        Some(d) => Some(d.to_path_buf()),
        None => dirs::config_dir().map(|d| d.join("display-hub")),
    }
}

fn read(dir: &Path) -> Result<Option<FileV1>, String> {
    let path = dir.join(FILE);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("couldn't read {}: {e}", path.display())),
    };
    let file: FileV1 = serde_json::from_slice(&bytes)
        .map_err(|e| format!("{} is damaged ({e}). Connect to the hub again.", path.display()))?;
    if file.version != VERSION {
        return Err(format!("{} is from a newer version of this app", path.display()));
    }
    if file.hub.as_ref().is_some_and(|h| h.pin().is_none()) {
        return Err(format!(
            "{} holds a key for the hub that can't be read. Connect to the hub again.",
            path.display()
        ));
    }
    Ok(Some(file))
}

pub fn load(dir: &Path) -> Result<Option<SavedHub>, String> {
    Ok(read(dir)?.and_then(|f| f.hub))
}

/// Whether the setup checklist was closed. A missing or unreadable file means not closed.
pub fn load_guide_dismissed(dir: &Path) -> bool {
    read(dir).ok().flatten().is_some_and(|f| f.guide_dismissed)
}

/// Saves the paired hub. Forgetting it (`None`) also brings the setup guide back, for the next hub.
pub fn save(dir: &Path, hub: Option<&SavedHub>) -> Result<(), String> {
    let guide_dismissed = hub.is_some() && load_guide_dismissed(dir);
    // Which firmware each hub has had stays, so that pairing with one again brings back nothing removed. The
    // codes of a hub's displays are forgotten with that hub.
    let mut codes = load_chip_codes(dir);
    if hub.is_none() {
        if let Ok(Some(old)) = load(dir) {
            codes.remove(&old.spki_sha256);
        }
    }
    write(dir, hub, guide_dismissed, load_official_copied(dir), codes)
}

/// Remembers whether the setup checklist was closed, keeping the paired hub as it is.
pub fn save_guide_dismissed(dir: &Path, dismissed: bool) -> Result<(), String> {
    let hub = read(dir)?.and_then(|f| f.hub);
    write(
        dir,
        hub.as_ref(),
        dismissed,
        load_official_copied(dir),
        load_chip_codes(dir),
    )
}

/// A missing or unreadable file has none. Then there is no paired hub to copy anything to either.
pub fn load_official_copied(dir: &Path) -> OfficialCopied {
    read(dir)
        .ok()
        .flatten()
        .map(|f| f.official_copied)
        .unwrap_or_default()
}

/// Remembers that this hub has had this official package.
pub fn save_official_copied(dir: &Path, hub: &str, package: &str) -> Result<(), String> {
    let (saved, dismissed, mut copied, codes) = match read(dir)? {
        Some(f) => (f.hub, f.guide_dismissed, f.official_copied, f.chip_codes),
        None => Default::default(),
    };
    copied.entry(hub.into()).or_default().insert(package.into());
    write(dir, saved.as_ref(), dismissed, copied, codes)
}

/// A missing or unreadable file has none.
pub fn load_chip_codes(dir: &Path) -> ChipCodes {
    read(dir).ok().flatten().map(|f| f.chip_codes).unwrap_or_default()
}

/// Remembers which board this display of this hub is on, as [`note_chip_code`] does.
pub fn save_chip_code(dir: &Path, hub: &str, display: &str, code: &ChipCode) -> Result<(), String> {
    let (saved, dismissed, copied, mut codes) = match read(dir)? {
        Some(f) => (f.hub, f.guide_dismissed, f.official_copied, f.chip_codes),
        None => Default::default(),
    };
    note_chip_code(&mut codes, hub, display, code);
    write(dir, saved.as_ref(), dismissed, copied, codes)
}

/// Writes atomically, so a crash leaves the old file or the new one.
fn write(
    dir: &Path,
    hub: Option<&SavedHub>,
    guide_dismissed: bool,
    official_copied: OfficialCopied,
    chip_codes: ChipCodes,
) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("couldn't save settings in {}: {e}", dir.display());
    std::fs::create_dir_all(dir).map_err(fail)?;
    let path = dir.join(FILE);
    let tmp = dir.join(format!("{FILE}.tmp"));
    let body = serde_json::to_vec_pretty(&FileV1 {
        version: VERSION,
        hub: hub.cloned(),
        guide_dismissed,
        official_copied,
        chip_codes,
    })
    .expect("serialises");
    write_then_rename(&owner_only(), &tmp, &path, &body).map_err(fail)
}

/// How a file only its owner may read is written.
pub(crate) fn owner_only() -> OpenOptions {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts
}

/// Renames `tmp` over `path`. On Windows another program, such as a virus scanner, may have either open for a
/// moment just after it was written, and the rename is refused meanwhile: so it is tried for up to two seconds.
fn rename_over(tmp: &Path, path: &Path) -> std::io::Result<()> {
    // "Access is denied" and "being used by another process".
    let held = |e: &std::io::Error| cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32));
    for _ in 0..40 {
        match std::fs::rename(tmp, path) {
            Err(e) if held(&e) => std::thread::sleep(std::time::Duration::from_millis(50)),
            ended => return ended,
        }
    }
    std::fs::rename(tmp, path)
}

/// Writes `body` to `tmp`, opened with `opts`, then renames it over `path`, so that a crash or a failure
/// leaves the old file or the new one. A temporary file that can't be finished is removed.
pub(crate) fn write_then_rename(
    opts: &OpenOptions,
    tmp: &Path,
    path: &Path,
    body: &[u8],
) -> std::io::Result<()> {
    let mut f = opts.open(tmp)?;
    let written = f.write_all(body).and_then(|_| f.sync_all());
    // Closed before it is renamed.
    drop(f);
    let written = written.and_then(|_| rename_over(tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_damage_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
        let hub = SavedHub::new(
            "raspberrypi.local",
            8443,
            &[0xab; 32],
            "Desk PC",
            Timestamp::from_unix(0).unwrap(),
        );
        save(dir.path(), Some(&hub)).unwrap();
        assert_eq!(load(dir.path()).unwrap(), Some(hub.clone()));
        assert_eq!(hub.pin(), Some([0xab; 32]));
        assert!(hub.fingerprint().starts_with("abab abab"));
        assert_eq!(hub.token_account(), "admin-token-abababababababab");
        save(dir.path(), None).unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
        std::fs::write(dir.path().join(FILE), "{").unwrap();
        assert!(load(dir.path()).unwrap_err().contains("damaged"));
    }

    #[test]
    fn closing_the_guide_is_remembered_and_forgetting_the_hub_brings_it_back() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!load_guide_dismissed(dir.path()));
        let hub = SavedHub::new("pi.local", 8443, &[1; 32], "PC", Timestamp::from_unix(0).unwrap());
        save(dir.path(), Some(&hub)).unwrap();
        save_guide_dismissed(dir.path(), true).unwrap();
        assert!(load_guide_dismissed(dir.path()));
        assert_eq!(load(dir.path()).unwrap(), Some(hub.clone()));
        // Saving the hub again (a refresh of its details) doesn't undo it.
        save(dir.path(), Some(&hub)).unwrap();
        assert!(load_guide_dismissed(dir.path()));
        save_guide_dismissed(dir.path(), false).unwrap();
        assert!(!load_guide_dismissed(dir.path()));
        save_guide_dismissed(dir.path(), true).unwrap();
        save(dir.path(), None).unwrap();
        assert!(!load_guide_dismissed(dir.path()));
        // A file from before this setting existed still loads.
        std::fs::write(dir.path().join(FILE), r#"{"version":1,"hub":null}"#).unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
        assert!(!load_guide_dismissed(dir.path()));
    }

    #[test]
    fn what_was_copied_to_each_hub_outlives_everything_but_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let hub = SavedHub::new("pi.local", 8443, &[1; 32], "PC", Timestamp::from_unix(0).unwrap());
        // A file from before this was kept still loads.
        let mut old = serde_json::json!({ "version": 1, "hub": hub, "guide_dismissed": true });
        std::fs::write(dir.path().join(FILE), old.to_string()).unwrap();
        assert!(load_official_copied(dir.path()).is_empty());
        let key = &hub.spki_sha256.clone();
        save_official_copied(dir.path(), key, "p1").unwrap();
        save_official_copied(dir.path(), key, "p2").unwrap();
        save_official_copied(dir.path(), "other", "p1").unwrap();
        let all = OfficialCopied::from([
            (key.to_string(), ["p1".to_string(), "p2".to_string()].into()),
            ("other".to_string(), ["p1".to_string()].into()),
        ]);
        assert_eq!(load_official_copied(dir.path()), all);
        assert_eq!(load(dir.path()).unwrap(), Some(hub.clone()), "the rest is kept");
        assert!(load_guide_dismissed(dir.path()));
        save_guide_dismissed(dir.path(), false).unwrap();
        save(dir.path(), Some(&hub)).unwrap();
        // Pairing with the same hub again mustn't bring back a package that was removed.
        save(dir.path(), None).unwrap();
        save(dir.path(), Some(&hub)).unwrap();
        assert_eq!(load_official_copied(dir.path()), all);

        // As version 0.1.1 of the app reads the file: what it doesn't know, it reads past.
        #[derive(Deserialize)]
        struct Released {
            version: u32,
            hub: Option<SavedHub>,
            #[serde(default)]
            guide_dismissed: bool,
        }
        let bytes = std::fs::read(dir.path().join(FILE)).unwrap();
        let read: Released = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            (read.version, read.hub, read.guide_dismissed),
            (1, Some(hub), false)
        );

        // A damaged file is never written over.
        old["hub"] = "x".into();
        std::fs::write(dir.path().join(FILE), old.to_string()).unwrap();
        assert!(save_official_copied(dir.path(), key, "p3").is_err());
    }

    fn code(last: u8) -> ChipCode {
        ChipCode::of_mac(&[2, 0, 0, 0, 0, last])
    }

    /// The displays of a hub that have a code, by id.
    fn known(dir: &Path, hub: &SavedHub) -> Vec<(String, ChipCode)> {
        let codes = load_chip_codes(dir).remove(&hub.spki_sha256);
        codes.unwrap_or_default().into_iter().collect()
    }

    #[test]
    fn codes_outlive_every_save_but_disconnecting_from_their_hub() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let at = Timestamp::from_unix(0).unwrap();
        let hub = SavedHub::new("pi.local", 8443, &[1; 32], "Study", at);
        let other = SavedHub::new("other.local", 8443, &[2; 32], "Study", at);
        // A file from before these were kept still loads.
        let old = serde_json::json!({
            "version": 1, "hub": hub, "guide_dismissed": true, "official_copied": { "h": ["p1"] },
        });
        std::fs::write(dir.join(FILE), old.to_string()).unwrap();
        assert!(load_chip_codes(dir).is_empty());
        save_chip_code(dir, &hub.spki_sha256, "desk", &code(1)).unwrap();
        save_chip_code(dir, &hub.spki_sha256, "hall", &code(2)).unwrap();
        // The same display id on another hub is another display.
        save_chip_code(dir, &other.spki_sha256, "desk", &code(1)).unwrap();
        assert_eq!(load(dir).unwrap(), Some(hub.clone()), "the rest is kept");
        assert!(load_guide_dismissed(dir));
        let copied = OfficialCopied::from([("h".to_string(), ["p1".to_string()].into())]);
        assert_eq!(load_official_copied(dir), copied);

        let of_hub = [("desk".to_string(), code(1)), ("hall".to_string(), code(2))];
        let of_other = [("desk".to_string(), code(1))];
        save_guide_dismissed(dir, false).unwrap();
        save_official_copied(dir, "h", "p2").unwrap();
        save(dir, Some(&hub)).unwrap();
        save(dir, Some(&other)).unwrap();
        save(dir, Some(&hub)).unwrap();
        assert_eq!(known(dir, &hub), of_hub);
        assert_eq!(known(dir, &other), of_other);

        // Disconnecting forgets those of that hub, and nothing else.
        let copied = load_official_copied(dir);
        save(dir, None).unwrap();
        assert!(known(dir, &hub).is_empty());
        assert_eq!(known(dir, &other), of_other);
        assert_eq!(load_official_copied(dir), copied);
        save(dir, Some(&hub)).unwrap();
        assert!(known(dir, &hub).is_empty(), "connecting again brings none back");

        // As version 0.1.1 of the app reads the file: what it doesn't know, it reads past.
        #[derive(Deserialize)]
        struct Released {
            version: u32,
            hub: Option<SavedHub>,
        }
        let read: Released = serde_json::from_slice(&std::fs::read(dir.join(FILE)).unwrap()).unwrap();
        assert_eq!((read.version, read.hub), (1, Some(hub)));
    }

    #[test]
    fn a_board_is_one_display_at_most() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let at = Timestamp::from_unix(0).unwrap();
        let hub = SavedHub::new("pi.local", 8443, &[1; 32], "Study", at);
        for (display, last) in [("desk", 1), ("hall", 2), ("new", 1), ("hall", 3)] {
            save_chip_code(dir, &hub.spki_sha256, display, &code(last)).unwrap();
        }
        // Desk's board came back as a new display, and Hall was put on another board.
        assert_eq!(
            known(dir, &hub),
            [("hall".to_string(), code(3)), ("new".to_string(), code(1))]
        );
    }

    #[test]
    fn what_isnt_a_code_in_the_file_is_left_out_and_spoils_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let hub = SavedHub::new(
            "pi.local",
            8443,
            &[1; 32],
            "Study",
            Timestamp::from_unix(0).unwrap(),
        );
        let write = |codes: serde_json::Value| {
            let file = serde_json::json!({ "version": 1, "hub": hub, "chip_codes": codes });
            std::fs::write(dir.join(FILE), file.to_string()).unwrap();
            assert_eq!(load(dir).unwrap(), Some(hub.clone()));
        };
        write(serde_json::json!({
            &hub.spki_sha256: {
                "desk": code(1).as_str(), "hall": "ABCDEFABCDEFABCD", "shed": "", "loft": "02:00:00:00:00:01",
                "attic": null, "porch": 12, "cellar": [code(2).as_str()],
            },
            "other": null,
        }));
        assert_eq!(known(dir, &hub), [("desk".to_string(), code(1))]);
        for spoilt in [serde_json::Value::Null, 12.into(), "x".into()] {
            write(spoilt);
            assert!(known(dir, &hub).is_empty());
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_save_waits_for_a_program_that_has_the_file_open_for_a_moment() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        save_guide_dismissed(dir.path(), false).unwrap();
        // Open with nothing shared, as a scanner may have it.
        let open = || {
            let mut opts = OpenOptions::new();
            opts.read(true).share_mode(0).open(dir.path().join(FILE)).unwrap()
        };
        let held = open();
        let (tmp, path) = (dir.path().join("new"), dir.path().join(FILE));
        let let_go = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            drop(held);
        });
        write_then_rename(&owner_only(), &tmp, &path, b"new").unwrap();
        let_go.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        // Held for good, it fails, and leaves the old file and no other.
        let held = open();
        assert!(write_then_rename(&owner_only(), &tmp, &path, b"newer").is_err());
        drop(held);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(!tmp.exists());
    }
}
