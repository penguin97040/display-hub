//! What shows until the app is paired: the first-run guide and pairing again.

use std::time::Instant;

use gpui::{prelude::*, AnyView, App, Window};
use hub_client::ClientError;
use hub_protocol::{ErrorBody, ErrorCode};

use super::displays;
use crate::app::Manager;
use crate::model::{Busy, Failure, Model};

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

pub fn release(_: &mut Window, cx: &mut App) -> AnyView {
    first(|_| {}, cx)
}

pub fn developer(_: &mut Window, cx: &mut App) -> AnyView {
    first(|m| m.install_line = None, cx)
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
            m.pairing.set(
                &hub_protocol::pairing::PairingString {
                    host: "raspberrypi.local".into(),
                    port: 8443,
                    spki_sha256: [0; 32],
                    secret: [0; 16],
                }
                .encode(),
            );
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
