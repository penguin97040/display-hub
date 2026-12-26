//! Runs the model's operations: network calls on a tokio runtime, and blocking work (the credential
//! store, files, the serial port) on its blocking threads. GPUI awaits the result (`app.rs`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use hub_client::usb::{ChipCode, UsbDisplay, UsbError};
use hub_client::HubClient;
use hub_core::api::{DisplayView, EnrolmentGrant, NewPage, PageContentInput};
use hub_core::{Clock, Source, SystemClock};
use hub_protocol::pairing::hex;
use hub_protocol::provisioning::Bundle;
use zeroize::Zeroizing;

use crate::firmware::{self, Board, InstallError, Loaded};
use crate::model::{
    checked_in_since, AddFailure, AfterFlash, Failure, InstallJob, MakerName, Moment, Op, Outcome,
    PackageSource, PortInfo, PortNews, PortOp, Refresh, Shelf, Watch, GOES_IN,
};
use crate::settings::{self, SavedHub};
use crate::templates_store;
use os_secrets::TokenStore;

fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("hub-worker")
            .enable_all()
            .build()
            .expect("the worker runtime starts")
    })
}

/// Runs `f` on the worker runtime. The handle is a future any executor can await.
pub fn spawn<F>(f: F) -> tokio::task::JoinHandle<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    runtime().spawn(f)
}

#[derive(Clone)]
struct Session {
    client: HubClient,
    token: Arc<Zeroizing<String>>,
}

/// Makes the board on a serial port, for a first install. Tests put a fake one in.
pub type Boards = Arc<dyn Fn(&str) -> Box<dyn Board> + Send + Sync>;

/// The computer's serial ports, as far as finding a display on one goes. Tests put fake ones in.
pub trait Ports: Send + Sync {
    fn list(&self) -> Vec<PortInfo>;
    /// Asks what is on a port. Blocks, for up to about ten seconds.
    fn hello(&self, port: &str) -> Result<UsbDisplay, UsbError>;
}

struct SerialPorts;

impl Ports for SerialPorts {
    fn list(&self) -> Vec<PortInfo> {
        list_ports()
    }

    fn hello(&self, port: &str) -> Result<UsbDisplay, UsbError> {
        hub_client::usb::hello(&mut open_port(port)?)
    }
}

/// Lists the ports, or asks what is on one. It needs no hub, and runs beside [`execute`]: the model sees
/// to it that nothing else uses a port meanwhile.
pub async fn look(ctx: Arc<Ctx>, op: PortOp) -> PortNews {
    let ports = ctx.ports.clone();
    blocking(move || match op {
        PortOp::List => PortNews::List(ports.list()),
        PortOp::Probe(port) => PortNews::Probe {
            said: ports.hello(&port),
            port,
        },
    })
    .await
}

/// What the worker needs: where to keep things, and the current connection.
pub struct Ctx {
    pub store: Arc<dyn TokenStore>,
    pub settings_dir: PathBuf,
    session: Mutex<Option<Session>>,
    /// Why the saved hub's credential couldn't be read, while that is why there is no session.
    unread: Mutex<Option<String>>,
    boards: Boards,
    ports: Arc<dyn Ports>,
}

impl Ctx {
    pub fn new(store: Arc<dyn TokenStore>, settings_dir: PathBuf) -> Arc<Self> {
        Self::with_boards(
            store,
            settings_dir,
            Arc::new(|port: &str| Box::new(crate::flasher::EspBoard::new(port)) as Box<dyn Board>),
            Arc::new(SerialPorts),
        )
    }

    pub fn with_boards(
        store: Arc<dyn TokenStore>,
        settings_dir: PathBuf,
        boards: Boards,
        ports: Arc<dyn Ports>,
    ) -> Arc<Self> {
        Arc::new(Self {
            store,
            settings_dir,
            session: Mutex::new(None),
            unread: Mutex::new(None),
            boards,
            ports,
        })
    }

    /// Picks up the saved hub's credential at start-up. `Ok(false)` means it is missing, so the
    /// owner must pair again.
    pub fn resume(&self, hub: &SavedHub) -> Result<bool, Failure> {
        let read = self.store.load(&hub.token_account());
        *self.unread.lock().unwrap() = read.as_ref().err().cloned();
        let Some(token) = read.map_err(Failure::Store)? else {
            return Ok(false);
        };
        let pin = hub
            .pin()
            .ok_or_else(|| Failure::Settings("the saved key for the hub can't be read".into()))?;
        let client = HubClient::pinned(&hub.host, hub.port, vec![pin]).map_err(Failure::Client)?;
        *self.session.lock().unwrap() = Some(Session {
            client,
            token: Arc::new(token),
        });
        Ok(true)
    }

    /// Tries the credential store again if start-up couldn't read it. That may ask the person to unlock it,
    /// so only a refresh does this, and until it works the model lets nothing but a person start one.
    fn read_again(&self) -> Result<(), Failure> {
        if self.unread.lock().unwrap().is_some() {
            if let Some(hub) = settings::load(&self.settings_dir).map_err(Failure::ReadFile)? {
                if !self.resume(&hub)? {
                    return Err(Failure::NoCredential);
                }
            }
        }
        Ok(())
    }

    fn session(&self) -> Result<Session, Failure> {
        if let Some(s) = self.session.lock().unwrap().clone() {
            return Ok(s);
        }
        Err(match self.unread.lock().unwrap().clone() {
            Some(why) => Failure::Store(why),
            None => Failure::Client(hub_client::ClientError::Status {
                status: 401,
                body: Some(hub_protocol::ErrorBody::new(
                    hub_protocol::ErrorCode::Unauthorised,
                    "not paired",
                )),
            }),
        })
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f)
        .await
        .expect("blocking work doesn't panic")
}

/// What each display shows, from the display list (the hub sends it with each display). A display
/// the hub didn't say anything about is left out, so it is never read as having no pages ticked.
fn ticks(displays: &[hub_core::api::DisplayView]) -> HashMap<String, Vec<String>> {
    displays
        .iter()
        .filter_map(|d| Some((d.id.clone(), d.pages.clone()?)))
        .collect()
}

async fn refresh(s: &Session) -> Result<Refresh, Failure> {
    let t = s.token.as_str();
    let (status, pages, displays, preview, helpers) = tokio::try_join!(
        s.client.status(t),
        s.client.pages(t),
        s.client.displays(t),
        s.client.preview_snapshot(t),
        s.client.helpers(t),
    )
    .map_err(Failure::Client)?;
    let ticks = ticks(&displays);
    let (firmware, firmware_error) = match shelf(s).await {
        Ok(f) => (f, None),
        Err(e) => (None, Some(Arc::new(e))),
    };
    Ok(Refresh {
        status,
        pages,
        displays,
        preview,
        helpers,
        ticks,
        firmware,
        firmware_error,
        used: HashMap::new(),
    })
}

fn sample_content(figures: serde_json::Value) -> PageContentInput {
    PageContentInput {
        data: Some(figures),
        note: None,
        expect_source: Some(Source::Demo),
    }
}

/// Adds a page, with sample figures if it shows those. One that can't be given them is removed again, as the
/// client does for a usage page.
async fn add_page(s: &Session, new: &NewPage) -> Result<(), hub_client::ClientError> {
    let page = s.client.add_page_with_samples(&s.token, new).await?;
    let design = page.design.as_ref().filter(|_| page.source == Source::Demo);
    if let Some(design) = design {
        let content = sample_content(crate::model::sample_figures(design));
        if let Err(e) = s.client.set_page_content(&s.token, &page.id, &content).await {
            let _ = s.client.remove_page(&s.token, &page.id).await;
            return Err(e);
        }
    }
    Ok(())
}

/// Which display used each of these setup codes. One the hub can't say anything about, as an older hub
/// can't, is left out: it only means that the app goes on without knowing.
async fn used(s: &Session, codes: Vec<String>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for id in codes {
        match s.client.enrolment(&s.token, &id).await {
            Ok(e) => {
                if let Some(display) = e.used_by {
                    out.insert(id, display);
                }
            }
            // The rest would only wait for the same.
            Err(e) if e.is_connection() => break,
            Err(_) => {}
        }
    }
    out
}

/// Whether a failure means the hub has no such route: a hub older than signed updates.
fn no_such_route(e: &hub_client::ClientError) -> bool {
    matches!(
        e,
        hub_client::ClientError::Status {
            status: 404 | 405,
            ..
        }
    )
}

/// The firmware lists. `Ok(None)` from a hub without signed updates, which isn't a failure; any
/// other failure is one, and the model keeps the lists it had.
async fn shelf(s: &Session) -> Result<Option<Shelf>, hub_client::ClientError> {
    let t = s.token.as_str();
    match tokio::try_join!(
        s.client.firmware_packages(t),
        s.client.firmware_signers(t),
        s.client.publishers(t),
    ) {
        Ok((packages, signers, publishers)) => Ok(Some(Shelf {
            packages,
            signers,
            publishers,
        })),
        Err(e) if no_such_route(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Reads a whole package file, refusing one too large to be a package before reading it.
fn read_package(path: &Path) -> Result<Vec<u8>, Failure> {
    let fail = |e: std::io::Error| Failure::ReadFile(format!("{}: {e}", path.display()));
    let len = std::fs::metadata(path).map_err(fail)?.len();
    if len > hub_protocol::limits::MAX_FIRMWARE_PACKAGE_BYTES {
        return Err(Failure::Package(format!(
            "the file is {len} bytes, more than a Display firmware file can be"
        )));
    }
    std::fs::read(path).map_err(fail)
}

fn check_package(bytes: Vec<u8>) -> Result<Loaded, Failure> {
    Loaded::check(bytes).map_err(|e| Failure::Package(e.to_string()))
}

/// Sends a checked package to the hub, then refreshes.
async fn upload(s: &Session, bytes: Arc<Vec<u8>>) -> Result<Outcome, Failure> {
    let bytes = Arc::try_unwrap(bytes).unwrap_or_else(|b| (*b).clone());
    let (package, new) = s
        .client
        .upload_firmware(&s.token, bytes)
        .await
        .map_err(Failure::Client)?;
    Ok(Outcome::Uploaded {
        package: Box::new(package),
        new,
        refresh: refresh_after(s).await,
    })
}

/// What came of setup details that were to go to a port.
enum SendEnd {
    Taken(UsbDisplay),
    Failed(UsbError),
    /// The port was not as it should be, so nothing was sent.
    NotTried,
}

/// The clock, and waiting by it: a test has its own, so as not to wait for real.
trait Time {
    fn now(&self) -> Instant;
    fn wait(&self, for_: Duration);
}

struct RealTime;

impl Time for RealTime {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn wait(&self, for_: Duration) {
        std::thread::sleep(for_);
    }
}

/// Sends setup details on `port`, unless what is there isn't what was there when it was chosen, or they hold
/// maker's keys and `watch` can't say it is the board they are for. Looked at just before the port is opened.
fn send_on(
    ports: &dyn Ports,
    time: &dyn Time,
    port: &str,
    listed: Option<&PortInfo>,
    watch: &Watch,
    bundle: &Bundle,
    send: impl FnOnce(&str, &Bundle) -> Result<UsbDisplay, UsbError>,
) -> SendEnd {
    let asked = Moment::of(time.now());
    let now = ports.list();
    watch.see(&now, asked);
    let changed = now.iter().find(|p| p.name == port) != listed;
    if changed || (bundle.firmware.is_some() && !watch.same_board()) {
        return SendEnd::NotTried;
    }
    match send(port, bundle) {
        Ok(d) => SendEnd::Taken(d),
        Err(e) => SendEnd::Failed(e),
    }
}

/// After a first install the board restarts, and a board with the chip's own USB disappears from the
/// PC and comes back, perhaps listed otherwise. Opens the port again until the display answers, for up to 40
/// seconds, but only while it is still that board. The error is `None` if nothing was ever sent.
fn send_after_install(
    ports: &dyn Ports,
    time: &dyn Time,
    job: &InstallJob,
    bundle: &Bundle,
    mut send: impl FnMut(&str, &Bundle) -> Result<UsbDisplay, UsbError>,
) -> Result<UsbDisplay, Option<UsbError>> {
    let deadline = time.now() + Duration::from_secs(40);
    let mut why = None;
    time.wait(GOES_IN);
    loop {
        let asked = Moment::of(time.now());
        let now = ports.list();
        job.watch.see(&now, asked);
        let on = now.into_iter().find(|p| p.name == job.port);
        // A port that isn't listed at all, but was typed in, can only be tried.
        let back = on.is_some() || job.listed.is_none();
        if back {
            match send_on(ports, time, &job.port, on.as_ref(), &job.watch, bundle, &mut send) {
                SendEnd::Taken(d) => return Ok(d),
                SendEnd::Failed(e @ (UsbError::Port(_) | UsbError::NoAnswer | UsbError::Stopped)) => {
                    why = Some(e);
                }
                SendEnd::Failed(e) => return Err(Some(e)),
                SendEnd::NotTried => {}
            }
        }
        if !job.watch.same_board() || time.now() >= deadline {
            return Err(why);
        }
        time.wait(Duration::from_secs(1));
    }
}

/// The display on the hub whose place `job` is to take. `None` if it takes none, if that display has gone, or if
/// the hub couldn't be asked.
async fn old_display(s: &Session, job: &InstallJob) -> Option<DisplayView> {
    let id = job.replaces.as_ref()?;
    let displays = s.client.displays(&s.token).await.ok()?;
    displays.into_iter().find(|d| d.id == *id)
}

/// The name of a display that has checked in between these two looks at it. Both times are the hub's own.
fn in_use_since(before: &DisplayView, after: DisplayView) -> Option<String> {
    // Only later says so: a hub that lost power may have lost its last check-ins.
    (after.last_seen_at > before.last_seen_at).then_some(after.name)
}

/// What came of [`provision_installed`].
struct Provisioned {
    after: AfterFlash,
    /// The id of the setup code, if the hub gave one.
    grant: Option<String>,
    /// The display whose place wasn't taken after all, by name, as it is still in use.
    still_in_use: Option<String>,
}

/// The provisioning half of a first install, once the board has restarted and the port is free:
/// setup details from the hub, with the package's keys, sent over USB. `before` is what the hub said, before the
/// install, of the display whose place this one is to take.
fn provision_installed(
    rt: &tokio::runtime::Handle,
    s: &Session,
    ports: &dyn Ports,
    job: &InstallJob,
    before: Option<&DisplayView>,
) -> Provisioned {
    job.watch.begin(Moment::of(Instant::now()));
    // The one installed on has been in its loader or blank since, so one that checks in is another board.
    let still_in_use = before.and_then(|before| in_use_since(before, rt.block_on(old_display(s, job))?));
    let replaces = job.replaces.as_deref().filter(|_| still_in_use.is_none());
    let (after, grant) = match rt.block_on(s.client.new_enrolment(&s.token, &job.name, replaces)) {
        Ok(grant) => send_grant(ports, job, grant),
        Err(e) => (AfterFlash::Hub(e), None),
    };
    Provisioned {
        after,
        grant,
        still_in_use,
    }
}

/// Makes setup details of what the hub gave and sends them. Also gives the id of their setup code, if the hub gave
/// one.
fn send_grant(ports: &dyn Ports, job: &InstallJob, grant: EnrolmentGrant) -> (AfterFlash, Option<String>) {
    let code = grant.id.clone();
    let mut bundle =
        match hub_client::provisioning::bundle(&grant, job.hosts.clone(), job.hub_port, job.wifi.clone()) {
            Ok(b) => b,
            Err(e) => return (AfterFlash::Hub(hub_client::ClientError::Invalid(e)), code),
        };
    bundle.firmware = Some(job.firmware.clone());
    let problems = bundle.problems();
    if !problems.is_empty() {
        let e = hub_client::ClientError::Invalid(problems.join("; "));
        return (AfterFlash::Hub(e), code);
    }
    let after = match send_after_install(ports, &RealTime, job, &bundle, send_usb) {
        Ok(d) => AfterFlash::Sent(d),
        Err(error) => AfterFlash::Usb {
            error,
            bundle: Box::new(bundle),
        },
    };
    (after, code)
}

/// The refresh that follows a change. The change is already made, so a refresh that fails must not
/// turn its result into an error (a one-time secret would be thrown away, a form would stay open
/// and be pressed again). It comes back as `None`, and the model marks a refresh as due.
async fn refresh_after(s: &Session) -> Option<Refresh> {
    refresh(s).await.ok()
}

pub async fn execute(ctx: Arc<Ctx>, op: Op) -> Result<Outcome, Failure> {
    let c = Failure::Client;
    match op {
        Op::Pair { pairing, label } => {
            // Check the store first: a token the hub issued but this PC can't keep would be stranded.
            let store = ctx.store.clone();
            blocking(move || store.check()).await.map_err(Failure::Store)?;
            let client =
                HubClient::pinned(&pairing.host, pairing.port, vec![pairing.spki_sha256]).map_err(c)?;
            let resp = client.pair(&pairing.secret_text(), &label).await.map_err(c)?;
            // TLS already proved the key; this catches a hub reporting a different one.
            if resp.identity.spki_sha256 != hex(&pairing.spki_sha256) {
                return Err(c(hub_client::ClientError::IdentityMismatch));
            }
            let hub = SavedHub::new(
                &pairing.host,
                pairing.port,
                &pairing.spki_sha256,
                &label,
                SystemClock.now(),
            );
            let token = Zeroizing::new(resp.admin_token.clone());
            let (store, account, saved_token) = (ctx.store.clone(), hub.token_account(), token.clone());
            blocking(move || store.save(&account, &saved_token))
                .await
                .map_err(Failure::PairedNotKept)?;
            let (dir, saved) = (ctx.settings_dir.clone(), hub.clone());
            blocking(move || settings::save(&dir, Some(&saved)))
                .await
                .map_err(Failure::PairedNotKept)?;
            let session = Session {
                client,
                token: Arc::new(token),
            };
            *ctx.session.lock().unwrap() = Some(session.clone());
            Ok(Outcome::Paired {
                hub,
                refresh: refresh_after(&session).await,
            })
        }
        Op::Refresh { codes } => {
            let unread = ctx.clone();
            blocking(move || unread.read_again()).await?;
            let s = ctx.session()?;
            // Before the lists, so that a display said to have used one is on them.
            let used = used(&s, codes).await;
            let mut now = refresh(&s).await?;
            now.used = used;
            Ok(Outcome::Refreshed(Some(now)))
        }
        Op::AddPages { pages } => {
            let s = ctx.session()?;
            let total = pages.len();
            let mut failed = None;
            for (added, new) in pages.iter().enumerate() {
                if let Err(error) = add_page(&s, new).await {
                    // Nothing was added yet: an ordinary failure. Otherwise the pages already added
                    // stay, so say how far it got.
                    if added == 0 {
                        return Err(c(error));
                    }
                    failed = Some(AddFailure {
                        added,
                        total,
                        title: new.title.clone(),
                        error,
                    });
                    break;
                }
            }
            // The pages are on the hub now, so a refresh that fails must not fail the whole
            // operation: the form would stay open and Add would make them twice.
            Ok(Outcome::Added {
                refresh: refresh_after(&s).await,
                failed,
            })
        }
        Op::SaveEdit { id, change, content } => {
            let s = ctx.session()?;
            // New content alone changes nothing else about the page.
            if change != Default::default() {
                s.client
                    .change_page_with_samples(&s.token, &id, &change)
                    .await
                    .map_err(c)?;
            }
            // On its own, or for a hub that doesn't take both together.
            if let Some(content) = content {
                s.client
                    .set_page_content(&s.token, &id, &content)
                    .await
                    .map_err(c)?;
            }
            Ok(Outcome::Refreshed(refresh_after(&s).await))
        }
        Op::RemovePage { id } => {
            let s = ctx.session()?;
            s.client.remove_page(&s.token, &id).await.map_err(c)?;
            Ok(Outcome::Refreshed(refresh_after(&s).await))
        }
        Op::Reorder { ids } => {
            let s = ctx.session()?;
            s.client.reorder_pages(&s.token, ids).await.map_err(c)?;
            Ok(Outcome::Refreshed(refresh_after(&s).await))
        }
        Op::RevokeDisplay { id } => {
            let s = ctx.session()?;
            s.client.revoke_display(&s.token, &id).await.map_err(c)?;
            Ok(Outcome::Refreshed(refresh_after(&s).await))
        }
        Op::RemoveOld { id, since } => {
            let s = ctx.session()?;
            let now = refresh(&s).await?;
            match now.displays.iter().find(|d| d.id == id) {
                Some(d) if checked_in_since(d, since) => Ok(Outcome::StillInUse {
                    name: d.name.clone(),
                    refresh: now,
                }),
                _ => {
                    s.client.revoke_display(&s.token, &id).await.map_err(c)?;
                    Ok(Outcome::Refreshed(refresh_after(&s).await))
                }
            }
        }
        Op::SetDisplayPages { display, ids } => {
            let s = ctx.session()?;
            s.client
                .set_display_pages(&s.token, &display, ids)
                .await
                .map_err(c)?;
            Ok(Outcome::Refreshed(refresh_after(&s).await))
        }
        Op::NewEnrolment { name, replaces } => {
            let s = ctx.session()?;
            let grant = s
                .client
                .new_enrolment(&s.token, &name, replaces.as_deref())
                .await
                .map_err(c)?;
            Ok(Outcome::Enrolment {
                grant,
                refresh: refresh_after(&s).await,
            })
        }
        Op::ReplaceDesign {
            page,
            design,
            template,
            sample,
        } => {
            let s = ctx.session()?;
            let change = hub_core::api::PageChange {
                // Refused, all of it, if another computer has given the page another source.
                content: sample.map(sample_content),
                design: Some(design),
                template: Some(template),
                ..Default::default()
            };
            let page = s.client.change_page(&s.token, &page, &change).await.map_err(c)?;
            Ok(Outcome::DesignReplaced {
                page: Box::new(page),
                refresh: refresh_after(&s).await,
            })
        }
        Op::RenameDisplay { id, name } => {
            let s = ctx.session()?;
            s.client.rename_display(&s.token, &id, &name).await.map_err(c)?;
            Ok(Outcome::DisplayRenamed {
                refresh: refresh_after(&s).await,
            })
        }
        Op::NewHelper(new) => {
            let s = ctx.session()?;
            let invite = s.client.new_helper(&s.token, &new).await.map_err(c)?;
            Ok(Outcome::HelperInvite {
                invite,
                refresh: refresh_after(&s).await,
            })
        }
        Op::RevokeHelper { id } => {
            let s = ctx.session()?;
            s.client.revoke_helper(&s.token, &id).await.map_err(c)?;
            Ok(Outcome::Refreshed(refresh_after(&s).await))
        }
        Op::SaveGuide { dismissed } => {
            let dir = ctx.settings_dir.clone();
            blocking(move || settings::save_guide_dismissed(&dir, dismissed))
                .await
                .map_err(Failure::Settings)?;
            Ok(Outcome::GuideSaved)
        }
        Op::SaveOfficial { hub, package } => {
            let dir = ctx.settings_dir.clone();
            blocking(move || settings::save_official_copied(&dir, &hub, &package))
                .await
                .map_err(Failure::Settings)?;
            Ok(Outcome::OfficialSaved)
        }
        Op::SaveChipCode { hub, display, code } => {
            let dir = ctx.settings_dir.clone();
            blocking(move || settings::save_chip_code(&dir, &hub, &display, &code))
                .await
                .map_err(Failure::Settings)?;
            Ok(Outcome::ChipCodeSaved)
        }
        Op::SendUsb {
            port,
            listed,
            bundle,
            watch,
        } => {
            let ports = ctx.ports.clone();
            let ended = blocking(move || {
                send_on(
                    &*ports,
                    &RealTime,
                    &port,
                    listed.as_ref(),
                    &watch,
                    &bundle,
                    send_usb,
                )
            })
            .await;
            match ended {
                SendEnd::Taken(display) => Ok(Outcome::Sent(display)),
                SendEnd::Failed(e) => Err(Failure::Usb(e)),
                SendEnd::NotTried => Err(Failure::PortChanged),
            }
        }
        Op::SaveBundle { path, bundle } => {
            let out = path.clone();
            blocking(move || save_bundle(&path, &bundle))
                .await
                .map_err(Failure::File)?;
            Ok(Outcome::Saved(out))
        }
        Op::ReadTemplate { path } => {
            // The file's name only: its folder may say who the person is.
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let file = hub_templates::quoted(&name, 40);
            let result = blocking(move || templates_store::read_file(&path)).await;
            Ok(Outcome::TemplateRead {
                file,
                result: result.map(Box::new),
            })
        }
        Op::SaveTemplate { template } => {
            let dir = ctx.settings_dir.clone();
            blocking(move || templates_store::save(&dir, &template))
                .await
                .map_err(Failure::File)?;
            Ok(Outcome::TemplateSaved)
        }
        Op::RemoveTemplate { id } => {
            let (dir, gone) = (ctx.settings_dir.clone(), id.clone());
            blocking(move || templates_store::remove(&dir, &gone))
                .await
                .map_err(Failure::File)?;
            Ok(Outcome::TemplateRemoved { id })
        }
        Op::SaveExport { path, json } => {
            let out = path.clone();
            blocking(move || save_export(&path, &json))
                .await
                .map_err(Failure::File)?;
            Ok(Outcome::Exported(out))
        }
        Op::Forget => {
            let hub = settings::load(&ctx.settings_dir).ok().flatten();
            if let Some(h) = hub {
                let (store, account) = (ctx.store.clone(), h.token_account());
                blocking(move || store.delete(&account))
                    .await
                    .map_err(Failure::Store)?;
            }
            let dir = ctx.settings_dir.clone();
            blocking(move || settings::save(&dir, None))
                .await
                .map_err(Failure::Settings)?;
            *ctx.session.lock().unwrap() = None;
            *ctx.unread.lock().unwrap() = None;
            Ok(Outcome::Forgotten)
        }
        Op::UploadFirmware { path } => {
            let s = ctx.session()?;
            let bytes = blocking(move || read_package(&path)).await?;
            // Checked here first, so a damaged file is explained without a round trip.
            let bytes = blocking(move || check_package(bytes).map(|l| l.bytes)).await?;
            upload(&s, bytes).await
        }
        // Checked when the app started; the very bytes that passed are what goes to the hub.
        Op::UploadLoaded { loaded } => upload(&ctx.session()?, loaded.bytes).await,
        Op::RemoveFirmware { id } => {
            let s = ctx.session()?;
            s.client.delete_firmware(&s.token, &id).await.map_err(c)?;
            Ok(Outcome::Refreshed(refresh_after(&s).await))
        }
        Op::OfferFirmware { display, package } => {
            let s = ctx.session()?;
            s.client
                .offer_firmware(&s.token, &display, &package)
                .await
                .map_err(c)?;
            Ok(Outcome::Refreshed(refresh_after(&s).await))
        }
        Op::CancelOffer { display } => {
            let s = ctx.session()?;
            s.client
                .cancel_firmware_offer(&s.token, &display)
                .await
                .map_err(c)?;
            Ok(Outcome::Refreshed(refresh_after(&s).await))
        }
        Op::SetSignerLabel { key_id, label } => {
            let s = ctx.session()?;
            match label {
                Some(l) => s.client.set_signer_label(&s.token, &key_id, &l).await.map(|_| ()),
                None => s.client.remove_signer_label(&s.token, &key_id).await,
            }
            .map_err(c)?;
            Ok(Outcome::Refreshed(refresh_after(&s).await))
        }
        Op::NewPublisher { label } => {
            let s = ctx.session()?;
            let invite = s.client.new_publisher(&s.token, &label).await.map_err(c)?;
            Ok(Outcome::PublisherInvite {
                invite,
                refresh: refresh_after(&s).await,
            })
        }
        Op::RevokePublisher { id } => {
            let s = ctx.session()?;
            s.client.revoke_publisher(&s.token, &id).await.map_err(c)?;
            Ok(Outcome::Refreshed(refresh_after(&s).await))
        }
        Op::LoadPackage { from } => {
            let bytes = match from {
                PackageSource::File(path) => blocking(move || read_package(&path)).await?,
                PackageSource::Hub(id) => {
                    let s = ctx.session()?;
                    s.client.firmware_file(&s.token, &id).await.map_err(c)?
                }
            };
            let loaded = blocking(move || check_package(bytes)).await?;
            Ok(Outcome::PackageLoaded(Box::new(loaded)))
        }
        Op::Install(job) => {
            // Paired first, and the hub there now, not only when it last answered: nothing is erased for a PC
            // that can't then make setup details.
            let s = ctx.session()?;
            s.client.status(&s.token).await.map_err(c)?;
            let (boards, ports) = (ctx.boards.clone(), ctx.ports.clone());
            let rt = tokio::runtime::Handle::current();
            let session = s.clone();
            let (done, job) = blocking(move || {
                // As late as can be: if the board is that display after all, it may check in until it is put
                // into its loader, and would then be taken for another.
                let before = rt.block_on(old_display(&session, &job));
                let done = install_on(&boards, &*ports, &job, |chip_code| {
                    // A board known to be that display is no other, whenever it checked in.
                    let is = job.guard.as_ref().map(|g| g.which(chip_code.as_ref()));
                    let before = before.as_ref().filter(|_| is != Some(firmware::BoardIs::Same));
                    let done = provision_installed(&rt, &session, &*ports, &job, before);
                    (done, chip_code)
                });
                (done, job)
            })
            .await;
            let (done, chip_code) = done.map_err(Failure::Install)?;
            let Provisioned {
                after,
                grant,
                still_in_use,
            } = done;
            let chip_code = match &after {
                AfterFlash::Sent(display) => firmware::code_to_keep(chip_code, display),
                _ => chip_code,
            };
            // The owner's name for the maker's key, after any install the hub can be told about,
            // whether or not the setup details went: the hub keeps it by key id, so it is harmless
            // before a display trusts the key. A failure here doesn't undo the install: the model
            // says so, and the name can be set on the Firmware screen.
            let label = match &job.label {
                None => MakerName::Done,
                Some(_) if !after.hub_reachable() => MakerName::Unreachable,
                Some((key_id, label)) => match s.client.set_signer_label(&s.token, key_id, label).await {
                    Ok(_) => MakerName::Done,
                    Err(e) => MakerName::Failed(e),
                },
            };
            Ok(Outcome::Installed {
                after,
                refresh: refresh_after(&s).await,
                label,
                grant,
                still_in_use,
                chip_code,
            })
        }
    }
}

/// Installs firmware on the port of `job`, then runs `after` with the code of the board. Nothing is opened
/// if what is on that port isn't what was there when it was chosen.
fn install_on<T>(
    boards: &Boards,
    ports: &dyn Ports,
    job: &InstallJob,
    after: impl FnOnce(Option<ChipCode>) -> T,
) -> Result<T, InstallError> {
    let now = ports.list().into_iter().find(|p| p.name == job.port);
    if now != job.listed {
        return Err(InstallError::PortChanged);
    }
    let guard = job.guard.as_ref();
    firmware::install(
        boards(&job.port),
        &job.loaded,
        &job.plan,
        guard,
        &job.progress,
        after,
    )
}

fn list_ports() -> Vec<PortInfo> {
    let mut ports: Vec<PortInfo> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| {
            let usb = matches!(p.port_type, serialport::SerialPortType::UsbPort(_));
            let device = match &p.port_type {
                serialport::SerialPortType::UsbPort(u) => {
                    let serial = u.serial_number.as_deref().unwrap_or_default();
                    Some(format!("{:04x}:{:04x}:{serial}", u.vid, u.pid))
                }
                _ => None,
            };
            let description = match p.port_type {
                serialport::SerialPortType::UsbPort(u) => {
                    let what = [u.manufacturer, u.product]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" ");
                    if what.is_empty() {
                        format!("USB {:04x}:{:04x}", u.vid, u.pid)
                    } else {
                        format!("USB, {what}")
                    }
                }
                serialport::SerialPortType::PciPort => "Built-in serial port".into(),
                serialport::SerialPortType::BluetoothPort => "Bluetooth".into(),
                serialport::SerialPortType::Unknown => "Serial port".into(),
            };
            PortInfo {
                name: p.port_name,
                description,
                usb,
                device,
            }
        })
        .collect();
    drop_mac_dial_in_twins(&mut ports);
    // USB ports first: that's where a display is.
    ports.sort_by_key(|p| (!p.usb, p.name.clone()));
    ports
}

/// A Mac lists every serial port twice, as `/dev/cu.NAME` (the one to use) and `/dev/tty.NAME`
/// (which waits for a signal that a USB display never gives). Keeps only the `cu` one.
fn drop_mac_dial_in_twins(ports: &mut Vec<PortInfo>) {
    let names: Vec<String> = ports.iter().map(|p| p.name.clone()).collect();
    ports.retain(|p| match p.name.strip_prefix("/dev/tty.") {
        Some(rest) => !names.contains(&format!("/dev/cu.{rest}")),
        None => true,
    });
}

/// Opens a display's port. Closing it again is dropping it.
fn open_port(port: &str) -> Result<Box<dyn serialport::SerialPort>, UsbError> {
    let mut p = serialport::new(port, hub_protocol::usb::BAUD_RATE)
        .timeout(Duration::from_millis(100))
        // Many USB serial devices only send while DTR is set. RTS stays low, because on ESP32
        // boards RTS can hold the chip in reset.
        .dtr_on_open(true)
        .open()
        .map_err(|e| crate::flasher::port_error(port, &e, crate::flasher::still_listed(port)))?;
    let _ = p.write_request_to_send(false);
    Ok(p)
}

fn send_usb(port: &str, bundle: &Bundle) -> Result<UsbDisplay, UsbError> {
    hub_client::usb::provision(&mut open_port(port)?, bundle)
}

/// Writes an exported template where the person chose. It is made to be shared, so it is an ordinary
/// file.
fn save_export(path: &Path, json: &str) -> Result<(), String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // A new file, so that nothing of the person's beside the target is written over.
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    settings::write_then_rename(&opts, &tmp, path, json.as_bytes())
        .map_err(|e| format!("couldn't write {}: {e}", path.display()))
}

fn save_bundle(path: &Path, bundle: &Bundle) -> Result<(), String> {
    use std::io::Write;
    let fail = |e: std::io::Error| format!("couldn't write {}: {e}", path.display());
    // Always a new owner-only file, renamed over the target: writing into an existing file would
    // keep whatever permissions it had, and this one holds a secret and perhaps a Wi-Fi password.
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp).map_err(fail)?;
    let written = f
        .write_all(&serde_json::to_vec_pretty(bundle).expect("serialises"))
        .and_then(|_| f.sync_all())
        .and_then(|_| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map_err(fail)
}

#[cfg(all(test, unix))]
mod save_tests {
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn saving_over_a_readable_file_leaves_an_owner_only_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("setup.json");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let bundle: hub_protocol::provisioning::Bundle = serde_json::from_str(include_str!(
            "../../../protocol/v1/examples/device/provisioning-bundle.json"
        ))
        .unwrap();
        super::save_bundle(&path, &bundle).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("display-hub.provisioning"));
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no temporary file left"
        );
    }
}

#[cfg(test)]
mod tests {
    //! The manager's whole path against a real hub over pinned HTTPS: pairing through the model,
    //! page changes, and a simulated display picking them up on its next poll.

    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Instant;

    use display_simulator::render::{count_pages, screen};
    use display_simulator::{paired, Device, NoJitter};
    use hub_core::FakeClock;
    use hub_protocol::pairing::PairingString;

    use super::*;
    use crate::firmware::tests::FakeBoard;
    use crate::forms::{ContentEdit, Input, Shape};
    use crate::guidance::Next;
    use crate::model::{EnrolStage, Model, Outcome, Replaced};
    use crate::shown::Shown;
    use os_secrets::MemoryStore;

    #[test]
    fn a_mac_port_is_listed_once() {
        let port = |name: &str| PortInfo {
            name: name.into(),
            description: "USB".into(),
            usb: true,
            device: None,
        };
        let mut ports = vec![
            port("/dev/cu.usbmodem1101"),
            port("/dev/tty.usbmodem1101"),
            port("/dev/tty.lonely"),
            port("/dev/ttyACM0"),
        ];
        drop_mac_dial_in_twins(&mut ports);
        let names: Vec<_> = ports.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["/dev/cu.usbmodem1101", "/dev/tty.lonely", "/dev/ttyACM0"]);
    }

    /// One end of a cable, in memory.
    struct Cable {
        from: std::sync::mpsc::Receiver<Vec<u8>>,
        to: std::sync::mpsc::Sender<Vec<u8>>,
    }

    impl std::io::Read for Cable {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            use std::sync::mpsc::RecvTimeoutError::*;
            match self.from.recv_timeout(Duration::from_millis(50)) {
                Ok(bytes) => {
                    buf[..bytes.len()].copy_from_slice(&bytes);
                    Ok(bytes.len())
                }
                Err(Timeout) => Err(std::io::ErrorKind::TimedOut.into()),
                Err(Disconnected) => Ok(0),
            }
        }
    }

    impl std::io::Write for Cable {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let part = &bytes[..bytes.len().min(512)];
            let _ = self.to.send(part.to_vec());
            Ok(part.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Made-up ports: the simulated display is on COM5, and another program has COM6.
    struct Plugged(PathBuf);

    impl Ports for Plugged {
        fn list(&self) -> Vec<PortInfo> {
            ["COM5", "COM6"]
                .map(|name| PortInfo {
                    name: name.into(),
                    description: String::new(),
                    usb: true,
                    device: None,
                })
                .into()
        }

        fn hello(&self, port: &str) -> Result<UsbDisplay, UsbError> {
            if port != "COM5" {
                return Err(UsbError::Port("access denied".into()));
            }
            let ((to_display, from_app), (to_app, from_display)) =
                (std::sync::mpsc::channel(), std::sync::mpsc::channel());
            let state = self.0.clone();
            std::thread::spawn(move || {
                let mut end = Cable {
                    from: from_app,
                    to: to_app,
                };
                let _ = display_simulator::usb::answer(&mut end, &state);
            });
            hub_client::usb::hello(&mut Cable {
                from: from_display,
                to: to_display,
            })
        }
    }

    /// COM5, with this device on it.
    struct Swapped(Option<&'static str>);

    impl Ports for Swapped {
        fn list(&self) -> Vec<PortInfo> {
            let on = |device: &str| PortInfo {
                name: "COM5".into(),
                description: String::new(),
                usb: true,
                device: Some(device.into()),
            };
            self.0.map(on).into_iter().collect()
        }

        fn hello(&self, _: &str) -> Result<UsbDisplay, UsbError> {
            Err(UsbError::NoAnswer)
        }
    }

    #[test]
    fn nothing_is_erased_on_a_port_that_has_changed_since_it_was_confirmed() {
        let (mut m, now) = crate::model::tests::connected(vec![]);
        m.open_enrol();
        m.port_news(PortNews::List(Swapped(Some("board")).list()), now);
        m.choose_port("COM5");
        let said = Err(UsbError::NoAnswer);
        assert!(matches!(m.port_work(now), Some(PortOp::Probe(_))));
        m.port_news(
            PortNews::Probe {
                port: "COM5".into(),
                said,
            },
            now,
        );
        m.find_install();
        let loaded = crate::firmware::tests::usb_package("esp32s3", false).0;
        m.finish(Ok(Outcome::PackageLoaded(Box::new(loaded))), now);
        m.enrol.ssid.set("Home");
        m.submit_details();
        let Some(Op::Install(job)) = m.confirm_yes() else {
            panic!("an install")
        };
        // The last moment before it is erased.
        for on in [None, Some("printer")] {
            let boards: Boards = Arc::new(|_: &str| panic!("the port is opened"));
            let after = install_on(&boards, &Swapped(on), &job, |_| ());
            assert_eq!(after, Err(InstallError::PortChanged));
        }
        m.finish(Err(Failure::Install(InstallError::PortChanged)), now);
        assert_eq!(m.enrol.stage, crate::model::EnrolStage::Find);
        let n = m.notice.as_ref().unwrap();
        assert!(
            n.title.contains("COM5") && n.detail.contains("type your Wi-Fi details again"),
            "{n:?}"
        );
        // The same as it was: it goes on to the board.
        let opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = opened.clone();
        let boards: Boards = Arc::new(move |_: &str| {
            seen.store(true, std::sync::atomic::Ordering::Relaxed);
            Box::new(NoBoard)
        });
        assert!(install_on(&boards, &Swapped(Some("board")), &job, |_| ()).is_err());
        assert!(opened.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_is_erased_if_the_hub_has_gone_since_it_last_answered() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hubd::open_hub(
            hubd::config::Config {
                data_dir: dir.path().join("hub"),
                ..Default::default()
            },
            Arc::new(FakeClock::parse("2026-11-10T20:00:00Z")),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let pairing = PairingString {
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            spki_sha256: hub.identity.spki_sha256,
            secret: hub.new_admin_pairing("test").unwrap(),
        };
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(hubd::serve_https(hub.clone(), listener, async {
            let _ = rx.await;
        }));
        let opened = Arc::new(AtomicUsize::new(0));
        let seen = opened.clone();
        let ctx = Ctx::with_boards(
            Arc::new(MemoryStore::default()),
            dir.path().join("pc"),
            Arc::new(move |_: &str| {
                seen.fetch_add(1, Ordering::Relaxed);
                Box::new(NoBoard)
            }),
            Arc::new(Swapped(Some("board"))),
        );
        let mut m = Model::new(None, "Desk PC");
        m.pairing.set(&pairing.encode());
        let op = m.submit_pairing();
        run(&mut m, &ctx, op).await;
        m.open_install();
        let loaded = crate::firmware::tests::usb_package("esp32s3", false).0;
        m.finish(Ok(Outcome::PackageLoaded(Box::new(loaded))), Instant::now());
        let ask = |m: &mut Model| {
            m.enrol.ports = Swapped(Some("board")).list();
            m.enrol.ssid.set("Home");
            m.enrol.password.set("correct horse");
            m.ask_install("COM5");
            m.confirm_yes()
        };
        // While it answers, the install goes on to the board.
        let op = ask(&mut m);
        run(&mut m, &ctx, op).await;
        assert_eq!(opened.swap(0, Ordering::Relaxed), 1, "{:?}", m.notice);
        assert!(m.enrol.password.text.is_empty());

        let op = ask(&mut m);
        let _ = tx.send(());
        server.await.unwrap().unwrap();
        run(&mut m, &ctx, op).await;
        assert_eq!(opened.load(Ordering::Relaxed), 0, "the port is never opened");
        let n = m.notice.as_ref().unwrap();
        assert!(
            n.title == "Can't reach the hub" && n.detail.contains("Nothing was erased"),
            "{n:?}"
        );
        assert_eq!(m.online, Some(false));
        assert_eq!(m.enrol.stage, crate::model::EnrolStage::Form);
        assert_eq!(m.enrol.password.text, "correct horse", "as the notice says");
    }

    /// A board that does something while it is being erased.
    struct Meanwhile {
        board: FakeBoard,
        does: Box<dyn Fn() + Send>,
    }

    impl Board for Meanwhile {
        fn connect(&mut self) -> Result<firmware::BoardInfo, firmware::BoardError> {
            self.board.connect()
        }
        fn erase_all(&mut self) -> Result<(), firmware::BoardError> {
            (self.does)();
            self.board.erase_all()
        }
        fn write(
            &mut self,
            offset: u32,
            bytes: &[u8],
            progress: &mut dyn FnMut(u64),
        ) -> Result<(), firmware::BoardError> {
            self.board.write(offset, bytes, progress)
        }
        fn restart(self: Box<Self>) -> Result<(), firmware::BoardError> {
            Box::new(self.board).restart()
        }
    }

    /// COM5 with the board on it, until it has restarted and been seen once more. Then it is something else, so
    /// that nothing is ever sent, and no real port is opened.
    struct ThenGone {
        log: Arc<Mutex<Vec<String>>>,
        looks: AtomicUsize,
    }

    impl Ports for ThenGone {
        fn list(&self) -> Vec<PortInfo> {
            let restarted = self.log.lock().unwrap().contains(&"restart".to_string());
            let gone = restarted && self.looks.fetch_add(1, Ordering::Relaxed) > 0;
            Swapped(Some(if gone { "printer" } else { "board" })).list()
        }
        fn hello(&self, _: &str) -> Result<UsbDisplay, UsbError> {
            Err(UsbError::NoAnswer)
        }
    }

    /// Whether any file in this folder, or in one inside it, holds this text.
    fn holds(dir: &Path, text: &str) -> bool {
        std::fs::read_dir(dir).unwrap().any(|e| {
            let path = e.unwrap().path();
            if path.is_dir() {
                return holds(&path, text);
            }
            let bytes = std::fs::read(&path).unwrap_or_default();
            bytes.windows(text.len()).any(|w| w == text.as_bytes())
        })
    }

    /// What Desk, whose place is to be taken, does while a board is being installed on.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Desk {
        /// It checks in while another board is being installed on.
        ChecksIn,
        /// So it does here, but its board is remembered and is the one on the port: it did so just before.
        IsTheBoard,
        Quiet,
        /// Another computer removes it meanwhile.
        Removed,
        /// The hub stops answering meanwhile.
        HubAway,
        /// Its board is remembered, and isn't the one on the port.
        AnotherBoard,
    }

    /// Reinstalls Desk against a hub of its own, and checks what came of it.
    async fn reinstall_while(case: Desk) {
        let code = |last: u8| ChipCode::of_mac(&[2, 0, 0, 0, 0, last]);
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::parse("2026-11-10T20:00:00Z");
        let hub = hubd::open_hub(
            hubd::config::Config {
                data_dir: dir.path().join("hub"),
                ..Default::default()
            },
            Arc::new(clock.clone()),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let pairing = PairingString {
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            spki_sha256: hub.identity.spki_sha256,
            secret: hub.new_admin_pairing("test").unwrap(),
        };
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(hubd::serve_https(hub.clone(), listener, async {
            let _ = rx.await;
        }));
        let stop = Arc::new(Mutex::new(Some((tx, server))));

        let (mut fake, log) = FakeBoard::new("esp32s3", 16 << 20);
        fake.info.as_mut().unwrap().chip_code = Some(code(1));
        let board: Arc<Mutex<Option<Box<dyn Board>>>> = Arc::default();
        let on_port = board.clone();
        let ctx = Ctx::with_boards(
            Arc::new(MemoryStore::default()),
            dir.path().join("pc"),
            Arc::new(move |_: &str| on_port.lock().unwrap().take().expect("opened once")),
            Arc::new(ThenGone {
                log: log.clone(),
                looks: AtomicUsize::new(0),
            }),
        );
        let mut m = Model::new(None, "Study");
        m.pairing.set(&pairing.encode());
        let op = m.submit_pairing();
        run(&mut m, &ctx, op).await;
        m.open_enrol();
        m.enrol.ssid.set("Home");
        let op = m.create_setup();
        run(&mut m, &ctx, op).await;
        let mut bundle = m.enrol.bundle.clone().expect("a bundle");
        bundle.hub.hosts.retain(|h| h == "127.0.0.1");
        let desk = paired::enrol(&bundle, &dir.path().join("desk")).await.unwrap();
        paired::snapshot(&desk).await.unwrap();
        let old = desk.device_id.clone();
        let op = m.refresh();
        run(&mut m, &ctx, op).await;
        m.close_enrol();

        m.open_install();
        let loaded = crate::firmware::tests::usb_package("esp32s3", false).0;
        m.finish(Ok(Outcome::PackageLoaded(Box::new(loaded))), Instant::now());
        m.enrol.ports = Swapped(Some("board")).list();
        m.enrol.ssid.set("Home");
        m.ask_install("COM5");
        let Some(Op::Install(mut job)) = m.confirm_yes() else {
            panic!("an install")
        };
        job.replaces = Some(old.clone());
        job.hosts = vec!["127.0.0.1".into()];
        let codes = match case {
            Desk::AnotherBoard => [(old.clone(), code(2))].into(),
            Desk::IsTheBoard => [(old.clone(), code(1))].into(),
            _ => std::collections::BTreeMap::new(),
        };
        let guard = firmware::BoardGuard::new(&old, "Desk", m.displays(), Some(&codes), |_| false);
        job.guard = Some(guard);
        let op = Op::Install(job);
        for c in [code(1), code(2)] {
            assert!(!format!("{op:?}").contains(c.as_str()));
        }

        // It last checked in a while before the install, by the hub's clock.
        clock.advance(60);
        let rt = tokio::runtime::Handle::current();
        let (session, id, stop_hub) = (ctx.session().unwrap(), old.clone(), stop.clone());
        let does = Box::new(move || match case {
            Desk::ChecksIn | Desk::IsTheBoard => {
                rt.block_on(paired::snapshot(&desk)).unwrap();
                // An install takes a while from here.
                clock.advance(60);
            }
            Desk::Removed => {
                let removed = session.client.revoke_display(&session.token, &id);
                rt.block_on(removed).unwrap();
            }
            Desk::HubAway => {
                let (tx, server) = stop_hub.lock().unwrap().take().unwrap();
                let _ = tx.send(());
                rt.block_on(server).unwrap().unwrap();
            }
            Desk::Quiet | Desk::AnotherBoard => {}
        });
        *board.lock().unwrap() = Some(Box::new(Meanwhile { board: fake, does }));

        let ended = execute(ctx.clone(), op).await;
        let log = log.lock().unwrap().clone();
        if case == Desk::AnotherBoard {
            assert!(
                matches!(&ended, Err(Failure::Install(InstallError::WrongBoard { wanted, is: None })) if wanted == "Desk"),
                "{ended:?}"
            );
            assert_eq!(log, ["connect", "restart", "port closed"]);
        } else {
            assert!(!format!("{ended:?}").contains(code(1).as_str()));
            let Ok(Outcome::Installed {
                after,
                still_in_use,
                chip_code,
                ..
            }) = ended
            else {
                panic!("{case:?}: {ended:?}")
            };
            assert_eq!(chip_code, Some(code(1)));
            let in_use = (case == Desk::ChecksIn).then_some("Desk");
            assert_eq!(still_in_use.as_deref(), in_use, "{case:?}");
            match after {
                AfterFlash::Hub(e) => assert!(case == Desk::HubAway && e.is_connection(), "{e:?}"),
                AfterFlash::Usb { error: None, bundle } => {
                    // The display joins with them: beside Desk if that is in use, or else in its place.
                    paired::enrol(&bundle, &dir.path().join("new")).await.unwrap();
                    let s = ctx.session().unwrap();
                    let now = s.client.displays(&s.token).await.unwrap();
                    assert_eq!(
                        now.iter().any(|d| d.id == old),
                        case == Desk::ChecksIn,
                        "{case:?}"
                    );
                    assert_eq!(now.len(), if case == Desk::ChecksIn { 2 } else { 1 }, "{case:?}");
                }
                other => panic!("{case:?}: {other:?}"),
            }
        }
        let running = stop.lock().unwrap().take();
        if let Some((tx, server)) = running {
            let _ = tx.send(());
            server.await.unwrap().unwrap();
        }
        // The hub never hears of a code.
        assert!(holds(&dir.path().join("hub"), "Desk"), "it is there to be found");
        for c in [code(1), code(2)] {
            assert!(!holds(&dir.path().join("hub"), c.as_str()), "{case:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_reinstall_takes_a_place_only_from_a_display_that_has_gone_quiet() {
        tokio::join!(
            reinstall_while(Desk::ChecksIn),
            reinstall_while(Desk::IsTheBoard),
            reinstall_while(Desk::Quiet),
            reinstall_while(Desk::Removed),
            reinstall_while(Desk::HubAway),
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_reinstall_of_another_board_never_reaches_the_hub_or_the_erase() {
        reinstall_while(Desk::AnotherBoard).await;
    }

    /// The check that an install started now on COM5 would make.
    fn guard_now(m: &mut Model) -> firmware::BoardGuard {
        m.enrol.stage = EnrolStage::Choose;
        let loaded = crate::firmware::tests::usb_package("esp32s3", false).0;
        m.finish(Ok(Outcome::PackageLoaded(Box::new(loaded))), Instant::now());
        m.enrol.ports = Swapped(Some("board")).list();
        m.enrol.port = Some("COM5".into());
        m.enrol.ssid.set("Home");
        m.enrol.password.set("made up words");
        m.ask_install("COM5");
        let Some(Op::Install(job)) = m.confirm_yes() else {
            panic!("an install: {:?}", m.notice)
        };
        job.guard.expect("an install from a card is always checked")
    }

    #[test]
    fn a_reinstall_is_checked_though_its_card_goes_and_never_stops_at_what_it_made_itself() {
        use crate::firmware::BoardIs;
        let code = |last: u8| ChipCode::of_mac(&[2, 0, 0, 0, 0, last]);
        // These displays on the hub: by id, name and how long after the start they joined.
        let on_hub = |m: &mut Model, displays: &[(&str, &str, i64)]| {
            let mut r = m.last.clone().unwrap();
            let start = r.status.now;
            let view = |(id, name, joined): &(&str, &str, i64)| {
                let at = start.plus_seconds(*joined);
                serde_json::from_value(serde_json::json!({
                    "id": id, "name": name, "enrolled_at": at, "last_seen_at": at,
                }))
                .unwrap()
            };
            r.displays = displays.iter().map(view).collect();
            m.finish(Ok(Outcome::Refreshed(Some(r))), Instant::now());
        };
        let remember = |m: Model, codes: &[(&str, u8)]| {
            let hub = m.hub.as_ref().unwrap().spki_sha256.clone();
            let codes = codes.iter().map(|(id, c)| (id.to_string(), code(*c))).collect();
            m.with_chip_codes([(hub, codes)].into())
        };
        let (desk, kitchen) = (("d", "Desk", -9000), ("k", "Kitchen", -9000));
        let start = || {
            let (mut m, _) = crate::model::tests::connected(vec![]);
            on_hub(&mut m, &[desk, kitchen]);
            let mut m = remember(m, &[("d", 1), ("k", 2)]);
            m.open_reinstall("d");
            m
        };
        let is_kitchen = |guard: &firmware::BoardGuard| {
            let stop = guard.stops(Some(&code(2)));
            matches!(stop, Some(InstallError::WrongBoard { wanted, is: Some(is) })
                if wanted == "Desk" && is.id == "k" && is.name == "Kitchen")
        };

        // Another computer removes Desk while its reinstall is open.
        let mut m = start();
        on_hub(&mut m, &[kitchen]);
        let guard = guard_now(&mut m);
        assert!(is_kitchen(&guard), "{guard:?}");
        assert_eq!(guard.which(Some(&code(1))), BoardIs::Unknown);

        // Installed, and set up again as nothing was seen of it. By then it has joined after all, its board
        // remembered, in Desk's place or beside it.
        for hub_has in [
            vec![kitchen, ("n", "Desk", 600)],
            vec![desk, kitchen, ("n", "Desk", 600)],
        ] {
            let mut m = start();
            assert_eq!(guard_now(&mut m).which(Some(&code(1))), BoardIs::Same);
            let took = UsbDisplay {
                device: hub_protocol::device::DeviceInfo {
                    device_type: "desk".into(),
                    firmware_version: "1.0.0".into(),
                    hardware_revision: "simulated".into(),
                    protocol_version: 1,
                    firmware: None,
                },
                provisioned: false,
                chip_code: None,
            };
            let done = Outcome::Installed {
                after: AfterFlash::Sent(took),
                refresh: None,
                label: MakerName::Done,
                grant: Some("grant".into()),
                still_in_use: None,
                chip_code: Some(code(1)),
            };
            m.finish(Ok(done), Instant::now());
            m.set_up_again();
            on_hub(&mut m, &hub_has);
            let mut m = remember(m, &[("k", 2), ("n", 1)]);
            let guard = guard_now(&mut m);
            assert_eq!(guard.stops(Some(&code(1))), None, "the right board: {guard:?}");
            assert!(is_kitchen(&guard), "{guard:?}");
        }

        // Add a display is never checked.
        let mut m = start();
        m.open_enrol();
        m.ask_install("COM5");
        assert!(!matches!(m.confirm_yes(), Some(Op::Install(job)) if job.guard.is_some()));
    }

    #[test]
    fn only_the_hubs_own_times_say_that_a_display_is_in_use() {
        let seen = |at: Option<&str>| -> DisplayView {
            serde_json::from_value(serde_json::json!({
                "id": "d", "name": "Desk", "enrolled_at": "2020-01-01T00:00:00Z", "last_seen_at": at,
            }))
            .unwrap()
        };
        // Far from this computer's clock, as a hub that has lost its own may be.
        let (first, later) = (Some("2020-01-01T00:00:10Z"), Some("2020-01-01T00:00:11Z"));
        let in_use = |before, after| in_use_since(&seen(before), seen(after));
        assert_eq!(in_use(first, later).as_deref(), Some("Desk"));
        assert_eq!(in_use(None, first).as_deref(), Some("Desk"));
        assert_eq!(in_use(first, first), None);
        // The hub lost power, and its last check-ins with it.
        assert_eq!(in_use(later, first), None);
        assert_eq!(in_use(first, None), None);
        assert_eq!(in_use(None, None), None);
    }

    #[test]
    fn a_code_isnt_shown_by_what_carries_it() {
        let code = ChipCode::of_mac(&[2, 0, 0, 0, 0, 1]);
        let display = UsbDisplay {
            device: hub_protocol::device::DeviceInfo {
                device_type: "desk".into(),
                firmware_version: "1.0.0".into(),
                hardware_revision: "x".into(),
                protocol_version: 1,
                firmware: None,
            },
            provisioned: true,
            chip_code: Some(code.clone()),
        };
        let save = Op::SaveChipCode {
            hub: "h".into(),
            display: "d".into(),
            code: code.clone(),
        };
        let probe = PortNews::Probe {
            port: "COM5".into(),
            said: Ok(display.clone()),
        };
        for said in [
            format!("{save:?}"),
            format!("{probe:?}"),
            format!("{:?}", Outcome::Sent(display)),
        ] {
            assert!(
                said.contains("ChipCode(..)") && !said.contains(code.as_str()),
                "{said}"
            );
        }
    }

    #[tokio::test]
    async fn a_saved_code_is_there_when_the_app_starts_again() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::new(Arc::new(MemoryStore::default()), dir.path().into());
        let code = ChipCode::of_mac(&[2, 0, 0, 0, 0, 1]);
        let op = Op::SaveChipCode {
            hub: "h".into(),
            display: "d".into(),
            code: code.clone(),
        };
        assert!(matches!(execute(ctx, op).await, Ok(Outcome::ChipCodeSaved)));
        assert_eq!(settings::load_chip_codes(dir.path())["h"]["d"], code);
    }

    #[tokio::test]
    async fn nothing_is_sent_to_a_port_that_has_changed_since_it_was_chosen() {
        // A name no computer has, so that nothing could be opened if this were wrong.
        const PORT: &str = "no-such-port";
        struct On(Mutex<Option<&'static str>>);
        impl Ports for On {
            fn list(&self) -> Vec<PortInfo> {
                let on = |device: &str| PortInfo {
                    name: PORT.into(),
                    description: String::new(),
                    usb: true,
                    device: Some(device.into()),
                };
                self.0.lock().unwrap().map(on).into_iter().collect()
            }
            fn hello(&self, _: &str) -> Result<UsbDisplay, UsbError> {
                Err(UsbError::NoAnswer)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let ports = Arc::new(On(Mutex::new(Some("board"))));
        let ctx = Ctx::with_boards(
            Arc::new(MemoryStore::default()),
            dir.path().join("pc"),
            Arc::new(|_: &str| panic!("nothing is installed")),
            ports.clone(),
        );
        for (on, opened) in [(None, false), (Some("printer"), false), (Some("board"), true)] {
            let (mut m, now) = crate::model::tests::connected(vec![]);
            m.open_enrol();
            *ports.0.lock().unwrap() = Some("board");
            m.port_news(PortNews::List(ports.list()), now);
            m.enrol.bundle = Some(
                serde_json::from_str(include_str!(
                    "../../../protocol/v1/examples/device/provisioning-bundle.json"
                ))
                .unwrap(),
            );
            m.enrol.stage = crate::model::EnrolStage::Ready;
            m.choose_port(PORT);
            let op = m.send_chosen().expect("a send");
            *ports.0.lock().unwrap() = on;
            let ended = execute(ctx.clone(), op).await;
            assert_eq!(matches!(ended, Err(Failure::Usb(_))), opened, "{on:?}: {ended:?}");
            m.finish(ended, now);
            if !opened {
                assert!(m.notice.as_ref().unwrap().title.contains("unplugged or changed"));
                assert!(m.enrol.port.is_none() && m.enrol.bundle.is_some());
            }
        }
    }

    #[test]
    fn after_an_install_the_details_stop_at_another_display() {
        /// COM5, with one of these on it at each look, the last from then on.
        struct Then(Mutex<Vec<Option<&'static str>>>);
        impl Ports for Then {
            fn list(&self) -> Vec<PortInfo> {
                let mut on = self.0.lock().unwrap();
                let now = if on.len() > 1 { on.remove(0) } else { on[0] };
                Swapped(now).list()
            }
            fn hello(&self, _: &str) -> Result<UsbDisplay, UsbError> {
                Err(UsbError::NoAnswer)
            }
        }
        /// Time that passes only when it is waited for.
        struct Waited(std::cell::Cell<Instant>);
        impl Time for Waited {
            fn now(&self) -> Instant {
                self.0.get()
            }
            fn wait(&self, for_: Duration) {
                self.0.set(self.now() + for_);
            }
        }
        let display = || UsbDisplay {
            device: hub_protocol::device::DeviceInfo {
                device_type: "desk".into(),
                firmware_version: "1.0.0".into(),
                hardware_revision: "x".into(),
                protocol_version: 1,
                firmware: None,
            },
            provisioned: false,
            chip_code: None,
        };
        let loaded = crate::firmware::tests::usb_package("esp32s3", false).0;
        let (mut m, _) = crate::model::tests::connected(vec![]);
        m.open_install();
        m.finish(
            Ok(Outcome::PackageLoaded(Box::new(loaded.clone()))),
            Instant::now(),
        );
        m.enrol.ports = Swapped(Some("loader")).list();
        m.enrol.ssid.set("Home");
        m.ask_install("COM5");
        let Some(Op::Install(mut job)) = m.confirm_yes() else {
            panic!("an install")
        };
        let mut bundle: Bundle = serde_json::from_str(include_str!(
            "../../../protocol/v1/examples/device/provisioning-bundle.json"
        ))
        .unwrap();
        bundle.firmware = Some(crate::firmware::bundle_firmware(&loaded.checked));
        // What is there at each look, and which try the display answers: how many tries, and whether it was sent.
        let mut run = |on: &[Option<&'static str>], answers: usize| {
            job.watch = Watch::on("COM5");
            let time = Waited(std::cell::Cell::new(Instant::now()));
            job.watch.begin(Moment::of(time.now()));
            let mut tries = 0;
            let ports = Then(Mutex::new(on.to_vec()));
            let ended = send_after_install(&ports, &time, &job, &bundle, |_, _| {
                tries += 1;
                if tries == answers {
                    Ok(display())
                } else {
                    Err(UsbError::NoAnswer)
                }
            });
            (tries, ended)
        };
        // It comes back listed otherwise, and answers the second time.
        let (tries, ended) = run(&[None, Some("board")], 2);
        assert!(tries == 2 && ended.is_ok(), "{ended:?}");
        // Swapped after the first try, which may have arrived.
        let (tries, ended) = run(&[Some("board"), Some("board"), Some("printer")], 2);
        assert!(
            tries == 1 && matches!(ended, Err(Some(UsbError::NoAnswer))),
            "{ended:?}"
        );
        // Swapped before anything was sent.
        let (tries, ended) = run(&[Some("board"), Some("printer")], 1);
        assert!(tries == 0 && matches!(ended, Err(None)), "{ended:?}");
        // It never answers: given up after 40 seconds.
        let (tries, ended) = run(&[Some("board")], 0);
        assert!(
            (38..=41).contains(&tries) && matches!(ended, Err(Some(UsbError::NoAnswer))),
            "{tries}: {ended:?}"
        );
    }

    struct NoBoard;

    impl Board for NoBoard {
        fn connect(&mut self) -> Result<firmware::BoardInfo, firmware::BoardError> {
            Err(firmware::BoardError::NoBoard("made up".into()))
        }
        fn erase_all(&mut self) -> Result<(), firmware::BoardError> {
            unreachable!()
        }
        fn write(&mut self, _: u32, _: &[u8], _: &mut dyn FnMut(u64)) -> Result<(), firmware::BoardError> {
            unreachable!()
        }
        fn restart(self: Box<Self>) -> Result<(), firmware::BoardError> {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn the_wizard_finds_a_display_by_asking_its_port() {
        use crate::model::{FindNext, PortState};
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::with_boards(
            Arc::new(MemoryStore::default()),
            dir.path().join("pc"),
            Arc::new(|_: &str| panic!("nothing is installed")),
            Arc::new(Plugged(dir.path().join("display"))),
        );
        let (mut m, now) = crate::model::tests::connected(vec![]);
        m.open_enrol();
        while let Some(op) = m.port_work(now) {
            let news = look(ctx.clone(), op).await;
            m.port_news(news, now);
        }
        let states: Vec<PortState> = m.port_rows().into_iter().map(|r| r.state).collect();
        assert!(
            matches!(&states[0], PortState::New(d) if d.device_type == "llm-usage-display"),
            "{states:?}"
        );
        assert_eq!(states[1], PortState::Failed("access denied".into()));
        assert_eq!(m.enrol.port.as_deref(), Some("COM5"));
        assert_eq!(m.find_next(), FindNext::Details);
    }

    async fn run(model: &mut Model, ctx: &Arc<Ctx>, op: Option<Op>) {
        let op = op.expect("an operation");
        let result = execute(ctx.clone(), op).await;
        model.finish(result, Instant::now());
    }

    /// Adds pages from a built-in template the way the Pages screen does: pick it, fill in the form.
    async fn add_from(model: &mut Model, ctx: &Arc<Ctx>, template: &str, answers: &[(&str, &str)]) {
        let i = model.add.templates.iter().position(|t| t.id == template).unwrap();
        model.pick_template(i);
        let form = model.add.form.as_mut().unwrap();
        for (key, value) in answers {
            let i = form.template.settings.iter().position(|s| s.key == *key).unwrap();
            match form.inputs[i] {
                Input::Choice(_) => form.pick(i, value),
                _ => form.text_mut(i).unwrap().set(value),
            }
        }
        let op = model.submit_add();
        run(model, ctx, op).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_imported_file_is_kept_and_adds_its_page_to_the_hub() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hubd::open_hub(
            hubd::config::Config {
                data_dir: dir.path().join("hub"),
                ..Default::default()
            },
            Arc::new(FakeClock::parse("2026-11-10T20:00:00Z")),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let pairing = PairingString {
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            spki_sha256: hub.identity.spki_sha256,
            secret: hub.new_admin_pairing("test").unwrap(),
        };
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(hubd::serve_https(hub.clone(), listener, async {
            let _ = rx.await;
        }));
        let ctx = Ctx::new(Arc::new(MemoryStore::default()), dir.path().join("pc"));

        let path = dir.path().join("From a friend.json");
        std::fs::write(
            &path,
            r#"{"format":1,"id":"rain/1","name":"Rain","description":"Rain so far.",
               "setup":{"help":"Run it.","command":"never-kept"},
               "pages":[{"title":"Rain gauge","kind":"big_number","source":"manual"}]}"#,
        )
        .unwrap();
        let read = execute(ctx.clone(), Op::ReadTemplate { path }).await.unwrap();
        let Outcome::TemplateRead { file, result } = read else {
            panic!("a template read")
        };
        assert_eq!(file, "From a friend.json", "the name, not the folder");
        let imported = result.expect("the file is taken");
        assert!(imported.had_setup);

        let op = Op::SaveTemplate {
            template: Box::new(imported.template),
        };
        assert!(matches!(
            execute(ctx.clone(), op).await,
            Ok(Outcome::TemplateSaved)
        ));
        // As the app starts the next time.
        let mut m = Model::new(None, "Desk PC").with_imported(templates_store::load(&ctx.settings_dir));
        m.pairing.set(&pairing.encode());
        let op = m.submit_pairing();
        run(&mut m, &ctx, op).await;
        add_from(&mut m, &ctx, "rain/1", &[]).await;
        assert!(
            m.pages().iter().any(|p| p.title == "Rain gauge"),
            "{:?}",
            m.notice
        );

        let op = Op::RemoveTemplate { id: "rain/1".into() };
        assert!(matches!(
            execute(ctx.clone(), op).await,
            Ok(Outcome::TemplateRemoved { id }) if id == "rain/1"
        ));
        assert!(templates_store::load(&ctx.settings_dir).templates.is_empty());
        let _ = tx.send(());
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn an_export_is_written_whole_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::new(Arc::new(MemoryStore::default()), dir.path().join("pc"));
        let path = dir.path().join("weather.json");
        let save = |path: &Path, json: &str| {
            let op = Op::SaveExport {
                path: path.into(),
                json: json.into(),
            };
            execute(ctx.clone(), op)
        };
        for json in ["{\"first\":1}", "{}"] {
            assert!(matches!(save(&path, json).await, Ok(Outcome::Exported(p)) if p == path));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), json);
        }
        // Over a folder it fails, and leaves no temporary file.
        let taken = dir.path().join("taken.json");
        std::fs::create_dir(&taken).unwrap();
        assert!(matches!(save(&taken, "{}").await, Err(Failure::File(_))));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn only_a_missing_route_means_an_older_hub() {
        let status = |status| hub_client::ClientError::Status { status, body: None };
        assert!(no_such_route(&status(404)));
        assert!(no_such_route(&status(405)));
        for other in [401, 403, 409, 500, 503] {
            assert!(!no_such_route(&status(other)), "{other}");
        }
        assert!(!no_such_route(&hub_client::ClientError::Timeout));
    }

    #[test]
    fn ticks_come_from_the_display_list_and_an_older_hub_is_never_read_as_none_ticked() {
        let at = hub_protocol::Timestamp::parse("2026-11-10T20:00:00Z").unwrap();
        let display = |id: &str, pages: Option<Vec<String>>| hub_core::api::DisplayView {
            id: id.into(),
            name: id.into(),
            enrolled_at: at,
            last_seen_at: None,
            device: None,
            pages,
            firmware: None,
        };
        let shown = ticks(&[display("new", Some(vec!["a".into()])), display("old", None)]);
        assert_eq!(
            shown.get("new").map(Vec::as_slice),
            Some(["a".to_string()].as_slice())
        );
        assert!(!shown.contains_key("old"), "no answer is not an empty list");
        // An older hub's list has no `pages` at all.
        let old: hub_core::api::DisplayView = serde_json::from_value(serde_json::json!({
            "id": "d", "name": "D", "enrolled_at": "2026-11-10T20:00:00Z", "last_seen_at": null, "device": null
        }))
        .unwrap();
        assert_eq!(old.pages, None);
        assert!(!serde_json::to_string(&old).unwrap().contains("pages"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pairing_and_changes_in_the_manager_reach_a_display() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::parse("2026-11-10T20:00:00Z");
        let hub = hubd::open_hub(
            hubd::config::Config {
                data_dir: dir.path().join("hub"),
                ..Default::default()
            },
            Arc::new(clock.clone()),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(hubd::serve_https(hub.clone(), listener, async {
            let _ = rx.await;
        }));
        let pairing = PairingString {
            host: "127.0.0.1".into(),
            port,
            spki_sha256: hub.identity.spki_sha256,
            secret: hub.new_admin_pairing("test").unwrap(),
        };

        // A PC with no credential store is refused before the hub hands out a token.
        let broken = Ctx::new(
            Arc::new(MemoryStore {
                broken: true,
                ..Default::default()
            }),
            dir.path().join("pc0"),
        );
        let mut m = Model::new(None, "Desk PC");
        m.pairing.set(&pairing.encode());
        let op = m.submit_pairing();
        run(&mut m, &broken, op).await;
        assert!(
            m.notice.as_ref().unwrap().title.contains("No safe place"),
            "{:?}",
            m.notice
        );
        assert!(!m.connected());
        assert!(m.notice.as_ref().unwrap().detail.contains("hasn't been used"));

        // One that fails only once the hub has paired: the string is spent, and the app says so.
        let taken = dir.path().join("a-file");
        std::fs::write(&taken, "").unwrap();
        for ctx in [
            Ctx::new(Arc::new(Full), dir.path().join("pc0")),
            Ctx::new(Arc::new(MemoryStore::default()), taken.join("pc0")),
        ] {
            let spent = PairingString {
                secret: hub.new_admin_pairing("test").unwrap(),
                ..pairing.clone()
            };
            let mut m = Model::new(None, "Desk PC");
            m.pairing.set(&spent.encode());
            let op = m.submit_pairing();
            run(&mut m, &ctx, op).await;
            assert!(!m.connected() && m.pairing.text.is_empty());
            let said = m.notice.clone().unwrap();
            assert!(said.detail.contains("used up"), "{said:?}");
            m.pairing.set(&spent.encode());
            let op = m.submit_pairing();
            run(
                &mut m,
                &Ctx::new(Arc::new(MemoryStore::default()), dir.path().join("pc0")),
                op,
            )
            .await;
            assert_eq!(m.pairing_help, Some(crate::model::PairingHelp::Used));
        }

        // The string that a store refused before the hub was asked still works.
        let store = MemoryStore::default();
        let ctx = Ctx::new(Arc::new(store.clone()), dir.path().join("pc"));
        m.pairing.set(&pairing.encode());
        let op = m.submit_pairing();
        run(&mut m, &ctx, op).await;
        assert!(m.connected(), "{:?}", m.notice);
        assert!(m.pairing.text.is_empty(), "the pairing string is wiped");
        let saved = settings::load(&ctx.settings_dir).unwrap().unwrap();
        assert_eq!(saved.pin(), Some(hub.identity.spki_sha256));
        let token = store.load(&saved.token_account()).unwrap().unwrap();
        assert!(token.starts_with("dha_"));
        assert!(!std::fs::read_to_string(ctx.settings_dir.join("manager.json"))
            .unwrap()
            .contains("dha_"));

        // The same string can't be used twice.
        let mut again = Model::new(None, "Other PC");
        again.pairing.set(&pairing.encode());
        let other = Ctx::new(Arc::new(MemoryStore::default()), dir.path().join("pc2"));
        let op = again.submit_pairing();
        run(&mut again, &other, op).await;
        assert_eq!(again.pairing_help, Some(crate::model::PairingHelp::Used));

        // Pages, from templates, through the model. A demo usage page gets its sample figures.
        for service in ["claude-max", "chatgpt-plus"] {
            add_from(
                &mut m,
                &ctx,
                "usage-limits/1",
                &[("service", service), ("source", "demo")],
            )
            .await;
        }
        add_from(
            &mut m,
            &ctx,
            "usage-limits/1",
            &[("service", "opencode-go-plus"), ("source", "manual")],
        )
        .await;
        assert_eq!(m.pages().len(), 3, "{:?}", m.notice);
        assert!(
            matches!(m.page_rows(Instant::now())[0].shown, Shown::Meter(_)),
            "the demo page holds sample figures"
        );
        m.begin_edit("opencode-go-plus", Instant::now());
        let Some(ContentEdit {
            shape: Shape::UsageMeter { rows, .. },
            ..
        }) = m.edit.as_mut().unwrap().content.as_mut()
        else {
            panic!("usage editor")
        };
        rows[0].percent.set("37.5");
        rows[0].resets_in.set("2 h");
        let op = m.save_edit(Instant::now());
        run(&mut m, &ctx, op).await;
        let rows = m.page_rows(Instant::now());
        assert_eq!(rows[2].tag, "Typed in");
        let Shown::Meter(bars) = &rows[2].shown else {
            panic!("{:?}", rows[2].shown)
        };
        assert_eq!(bars[0].used_percent, Some(37.5));
        assert_eq!(bars[1].used_percent, None);

        // Other shapes and a helper page, listed whatever their kind, and typed-in content edited.
        add_from(&mut m, &ctx, "big-number/1", &[("title", "Water used")]).await;
        add_from(&mut m, &ctx, "pi-status/1", &[]).await;
        assert_eq!(m.pages().len(), 5, "{:?}", m.notice);
        assert!(m.add.setup.is_some(), "the Pi command is offered afterwards");
        let rows = m.page_rows(Instant::now());
        assert_eq!(
            (rows[3].kind.as_str(), rows[3].origin.as_str(), &rows[3].shown),
            ("Big number", "Typed in", &Shown::Empty)
        );
        assert_eq!(rows[4].origin, "Filled by a helper (feed pi-status)");
        m.begin_edit("water-used", Instant::now());
        let Some(ContentEdit {
            shape: Shape::BigNumber { value, unit, .. },
            ..
        }) = m.edit.as_mut().unwrap().content.as_mut()
        else {
            panic!("big number editor")
        };
        value.set("12.5");
        unit.set("L");
        let op = m.save_edit(Instant::now());
        run(&mut m, &ctx, op).await;
        assert_eq!(
            m.page_rows(Instant::now())[3].shown,
            Shown::BigNumber {
                value: "12.5 L".into(),
                caption: None
            }
        );
        // The page's template and settings are kept on the hub, and editing them changes the title.
        assert_eq!(m.pages()[3].template.as_deref(), Some("big-number/1"));
        m.begin_edit("water-used", Instant::now());
        let form = m.edit.as_mut().unwrap().form.as_mut().unwrap();
        form.text_mut(0).unwrap().set("Water today");
        let op = m.save_edit(Instant::now());
        run(&mut m, &ctx, op).await;
        assert_eq!(m.pages()[3].title, "Water today");
        assert_eq!(m.pages()[3].settings.as_ref().unwrap()["title"], "Water today");
        for id in ["water-used", "pi-status"] {
            m.ask_remove_page(id);
            let op = m.confirm_yes();
            run(&mut m, &ctx, op).await;
        }
        assert_eq!(m.pages().len(), 3);

        let op = m.move_page("opencode-go-plus", -1);
        run(&mut m, &ctx, op).await;
        assert_eq!(m.pages()[1].id, "opencode-go-plus");

        // A display, set up from the bundle the model builds.
        m.open_enrol();
        m.enrol.ssid.set("Home");
        let op = m.create_setup();
        run(&mut m, &ctx, op).await;
        let mut bundle = m.enrol.bundle.clone().expect("a bundle");
        assert_eq!(bundle.hub.port, port, "the port this PC reaches the hub on");
        // The test hub's advertised name doesn't resolve here; the address this PC uses does.
        assert_eq!(bundle.hub.hosts.last().map(String::as_str), Some("127.0.0.1"));
        bundle.hub.hosts.retain(|h| h == "127.0.0.1");
        let display_dir = dir.path().join("display");
        let state = paired::enrol(&bundle, &display_dir).await.unwrap();
        let mut device = Device::new(None, Box::new(NoJitter));
        device.accept(clock.now(), paired::snapshot(&state).await);
        let s = screen(&device, clock.now());
        assert_eq!(count_pages(&s), 3);
        assert!(
            s.find("OpenCode Go Plus").unwrap() < s.find("ChatGPT Plus").unwrap(),
            "{s}"
        );
        assert!(s.contains("37.5"), "{s}");

        // Removing a page in the manager: gone on the display's next poll.
        m.ask_remove_page("chatgpt-plus");
        let op = m.confirm_yes();
        run(&mut m, &ctx, op).await;
        device.accept(clock.now(), paired::snapshot(&state).await);
        assert_eq!(count_pages(&screen(&device, clock.now())), 2);

        // Choosing which pages the display shows: new displays show everything, and a saved
        // change reaches it on its next poll.
        let op = m.refresh();
        run(&mut m, &ctx, op).await;
        let display = m.displays()[0].id.clone();
        let first = m.pages()[0].id.clone();
        assert_eq!(m.tick_view(&display).unwrap().ticked, 2);
        assert_eq!(
            m.page_rows(Instant::now())[0].on_displays.as_deref(),
            Some("On: Desk")
        );
        m.toggle_tick(&display, &first);
        let op = m.save_due_ticks();
        run(&mut m, &ctx, op).await;
        assert!(!m.tick_view(&display).unwrap().saving, "{:?}", m.notice);
        assert_eq!(m.tick_view(&display).unwrap().ticked, 1);
        assert_eq!(
            m.page_rows(Instant::now())[0].on_displays.as_deref(),
            Some("Not on any display")
        );
        device.accept(clock.now(), paired::snapshot(&state).await);
        assert_eq!(count_pages(&screen(&device, clock.now())), 1);

        // Removing the display cuts it off.
        let op = m.refresh();
        run(&mut m, &ctx, op).await;
        assert_eq!(m.displays().len(), 1);
        m.ask_revoke(&state.device_id);
        let op = m.confirm_yes();
        run(&mut m, &ctx, op).await;
        assert!(paired::snapshot(&state).await.is_err());

        // Forgetting wipes the credential and settings, and the app starts over.
        m.forget();
        let op = m.confirm_yes();
        run(&mut m, &ctx, op).await;
        assert!(!m.connected());
        assert!(store.load(&saved.token_account()).unwrap().is_none());
        assert_eq!(settings::load(&ctx.settings_dir).unwrap(), None);
        let _ = Outcome::Forgotten;
        let _ = tx.send(());
        server.await.unwrap().unwrap();
    }

    /// A credential store that seems to work, but has no room.
    struct Full;

    impl TokenStore for Full {
        fn check(&self) -> Result<(), String> {
            Ok(())
        }
        fn load(&self, _: &str) -> Result<Option<Zeroizing<String>>, String> {
            Ok(None)
        }
        fn save(&self, _: &str, _: &str) -> Result<(), String> {
            Err("there is no room".into())
        }
        fn delete(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
    }

    /// A credential store that doesn't work until it is mended, and counts how often it is read.
    #[derive(Default)]
    struct Unreliable {
        inner: MemoryStore,
        works: AtomicBool,
        reads: AtomicUsize,
    }

    impl TokenStore for Unreliable {
        fn check(&self) -> Result<(), String> {
            match self.works.load(Ordering::Relaxed) {
                true => Ok(()),
                false => Err("the keyring isn't running".into()),
            }
        }
        fn load(&self, account: &str) -> Result<Option<Zeroizing<String>>, String> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            self.check()?;
            self.inner.load(account)
        }
        fn save(&self, account: &str, token: &str) -> Result<(), String> {
            self.check()?;
            self.inner.save(account, token)
        }
        fn delete(&self, account: &str) -> Result<(), String> {
            self.check()?;
            self.inner.delete(account)
        }
    }

    /// The app as it starts with a saved hub, at a port where no hub answers, and a store that doesn't work.
    fn started_without_a_store(dir: &Path, entry: bool, port: u16) -> (Arc<Unreliable>, Arc<Ctx>, Model) {
        let saved = SavedHub::new("127.0.0.1", port, &[7; 32], "Desk PC", SystemClock.now());
        settings::save(dir, Some(&saved)).unwrap();
        let store = Arc::new(Unreliable::default());
        if entry {
            store.inner.save(&saved.token_account(), "token").unwrap();
        }
        let ctx = Ctx::new(store.clone(), dir.into());
        assert!(matches!(ctx.resume(&saved), Err(Failure::Store(_))));
        let mut m = Model::new(Some(saved), "Desk PC");
        m.credential_unread = true;
        (store, ctx, m)
    }

    fn said(m: &Model) -> (String, Next) {
        let n = m.notice.as_ref().expect("a notice");
        (n.title.clone(), n.next)
    }

    #[tokio::test]
    async fn nothing_is_taken_for_a_lost_pairing_while_the_credential_cant_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let (store, ctx, mut m) = started_without_a_store(dir.path(), true, 9);
        m.open_helper();
        let op = m.create_helper();
        run(&mut m, &ctx, op).await;
        assert!(m.connected(), "{:?}", m.notice);
        assert_eq!(
            said(&m).0,
            "No safe place to keep this computer's access to the hub"
        );
        assert_eq!(said(&m).1, Next::Retry);
        assert_eq!(store.reads.load(Ordering::Relaxed), 1, "only at start-up");
    }

    #[tokio::test]
    async fn a_credential_that_couldnt_be_read_is_read_again_only_when_someone_asks() {
        let dir = tempfile::tempdir().unwrap();
        // Something that hangs up at once: Windows tries a port where nothing listens for two seconds.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { while listener.accept().await.is_ok() {} });
        let (store, ctx, mut m) = started_without_a_store(dir.path(), true, port);
        let op = m.refresh();
        run(&mut m, &ctx, op).await;
        assert_eq!(said(&m).1, Next::Retry);
        assert_eq!(store.reads.load(Ordering::Relaxed), 2);
        m.notice = None;
        let later = Instant::now() + Duration::from_secs(3600);
        assert!(m.refresh_due(later).is_none(), "not by a timer");
        // Once the store works, the hub is asked, and the checks go on by themselves.
        store.works.store(true, Ordering::Relaxed);
        let op = m.refresh();
        run(&mut m, &ctx, op).await;
        assert_eq!(said(&m).0, "Can't reach the hub");
        assert!(m.refresh_due(later).is_some());
    }

    #[tokio::test]
    async fn a_store_that_failed_for_a_hub_since_forgotten_is_forgotten_too() {
        let dir = tempfile::tempdir().unwrap();
        let (store, ctx, _) = started_without_a_store(dir.path(), true, 9);
        store.works.store(true, Ordering::Relaxed);
        execute(ctx.clone(), Op::Forget).await.unwrap();
        let after = execute(ctx, Op::Refresh { codes: Vec::new() }).await;
        assert!(matches!(after, Err(Failure::Client(_))));
    }

    #[tokio::test]
    async fn a_credential_that_turns_out_to_be_missing_is_said_to_be() {
        let dir = tempfile::tempdir().unwrap();
        let (store, ctx, mut m) = started_without_a_store(dir.path(), false, 9);
        store.works.store(true, Ordering::Relaxed);
        let op = m.refresh();
        run(&mut m, &ctx, op).await;
        assert!(m.needs_pairing);
        assert_eq!(said(&m).0, "This computer has lost its access to the hub");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_old_card_that_checks_in_while_the_question_is_open_isnt_removed() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::parse("2026-11-10T20:00:00Z");
        let hub = hubd::open_hub(
            hubd::config::Config {
                data_dir: dir.path().join("hub"),
                ..Default::default()
            },
            Arc::new(clock.clone()),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(hubd::serve_https(hub.clone(), listener, async {
            let _ = rx.await;
        }));
        let pairing = PairingString {
            host: "127.0.0.1".into(),
            port,
            spki_sha256: hub.identity.spki_sha256,
            secret: hub.new_admin_pairing("test").unwrap(),
        };
        let ctx = Ctx::new(Arc::new(MemoryStore::default()), dir.path().join("pc"));
        let mut m = Model::new(None, "Desk PC");
        m.pairing.set(&pairing.encode());
        let op = m.submit_pairing();
        run(&mut m, &ctx, op).await;
        m.open_enrol();
        m.enrol.ssid.set("Home");
        let op = m.create_setup();
        run(&mut m, &ctx, op).await;
        let mut bundle = m.enrol.bundle.clone().expect("a bundle");
        bundle.hub.hosts.retain(|h| h == "127.0.0.1");
        let state = paired::enrol(&bundle, &dir.path().join("display")).await.unwrap();

        for in_use in [true, false] {
            // Firmware was installed again since it last checked in, and that came back as a new display.
            clock.advance(60);
            let op = m.refresh();
            run(&mut m, &ctx, op).await;
            m.enrol.replaces = Some(Replaced {
                id: state.device_id.clone(),
                since: m.hub_now(Instant::now()),
            });
            m.enrol.stage = EnrolStage::Joined { name: "Desk".into() };
            m.ask_remove_old();
            clock.advance(60);
            if in_use {
                paired::snapshot(&state).await.unwrap();
            }
            let op = m.confirm_yes();
            run(&mut m, &ctx, op).await;
            assert_eq!(m.displays().len(), usize::from(in_use), "{:?}", m.notice);
            assert_eq!(
                said(&m).0,
                if in_use {
                    "The old Desk wasn't removed"
                } else {
                    "Removed the old Desk."
                }
            );
        }
        let _ = tx.send(());
        server.await.unwrap().unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn official_firmware_is_copied_once_whatever_becomes_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hubd::open_hub(
            hubd::config::Config {
                data_dir: dir.path().join("hub"),
                ..Default::default()
            },
            Arc::new(FakeClock::parse("2026-11-10T20:00:00Z")),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(hubd::serve_https(hub.clone(), listener, async {
            let _ = rx.await;
        }));
        let pairing = PairingString {
            host: "127.0.0.1".into(),
            port,
            spki_sha256: hub.identity.spki_sha256,
            secret: hub.new_admin_pairing("test").unwrap(),
        };
        let bundled = crate::firmware::Bundled {
            loaded: crate::firmware::tests::usb_package("esp32s3", false).0,
            board: crate::firmware::OFFICIAL_BOARD,
        };
        let (store, pc) = (MemoryStore::default(), dir.path().join("pc"));
        let ctx = Ctx::new(Arc::new(store.clone()), pc.clone());
        let mut m = Model::new(None, "Desk PC").with_bundled(Some(bundled.clone()));
        m.pairing.set(&pairing.encode());
        let op = m.submit_pairing();
        run(&mut m, &ctx, op).await;
        assert!(m.copy_official_due().is_none(), "first-time setup is showing");
        m.open_enrol();
        assert!(m.copy_official_due().is_none(), "the wizard is open");
        m.close_enrol();
        let op = m.copy_official_due();
        run(&mut m, &ctx, op).await;
        assert!(said(&m).0.starts_with("Copied official"), "{:?}", m.notice);
        assert_eq!(m.firmware_packages()[0].package_id, bundled.package_id());
        let op = m.save_official_due();
        run(&mut m, &ctx, op).await;
        let id = bundled.package_id();
        m.ask_remove_package(&id);
        let op = m.confirm_yes();
        run(&mut m, &ctx, op).await;
        assert!(m.firmware_packages().is_empty() && m.copy_official_due().is_none());

        // The app is started again.
        let ctx = Ctx::new(Arc::new(store), pc.clone());
        let saved = settings::load(&pc).unwrap().unwrap();
        assert!(ctx.resume(&saved).unwrap());
        let mut m = Model::new(Some(saved), "Desk PC")
            .with_bundled(Some(bundled))
            .with_official_copied(settings::load_official_copied(&pc));
        let op = m.refresh();
        run(&mut m, &ctx, op).await;
        assert!(m.copy_official_due().is_none() && m.save_official_due().is_none());
        // Only the button puts it back.
        let op = m.upload_bundled();
        run(&mut m, &ctx, op).await;
        assert_eq!(m.firmware_packages().len(), 1);
        let _ = tx.send(());
        server.await.unwrap().unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_save_half_done_or_overtaken_is_put_right_by_saving_again() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hubd::open_hub(
            hubd::config::Config {
                data_dir: dir.path().join("hub"),
                ..Default::default()
            },
            Arc::new(FakeClock::parse("2026-11-10T20:00:00Z")),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(hubd::serve_https(hub.clone(), listener, async {
            let _ = rx.await;
        }));
        let pairing = PairingString {
            host: "127.0.0.1".into(),
            port,
            spki_sha256: hub.identity.spki_sha256,
            secret: hub.new_admin_pairing("test").unwrap(),
        };
        let ctx = Ctx::new(Arc::new(MemoryStore::default()), dir.path().join("pc"));
        let mut m = Model::new(None, "Desk PC");
        m.pairing.set(&pairing.encode());
        let op = m.submit_pairing();
        run(&mut m, &ctx, op).await;
        let id = "claude-max";
        add_from(
            &mut m,
            &ctx,
            "usage-limits/1",
            &[("service", id), ("source", "manual")],
        )
        .await;
        m.begin_edit(id, Instant::now());
        // What another computer does to the page's source, or an older app in the first of two requests: the
        // figures would go in a second one.
        let s = ctx.session().unwrap();
        let demo = hub_core::api::PageChange {
            source: Some(hub_core::Source::Demo),
            ..Default::default()
        };

        let form = m.edit.as_mut().unwrap().form.as_mut().unwrap();
        let source = form
            .template
            .settings
            .iter()
            .position(|s| s.key == "source")
            .unwrap();
        form.pick(source, "demo");
        let Some(Op::SaveEdit { mut change, .. }) = m.save_edit(Instant::now()) else {
            panic!("saves")
        };
        assert!(change.content.take().is_some(), "this one sends them together");
        s.client.change_page(&s.token, id, &change).await.unwrap();
        m.finish(
            Err(Failure::Client(hub_client::ClientError::Timeout)),
            Instant::now(),
        );
        let op = m.refresh();
        run(&mut m, &ctx, op).await;
        assert_eq!(m.page_rows(Instant::now())[0].shown, Shown::Empty);
        assert!(m.edit.as_ref().unwrap().not_saved());
        let op = m.save_edit(Instant::now());
        run(&mut m, &ctx, op).await;
        assert!(matches!(m.page_rows(Instant::now())[0].shown, Shown::Meter(_)));
        assert!(!m.edit.as_ref().unwrap().is_changed());

        // Typed in again, and switched to sample data elsewhere just before its figures are saved.
        m.edit
            .as_mut()
            .unwrap()
            .form
            .as_mut()
            .unwrap()
            .pick(source, "manual");
        let op = m.save_edit(Instant::now());
        run(&mut m, &ctx, op).await;
        s.client.change_page(&s.token, id, &demo).await.unwrap();
        let edit = m.edit.as_mut().unwrap();
        let rows = edit.content.as_mut().unwrap().meter_rows_mut().unwrap();
        rows[0].percent.set("37.5");
        let op = m.save_edit(Instant::now());
        run(&mut m, &ctx, op).await;
        // The hub refused it as sample data, and nothing typed here is lost.
        assert!(m.edit_notices[0].words.title.contains("wasn't saved"));
        let on_hub = s.client.pages(&s.token).await.unwrap();
        assert_eq!(on_hub[0].source, hub_core::Source::Demo);
        let op = m.refresh();
        run(&mut m, &ctx, op).await;
        assert_eq!(m.page_rows(Instant::now())[0].tag, "Sample data");
        assert!(m.edit.as_ref().unwrap().is_changed());
        // Typed in again, it goes with the source.
        m.edit
            .as_mut()
            .unwrap()
            .form
            .as_mut()
            .unwrap()
            .pick(source, "manual");
        let op = m.save_edit(Instant::now());
        run(&mut m, &ctx, op).await;
        let row = &m.page_rows(Instant::now())[0];
        assert_eq!(row.tag, "Typed in");
        assert!(format!("{:?}", row.shown).contains("37.5"), "{:?}", row.shown);
        assert!(!m.edit.as_ref().unwrap().is_changed() && m.edit_notices.is_empty());
        let _ = tx.send(());
        server.await.unwrap().unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_design_is_replaced_on_the_hub_and_a_used_code_names_its_display() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hubd::open_hub(
            hubd::config::Config {
                data_dir: dir.path().join("hub"),
                ..Default::default()
            },
            Arc::new(FakeClock::parse("2026-11-10T20:00:00Z")),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(hubd::serve_https(hub.clone(), listener, async {
            let _ = rx.await;
        }));
        let pairing = PairingString {
            host: "127.0.0.1".into(),
            port,
            spki_sha256: hub.identity.spki_sha256,
            secret: hub.new_admin_pairing("test").unwrap(),
        };
        let ctx = Ctx::new(Arc::new(MemoryStore::default()), dir.path().join("pc"));
        let mut m = Model::new(None, "Desk PC");
        m.pairing.set(&pairing.encode());
        let op = m.submit_pairing();
        run(&mut m, &ctx, op).await;

        let file = |id: &str, figure: &str| {
            let path = dir.path().join("garden.json");
            let json = serde_json::json!({
                "format": 1, "id": id, "name": "Garden", "description": "The garden.",
                "pages": [{ "title": "Garden", "kind": "layout", "source": "helper", "feed": "garden",
                    "design": { "parts": [{ "type": "text", "text": format!("Now {{{figure}}}") }] } }]
            });
            std::fs::write(&path, json.to_string()).unwrap();
            path
        };
        m.section = crate::model::Section::Pages;
        m.open_new_page();
        let opened = m.add.opened;
        let op = m.pick(crate::model::Picked::Template(file("garden/1", "temp"), opened));
        run(&mut m, &ctx, op).await;
        let op = m.submit_add();
        run(&mut m, &ctx, op).await;
        let op = m.save_template_due();
        run(&mut m, &ctx, op).await;
        m.close_new_page();
        let id = m.pages()[0].id.clone();
        m.begin_edit(&id, Instant::now());
        let op = m.pick(crate::model::Picked::Design(file("garden/2", "wind"), id.clone()));
        run(&mut m, &ctx, op).await;
        let op = m.submit_replace();
        run(&mut m, &ctx, op).await;
        assert!(m.replace.is_none(), "{:?}", m.notice);
        let p = &m.pages()[0];
        assert_eq!(p.template.as_deref(), Some("garden/2"));
        assert!(p.design.as_ref().unwrap().to_string().contains("wind"));
        let form = m.edit.as_ref().unwrap().form.as_ref().unwrap();
        assert_eq!(form.template.id, "garden/2");
        assert!(!m.edit.as_ref().unwrap().is_changed());

        // As sample data, it is added with figures, and gets others with another design.
        for figure in ["temp", "wind"] {
            let text = format!("Now {{{figure}}}");
            let design = serde_json::json!({ "parts": [{ "type": "text", "text": text }] });
            let op = match m.pages().iter().find(|p| p.source == Source::Demo) {
                None => Op::AddPages {
                    pages: vec![serde_json::from_value(serde_json::json!({
                        "title": "Sample", "kind": "layout", "source": "demo", "design": design
                    }))
                    .unwrap()],
                },
                Some(p) => Op::ReplaceDesign {
                    page: p.id.clone(),
                    sample: Some(crate::model::sample_figures(&design)),
                    design,
                    template: "garden/2".into(),
                },
            };
            if let Err(e) = execute(ctx.clone(), op).await {
                panic!("{e:?}");
            }
            let op = m.refresh();
            run(&mut m, &ctx, op).await;
            let rows = m.page_rows(Instant::now());
            assert_eq!(rows[1].shown, Shown::Text("Now Sample".into()));
        }

        // A code no display has used, and one the hub has never heard of, say nothing.
        let s = ctx.session().unwrap();
        let grant = s.client.new_enrolment(&s.token, "Desk", None).await.unwrap();
        let codes = grant.id.into_iter().chain(["unheard-of".to_string()]).collect();
        match execute(ctx.clone(), Op::Refresh { codes }).await {
            Ok(Outcome::Refreshed(Some(r))) => assert!(r.used.is_empty()),
            Ok(_) => panic!("refreshes"),
            Err(e) => panic!("{e:?}"),
        }
        let _ = tx.send(());
        server.await.unwrap().unwrap();
    }
}

#[cfg(test)]
mod own_helper_tests {
    //! A maker's own helper, end to end: the page made in the manager, a helper invited for its feed
    //! in the manager, then a page sent with hub-send's library, as `hub-send page` sends it.

    use std::time::Instant;

    use hub_core::api::FeedContent;
    use hub_core::FakeClock;
    use hub_protocol::pairing::PairingString;
    use os_secrets::{MemoryStore, TokenStore};

    use super::*;
    use crate::model::Model;
    use crate::shown::Shown;

    async fn run(model: &mut Model, ctx: &Arc<Ctx>, op: Option<Op>) {
        let op = op.expect("an operation");
        let result = execute(ctx.clone(), op).await;
        model.finish(result, Instant::now());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_page_for_your_own_helper_fills_from_hub_send() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::parse("2026-11-10T20:00:00Z");
        let hub = hubd::open_hub(
            hubd::config::Config {
                data_dir: dir.path().join("hub"),
                ..Default::default()
            },
            Arc::new(clock.clone()),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(hubd::serve_https(hub.clone(), listener, async {
            let _ = rx.await;
        }));
        let pairing = PairingString {
            host: "127.0.0.1".into(),
            port,
            spki_sha256: hub.identity.spki_sha256,
            secret: hub.new_admin_pairing("test").unwrap(),
        };
        let ctx = Ctx::new(Arc::new(MemoryStore::default()), dir.path().join("pc"));
        let mut m = Model::new(None, "Desk PC");
        m.pairing.set(&pairing.encode());
        let op = m.submit_pairing();
        run(&mut m, &ctx, op).await;
        assert!(m.connected(), "{:?}", m.notice);

        // The page, made in the manager: a list, and one of a kind of the maker's own.
        for (title, shape, kind, feed) in [
            ("Bus times", Some("list"), "list", "bus-times"),
            ("Flights", None, "nearby-flights/1", "nearby-flights"),
        ] {
            m.open_helper_page();
            let f = m.add.helper_page.as_mut().unwrap();
            f.title.set(title);
            f.choose_kind(shape);
            f.custom_kind.set(kind);
            f.feed.set(feed);
            let op = m.submit_helper_page();
            run(&mut m, &ctx, op).await;
            assert_eq!(
                m.add.feed.first().map(|s| s.feed.as_str()),
                Some(feed),
                "{:?}",
                m.notice
            );
            m.finish_setup();
        }
        let rows = m.page_rows(Instant::now());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].origin, "Filled by a helper (feed bus-times)");
        assert_eq!(rows[0].freshness, "Waiting for its helper");
        assert_eq!(rows[1].kind, "Own design");

        // A helper invited for both feeds, from the manager's Settings.
        m.invite_for_feed("bus-times");
        m.helper.other.set("nearby-flights");
        let op = m.create_helper();
        run(&mut m, &ctx, op).await;
        let string = m.helper.string.clone().expect("a helper string");
        assert_eq!(m.invite_programs(), (false, true));

        // The helper's computer: hub-send login, then hub-send page.
        let profile = hub_send::Profile::new(
            "hub-send",
            dir.path().join("helper"),
            Box::new(MemoryStore::default()) as Box<dyn TokenStore>,
        );
        let cfg = profile.login(&string, clock.now()).await.unwrap();
        assert_eq!(cfg.feeds, ["bus-times", "nearby-flights"]);
        let helper = profile.open().unwrap();
        let example = crate::model::example_data("list").unwrap();
        let sent = helper
            .send_page(
                "bus-times",
                &FeedContent {
                    kind: "list".into(),
                    data: serde_json::from_str(example).unwrap(),
                    collected_at: None,
                    note: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(sent.updated, ["bus-times"]);
        let flights = serde_json::json!({"planes": [{"callsign": "NZ123"}]});
        let sent = helper
            .send_page(
                "nearby-flights",
                &FeedContent {
                    kind: "nearby-flights/1".into(),
                    data: flights.clone(),
                    collected_at: None,
                    note: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(sent.updated, ["nearby-flights"]);

        // The manager sees what arrived, and the helper with its feeds.
        let op = m.refresh();
        run(&mut m, &ctx, op).await;
        assert_eq!(m.helpers()[0].feeds, ["bus-times", "nearby-flights"]);
        let rows = m.page_rows(Instant::now());
        assert_eq!(rows[0].tag, "Live, from bus-times");
        let Shown::List(items) = &rows[0].shown else {
            panic!("{:?}", rows[0].shown)
        };
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(rows[1].tag, "Live, from nearby-flights");
        assert_eq!(
            m.pages()[1].content.as_ref().and_then(|c| c.data.clone()),
            Some(flights)
        );
        let _ = tx.send(());
        server.await.unwrap().unwrap();
    }
}

// Not on macOS, where a pseudo-terminal can't stand in for a USB port (see
// tools/display-simulator/tests/usb.rs).
#[cfg(all(test, unix, not(target_os = "macos")))]
mod install_tests {
    //! Install firmware through the model and the worker, against a real hub over pinned HTTPS and
    //! the simulated display on a pseudo-terminal: the flash goes through a fake board (the
    //! simulator's own `firmware install`), and the provisioning half is the real one.

    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    use display_simulator::firmware::store;
    use display_simulator::{paired, usb};
    use firmware_package::{build_and_sign, Release, SigningKey, UsbLayout, UsbPartFile};
    use hub_core::FakeClock;
    use hub_protocol::pairing::PairingString;
    use serialport::SerialPort;

    use super::*;
    use crate::firmware::{BoardError, BoardInfo};
    use crate::model::{EnrolStage, Model};
    use os_secrets::MemoryStore;

    /// Stands in for the board: "writing" is the simulator's own first install, done at restart.
    /// With `wipe` off it leaves the display as it was, as a board that didn't really take the
    /// firmware would.
    struct SimBoard {
        state: PathBuf,
        loaded: Loaded,
        wipe: bool,
    }

    impl Board for SimBoard {
        fn connect(&mut self) -> Result<BoardInfo, BoardError> {
            Ok(BoardInfo {
                chip: "esp32s3".into(),
                flash_bytes: 16 << 20,
                secure_download: false,
                chip_code: None,
            })
        }
        fn erase_all(&mut self) -> Result<(), BoardError> {
            Ok(())
        }
        fn write(&mut self, _: u32, bytes: &[u8], progress: &mut dyn FnMut(u64)) -> Result<(), BoardError> {
            progress(bytes.len() as u64);
            Ok(())
        }
        fn restart(self: Box<Self>) -> Result<(), BoardError> {
            if self.wipe {
                store::install_firmware(&self.state, &self.loaded.checked, &self.loaded.bytes)
                    .map_err(|e| BoardError::Other(e.to_string()))?;
            }
            Ok(())
        }
    }

    /// This computer's own ports are none of a test's business.
    struct OnlyPty;

    impl Ports for OnlyPty {
        fn list(&self) -> Vec<PortInfo> {
            Vec::new()
        }
        fn hello(&self, port: &str) -> Result<UsbDisplay, UsbError> {
            hub_client::usb::hello(&mut open_port(port)?)
        }
    }

    fn package(key: &SigningKey, key_set: Option<Vec<firmware_package::PublicKey>>) -> Loaded {
        let release = Release {
            device_type: store::DEVICE_TYPE.into(),
            hardware_revisions: vec![store::HARDWARE_REVISION.into()],
            firmware_version: "2.0.0".into(),
            security_counter: 3,
            summary: Some("The first signed release.".into()),
            key_set,
            usb_install: Some(UsbLayout {
                chip: "esp32s3".into(),
                min_flash_bytes: 4 << 20,
                app_offset: 0x10000,
                parts: vec![UsbPartFile {
                    name: "bootloader".into(),
                    offset: 0,
                    bytes: vec![7; 100],
                }],
            }),
        };
        let built = build_and_sign(key, &release, &[3; 4000]).unwrap();
        Loaded::check(built.bytes).unwrap()
    }

    /// The display end of a pty, answering until `stop` is set.
    fn display_on_pty(state: PathBuf, stop: Arc<AtomicBool>) -> String {
        let (mut master, slave) = serialport::TTYPort::pair().unwrap();
        let path = slave.name().unwrap();
        drop(slave);
        std::thread::spawn(move || {
            // Like a real port, it stays open after a bundle is accepted (the display refuses any
            // more), until the test is done with it.
            while !stop.load(Ordering::Relaxed) {
                let _ = usb::answer(&mut master, &state);
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        path
    }

    async fn run(model: &mut Model, ctx: &Arc<Ctx>, op: Option<Op>) {
        let result = execute(ctx.clone(), op.expect("an operation")).await;
        model.finish(result, Instant::now());
    }

    /// Picks the package, fills in the details, confirms and runs the install on `port`.
    async fn install(m: &mut Model, ctx: &Arc<Ctx>, loaded: Loaded, port: &str, maker: &str) {
        m.open_install();
        m.finish(Ok(Outcome::PackageLoaded(Box::new(loaded))), Instant::now());
        assert_eq!(m.enrol.stage, EnrolStage::Form, "{:?}", m.notice);
        m.enrol.name.set("Kitchen");
        m.enrol.ssid.set("Home");
        m.enrol.maker.set(maker);
        assert!(m.ask_install(port).is_none());
        let op = m.confirm_yes();
        assert!(matches!(op, Some(Op::Install(_))));
        run(m, ctx, op).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn install_firmware_gives_a_display_its_makers_keys_and_a_locked_one_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("display");
        let hub = hubd::open_hub(
            hubd::config::Config {
                data_dir: dir.path().join("hub"),
                ..Default::default()
            },
            Arc::new(FakeClock::parse("2026-11-17T09:00:00Z")),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(hubd::serve_https(hub.clone(), listener, async {
            let _ = rx.await;
        }));
        let pairing = PairingString {
            host: "127.0.0.1".into(),
            port,
            spki_sha256: hub.identity.spki_sha256,
            secret: hub.new_admin_pairing("test").unwrap(),
        };

        let maker = SigningKey::generate().unwrap().0;
        let recovery = SigningKey::generate().unwrap().0;
        let first = package(&maker, Some(vec![maker.public_key(), recovery.public_key()]));
        let wipe = Arc::new(AtomicBool::new(true));
        let boards: Boards = {
            let (state, first, wipe) = (state.clone(), first.clone(), wipe.clone());
            Arc::new(move |_port: &str| {
                Box::new(SimBoard {
                    state: state.clone(),
                    loaded: first.clone(),
                    wipe: wipe.load(Ordering::Relaxed),
                }) as Box<dyn Board>
            })
        };
        let ctx = Ctx::with_boards(
            Arc::new(MemoryStore::default()),
            dir.path().join("pc"),
            boards,
            Arc::new(OnlyPty),
        );
        let mut m = Model::new(None, "Desk PC");
        m.pairing.set(&pairing.encode());
        let op = m.submit_pairing();
        run(&mut m, &ctx, op).await;
        assert!(m.connected(), "{:?}", m.notice);
        assert!(m.shelf().is_some(), "this hub lists firmware");

        // The official firmware that came with the app goes to the hub as it was checked, with no
        // file to choose.
        m.fw.bundled = Some(crate::firmware::Bundled {
            loaded: first.clone(),
            board: crate::firmware::OFFICIAL_BOARD,
        });
        assert!(!m.bundled_on_hub());
        let op = m.upload_bundled();
        assert!(matches!(op, Some(Op::UploadLoaded { .. })));
        run(&mut m, &ctx, op).await;
        assert!(m.bundled_on_hub(), "{:?}", m.notice);
        assert_eq!(m.firmware_packages().len(), 1);
        assert_eq!(
            m.firmware_packages()[0].package_id,
            first.checked.package_id.to_hex()
        );

        // A display with no keys takes the package's key set and its security counter.
        let stop = Arc::new(AtomicBool::new(false));
        let path = display_on_pty(state.clone(), stop.clone());
        install(&mut m, &ctx, first.clone(), &path, "Kea Displays").await;
        assert!(
            matches!(m.enrol.stage, EnrolStage::Waiting { .. }),
            "{:?}",
            m.notice
        );
        assert!(
            m.notice
                .as_ref()
                .unwrap()
                .title
                .starts_with("Installed \"llm-usage-display\" 2.0.0"),
            "{:?}",
            m.notice
        );
        let keys = store::keys(&state).unwrap();
        assert_eq!(
            keys.trusted_keys,
            [maker.public_key().to_hex(), recovery.public_key().to_hex()]
        );
        assert_eq!(keys.security_floor, 3);
        assert_eq!(store::running_version(&state).unwrap(), "2.0.0");
        // The owner's name for the key is on the hub now.
        assert_eq!(
            m.signer(&maker.public_key().key_id().to_hex()).name(),
            "Kea Displays"
        );

        // The display enrols with what it was sent, and the Displays screen sees it join.
        let mut bundle = usb::load_bundle(&state).expect("the display kept the setup details");
        assert!(bundle.firmware.is_some());
        bundle.hub.hosts.retain(|h| h == "127.0.0.1");
        paired::enrol(&bundle, &state).await.unwrap();
        assert!(matches!(m.enrol.stage, EnrolStage::Waiting { .. }));
        let op = m.refresh();
        run(&mut m, &ctx, op).await;
        assert!(
            matches!(&m.enrol.stage, EnrolStage::Joined { name } if name == "Kitchen"),
            "{:?}",
            m.enrol.stage
        );
        let id = m.displays()[0].id.clone();
        let fw = m.display_firmware(&id, Instant::now()).unwrap();
        assert!(matches!(fw.trust, crate::firmware::Trust::Keys(ref k) if k.len() == 2));
        assert_eq!(fw.version.as_deref(), Some("2.0.0"));
        stop.store(true, Ordering::Relaxed);

        // Factory-reset, then an "install" that never reached the flash, of another maker's
        // package: the display still trusts the first maker, refuses the keys, and the app says so
        // in plain words.
        paired::reset(&state).unwrap();
        wipe.store(false, Ordering::Relaxed);
        let stranger = SigningKey::generate().unwrap().0;
        let stop = Arc::new(AtomicBool::new(false));
        let path = display_on_pty(state.clone(), stop.clone());
        m.close_enrol();
        install(&mut m, &ctx, package(&stranger, None), &path, "Weka Works").await;
        let n = m.notice.as_ref().unwrap();
        assert_eq!(
            n.title,
            "The Display firmware is installed, but the setup details weren't sent"
        );
        assert!(
            n.detail
                .contains("This display trusts another maker's Display firmware")
                && n.detail
                    .contains("Only installing Display firmware over USB, which erases the display"),
            "{}",
            n.detail
        );
        assert_eq!(
            store::keys(&state).unwrap(),
            keys,
            "nothing changed on the display"
        );
        // The owner's name for the stranger's key is saved all the same: the hub keeps it by key
        // id, whether or not any display trusts the key.
        assert!(!n.detail.contains("wasn't saved"), "{}", n.detail);
        assert_eq!(
            m.signer(&stranger.public_key().key_id().to_hex()).name(),
            "Weka Works"
        );
        stop.store(true, Ordering::Relaxed);

        let _ = tx.send(());
        server.await.unwrap().unwrap();
    }
}
