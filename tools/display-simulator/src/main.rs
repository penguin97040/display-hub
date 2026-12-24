use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use display_simulator::firmware::store::NextStart;
use display_simulator::firmware::{self, Acted, Firmware, Started, SystemUptime, TrialOutcome};
use display_simulator::render::screen;
use display_simulator::template::MAX_FILE_NAME;
use display_simulator::{paired, ClockJitter, Device, Link};
use hub_client::HubClient;
use hub_core::{Clock, SystemClock};
use hub_templates::{quoted, MAX_TEMPLATE_BYTES};
use std::sync::Arc;

/// Emulates a Display Hub display.
#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Args)]
struct Connection {
    /// A display set up with `enrol`: its folder of saved state. Polls over pinned HTTPS.
    #[arg(long, conflicts_with = "hub")]
    state: Option<PathBuf>,
    /// Or a development hub (`hubd dev`) on this computer, over plain HTTP with no sign-in.
    #[arg(long, default_value = "http://127.0.0.1:8080/")]
    hub: String,
    /// Where to keep the last good snapshot. Defaults to the state folder when there is one.
    #[arg(long)]
    cache: Option<PathBuf>,
}

/// Where polls go.
enum Target {
    Dev(HubClient),
    Paired(paired::State),
}

impl Target {
    async fn poll(&self) -> Result<hub_protocol::Snapshot, hub_client::ClientError> {
        match self {
            Target::Dev(c) => c.device_snapshot(None).await,
            Target::Paired(s) => paired::snapshot(s).await,
        }
    }

    /// Sends a heartbeat if paired with a state folder. False only if one was sent and failed.
    async fn heartbeat(&self, dir: Option<&std::path::Path>) -> bool {
        if let (Target::Paired(s), Some(dir)) = (self, dir) {
            if let Err(e) = paired::heartbeat(s, &paired::device_info(dir)).await {
                eprintln!("display-simulator: heartbeat not sent: {e}");
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum ConformAction {
    Check,
    Write,
}

#[derive(Subcommand)]
enum FirmwareAction {
    /// Print the trusted keys, floor, app slots and update record.
    Show {
        #[arg(long)]
        state: PathBuf,
    },
    /// Change the simulated board, set keys on a display that has none, or set test switches.
    Set {
        #[arg(long)]
        state: PathBuf,
        /// The version the factory image reports, until an update replaces it.
        #[arg(long)]
        version: Option<String>,
        /// The size of each app partition, in bytes.
        #[arg(long)]
        slot_bytes: Option<u64>,
        /// A key to trust (repeat for up to three): 130 hex digits, or a key file's public half. Only
        /// for a display with no keys, as a provisioning bundle would set them.
        #[arg(long = "trust")]
        trust: Vec<String>,
        /// The starting security floor, with --trust.
        #[arg(long, requires = "trust")]
        floor: Option<u32>,
        /// How the next new Display firmware behaves on its trial boot.
        #[arg(long, value_enum)]
        next_start: Option<NextStart>,
        /// Lose power once this many bytes of the next image are written.
        #[arg(long)]
        power_cut_after: Option<u64>,
        /// Make the next write to the spare slot fail.
        #[arg(long)]
        flash_fails: bool,
    },
    /// Simulate the app's Reinstall firmware over USB: erase everything, write the package's image, then take
    /// the keys and floor the app's provisioning bundle would carry (the package's key_set, or the key
    /// that signed it, and its security counter).
    Install {
        #[arg(long)]
        state: PathBuf,
        /// The package (`.dhfw`). It needs no USB-install parts here.
        #[arg(long)]
        package: PathBuf,
    },
}

#[derive(Subcommand)]
enum Command {
    /// Set this simulated display up from a provisioning bundle, as the app does over USB.
    Enrol {
        /// The provisioning bundle (JSON) the desktop app saved.
        #[arg(long)]
        bundle: PathBuf,
        /// Folder to keep the display's sign-in and saved data in.
        #[arg(long)]
        state: PathBuf,
    },
    /// Wait on a pseudo-terminal for the desktop app to send a bundle over "USB", then enrol
    /// with it. Prints the port's path for the app. Unix only.
    Usb {
        /// Folder to keep the display's sign-in and saved data in.
        #[arg(long)]
        state: PathBuf,
        /// Exit after one bundle instead of waiting for more (which are refused until `reset`).
        #[arg(long)]
        once: bool,
    },
    /// Erase the display's sign-in and saved data, as a factory reset does.
    Reset {
        #[arg(long)]
        state: PathBuf,
    },
    /// Poll once, draw the screen and exit. Exit status: 0 online, 3 showing saved data, 4 nothing to show.
    Once {
        #[command(flatten)]
        conn: Connection,
    },
    /// Poll repeatedly as a display does, redrawing after each poll. Stop with Ctrl+C.
    Poll {
        #[command(flatten)]
        conn: Connection,
        /// Stop after this many polls.
        #[arg(long)]
        max_polls: Option<u32>,
        /// Wait at most this many seconds between polls (to watch changes quickly while testing).
        #[arg(long)]
        max_wait: Option<u64>,
    },
    /// Conformance vectors for Display firmware (protocol/v1/vectors and protocol/v1/firmware):
    /// `check` proves the files match this reference display; `write` regenerates the snapshot vectors
    /// from protocol/v1, and writes any Display firmware vector that is missing or out of date (signatures are
    /// random, so the others are kept as they are).
    Conform {
        #[arg(value_enum)]
        action: ConformAction,
        /// The snapshot vectors folder.
        #[arg(long, default_value = "protocol/v1/vectors")]
        dir: PathBuf,
        /// The Display firmware update vectors folder.
        #[arg(long, default_value = "protocol/v1/firmware")]
        firmware_dir: PathBuf,
        /// The protocol folder the snapshot vectors are built from (for `write`).
        #[arg(long, default_value = "protocol/v1")]
        protocol: PathBuf,
    },
    /// This display's signed-update state: show it, change the board or test switches, or simulate
    /// the app's first install over USB.
    Firmware {
        #[command(subcommand)]
        action: FirmwareAction,
    },
    /// Check a template file as the app does when it imports one, and say how much of the screen its Custom
    /// layout pages fill with the file's sample figures. Exit status: 0 if it can be used, 1 if not.
    Template {
        /// The template (`.json`).
        file: PathBuf,
        /// Also draw its Custom layout pages with those figures, into this `.svg` file.
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// Check snapshot files against protocol v1 as a hub must follow it.
    Validate {
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
}

fn target(conn: &Connection) -> Result<(Target, Option<PathBuf>), ExitCode> {
    let fail = |e: String| {
        eprintln!("display-simulator: {e}");
        ExitCode::from(2)
    };
    match &conn.state {
        Some(dir) => {
            let state = paired::load(dir).map_err(fail)?;
            Ok((
                Target::Paired(state),
                Some(conn.cache.clone().unwrap_or_else(|| paired::cache_file(dir))),
            ))
        }
        None => Ok((
            Target::Dev(HubClient::loopback_dev(&conn.hub).map_err(|e| fail(e.to_string()))?),
            conn.cache.clone(),
        )),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    // This process starting is the display starting: its running time begins at zero here.
    let uptime = SystemUptime::new();
    let cli = Cli::parse();
    let clock = SystemClock;
    match cli.command {
        Command::Enrol { bundle, state } => {
            let bundle = match std::fs::read(&bundle).map_err(|e| e.to_string()).and_then(|b| {
                serde_json::from_slice::<hub_protocol::provisioning::Bundle>(&b).map_err(|e| e.to_string())
            }) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("display-simulator: couldn't read the bundle: {e}");
                    return ExitCode::from(2);
                }
            };
            match paired::enrol(&bundle, &state).await {
                Ok(s) => {
                    println!(
                        "Enrolled as {} with the hub at {}.",
                        s.device_id,
                        s.hub.hosts.join(" or ")
                    );
                    println!("Delete the bundle file now: its code is used up, but it may hold your Wi-Fi password.");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("display-simulator: enrolment failed: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Usb { state, once } => usb(&state, once).await,
        Command::Conform {
            action,
            dir,
            firmware_dir,
            protocol,
        } => match action {
            ConformAction::Write => {
                let snapshots = display_simulator::conform::write(&protocol, &dir).map_err(|e| e.to_string());
                let updates = firmware::vectors::write(&firmware_dir);
                match (snapshots, updates) {
                    (Ok(n), Ok((written, kept))) => {
                        println!("Wrote {n} vectors to {}.", dir.display());
                        println!(
                            "Wrote {written} Display firmware vectors to {}, and kept {kept} that are still right.",
                            firmware_dir.display()
                        );
                        ExitCode::SUCCESS
                    }
                    (Err(e), _) | (_, Err(e)) => {
                        eprintln!("display-simulator: {e}");
                        ExitCode::FAILURE
                    }
                }
            }
            ConformAction::Check => {
                let results = [
                    display_simulator::conform::check(&dir),
                    firmware::vectors::check(&firmware_dir),
                ];
                let mut total = 0;
                let mut all = Vec::new();
                for r in results {
                    match r {
                        Ok((n, failures)) if n > 0 => {
                            total += n;
                            all.extend(failures);
                        }
                        Ok(_) => all.push("a vectors folder is empty".into()),
                        Err(e) => all.push(e.to_string()),
                    }
                }
                if all.is_empty() {
                    println!("All {total} vectors match the reference display.");
                    ExitCode::SUCCESS
                } else {
                    for f in &all {
                        eprintln!("FAIL {f}");
                    }
                    eprintln!("{} of {total} vectors failed", all.len());
                    ExitCode::FAILURE
                }
            }
        },
        Command::Firmware { action } => firmware_command(action),
        Command::Reset { state } => match paired::reset(&state) {
            Ok(()) => {
                println!("Erased the display's sign-in and saved data.");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("display-simulator: {e}");
                ExitCode::FAILURE
            }
        },
        Command::Once { conn } => {
            let (hub, cache) = match target(&conn) {
                Ok(t) => t,
                Err(code) => return code,
            };
            let mut device = Device::new(cache, Box::new(ClockJitter::default()));
            device.accept(clock.now(), hub.poll().await);
            print!("{}", screen(&device, clock.now()));
            match (&device.link, &device.held) {
                (Link::Online { .. }, _) => ExitCode::SUCCESS,
                (_, Some(_)) => ExitCode::from(3),
                (_, None) => ExitCode::from(4),
            }
        }
        Command::Poll {
            conn,
            max_polls,
            max_wait,
        } => {
            let (hub, cache) = match target(&conn) {
                Ok(t) => t,
                Err(code) => return code,
            };
            let mut device = Device::new(cache, Box::new(ClockJitter::default()));
            let mut updates = match (&hub, &conn.state) {
                (Target::Paired(_), Some(dir)) => match Firmware::open(dir, Arc::new(uptime)) {
                    Ok(mut fw) => match fw.boot() {
                        Ok(started) => {
                            println!("{}", started_text(&started));
                            Some(fw)
                        }
                        Err(e) => {
                            eprintln!("display-simulator: couldn't start: {e}");
                            return ExitCode::FAILURE;
                        }
                    },
                    Err(e) => {
                        eprintln!("display-simulator: couldn't read the Display firmware state: {e}");
                        return ExitCode::FAILURE;
                    }
                },
                _ => None,
            };
            let mut polls = 0;
            let mut heartbeats = Heartbeats::default();
            loop {
                let result = hub.poll().await;
                let offer = result.as_ref().ok().and_then(|s| s.firmware_update.clone());
                if let (Some(fw), Target::Paired(state)) = (updates.as_mut(), &hub) {
                    if let Err(e) = act_on_updates(fw, state, &result, offer.as_ref()).await {
                        eprintln!("display-simulator: Display firmware update: {e}");
                    }
                }
                let mut wait = device.accept(clock.now(), result);
                if updates.as_ref().is_some_and(Firmware::in_trial) {
                    // On trial, check in often: it has five minutes to reach the hub.
                    wait = wait.min(std::time::Duration::from_secs(TRIAL_POLL_SECONDS));
                }
                // Not while on trial: the hub counts a heartbeat naming the new version as installed,
                // and the firmware hasn't been marked good yet.
                let attempts = conn
                    .state
                    .as_deref()
                    .and_then(|d| display_simulator::firmware::store::record(d).ok())
                    .map(|r| r.budget().attempts_left);
                let now = std::time::Instant::now();
                if matches!(device.link, Link::Online { .. })
                    && !updates.as_ref().is_some_and(Firmware::in_trial)
                    && heartbeats.due(now, attempts)
                {
                    let taken = hub.heartbeat(conn.state.as_deref()).await;
                    heartbeats.sent(now, attempts, taken);
                }
                if let Some(max) = max_wait {
                    wait = wait.min(std::time::Duration::from_secs(max));
                }
                print!("{}", screen(&device, clock.now()));
                println!("Next poll in {} s\n", wait.as_secs());
                polls += 1;
                if max_polls.is_some_and(|m| polls >= m) {
                    return ExitCode::SUCCESS;
                }
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = tokio::signal::ctrl_c() => return ExitCode::SUCCESS,
                }
            }
        }
        Command::Template { file, svg } => check_template(&file, svg.as_deref()),
        Command::Validate { files } => {
            let mut failed = false;
            for f in files {
                let result = std::fs::read(&f)
                    .map_err(|e| e.to_string())
                    .and_then(|b| {
                        serde_json::from_slice::<hub_protocol::Snapshot>(&b).map_err(|e| e.to_string())
                    })
                    .and_then(|s| {
                        s.validate()
                            .map_err(|v| v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("\n  "))
                    });
                match result {
                    Ok(()) => println!("valid    {}", f.display()),
                    Err(e) => {
                        failed = true;
                        println!("INVALID  {}\n  {e}", f.display());
                    }
                }
            }
            if failed {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
    }
}

fn check_template(file: &Path, svg: Option<&Path>) -> ExitCode {
    let fail = |e: String| {
        eprintln!("{e}");
        ExitCode::FAILURE
    };
    // So that a slip can't write over the template, or another file that isn't a picture.
    if svg.is_some_and(|p| p.extension().is_none_or(|x| !x.eq_ignore_ascii_case("svg"))) {
        return fail("The picture's file name has to end in .svg.".into());
    }
    let same = |p: &Path| matches!((p.canonicalize(), file.canonicalize()), (Ok(a), Ok(b)) if a == b);
    if svg.is_some_and(same) {
        return fail(
            "The picture can't have the template's own file name, as it would write over it.".into(),
        );
    }
    let name = file
        .file_name()
        .map(|n| quoted(&n.to_string_lossy(), MAX_FILE_NAME))
        .unwrap_or_default();
    // One byte over the most is enough to refuse it, however big it is.
    let mut bytes = Vec::new();
    let read =
        std::fs::File::open(file).and_then(|f| f.take(MAX_TEMPLATE_BYTES as u64 + 1).read_to_end(&mut bytes));
    let bytes = match read.map(|_| bytes) {
        Ok(b) => b,
        Err(e) => return fail(format!("{name} can't be used: it couldn't be opened ({e}).")),
    };
    let checked = match display_simulator::template::check(&name, &bytes) {
        Ok(c) => c,
        Err(why) => return fail(why),
    };
    for line in &checked.said {
        println!("{line}");
    }
    match (svg, checked.svg) {
        (Some(_), None) => println!("It has no Custom layout page, so there is no picture to draw."),
        (Some(path), Some(picture)) => {
            if let Err(e) = std::fs::write(path, picture) {
                return fail(format!("The picture couldn't be saved: {e}."));
            }
            println!("Drew a picture of it in {}.", path.display());
        }
        (None, _) => {}
    }
    ExitCode::SUCCESS
}

/// How often new firmware on trial polls, so it reaches the hub well within its five minutes.
const TRIAL_POLL_SECONDS: u64 = 15;

/// When `run` sends a heartbeat: once an hour, and once as soon as the attempts left change, so the
/// app doesn't show a pause late or keep showing it after the display has recovered. If the hub
/// doesn't take the change, the same value is tried again every five minutes until it does, never
/// at every poll, which keeps it to a handful an hour however long the hub is away. A newer change
/// still goes at the next poll.
#[derive(Default)]
struct Heartbeats {
    /// When the last heartbeat was sent, taken or not.
    last: Option<std::time::Instant>,
    /// The attempts left that the hub last took.
    sent_attempts: Option<u32>,
    /// When the last heartbeat failed, and the attempts left it carried, if the hub hasn't taken
    /// one since.
    failed: Option<(std::time::Instant, Option<u32>)>,
}

impl Heartbeats {
    const EVERY: std::time::Duration = std::time::Duration::from_secs(3600);
    /// How soon a change the hub didn't take is tried again with the same value.
    const RETRY: std::time::Duration = std::time::Duration::from_secs(300);

    fn due(&self, now: std::time::Instant, attempts: Option<u32>) -> bool {
        let held_back = self
            .failed
            .is_some_and(|(t, tried)| tried == attempts && now.duration_since(t) < Self::RETRY);
        self.last.is_none_or(|t| now.duration_since(t) >= Self::EVERY)
            || (attempts.is_some() && attempts != self.sent_attempts && !held_back)
    }

    /// Records a heartbeat carrying `attempts`, and whether the hub took it.
    fn sent(&mut self, now: std::time::Instant, attempts: Option<u32>, taken: bool) {
        self.last = Some(now);
        if taken {
            self.sent_attempts = attempts;
            self.failed = None;
        } else {
            self.failed = Some((now, attempts));
        }
    }
}

fn started_text(s: &Started) -> String {
    match s {
        Started::Normal { version } => format!("Running Display firmware {version}."),
        Started::Trial { version } => {
            format!(
                "Started new Display firmware {version} on trial: it must reach the hub within five minutes."
            )
        }
        Started::RolledBack { version } => {
            format!("Update didn't work. This display went back to {version}. Nothing was lost.")
        }
        Started::Interrupted { version } => {
            format!("An update was cut short. Still running {version}; it will be reported as failed.")
        }
    }
}

/// One poll's part in signed updates: the trial boot's check-in, any unanswered report, and the
/// offer in the snapshot.
async fn act_on_updates(
    fw: &mut Firmware,
    state: &paired::State,
    result: &Result<hub_protocol::Snapshot, hub_client::ClientError>,
    offer: Option<&hub_protocol::firmware::FirmwareUpdate>,
) -> std::io::Result<()> {
    // The poll was the trial boot's check-in, if there is one. Then time passing: the trial's five
    // minutes, and running time towards the attempt budget.
    let checked_in = if fw.in_trial() {
        fw.check_in_with(result)?
    } else {
        TrialOutcome::NotInTrial
    };
    let outcome = match checked_in {
        TrialOutcome::Waiting | TrialOutcome::NotInTrial => fw.tick()?,
        other => other,
    };
    match outcome {
        TrialOutcome::MarkedGood { version } => {
            println!("Display firmware {version} reached the hub and is now marked good.")
        }
        TrialOutcome::RolledBack(s) => println!("{}", started_text(&s)),
        TrialOutcome::Waiting | TrialOutcome::NotInTrial => {}
    }
    fw.send_report(state).await?;
    if let Some(offer) = offer {
        match fw.on_offer(state, offer).await? {
            Acted::Ignored | Acted::Busy => {}
            Acted::Waiting { seconds } => println!(
                "A Display firmware update is offered, but this display has no download attempts left. It earns the next after {} more minutes of running.",
                seconds.div_ceil(60)
            ),
            Acted::Refused(r) => println!("Refused the offered Display firmware ({r}). Nothing was written."),
            Acted::Failed(f) => println!(
                "The Display firmware update failed ({}). The old Display firmware is still running.",
                f.reason().as_str()
            ),
            Acted::PowerCut => {
                println!("The power went off during the update (a test switch). Starting again.");
                println!("{}", started_text(&fw.boot()?));
            }
            Acted::Restarted(s) => println!("Installed the update and restarted. {}", started_text(&s)),
        }
    }
    Ok(())
}

/// A key to trust: 130 hex digits, or a key file's public half.
fn trusted_key(arg: &str) -> Result<String, String> {
    if let Some(k) =
        firmware_package::PublicKey::from_hex(arg).filter(firmware_package::PublicKey::is_valid_point)
    {
        return Ok(k.to_hex());
    }
    let bytes = std::fs::read(arg)
        .map_err(|e| format!("{arg:?} is neither a public key nor a readable key file: {e}"))?;
    firmware_package::keyfile::public_key(&bytes)
        .map(|k| k.to_hex())
        .map_err(|e| format!("{arg} isn't a key file: {e}"))
}

fn firmware_command(action: FirmwareAction) -> ExitCode {
    let result = match action {
        FirmwareAction::Show { state } => show_firmware(&state),
        FirmwareAction::Set {
            state,
            version,
            slot_bytes,
            trust,
            floor,
            next_start,
            power_cut_after,
            flash_fails,
        } => (|| -> Result<(), String> {
            let mut board = firmware::store::board(&state).map_err(|e| e.to_string())?;
            if let Some(v) = version {
                firmware_package::manifest::check_firmware_version(&v)
                    .map_err(|p| format!("--version {p}"))?;
                board.factory_version = v;
            }
            if let Some(n) = slot_bytes {
                if n == 0 || n > firmware_package::limits::MAX_IMAGE_SIZE {
                    return Err(format!(
                        "--slot-bytes must be from 1 to {}",
                        firmware_package::limits::MAX_IMAGE_SIZE
                    ));
                }
                board.slot_bytes = n;
            }
            firmware::store::set_board(&state, &board).map_err(|e| e.to_string())?;
            if !trust.is_empty() {
                let keys = trust
                    .iter()
                    .map(|t| trusted_key(t))
                    .collect::<Result<Vec<_>, _>>()?;
                let section = hub_protocol::firmware::BundleFirmware {
                    trusted_keys: keys,
                    security_counter: floor.unwrap_or(0),
                };
                let problems = section.problems();
                if !problems.is_empty() {
                    return Err(problems.join("; "));
                }
                let store = firmware::store::keys(&state).map_err(|e| e.to_string())?;
                if !store.trusted_keys.is_empty() {
                    return Err(
                        "this display already trusts keys; only `firmware install` can change them".into(),
                    );
                }
                firmware::store::accept_bundle(&state, Some(&section))
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
            }
            let mut switches = firmware::store::switches(&state).map_err(|e| e.to_string())?;
            if let Some(n) = next_start {
                switches.next_start = n;
            }
            if power_cut_after.is_some() {
                switches.power_cut_after_image_bytes = power_cut_after;
            }
            if flash_fails {
                switches.flash_fails = true;
            }
            firmware::store::set_switches(&state, &switches).map_err(|e| e.to_string())?;
            show_firmware(&state)
        })(),
        FirmwareAction::Install { state, package } => (|| -> Result<(), String> {
            let checked =
                firmware_package::check_file(&package).map_err(|e| format!("{}: {e}", package.display()))?;
            let bytes = std::fs::read(&package).map_err(|e| e.to_string())?;
            firmware::store::install_firmware(&state, &checked, &bytes).map_err(|e| e.to_string())?;
            let section = firmware::store::bundle_for(&checked);
            firmware::store::accept_bundle(&state, Some(&section))
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            println!(
                "Erased the display and installed {} {}, signed by {}.",
                checked.manifest.device_type,
                checked.manifest.firmware_version,
                checked.signer().fingerprint()
            );
            println!("Set it up with `usb` or `enrol`, as after a factory reset.");
            show_firmware(&state)
        })(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("display-simulator: {e}");
            ExitCode::FAILURE
        }
    }
}

fn show_firmware(state: &std::path::Path) -> Result<(), String> {
    use firmware::store;
    let text = |e: std::io::Error| e.to_string();
    let board = store::board(state).map_err(text)?;
    let keys = store::keys(state).map_err(text)?;
    let ota = store::ota(state).map_err(text)?;
    let record = store::record(state).map_err(text)?;
    let switches = store::switches(state).map_err(text)?;
    println!(
        "Display firmware {} ({}, {})",
        store::running_version(state).map_err(text)?,
        store::DEVICE_TYPE,
        store::HARDWARE_REVISION
    );
    if keys.trusted_keys.is_empty() {
        println!("Trusted keys: none, so every update is refused");
    } else {
        println!("Trusted keys:");
        for k in keys.keys() {
            println!("  {}", k.fingerprint());
        }
    }
    println!("Security floor: {}", keys.security_floor);
    println!("App slots: {} bytes each", board.slot_bytes);
    for name in [store::SlotName::A, store::SlotName::B] {
        let slot = ota.slot(name);
        let marks = [
            (ota.running == name).then_some("running"),
            (ota.boot == name).then_some("boots next"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
        println!(
            "  {}: {:?}, {}{}",
            name.as_str(),
            slot.state,
            match (slot.state, slot.firmware_version.as_deref()) {
                (store::SlotState::Empty, _) => "nothing to start",
                (_, Some(v)) => v,
                (_, None) => "factory image",
            },
            if marks.is_empty() {
                String::new()
            } else {
                format!(" ({marks})")
            }
        );
    }
    if let Some(id) = &record.last_offer_id {
        println!("Last offer acted on: {id}");
    }
    if let Some(p) = &record.pending {
        println!(
            "Waiting for its trial boot: {} (security counter {})",
            p.firmware_version, p.security_counter
        );
    }
    if let Some(r) = &record.last_result {
        println!(
            "Last result: {}{}{}",
            r.state.as_str(),
            r.reason.map(|x| format!(" ({})", x.as_str())).unwrap_or_default(),
            if r.answered { "" } else { ", not yet reported" }
        );
    }
    let budget = record.budget();
    if budget.is_full() {
        println!(
            "Download attempts left: {} of {}",
            budget.attempts_left,
            firmware::rules::FULL_BUDGET
        );
    } else {
        println!(
            "Download attempts left: {} of {} ({} of {} hours of running counted towards the next)",
            budget.attempts_left,
            firmware::rules::FULL_BUDGET,
            budget.credit_hours,
            firmware::rules::CREDIT_HOURS_PER_ATTEMPT
        );
    }
    let mut on = Vec::new();
    match switches.next_start {
        NextStart::Normal => {}
        NextStart::Fails => on.push("the next new Display firmware fails to start".to_string()),
        NextStart::NoHub => on.push("the next new Display firmware can't reach the hub".to_string()),
    }
    if let Some(n) = switches.power_cut_after_image_bytes {
        on.push(format!("the power goes off after {n} bytes of the next image"));
    }
    if switches.flash_fails {
        on.push("the next write to the spare slot fails".into());
    }
    if !on.is_empty() {
        println!("Test switches: {}", on.join("; "));
    }
    Ok(())
}

#[cfg(unix)]
async fn usb(state: &std::path::Path, once: bool) -> ExitCode {
    use serialport::SerialPort as _;
    use std::io::Write;

    let (mut master, slave) = match serialport::TTYPort::pair() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("display-simulator: couldn't make a pseudo-terminal: {e}");
            return ExitCode::FAILURE;
        }
    };
    // The manager opens the other end by name, and wants it to itself, so this copy is closed.
    println!("Serial port: {}", slave.name().unwrap_or_default());
    drop(slave);
    println!("Waiting for the desktop app. Stop with Ctrl+C.");
    let _ = std::io::stdout().flush();
    loop {
        match display_simulator::usb::answer(&mut master, state) {
            Ok(Some(bundle)) => {
                println!(
                    "Received setup details for the hub at {}. Enrolling.",
                    bundle.hub.hosts.join(" or ")
                );
                match paired::enrol(&bundle, state).await {
                    Ok(s) => println!("Enrolled as {}.", s.device_id),
                    Err(e) => eprintln!("display-simulator: enrolment failed: {e}"),
                }
                let _ = std::io::stdout().flush();
                if once {
                    return ExitCode::SUCCESS;
                }
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(e) => {
                eprintln!("display-simulator: the serial port failed: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
}

#[cfg(not(unix))]
async fn usb(_state: &std::path::Path, _once: bool) -> ExitCode {
    eprintln!("display-simulator: `usb` needs a pseudo-terminal, which only Linux and macOS have");
    ExitCode::from(2)
}

#[cfg(test)]
mod tests {
    use super::Heartbeats;
    use std::time::{Duration, Instant};

    #[test]
    fn a_change_in_attempts_is_sent_once_and_then_hourly() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut h = Heartbeats::default();
        assert!(h.due(start, Some(5)), "the first poll");
        h.sent(start, Some(5), true);
        assert!(!h.due(at(300), Some(5)));
        // A change goes at once. Taken, the next polls don't repeat it.
        assert!(h.due(at(300), Some(4)));
        h.sent(at(300), Some(4), true);
        for poll in 2..12 {
            assert!(!h.due(at(300 * poll), Some(4)), "poll {poll}");
        }
        // The hourly one carries it again.
        assert!(h.due(at(300 + 3600), Some(4)));
        // A display without a budget to report is heard from hourly.
        let mut h = Heartbeats::default();
        h.sent(start, None, true);
        assert!(!h.due(at(600), None));
        assert!(h.due(at(3600), None));
    }

    #[test]
    fn a_change_the_hub_didnt_take_is_tried_again_after_five_minutes() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut h = Heartbeats::default();
        h.sent(start, Some(5), true);
        assert!(h.due(at(60), Some(4)));
        h.sent(at(60), Some(4), false);
        // Not at the next polls.
        for s in [75, 120, 300, 359] {
            assert!(!h.due(at(s), Some(4)), "{s} s");
        }
        // Five minutes on, it is sent again; failing again, it waits another five.
        assert!(h.due(at(360), Some(4)));
        h.sent(at(360), Some(4), false);
        assert!(!h.due(at(420), Some(4)));
        assert!(h.due(at(660), Some(4)));
        // Taken: that stops it, until the hourly one.
        h.sent(at(660), Some(4), true);
        for s in [720, 960, 1260, 3600] {
            assert!(!h.due(at(s), Some(4)), "{s} s");
        }
        assert!(h.due(at(660 + 3600), Some(4)));
    }

    #[test]
    fn a_new_change_isnt_held_back_by_an_earlier_one_the_hub_didnt_take() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut h = Heartbeats::default();
        h.sent(start, Some(5), true);
        h.sent(at(60), Some(4), false);
        assert!(!h.due(at(120), Some(4)), "the same value waits");
        // A newer change goes at the next poll, and if that fails, it is the one that waits.
        assert!(h.due(at(120), Some(3)));
        h.sent(at(120), Some(3), false);
        assert!(!h.due(at(180), Some(3)));
        assert!(
            h.due(at(180), Some(4)),
            "differs from both the taken and the failed value"
        );
        // Back to what the hub last took: nothing to send.
        assert!(!h.due(at(180), Some(5)));
        assert!(h.due(at(420), Some(3)));
    }
}
