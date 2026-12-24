//! Whether the board firmware was installed on has been in sight ever since. Its maker's keys go to it only
//! while it has: another display on the same port may be listed just as it was.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use super::{same_port, PortInfo};

/// How long a board may take to go and come back when it restarts, as it can when its port is opened. Away for
/// longer, or not looked at for longer, another may be in its place.
pub const RESTARTS_IN: Duration = Duration::from_secs(10);

/// How long a board that was told to restart may still be listed as it was before.
pub const GOES_IN: Duration = Duration::from_millis(1500);

/// A moment by both of the computer's clocks. The steady one may stop while the computer sleeps, and the one on
/// its wall may be put right.
#[derive(Clone, Copy, Debug)]
pub struct Moment {
    pub steady: Instant,
    pub wall: SystemTime,
}

impl Moment {
    /// Now, which is `steady` by the steady clock.
    pub fn of(steady: Instant) -> Self {
        let wall = SystemTime::now();
        Self { steady, wall }
    }

    /// Whether more than this has passed since then by either clock, or they differ by more than this on how long it
    /// was. A small correction to the one on the wall does neither.
    fn is_past(&self, long: Duration, then: Moment) -> bool {
        let steady = self.steady.saturating_duration_since(then.steady);
        steady > long
            || match self.wall.duration_since(then.wall) {
                Ok(wall) => wall > long || steady.abs_diff(wall) > long,
                Err(back) => steady + back.duration() > long,
            }
    }
}

/// One watch, kept from the end of an install for as long as its keys wait. The model and the worker both look,
/// as the worker sends the setup details, and share what they see.
// Another board that first appears between `GOES_IN` and `RESTARTS_IN` after the restart is taken for this one, even
// with another serial number, as a board may rightly be listed otherwise once it has restarted.
// Later: when a display's `hello` gives its own id, and the installer reads the same id from the chip, the keys can
// go on a match and this watch can go.
#[derive(Clone, Debug, Default)]
pub struct Watch(Arc<Mutex<Watched>>);

#[derive(Debug, Default)]
struct Watched {
    port: String,
    /// When the install ended.
    began: Option<Instant>,
    /// When the last list taken was asked for.
    looked: Option<Instant>,
    /// When the board was last there.
    seen: Option<Moment>,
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
    pub fn begin(&self, at: Moment) {
        let mut w = self.get();
        if w.began.is_none() {
            (w.began, w.looked, w.seen) = (Some(at.steady), Some(at.steady), Some(at));
        }
    }

    pub fn begun(&self) -> bool {
        self.get().began.is_some()
    }

    /// Takes a list of the ports, asked for at this moment. One older than the last says nothing new.
    pub fn see(&self, ports: &[PortInfo], at: Moment) {
        let mut w = self.get();
        let (Some(began), Some(seen)) = (w.began, w.seen) else {
            return;
        };
        if w.looked.is_some_and(|l| at.steady < l) {
            return;
        }
        w.looked = Some(at.steady);
        if at.is_past(RESTARTS_IN, seen) {
            w.lost = true;
        }
        let Some(here) = ports.iter().find(|p| same_port(&p.name, &w.port)) else {
            return;
        };
        if w.listed.as_ref().is_some_and(|l| l.device != here.device) {
            w.lost = true;
        }
        w.seen = Some(at);
        if at.steady.saturating_duration_since(began) >= GOES_IN {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn com5(device: &str, description: &str) -> [PortInfo; 1] {
        [PortInfo {
            name: "COM5".into(),
            description: description.into(),
            usb: true,
            device: Some(device.into()),
        }]
    }

    /// A watch that has seen a board come back.
    fn watched() -> (Watch, Moment) {
        let (w, at) = (Watch::on("COM5"), Moment::of(Instant::now()));
        w.begin(at);
        let at = Moment::of(at.steady + secs(2));
        w.see(&com5("kea", "Kea"), at);
        assert!(w.same_board());
        (w, at)
    }

    #[test]
    fn a_computer_that_slept_may_have_another_board() {
        for (steady, wall, same) in [
            (1, 1, true),
            (1, 9, true),
            (1, 60, false),
            (60, 1, false),
            // A small correction, which says nothing of the board.
            (1, -5, true),
            (9, -5, false),
            (1, -60, false),
        ] {
            let (w, mut at) = watched();
            at.steady += secs(steady);
            at.wall = match u64::try_from(wall) {
                Ok(on) => at.wall + secs(on),
                Err(_) => at.wall - secs(i64::unsigned_abs(wall)),
            };
            w.see(&com5("kea", "Kea"), at);
            assert_eq!(w.same_board(), same, "{steady} by one clock, {wall} by the other");
        }
    }

    #[test]
    fn only_the_device_says_which_board_it_is() {
        for (device, description, same) in [("kea", "Kea, busy", true), ("tui", "Kea", false)] {
            let (w, at) = watched();
            w.see(&com5(device, description), Moment::of(at.steady + secs(1)));
            assert_eq!(w.same_board(), same, "{device} {description}");
        }
    }

    #[test]
    fn a_list_older_than_the_last_one_says_nothing() {
        let (w, at) = watched();
        w.see(&com5("tui", "Tui"), Moment::of(at.steady - secs(1)));
        assert!(w.same_board());
        // Nor can one from before a list that the board was missing from.
        let (w, at) = (Watch::on("COM5"), Moment::of(Instant::now()));
        w.begin(at);
        w.see(&[], Moment::of(at.steady + secs(9)));
        w.see(&com5("tui", "Tui"), Moment::of(at.steady + secs(8)));
        w.see(&com5("kea", "Kea"), Moment::of(at.steady + secs(10)));
        assert!(w.same_board());
    }
}
