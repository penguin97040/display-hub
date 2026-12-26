#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
//! Display Hub manager: pairs with the hub on the Raspberry Pi, and manages its pages and displays.

mod app;
mod assets;
mod field;
mod firmware;
mod flasher;
mod forms;
#[cfg(feature = "dev-gallery")]
mod gallery;
mod guidance;
mod kit;
mod model;
mod settings;
mod shown;
mod templates_store;
mod worker;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use gpui::{px, size, App, AppContext, Bounds, QuitMode, Size, TitlebarOptions, WindowBounds, WindowOptions};
use gpui_platform::application;

use crate::guidance::{Guidance, Next, Tone};
use crate::model::{Model, Op};

/// The PC's offset from UTC, read once at start-up while there is one thread (the `time` crate
/// refuses to read it later on Linux).
pub static LOCAL_OFFSET: OnceLock<time::UtcOffset> = OnceLock::new();

struct Args {
    smoke_test: bool,
    config_dir: Option<PathBuf>,
    #[cfg(feature = "dev-gallery")]
    gallery: Option<gallery::Request>,
}

fn args() -> Result<Args, String> {
    let mut out = Args {
        smoke_test: false,
        config_dir: None,
        #[cfg(feature = "dev-gallery")]
        gallery: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--smoke-test" => out.smoke_test = true,
            // For testing: keep settings somewhere other than the user's configuration folder.
            "--config-dir" => out.config_dir = Some(it.next().ok_or("--config-dir needs a folder")?.into()),
            "--version" => {
                println!("hub-manager {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            #[cfg(feature = "dev-gallery")]
            "--gallery" => {
                let name = it.next().ok_or("--gallery needs a screen's name")?;
                out.gallery = Some(gallery::Request::new(name));
            }
            #[cfg(feature = "dev-gallery")]
            "--size" => {
                let gallery = out.gallery.as_mut().ok_or("--size goes after --gallery")?;
                gallery.set_size(&it.next().ok_or("--size needs a size such as 1120x740")?)?;
            }
            #[cfg(feature = "dev-gallery")]
            "--parked" => out
                .gallery
                .as_mut()
                .ok_or("--parked goes after --gallery")?
                .park(),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(out)
}

/// A default name for this PC on the hub's list of admins.
fn pc_name() -> String {
    let raw = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .unwrap_or_default();
    hub_core::model::clean_title(raw.trim()).unwrap_or_else(|| "This computer".into())
}

fn main() {
    if let Ok(o) = time::UtcOffset::current_local_offset() {
        let _ = LOCAL_OFFSET.set(o);
    }
    let args = match args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("hub-manager: {e}");
            std::process::exit(2);
        }
    };
    // Before anything reads settings or the credential store: the gallery uses neither.
    #[cfg(feature = "dev-gallery")]
    if let Some(request) = args.gallery {
        if let Err(e) = gallery::run(request) {
            eprintln!("hub-manager: {e}");
            std::process::exit(2);
        }
        return;
    }
    let smoke_test = args.smoke_test;
    let dir = settings::folder(args.config_dir.as_deref()).unwrap_or_else(|| PathBuf::from("."));
    // Settings and the credential are read before the window opens, so the first frame is right.
    let (saved, mut problem) = match settings::load(&dir) {
        Ok(s) => (s, None),
        Err(e) => (
            None,
            Some(Guidance {
                tone: Tone::Problem,
                title: "Settings couldn't be read".into(),
                detail: e,
                next: Next::None,
            }),
        ),
    };
    let guide_dismissed = settings::load_guide_dismissed(&dir);
    let copied = settings::load_official_copied(&dir);
    let codes = settings::load_chip_codes(&dir);
    let imported = templates_store::load(&dir);
    let ctx = worker::Ctx::new(
        Arc::new(os_secrets::OsStore {
            service: "display-hub-manager",
        }),
        dir,
    );
    // The official firmware that came with the app is read and checked here too.
    let mut model = Model::new(saved, &pc_name())
        .with_guide_dismissed(guide_dismissed)
        // Opening the window to see that it opens must copy nothing to a hub.
        .with_bundled(firmware::bundled().filter(|_| !smoke_test))
        .with_official_copied(copied)
        .with_chip_codes(codes)
        .with_imported(imported);
    if problem.is_some() {
        // It says to pair again: there was a hub.
        model.start_at_pairing();
    }
    let mut start = None;
    if let Some(hub) = model.hub.clone() {
        match ctx.resume(&hub) {
            Ok(true) => start = Some(Op::Refresh { codes: Vec::new() }),
            Ok(false) => {
                model.pair_again();
                problem = Some(guidance::credential_missing());
            }
            // The first check of the hub is what it stopped.
            Err(model::Failure::Store(e)) => {
                model.credential_unread = true;
                problem = Some(guidance::from_store(&e, guidance::Doing::Other).stopped_a_check());
            }
            Err(_) => model.pair_again(),
        }
    }
    model.notice = problem;
    if start.is_some() {
        model.busy = Some(model::Busy::Refreshing);
    }

    application()
        .with_assets(assets::Assets)
        // On macOS too, where an app otherwise goes on with no window: closing it asks as if it stops.
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            assets::set_up_text(cx);
            let bounds = Bounds::centered(None, size(px(1280.0), px(820.0)), cx);
            let window = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Display Hub".into()),
                        ..Default::default()
                    }),
                    window_min_size: Some(Size {
                        width: px(720.0),
                        height: px(520.0),
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    cx.new(|cx| {
                        let manager = app::Manager::new(model, ctx, smoke_test, start, cx);
                        manager.guard_closing(window, cx);
                        manager
                    })
                },
            );
            if let Err(e) = window {
                eprintln!("hub-manager: couldn't open a window: {e}");
                cx.quit();
                return;
            }
            if smoke_test {
                println!("launched");
            }
            cx.activate(true);
        });
}
