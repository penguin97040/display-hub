use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use clap::{Args, Parser, Subcommand};
use hub_core::{Clock, SystemClock};
use hub_protocol::pairing::{fingerprint, PairingString};
use hubd::config::Config;
use hubd::dev::{self, DevState, Fault, Scenario};
use hubd::secret::Role;

const DEFAULT_CONFIG: &str = "/etc/display-hub/hubd.toml";

/// Display Hub service.
#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args, Clone)]
struct Settings {
    /// Configuration file. Defaults to /etc/display-hub/hubd.toml if it exists, otherwise built-in defaults.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Overrides `data_dir` from the configuration.
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// Overrides `listen` from the configuration.
    #[arg(long, global = true)]
    listen: Option<SocketAddr>,
}

impl Settings {
    fn load(&self) -> anyhow::Result<Config> {
        let mut config = match &self.config {
            Some(p) => Config::load(p)?,
            None if std::path::Path::new(DEFAULT_CONFIG).exists() => Config::load(DEFAULT_CONFIG.as_ref())?,
            None => Config::default(),
        };
        if let Some(d) = &self.data_dir {
            config.data_dir = d.clone();
        }
        if let Some(l) = self.listen {
            config.listen = l;
        }
        config.check().map_err(anyhow::Error::msg)?;
        Ok(config)
    }
}

#[derive(Subcommand)]
enum Command {
    /// Run the hub: HTTPS for displays and the desktop app on the local network.
    Serve {
        #[command(flatten)]
        settings: Settings,
    },
    /// Print a one-time pairing code for the desktop app (valid 10 minutes).
    PairAdmin {
        #[command(flatten)]
        settings: Settings,
        /// Host name or address the app should use, if not this machine's `.local` name.
        #[arg(long)]
        host: Option<String>,
        /// A name for this admin in `hubd admin list`.
        #[arg(long, default_value = "Desktop app")]
        label: String,
    },
    /// Print a one-time helper code for `hub-send login` or `usage-helper login` (valid 10 minutes),
    /// without the app.
    PairHelper {
        #[command(flatten)]
        settings: Settings,
        /// Host name or address the helper should use, if not this machine's `.local` name.
        #[arg(long, conflicts_with = "local")]
        host: Option<String>,
        /// For a helper on this machine: use the address the hub listens on, loopback by default.
        #[arg(long)]
        local: bool,
        /// A feed the helper may send to, such as garden-weather. Repeat for more than one.
        #[arg(long = "feed", required = true)]
        feeds: Vec<String>,
        /// A name for the helper, such as the computer's name.
        #[arg(long, default_value = "Helper")]
        label: String,
    },
    /// Print a one-time publisher code for a Display firmware maker's `hub-firmware login` (valid 10
    /// minutes), without the app. A publisher may upload and list Display firmware files, nothing else.
    PairPublisher {
        #[command(flatten)]
        settings: Settings,
        /// Host name or address the maker's computer should use, if not this machine's `.local` name.
        #[arg(long, conflicts_with = "local")]
        host: Option<String>,
        /// For `hub-firmware` on this machine: use the address the hub listens on, loopback by default.
        #[arg(long)]
        local: bool,
        /// A name for the publisher, such as the maker or their computer.
        #[arg(long, default_value = "Publisher")]
        label: String,
    },
    /// List or revoke admin access.
    Admin {
        #[command(subcommand)]
        action: AdminAction,
        #[command(flatten)]
        settings: Settings,
    },
    /// List or revoke helpers.
    Helper {
        #[command(subcommand)]
        action: HelperAction,
        #[command(flatten)]
        settings: Settings,
    },
    /// Print the fingerprint of the hub's TLS key (a short code that identifies the hub), to compare with
    /// what the app shows.
    Fingerprint {
        #[command(flatten)]
        settings: Settings,
    },
    /// Copy the database and identity into a new folder. Safe while the hub runs. The folder holds
    /// the hub's private key: keep it as safe as the Pi.
    Backup {
        /// A folder that doesn't exist yet.
        dest: PathBuf,
        #[command(flatten)]
        settings: Settings,
    },
    /// Put a backup in place. Stop the hub first. Anything already there is moved aside, not deleted.
    Restore {
        /// A folder made by `hubd backup`.
        src: PathBuf,
        /// Replace the hub that's there now (it's moved to replaced-<time>/ in the data folder).
        #[arg(long)]
        replace: bool,
        #[command(flatten)]
        settings: Settings,
    },
    /// Check the configuration, data folder, identity and database, changing nothing.
    Check {
        #[command(flatten)]
        settings: Settings,
    },
    /// Write a setup file for a display, without the desktop app (for a headless setup or the
    /// simulator). It works once, within 10 minutes, and has no Wi-Fi details.
    DisplayBundle {
        /// The display's name in the app.
        #[arg(long, default_value = "Display")]
        name: String,
        /// Addresses the display tries, in order. Repeat for more. Defaults to this machine's
        /// advertised hosts.
        #[arg(long = "host")]
        hosts: Vec<String>,
        /// Where to write the file (created owner-only).
        #[arg(long)]
        out: PathBuf,
        #[command(flatten)]
        settings: Settings,
    },
    /// Development mode: plain HTTP on this computer only, sample figures, no authentication.
    /// Never deploy it.
    Dev {
        /// Address to listen on. Only loopback addresses are accepted.
        #[arg(long, default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
        #[arg(long, value_enum, default_value_t = Scenario::Demo)]
        scenario: Scenario,
        /// Reproduce a fault, to try a display's error handling.
        #[arg(long, value_enum, default_value_t = Fault::None)]
        fault: Fault,
        /// Poll interval suggested to displays, in seconds (30-3600).
        #[arg(long, default_value_t = 300)]
        refresh: u32,
    },
}

#[derive(Subcommand)]
enum AdminAction {
    /// List every admin that has connected, and whether it is still allowed.
    List,
    /// Revoke one admin, by the id `list` shows.
    Revoke { id: String },
    /// Revoke every admin. Connect again afterwards with `pair-admin`.
    RevokeAll,
}

#[derive(Subcommand)]
enum HelperAction {
    /// List every helper that has connected, its feeds, and whether it is still allowed.
    List {
        /// One helper per line for scripts: id, `active` or `revoked`, then the label, separated by tabs.
        #[arg(long)]
        plain: bool,
    },
    /// Revoke one helper, by the id `list` shows. Its token stops working at once. Revoking one that
    /// is already revoked is fine.
    Revoke { id: String },
}

fn init_logging() {
    use std::io::IsTerminal;
    let filter = tracing_subscriber::EnvFilter::try_from_env("HUBD_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .with_ansi(std::io::stderr().is_terminal());
    // Under systemd, journald adds its own timestamps.
    if std::env::var_os("JOURNAL_STREAM").is_some() {
        builder.without_time().init();
    } else {
        builder.init();
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    init_logging();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    match cli.command {
        Command::Serve { settings } => {
            let config = settings.load()?;
            let _lock = hubd::maintenance::lock(&config.data_dir)?;
            let listen = config.listen;
            let hub = hubd::open_hub(config, clock)?;
            let listener = tokio::net::TcpListener::bind(listen)
                .await
                .with_context(|| format!("listening on {listen}"))?;
            tracing::info!(
                address = %listener.local_addr()?,
                fingerprint = %fingerprint(&hub.identity.spki_sha256),
                "serving HTTPS on the local network"
            );
            if hubd::api::clock_synchronised() == Some(false) {
                tracing::warn!(
                    "the system clock isn't synchronised yet; ages and reset times may be wrong until it is"
                );
            }
            hubd::serve_https(hub, listener, hubd::shutdown_signal()).await?;
            tracing::info!("stopped");
        }
        Command::PairAdmin {
            settings,
            host,
            label,
        } => {
            let config = settings.load()?;
            let port = config.listen.port();
            let hosts = config.hosts();
            let hint = hubd::config::pairing_hint(host.as_deref(), &hosts);
            let host = host.unwrap_or_else(|| hosts[0].clone());
            let hub = hubd::open_hub(config, clock)?;
            let secret = hub.new_admin_pairing(&label)?;
            let pairing = PairingString {
                host,
                port,
                spki_sha256: hub.identity.spki_sha256,
                secret,
            };
            println!("Pairing code for Display Hub on your computer. It works once, within 10 minutes:\n");
            println!("  {}\n", pairing.encode());
            println!("Hub fingerprint: {}", fingerprint(&hub.identity.spki_sha256));
            println!("Paste the whole code into the Display Hub app. Don't share it or save it anywhere.");
            if let Some(hint) = hint {
                println!("{hint}");
            }
        }
        Command::PairHelper {
            settings,
            host,
            local,
            feeds,
            label,
        } => {
            if let Err(e) = hubd::api::check_feeds(&feeds) {
                anyhow::bail!("{}", e.body.error.message);
            }
            let config = settings.load()?;
            let port = config.listen.port();
            let host = match host {
                Some(h) => h,
                None if local => config.local_host(),
                None => config.hosts().remove(0),
            };
            let hub = hubd::open_hub(config, clock)?;
            let invite = hub.new_helper_invite(&label, &feeds, "command line")?;
            let mut secret = [0u8; 16];
            use base64::Engine;
            let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&invite.secret)?;
            secret.copy_from_slice(&raw);
            let pairing = PairingString {
                host,
                port,
                spki_sha256: hub.identity.spki_sha256,
                secret,
            };
            println!(
                "Helper code for `hub-send login` (or `usage-helper login` on a computer). It works once, within 10 minutes:\n"
            );
            println!("  {}\n", pairing.encode());
            println!("Paste it when the login asks. Don't share it or save it anywhere.");
        }
        Command::PairPublisher {
            settings,
            host,
            local,
            label,
        } => {
            let config = settings.load()?;
            let port = config.listen.port();
            let host = match host {
                Some(h) => h,
                None if local => config.local_host(),
                None => config.hosts().remove(0),
            };
            let hub = hubd::open_hub(config, clock)?;
            let invite = hub.new_publisher_invite(&label, "command line")?;
            let mut secret = [0u8; 16];
            use base64::Engine;
            let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&invite.secret)?;
            secret.copy_from_slice(&raw);
            let pairing = PairingString {
                host,
                port,
                spki_sha256: hub.identity.spki_sha256,
                secret,
            };
            println!("Publisher code for `hub-firmware login`. It works once, within 10 minutes:\n");
            println!("  {}\n", pairing.encode());
            println!("Hub fingerprint: {}", fingerprint(&hub.identity.spki_sha256));
            println!(
                "Paste it when `hub-firmware login` asks. It lets that computer upload Display firmware \
                 files to this hub, and nothing else. Don't share it or save it anywhere."
            );
        }
        Command::Admin { action, settings } => {
            let hub = hubd::open_hub(settings.load()?, clock.clone())?;
            match action {
                AdminAction::List => {
                    let admins = hub.store.admins()?;
                    if admins.is_empty() {
                        println!("No admins have connected yet. Run `hubd pair-admin`.");
                    }
                    for a in admins {
                        println!(
                            "{}  {}  connected {}  {}",
                            a.subject,
                            if a.revoked { "REVOKED" } else { "active " },
                            a.created_at,
                            a.label
                        );
                    }
                }
                AdminAction::Revoke { id } => {
                    let n = hub.store.revoke(Role::Admin, &id, clock.now())?;
                    hub.store
                        .audit(clock.now(), "admin_revoked", &format!("{id} (command line)"))?;
                    if n == 0 {
                        anyhow::bail!("no active admin with id {id}; see `hubd admin list`");
                    }
                    println!("Revoked {id}. It can no longer change the hub.");
                }
                AdminAction::RevokeAll => {
                    let n = hub.store.revoke_all(Role::Admin, clock.now())?;
                    hub.store
                        .audit(clock.now(), "admin_revoked_all", &format!("{n} (command line)"))?;
                    println!("Revoked {n} admin(s). Run `hubd pair-admin` to connect the app again.");
                }
            }
        }
        Command::Helper { action, settings } => {
            let hub = hubd::open_hub(settings.load()?, clock.clone())?;
            match action {
                HelperAction::List { plain: true } => {
                    for (id, label, _, revoked) in hub.store.helpers()? {
                        let label: String = label.chars().filter(|c| !c.is_control()).collect();
                        println!("{id}\t{}\t{label}", if revoked { "revoked" } else { "active" });
                    }
                }
                HelperAction::List { plain: false } => {
                    let helpers = hub.store.helpers()?;
                    if helpers.is_empty() {
                        println!("No helpers have connected yet. Run `hubd pair-helper`.");
                    }
                    for (id, label, created_at, revoked) in helpers {
                        let feeds = hub.store.helper_feeds(&id)?;
                        println!(
                            "{id}  {}  connected {created_at}  {label}  feeds: {}",
                            if revoked { "REVOKED" } else { "active " },
                            feeds.join(", ")
                        );
                    }
                }
                HelperAction::Revoke { id } => {
                    let n = hub.store.revoke(Role::Helper, &id, clock.now())?;
                    if n == 0 {
                        if hub.store.helpers()?.iter().any(|(h, ..)| *h == id) {
                            println!("{id} was already cut off. Its token doesn't work.");
                        } else {
                            anyhow::bail!("no helper with id {id}; see `hubd helper list`");
                        }
                    } else {
                        hub.store
                            .audit(clock.now(), "helper_revoked", &format!("{id} (command line)"))?;
                        println!("Revoked {id}. Its token no longer works.");
                    }
                }
            }
        }
        Command::Fingerprint { settings } => {
            let hub = hubd::open_hub(settings.load()?, clock)?;
            println!("{}", fingerprint(&hub.identity.spki_sha256));
        }
        Command::Backup { dest, settings } => {
            let config = settings.load()?;
            if !hubd::store::Store::exists(&config.db_path()) {
                anyhow::bail!("there's no hub in {} to back up", config.data_dir.display());
            }
            let hub = hubd::open_hub(config.clone(), clock)?;
            let s = hubd::maintenance::backup(&hub, &config, &dest)?;
            println!(
                "Backed up to {}: {} pages, {} displays.",
                dest.display(),
                s.pages,
                s.displays
            );
            println!("Key fingerprint: {}", s.fingerprint);
            println!("The folder holds the hub's private key. Keep it as safe as the Pi itself.");
        }
        Command::Restore {
            src,
            replace,
            settings,
        } => {
            let config = settings.load()?;
            let (s, aside) = hubd::maintenance::restore(&config, &src, replace, clock.as_ref())?;
            if let Some(a) = aside {
                println!("Moved the previous hub's files to {}.", a.display());
            }
            println!(
                "Restored: {} pages, {} displays, key fingerprint {}.",
                s.pages, s.displays, s.fingerprint
            );
            println!("Start the hub again: sudo systemctl start display-hub");
        }
        Command::Check { settings } => {
            let config = settings.load()?;
            let findings = hubd::maintenance::check(&config);
            for f in &findings {
                println!("{} {}", if f.ok { "ok     " } else { "PROBLEM" }, f.text);
            }
            if findings.iter().any(|f| !f.ok) {
                std::process::exit(1);
            }
        }
        Command::DisplayBundle {
            name,
            hosts,
            out,
            settings,
        } => {
            let config = settings.load()?;
            let hosts = if hosts.is_empty() { config.hosts() } else { hosts };
            let port = config.listen.port();
            let hub = hubd::open_hub(config, clock)?;
            let grant = hub.new_enrolment_grant(&name, None, "command line")?;
            let bundle = hub_protocol::provisioning::Bundle {
                format: hub_protocol::provisioning::FORMAT.into(),
                version: hub_protocol::provisioning::VERSION,
                hub: hub_protocol::provisioning::HubLocation {
                    hosts,
                    port,
                    server_name: hub_protocol::provisioning::HUB_SERVER_NAME.into(),
                    trust_anchors: vec![hub_protocol::provisioning::TrustAnchor {
                        certificate_pem: grant.identity.certificate_pem,
                        spki_sha256: grant.identity.spki_sha256,
                    }],
                },
                enrolment: hub_protocol::provisioning::Enrolment {
                    secret: grant.secret,
                    expires_at: grant.expires_at,
                },
                wifi: None,
                firmware: None,
            };
            let problems = bundle.problems();
            if !problems.is_empty() {
                anyhow::bail!("the setup file wouldn't be valid: {}", problems.join("; "));
            }
            write_private(&out, &serde_json::to_vec_pretty(&bundle)?)?;
            println!(
                "Wrote {}. It works once, until {} (UTC).",
                out.display(),
                grant.expires_at
            );
            println!("It holds a one-time secret: delete it once the display has enrolled.");
        }
        Command::Dev {
            listen,
            scenario,
            fault,
            refresh,
        } => {
            dev::check_bind(listen)?;
            let listener = tokio::net::TcpListener::bind(listen)
                .await
                .with_context(|| format!("listening on {listen}"))?;
            tracing::warn!(
                "DEVELOPMENT MODE: plain HTTP, no authentication, sample figures. Loopback only; never deploy."
            );
            tracing::info!(address = %listener.local_addr()?, ?scenario, ?fault, "serving");
            let state = DevState {
                clock,
                scenario,
                fault,
                refresh_after_seconds: refresh,
            };
            hubd::serve_plain(listener, dev::router(state), hubd::shutdown_signal()).await?;
            tracing::info!("stopped");
        }
    }
    Ok(())
}

/// Creates a file only its owner can read, refusing to overwrite one.
fn write_private(path: &std::path::Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(path)
        .with_context(|| format!("creating {}", path.display()))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}
