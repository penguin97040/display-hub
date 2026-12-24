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

/// What the app knows about whether the hub it just paired with has displays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstDisplay {
    /// It has none, so the first can be added.
    Ready,
    /// The app is finding out, or is about to.
    Checking,
    /// The hub didn't answer.
    Unreachable,
    /// Something else stopped the app finding out, and what that was is said in the notice.
    Unknown,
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
    /// The pairing string goes when its step is left, as it holds a secret, and so does what was wrong with it.
    pub fn setup_go(&mut self, on: bool) {
        if self.working() {
            return;
        }
        let was = self.setup.at;
        self.setup.at = match (was, on) {
            (SetupStep::Need, true) | (SetupStep::Connect, false) => SetupStep::Install,
            (SetupStep::Install, true) => SetupStep::Connect,
            (SetupStep::Install, false) => SetupStep::Need,
            (at, _) => at,
        };
        if was == SetupStep::Connect && self.setup.at != was {
            self.pairing.clear();
            self.field_error.take_if(|e| e.at == Some(FieldId::Pairing));
        }
    }

    /// Whether the step showing is one that asks for nothing. What is wrong with the pairing form, and what
    /// was last said about it, wait there for it.
    pub fn setup_only_reads(&self) -> bool {
        matches!(self.setup_step(), Some(SetupStep::Need | SetupStep::Install))
    }

    /// The first display, as far as is known.
    pub fn first_display(&self) -> FirstDisplay {
        // The first check, or the quick second try after a miss that nothing was said of. Neither comes
        // while the credential can't be read.
        let due = !self.credential_unread && (self.refreshed_at.is_none() || self.missed_refreshes > 0);
        if self.last.is_some() {
            FirstDisplay::Ready
        } else if due || self.busy == Some(Busy::Refreshing) {
            FirstDisplay::Checking
        } else if self.online == Some(false) {
            FirstDisplay::Unreachable
        } else {
            FirstDisplay::Unknown
        }
    }

    /// Whether a check for displays has failed, so that trying again is offered.
    pub fn first_display_tried(&self) -> bool {
        !self.first_display_ready() && self.refreshed_at.is_some()
    }

    /// The command to show for a new pairing string: one with the Pi's address in it while that is the way
    /// round what went wrong.
    pub fn new_pairing_command(&self) -> &'static str {
        match self.pairing_help {
            Some(PairingHelp::ByAddress) => PAIR_BY_ADDRESS_COMMAND,
            Some(PairingHelp::Used) | None => NEW_PAIRING_COMMAND,
        }
    }

    /// Whether there is anything in the pairing code's box to send.
    pub fn pairing_filled(&self) -> bool {
        !self.pairing.trimmed().is_empty()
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
    fn setup_goes_through_its_steps_and_back_and_keeps_the_name_but_not_the_string() {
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
        m.pc_name.set("Desk PC");
        m.setup_go(false);
        assert_eq!(step(&m), Some(SetupStep::Install));
        assert!(m.pairing.text.is_empty(), "it holds a secret");
        m.setup_go(true);
        assert_eq!(
            (m.pairing.text.as_str(), m.pc_name.text.as_str()),
            ("", "Desk PC")
        );
    }

    #[test]
    fn there_is_nothing_to_send_while_the_box_is_empty() {
        let mut m = Model::new(None, "PC");
        assert!(!m.pairing_filled());
        m.pairing.set("  ");
        assert!(!m.pairing_filled());
        // Whatever it is, so that what is wrong with it can be said.
        m.pairing.set("hello");
        assert!(m.pairing_filled());
    }

    #[test]
    fn a_step_cant_be_left_while_pairing() {
        let mut m = sent();
        m.setup_go(false);
        assert_eq!(step(&m), Some(SetupStep::Connect));
    }

    #[test]
    fn what_went_wrong_with_pairing_waits_at_its_step() {
        // Under the string, which goes, so what was wrong with it goes too.
        let mut m = Model::new(None, "PC");
        m.setup_go(true);
        m.setup_go(true);
        m.pairing.set("hello");
        assert!(m.submit_pairing().is_none());
        m.setup_go(false);
        assert!(m.setup_only_reads() && m.form_error().is_none());
        assert!(m.unplaced_error().is_none(), "nor is it said there");
        m.setup_go(true);
        assert!(m.form_error().is_none(), "the box is empty");

        // Under the name, which stays.
        let mut m = Model::new(None, "");
        m.start_at_pairing();
        m.pairing.set(&string());
        assert!(m.submit_pairing().is_none());
        m.setup_go(false);
        assert!(m.form_error().is_none());
        m.setup_go(true);
        assert_eq!(m.form_error().unwrap().at, Some(FieldId::PcName));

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
        assert_eq!(m.notice.as_ref().unwrap().title, "Connected");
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
    fn checking_for_displays_is_said_only_while_something_checks() {
        let failed = |f: Failure| {
            let (mut m, now) = paired(None);
            assert_eq!(
                m.first_display(),
                FirstDisplay::Checking,
                "the first check is due"
            );
            assert!(!m.first_display_tried());
            m.refresh_due(now).unwrap();
            assert_eq!(m.first_display(), FirstDisplay::Checking);
            m.finish(Err(f), now);
            (m, now)
        };
        let refused = Failure::Client(ClientError::Status {
            status: 500,
            body: None,
        });
        for f in [refused, Failure::Store("locked".into())] {
            let (mut m, _) = failed(f);
            assert_eq!(m.first_display(), FirstDisplay::Unknown);
            // Whether or not the notice is still there.
            m.dismiss_notice();
            assert!(m.first_display_tried() && !m.first_display_ready());
            m.refresh().unwrap();
            assert_eq!(m.first_display(), FirstDisplay::Checking);
        }
        // A first miss is tried again within seconds, and nothing is said of it.
        let (mut m, now) = failed(Failure::Client(ClientError::Timeout));
        assert_eq!(m.first_display(), FirstDisplay::Checking);
        m.refresh_due(now + RETRY_SOON).unwrap();
        m.finish(Err(Failure::Client(ClientError::Timeout)), now + RETRY_SOON);
        assert_eq!(m.first_display(), FirstDisplay::Unreachable);
        m.refresh().unwrap();
        m.finish(Ok(Outcome::Refreshed(Some(with(&[])))), now);
        assert_eq!(m.first_display(), FirstDisplay::Ready);
    }

    #[test]
    fn one_command_makes_a_new_string_and_it_suits_what_went_wrong() {
        let mut m = sent();
        assert_eq!(m.new_pairing_command(), NEW_PAIRING_COMMAND);
        m.finish(Err(Failure::Client(ClientError::Timeout)), Instant::now());
        assert_eq!(m.pairing_help, Some(PairingHelp::ByAddress));
        assert_eq!(m.new_pairing_command(), PAIR_BY_ADDRESS_COMMAND);
        m.pairing.set(&string());
        m.submit_pairing().unwrap();
        assert_eq!(m.new_pairing_command(), NEW_PAIRING_COMMAND);
    }

    #[test]
    fn a_string_goes_once_the_hub_wont_take_it_again() {
        let refused = |code| {
            Failure::Client(ClientError::Status {
                status: 401,
                body: Some(hub_protocol::ErrorBody::new(code, "msg")),
            })
        };
        for (f, kept) in [
            (refused(ErrorCode::EnrolmentUsed), false),
            (refused(ErrorCode::EnrolmentExpired), false),
            (Failure::PairedNotKept("disk full".into()), false),
            (refused(ErrorCode::RateLimited), true),
            (Failure::Client(ClientError::Timeout), true),
            // Looked at before anything is sent.
            (Failure::Store("locked".into()), true),
        ] {
            let mut m = sent();
            let said = format!("{f:?}");
            m.finish(Err(f), Instant::now());
            assert_eq!(!m.pairing.text.is_empty(), kept, "{said}");
        }
    }

    #[test]
    fn a_store_that_fails_while_pairing_says_whether_the_string_still_works() {
        let said = |f: Failure| {
            let mut m = sent();
            m.finish(Err(f), Instant::now());
            m.notice.unwrap().detail
        };
        let before = said(Failure::Store("locked".into()));
        assert!(
            before.contains("locked. ")
                && before.contains("then try again")
                && before.contains("hasn't been used"),
            "{before}"
        );
        let after = said(Failure::PairedNotKept("disk full".into()));
        assert!(
            after.contains("disk full. ") && after.contains("new one"),
            "{after}"
        );
        // Nothing about a string where there is none.
        let (mut m, now) = connected(vec![]);
        m.refresh().unwrap();
        m.finish(Err(Failure::Store("locked".into())), now);
        let detail = m.notice.unwrap().detail;
        assert!(
            detail.contains("then try again") && !detail.contains("pairing"),
            "{detail}"
        );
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
        assert_eq!(m.notice.as_ref().unwrap().title, "Connected");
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
