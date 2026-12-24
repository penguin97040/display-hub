//! Tokens in the operating system's credential store: Windows Credential Manager, the login
//! keychain on macOS, or the Secret Service on Linux. Never a plain file. If no store is
//! available, callers say so and refuse to pair, rather than falling back to one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use zeroize::Zeroizing;

pub trait TokenStore: Send + Sync {
    /// Checks the store works before anything is entrusted to it.
    fn check(&self) -> Result<(), String>;
    fn load(&self, account: &str) -> Result<Option<Zeroizing<String>>, String>;
    fn save(&self, account: &str, token: &str) -> Result<(), String>;
    fn delete(&self, account: &str) -> Result<(), String>;
}

/// The operating system's store, through `keyring-core`. Entries are named by `service` (the app)
/// and an account name.
pub struct OsStore {
    pub service: &'static str,
}

/// Opens the store the first time it works. One that didn't open is tried again at the next call: it may
/// have been started since.
fn init() -> Result<(), String> {
    static OPENED: Mutex<bool> = Mutex::new(false);
    open_once(&OPENED, || {
        #[cfg(windows)]
        let store = windows_native_keyring_store::Store::new();
        // The user's login keychain, not the iCloud or "protected data" stores (those need a
        // signed app with entitlements).
        #[cfg(target_os = "macos")]
        let store = apple_native_keyring_store::keychain::Store::new();
        #[cfg(all(unix, not(target_os = "macos")))]
        let store = zbus_secret_service_keyring_store::Store::new();
        #[cfg(any(windows, unix))]
        {
            store
                .map(|s| keyring_core::set_default_store(s))
                .map_err(|e| e.to_string())
        }
        #[cfg(not(any(windows, unix)))]
        Err("this kind of computer's password store isn't supported yet".to_string())
    })
}

/// Runs `open` until it has worked once. Callers wait for one another, so it never runs twice at a time.
fn open_once(opened: &Mutex<bool>, open: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    // If opening panicked, it hasn't been opened.
    let mut opened = opened.lock().unwrap_or_else(|e| e.into_inner());
    if !*opened {
        open()?;
        *opened = true;
    }
    Ok(())
}

fn entry(service: &str, account: &str) -> Result<keyring_core::Entry, String> {
    init()?;
    keyring_core::Entry::new(service, account).map_err(|e| e.to_string())
}

impl TokenStore for OsStore {
    fn check(&self) -> Result<(), String> {
        let probe = entry(self.service, "probe")?;
        probe.set_password("probe").map_err(|e| e.to_string())?;
        let back = probe.get_password().map_err(|e| e.to_string())?;
        probe.delete_credential().map_err(|e| e.to_string())?;
        if back == "probe" {
            Ok(())
        } else {
            Err("the password store gave back something else".into())
        }
    }

    fn load(&self, account: &str) -> Result<Option<Zeroizing<String>>, String> {
        match entry(self.service, account)?.get_password() {
            Ok(t) => Ok(Some(Zeroizing::new(t))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn save(&self, account: &str, token: &str) -> Result<(), String> {
        entry(self.service, account)?
            .set_password(token)
            .map_err(|e| e.to_string())
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        match entry(self.service, account)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// An in-memory store, for tests. `broken` behaves like a machine with no store.
#[derive(Default, Clone)]
pub struct MemoryStore {
    pub items: Arc<Mutex<HashMap<String, String>>>,
    pub broken: bool,
}

impl TokenStore for MemoryStore {
    fn check(&self) -> Result<(), String> {
        if self.broken {
            Err("no password store is running".into())
        } else {
            Ok(())
        }
    }

    fn load(&self, account: &str) -> Result<Option<Zeroizing<String>>, String> {
        self.check()?;
        Ok(self
            .items
            .lock()
            .unwrap()
            .get(account)
            .cloned()
            .map(Zeroizing::new))
    }

    fn save(&self, account: &str, token: &str) -> Result<(), String> {
        self.check()?;
        self.items.lock().unwrap().insert(account.into(), token.into());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        self.check()?;
        self.items.lock().unwrap().remove(account);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_that_didnt_open_is_tried_again_and_one_that_did_is_kept() {
        let opened = Mutex::new(false);
        let mut tries = 0;
        for works in [false, false, true, false] {
            let result = open_once(&opened, || {
                tries += 1;
                works.then_some(()).ok_or_else(|| "not running".into())
            });
            // The last is never asked.
            assert_eq!(result.is_ok(), tries == 3);
        }
        assert_eq!(tries, 3);
    }
}
