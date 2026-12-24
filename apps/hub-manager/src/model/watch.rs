//! Whether the board firmware was installed on has been in sight ever since. Its maker's keys go to it only
//! while it has: another display on the same port may be listed just as it was.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::{same_port, PortInfo};

/// How long a board may take to go and come back when it restarts, as it can when its port is opened. Away for
/// longer, or not looked at for longer, another may be in its place.
pub const RESTARTS_IN: Duration = Duration::from_secs(10);

/// How long a board that was told to restart may still be listed as it was before.
pub const GOES_IN: Duration = Duration::from_millis(1500);

/// One watch, kept from the end of an install for as long as its keys wait. The model and the worker both look,
/// as the worker sends the setup details, and share what they see.
#[derive(Clone, Debug, Default)]
pub struct Watch(Arc<Mutex<Watched>>);

#[derive(Debug, Default)]
struct Watched {
    port: String,
    /// When the install ended.
    began: Option<Instant>,
    /// When the board was last there.
    seen: Option<Instant>,
    /// How it was first listed after that, as it may be listed otherwise with its new firmware.
    listed: Option<PortInfo>,
    /// It has been out of sight, or something else was there. That never becomes untrue again.
    lost: bool,
}

impl Watch {
    pub fn on(port: &str) -> Self {
        Self(Arc::new(Mutex::new(Watched {
            port: port.to_string(),
            ..Watched::default()
        })))
    }

    fn get(&self) -> MutexGuard<'_, Watched> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The firmware is in, and the board is restarting. Only the first time counts.
    pub fn begin(&self, now: Instant) {
        let mut w = self.get();
        if w.began.is_none() {
            (w.began, w.seen) = (Some(now), Some(now));
        }
    }

    pub fn begun(&self) -> bool {
        self.get().began.is_some()
    }

    /// Takes a list of the ports.
    pub fn see(&self, ports: &[PortInfo], now: Instant) {
        let mut w = self.get();
        let (Some(began), Some(seen)) = (w.began, w.seen) else {
            return;
        };
        if now.saturating_duration_since(seen) > RESTARTS_IN {
            w.lost = true;
        }
        let Some(here) = ports.iter().find(|p| same_port(&p.name, &w.port)) else {
            return;
        };
        if w.listed.as_ref().is_some_and(|l| l != here) {
            w.lost = true;
        }
        w.seen = Some(seen.max(now));
        if now.saturating_duration_since(began) >= GOES_IN {
            w.listed.get_or_insert_with(|| here.clone());
        }
    }

    /// Whether what is on the port is the board installed on, as far as looking can tell.
    pub fn same_board(&self) -> bool {
        let w = self.get();
        w.began.is_some() && !w.lost
    }

    /// How that board is listed, once it has been.
    pub fn listed(&self) -> Option<PortInfo> {
        self.get().listed.clone()
    }
}
