//! First-time setup's steps, and pairing again.

use std::time::Instant;

use gpui::{prelude::*, AnyView, App, Window};
use hub_client::ClientError;
use hub_protocol::{ErrorBody, ErrorCode};

use super::{displays, sample::now};
use crate::app::Manager;
use crate::model::{Busy, Failure, Model, Outcome, Refresh, SetupStep};
use crate::settings::SavedHub;

/// A made-up line of the shape a release build shows.
pub(super) const INSTALL_LINE: &str =
    "d=$(mktemp -d) && cd \"$d\" && curl -fsSL -o 'display-hub-pi-arm64-0.0.0.tar.gz' \
     'https://example.com/releases/v0.0.0/display-hub-pi-arm64-0.0.0.tar.gz' && echo \
     '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  display-hub-pi-arm64-0.0.0.tar.gz' \
     | sha256sum -c - && tar -xzf 'display-hub-pi-arm64-0.0.0.tar.gz' && sudo bash display-hub-pi/install.sh";

fn first(then: impl FnOnce(&mut Model), cx: &mut App) -> AnyView {
    let mut model = Model::new(None, "Study PC");
    model.install_line = Some(INSTALL_LINE);
    then(&mut model);
    cx.new(|cx| Manager::for_gallery(model, cx)).into()
}

/// The same at this step, reached as the owner would.
fn step(at: SetupStep, then: impl FnOnce(&mut Model), cx: &mut App) -> AnyView {
    first(
        |m| {
            while m.setup_step() != Some(at) {
                m.setup_go(true);
            }
            then(m);
        },
        cx,
    )
}

/// Pairing for the first time, sent to the hub.
fn sent(m: &mut Model) {
    m.pairing.set(&string());
    m.submit_pairing();
}

fn string() -> String {
    hub_protocol::pairing::PairingString {
        host: "raspberrypi.local".into(),
        port: 8443,
        spki_sha256: [0; 32],
        secret: [0; 16],
    }
    .encode()
}

/// Just paired for the first time, with what the hub then said.
fn paired(refresh: Option<Refresh>, then: impl FnOnce(&mut Model), cx: &mut App) -> AnyView {
    step(
        SetupStep::Connect,
        |m| {
            sent(m);
            let hub = SavedHub::new("raspberrypi.local", 8443, &[0; 32], "Study PC", now());
            m.finish(Ok(Outcome::Paired { hub, refresh }), Instant::now());
            then(m);
        },
        cx,
    )
}

pub fn pi_help(_: &mut Window, cx: &mut App) -> AnyView {
    first(|m| m.setup.pi_help = true, cx)
}

pub fn install(_: &mut Window, cx: &mut App) -> AnyView {
    step(SetupStep::Install, |_| {}, cx)
}

pub fn install_at_the_pi(_: &mut Window, cx: &mut App) -> AnyView {
    step(SetupStep::Install, |m| m.setup.at_the_pi = true, cx)
}

pub fn connect(_: &mut Window, cx: &mut App) -> AnyView {
    step(SetupStep::Connect, |_| {}, cx)
}

pub fn connect_at_the_pi(_: &mut Window, cx: &mut App) -> AnyView {
    step(SetupStep::Connect, |m| m.setup.at_the_pi = true, cx)
}

pub fn connect_wrong(_: &mut Window, cx: &mut App) -> AnyView {
    step(
        SetupStep::Connect,
        |m| {
            m.pairing.set("not a string");
            m.submit_pairing();
        },
        cx,
    )
}

pub fn connect_used(_: &mut Window, cx: &mut App) -> AnyView {
    let used = ClientError::Status {
        status: 401,
        body: Some(ErrorBody::new(ErrorCode::EnrolmentUsed, "made up")),
    };
    connect_failed(used, cx)
}

/// The hub's name can't be looked up.
pub fn connect_by_address(_: &mut Window, cx: &mut App) -> AnyView {
    connect_failed(
        ClientError::NameNotFound {
            host: "raspberrypi.local".into(),
            detail: "made up".into(),
        },
        cx,
    )
}

/// Something else answered at the hub's address.
pub fn connect_other_key(_: &mut Window, cx: &mut App) -> AnyView {
    connect_failed(ClientError::IdentityMismatch, cx)
}

fn connect_failed(error: ClientError, cx: &mut App) -> AnyView {
    step(
        SetupStep::Connect,
        |m| {
            sent(m);
            m.finish(Err(Failure::Client(error)), Instant::now());
        },
        cx,
    )
}

/// This computer can't keep the hub's credential.
pub fn connect_no_store(_: &mut Window, cx: &mut App) -> AnyView {
    step(
        SetupStep::Connect,
        |m| {
            sent(m);
            m.finish(
                Err(Failure::Store("the credential store is locked".into())),
                Instant::now(),
            );
        },
        cx,
    )
}

/// The hub paired it, but this computer couldn't keep what it was given.
pub fn connect_not_kept(_: &mut Window, cx: &mut App) -> AnyView {
    step(
        SetupStep::Connect,
        |m| {
            sent(m);
            m.finish(
                Err(Failure::PairedNotKept("the disk is full".into())),
                Instant::now(),
            );
        },
        cx,
    )
}

pub fn connecting(_: &mut Window, cx: &mut App) -> AnyView {
    step(SetupStep::Connect, sent, cx)
}

pub fn disconnected(_: &mut Window, cx: &mut App) -> AnyView {
    displays::after(
        |_, _| {},
        |m| m.finish(Ok(Outcome::Forgotten), Instant::now()),
        cx,
    )
}

pub fn first_display(_: &mut Window, cx: &mut App) -> AnyView {
    paired(
        displays::model(|hub, displays| {
            hub.checklist = true;
            displays.clear();
        })
        .last,
        |_| {},
        cx,
    )
}

/// Paired, but the hub hasn't said what it has.
pub fn first_display_unknown(_: &mut Window, cx: &mut App) -> AnyView {
    paired(None, |_| {}, cx)
}

pub fn first_display_unreachable(_: &mut Window, cx: &mut App) -> AnyView {
    paired(
        None,
        |m| {
            m.refresh();
            m.finish(Err(Failure::Client(ClientError::Timeout)), Instant::now());
        },
        cx,
    )
}

/// Something other than the connection stopped the check, and what was said of it is dismissed.
pub fn first_display_not_found_out(_: &mut Window, cx: &mut App) -> AnyView {
    let refused = ClientError::Status {
        status: 500,
        body: None,
    };
    paired(
        None,
        |m| {
            m.refresh();
            m.finish(Err(Failure::Client(refused)), Instant::now());
            m.dismiss_notice();
        },
        cx,
    )
}

/// Pairing again, which shows the form without scrolling.
fn pair_again(then: impl FnOnce(&mut Model), cx: &mut App) -> AnyView {
    displays::after(
        |_, _| {},
        |m| {
            m.pair_again();
            then(m);
        },
        cx,
    )
}

/// A try at pairing that the hub answered with this.
fn refused(code: ErrorCode, cx: &mut App) -> AnyView {
    failed(
        ClientError::Status {
            status: 401,
            body: Some(ErrorBody::new(code, "made up")),
        },
        cx,
    )
}

fn failed(error: ClientError, cx: &mut App) -> AnyView {
    pair_again(
        |m| {
            m.busy = Some(Busy::Pairing {
                address: "raspberrypi.local:8443".into(),
            });
            m.finish(Err(Failure::Client(error)), Instant::now());
        },
        cx,
    )
}

/// This computer can't look up the hub's name.
pub fn by_address(_: &mut Window, cx: &mut App) -> AnyView {
    failed(
        ClientError::NameNotFound {
            host: "raspberrypi.local".into(),
            detail: "made up".into(),
        },
        cx,
    )
}

pub fn need(_: &mut Window, cx: &mut App) -> AnyView {
    first(|_| {}, cx)
}

pub fn install_developer(_: &mut Window, cx: &mut App) -> AnyView {
    step(SetupStep::Install, |m| m.install_line = None, cx)
}

pub fn again(_: &mut Window, cx: &mut App) -> AnyView {
    pair_again(|_| {}, cx)
}

pub fn bad_string(_: &mut Window, cx: &mut App) -> AnyView {
    pair_again(
        |m| {
            m.pairing.set("not a string");
            m.submit_pairing();
        },
        cx,
    )
}

pub fn mistyped(_: &mut Window, cx: &mut App) -> AnyView {
    pair_again(
        |m| {
            m.pairing.set("dh1.half");
            m.submit_pairing();
        },
        cx,
    )
}

pub fn no_name(_: &mut Window, cx: &mut App) -> AnyView {
    pair_again(
        |m| {
            m.pairing.set(&string());
            m.pc_name.clear();
            m.submit_pairing();
        },
        cx,
    )
}

pub fn expired(_: &mut Window, cx: &mut App) -> AnyView {
    refused(ErrorCode::EnrolmentExpired, cx)
}

pub fn used(_: &mut Window, cx: &mut App) -> AnyView {
    refused(ErrorCode::EnrolmentUsed, cx)
}

pub fn pairing(_: &mut Window, cx: &mut App) -> AnyView {
    pair_again(
        |m| {
            m.busy = Some(Busy::Pairing {
                address: "raspberrypi.local:8443".into(),
            })
        },
        cx,
    )
}
