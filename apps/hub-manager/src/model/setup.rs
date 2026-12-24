//! First-time setup's steps, from what to have ready to the first display, and pairing again. What each
//! step says is the view's.

use super::*;

/// What shows in place of the app's sections.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SetupStep {
    /// What to have ready.
    #[default]
    Need,
    /// Installing the hub on the Pi.
    Install,
    /// Pairing for the first time.
    Connect,
    /// Paired. What is left is the first display, now or later.
    Display,
    /// Pairing again with a hub paired before. It isn't one of the steps above: the hub is there.
    PairAgain,
}

/// Where first-time setup is.
#[derive(Debug, Default)]
pub struct FirstSetup {
    /// The step it is on until this computer is paired.
    at: SetupStep,
    /// The hub is installed at the Pi's own screen and keyboard, not over SSH from this computer.
    pub at_the_pi: bool,
    /// How to get a Pi ready is showing.
    pub pi_help: bool,
    /// This computer was paired for the first time, and its hub may have no display yet: the first one is
    /// offered until someone answers, or the hub turns out to have one.
    display_next: bool,
}

impl Model {
    /// Starts first-time setup at pairing, for someone whose hub is there already.
    pub fn start_at_pairing(&mut self) {
        self.setup.at = SetupStep::Connect;
    }

    /// The step to show in place of the app's sections, or `None` once there is nothing left of setup.
    pub fn setup_step(&self) -> Option<SetupStep> {
        if self.connected() {
            return self.setup.display_next.then_some(SetupStep::Display);
        }
        Some(if self.first_run() {
            self.setup.at
        } else {
            SetupStep::PairAgain
        })
    }

    /// Goes to the next step, or back to the one before. Pairing is what leads on from the last of these.
    pub fn setup_go(&mut self, on: bool) {
        if self.working() {
            return;
        }
        self.setup.at = match (self.setup.at, on) {
            (SetupStep::Need, true) | (SetupStep::Connect, false) => SetupStep::Install,
            (SetupStep::Install, true) => SetupStep::Connect,
            (SetupStep::Install, false) => SetupStep::Need,
            (at, _) => at,
        };
    }

    /// Whether the step showing is one that asks for nothing. What is wrong with the pairing form, and what
    /// was last said about it, wait there for it.
    pub fn setup_only_reads(&self) -> bool {
        matches!(self.setup_step(), Some(SetupStep::Need | SetupStep::Install))
    }

    /// Leaves the first display for later.
    pub fn first_display_later(&mut self) {
        self.setup.display_next = false;
    }

    /// Whether the first display can be added: once the hub has said that it has none.
    pub fn first_display_ready(&self) -> bool {
        self.last.is_some()
    }

    /// This computer is about to be paired, before the hub it had (if any) is replaced.
    pub(super) fn setup_paired(&mut self) {
        self.setup.display_next |= self.first_run();
    }

    /// Notes the displays on the hub: with one there already, there is no first one to offer.
    pub(super) fn setup_displays(&mut self, displays: &[DisplayView]) {
        if !displays.is_empty() {
            self.setup.display_next = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{connected, display, refresh, ts};
    use super::*;

    fn string() -> String {
        PairingString {
            host: "pi.local".into(),
            port: 8443,
            spki_sha256: [1; 32],
            secret: [2; 16],
        }
        .encode()
    }

    fn hub() -> SavedHub {
        SavedHub::new("pi.local", 8443, &[1; 32], "PC", ts("2026-11-10T19:00:00Z"))
    }

    fn with(displays: &[&str]) -> Refresh {
        let mut r = refresh(vec![]);
        r.displays = displays.iter().map(|d| display(d, d)).collect();
        r
    }

    /// Set up as far as sending the pairing string.
    fn sent() -> Model {
        let mut m = Model::new(None, "PC");
        m.setup_go(true);
        m.setup_go(true);
        m.pairing.set(&string());
        m.submit_pairing().unwrap();
        m
    }

    fn paired(refresh: Option<Refresh>) -> (Model, Instant) {
        let (mut m, now) = (sent(), Instant::now());
        m.finish(Ok(Outcome::Paired { hub: hub(), refresh }), now);
        (m, now)
    }

    fn step(m: &Model) -> Option<SetupStep> {
        m.setup_step()
    }

    #[test]
    fn setup_goes_through_its_steps_and_back_and_keeps_what_was_typed() {
        let mut m = Model::new(None, "PC");
        assert_eq!(step(&m), Some(SetupStep::Need));
        m.setup_go(false);
        assert_eq!(step(&m), Some(SetupStep::Need), "there is nothing before it");
        m.setup_go(true);
        assert_eq!(step(&m), Some(SetupStep::Install));
        m.setup_go(true);
        assert_eq!(step(&m), Some(SetupStep::Connect));
        m.setup_go(true);
        assert_eq!(step(&m), Some(SetupStep::Connect), "only pairing leads on");
        m.pairing.set("dh1.half");
        m.setup_go(false);
        assert_eq!(step(&m), Some(SetupStep::Install));
        m.setup_go(true);
        assert_eq!(m.pairing.text, "dh1.half");
    }

    #[test]
    fn a_step_cant_be_left_while_pairing() {
        let mut m = sent();
        m.setup_go(false);
        assert_eq!(step(&m), Some(SetupStep::Connect));
    }

    #[test]
    fn what_went_wrong_with_pairing_waits_at_its_step() {
        // Under the field.
        let mut m = Model::new(None, "PC");
        m.setup_go(true);
        m.setup_go(true);
        m.pairing.set("hello");
        assert!(m.submit_pairing().is_none());
        m.setup_go(false);
        assert!(m.setup_only_reads() && m.form_error().is_none());
        assert!(m.unplaced_error().is_none(), "nor is it said there");
        m.setup_go(true);
        assert_eq!(m.form_error().unwrap().at, Some(FieldId::Pairing));

        // About the hub, with how to get round it.
        let mut m = sent();
        m.finish(Err(Failure::Client(ClientError::Timeout)), Instant::now());
        m.setup_go(false);
        m.escape();
        m.setup_go(true);
        assert!(m.notice.is_some(), "Escape on another step doesn't dismiss it");
        assert_eq!(m.pairing_help, Some(PairingHelp::ByAddress));
        m.escape();
        assert!(m.notice.is_none());
    }

    #[test]
    fn a_hub_with_no_displays_offers_the_first_one() {
        let (mut m, _) = paired(Some(with(&[])));
        assert!(m.connected() && m.first_display_ready());
        assert_eq!(step(&m), Some(SetupStep::Display));
        assert!(m.notice.is_none(), "the step says it is paired");
        m.first_display_later();
        assert_eq!((step(&m), m.section), (None, Section::Displays));
        assert!(m.guide_items().is_some(), "the checklist has it from there");

        let (mut m, _) = paired(Some(with(&[])));
        m.open_enrol();
        assert!(m.enrol.open && step(&m).is_none());
        m.close_enrol();
        assert_eq!(step(&m), None, "asked once");
    }

    #[test]
    fn a_hub_with_displays_goes_straight_to_them() {
        let (m, _) = paired(Some(with(&["Desk"])));
        assert_eq!((step(&m), m.section), (None, Section::Displays));
        assert_eq!(m.notice.as_ref().unwrap().title, "Paired");
    }

    #[test]
    fn whether_the_hub_has_displays_is_waited_for() {
        // Paired, but the lists couldn't be read afterwards.
        let (mut m, now) = paired(None);
        assert_eq!(step(&m), Some(SetupStep::Display));
        assert!(!m.first_display_ready(), "it may have some");
        m.refresh().unwrap();
        m.finish(Ok(Outcome::Refreshed(Some(with(&["Desk"])))), now);
        assert_eq!(step(&m), None);
        // Nor does it come back if that display is removed.
        m.refresh().unwrap();
        m.finish(Ok(Outcome::Refreshed(Some(with(&[])))), now);
        assert_eq!(step(&m), None);

        let (mut m, now) = paired(None);
        m.refresh().unwrap();
        m.finish(Ok(Outcome::Refreshed(Some(with(&[])))), now);
        assert!(m.first_display_ready() && step(&m) == Some(SetupStep::Display));
        // It needn't be waited for.
        let (mut m, _) = paired(None);
        m.first_display_later();
        assert_eq!(step(&m), None);
    }

    #[test]
    fn pairing_again_is_one_step_and_offers_no_first_display() {
        let (mut m, now) = connected(vec![]);
        assert_eq!(step(&m), None);
        m.pair_again();
        assert_eq!(step(&m), Some(SetupStep::PairAgain));
        m.setup_go(false);
        assert_eq!(step(&m), Some(SetupStep::PairAgain));
        assert!(!m.setup_only_reads());
        let hub = m.hub.clone().unwrap();
        m.finish(
            Ok(Outcome::Paired {
                hub,
                refresh: Some(with(&[])),
            }),
            now,
        );
        assert_eq!(step(&m), None);
        assert_eq!(m.notice.as_ref().unwrap().title, "Paired");
    }

    #[test]
    fn a_first_pairing_that_is_lost_at_once_still_leads_to_the_first_display() {
        let (mut m, now) = paired(Some(with(&[])));
        m.pair_again();
        assert_eq!(step(&m), Some(SetupStep::PairAgain));
        m.finish(
            Ok(Outcome::Paired {
                hub: hub(),
                refresh: Some(with(&[])),
            }),
            now,
        );
        assert_eq!(step(&m), Some(SetupStep::Display));
    }

    #[test]
    fn disconnecting_leads_back_to_pairing_not_to_installing_a_hub() {
        let (mut m, now) = connected(vec![]);
        m.finish(Ok(Outcome::Forgotten), now);
        assert_eq!(step(&m), Some(SetupStep::Connect));
        assert!(m.notice.is_some(), "which says it is disconnected");
        m.setup_go(false);
        assert_eq!(step(&m), Some(SetupStep::Install), "for a new hub");
    }

    #[test]
    fn the_checklist_is_spoken_of_only_where_it_shows() {
        let said = |dismissed: bool| {
            let (mut m, now) = connected(vec![]);
            m.guide_dismissed = dismissed;
            m.pair_again();
            let hub = m.hub.clone().unwrap();
            m.finish(
                Ok(Outcome::Paired {
                    hub,
                    refresh: Some(with(&[])),
                }),
                now,
            );
            m.notice.unwrap().detail
        };
        assert!(said(false).contains("checklist"));
        assert!(!said(true).contains("checklist"));
    }
}
