//! A client for a Display Hub, used by the desktop manager, the display simulator and the usage helper.
//!
//! Every response body is read with a size cap, every request has a timeout, and failures are
//! sorted into kinds a person can act on ([`ClientError`]).

pub mod pin;
pub mod provisioning;
pub mod usb;

use std::time::Duration;

use hub_core::api::*;
use hub_core::Source;
use hub_protocol::device::{DeviceInfo, EnrolRequest, EnrolResponse};
use hub_protocol::limits::MAX_SNAPSHOT_BYTES;
use hub_protocol::{ErrorBody, ReceiveError, Snapshot, PROTOCOL_HEADER, PROTOCOL_VERSION};
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::Serialize;
use url::Url;
use usage::{ManualFigures, NewSubscription, SubscriptionChange, SubscriptionView};

/// The largest response body the client reads from any endpoint but a firmware file. The biggest
/// honest one is the list of pages: 50 pages, each with a design, its figures and its settings at
/// their limits, come to about 460 KB.
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// The time allowed for a firmware upload or download, which can be megabytes over Wi-Fi.
pub const FIRMWARE_TIMEOUT: Duration =
    Duration::from_secs(hub_protocol::limits::FIRMWARE_DOWNLOAD_TIMEOUT_SECONDS);
const TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long an idle connection is kept for reuse. The hub gives up on a quiet connection after about
/// 10 seconds, so this is well under that: a connection that has sat longer may already be dead at
/// the other end (a VPN can lose the close), and is better replaced than tried.
const POOL_IDLE: Duration = Duration::from_secs(4);

/// The usual time allowed for a call, and for opening its connection. Tests use shorter ones.
#[derive(Clone, Copy, Debug)]
struct Waits {
    total: Duration,
    connect: Duration,
}

const WAITS: Waits = Waits {
    total: TIMEOUT,
    connect: CONNECT_TIMEOUT,
};

/// Why a call to the hub failed, in terms a person can act on.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("this address is not allowed: {0}")]
    AddressRefused(String),
    #[error("can't reach the hub: {0}")]
    Unreachable(String),
    /// The host name couldn't be looked up at all (as opposed to a hub that didn't answer).
    #[error("can't find {host} on the network: {detail}")]
    NameNotFound { host: String, detail: String },
    #[error(
        "the server at this address isn't the hub you connected to: its key is different. Someone may \
         be impersonating the hub, so nothing was sent. If you reinstalled the hub, connect again."
    )]
    IdentityMismatch,
    #[error("the hub took too long to answer")]
    Timeout,
    #[error("the hub answered with an error ({status}): {}", .body.as_ref().map(|b| b.error.message.as_str()).unwrap_or("no details"))]
    Status { status: u16, body: Option<ErrorBody> },
    #[error("the hub's answer was larger than {0} bytes")]
    TooLarge(usize),
    #[error(transparent)]
    Snapshot(#[from] ReceiveError),
    #[error("the hub's answer was not understood: {0}")]
    Malformed(String),
    /// Refused before anything was sent, such as figures a usage page can't take. A sentence for
    /// the owner.
    #[error("{0}")]
    Invalid(String),
}

impl ClientError {
    /// Whether the request may have reached the hub at all.
    pub fn is_connection(&self) -> bool {
        matches!(
            self,
            ClientError::Unreachable(_)
                | ClientError::NameNotFound { .. }
                | ClientError::Timeout
                | ClientError::IdentityMismatch
        )
    }

    /// The structured error code, when the hub sent one.
    pub fn code(&self) -> Option<hub_protocol::ErrorCode> {
        match self {
            ClientError::Status { body: Some(b), .. } => Some(b.error.code),
            _ => None,
        }
    }
}

/// A connection to one hub.
#[derive(Clone, Debug)]
pub struct HubClient {
    base: Url,
    http: reqwest::Client,
}

impl HubClient {
    /// Plain HTTP to a hub in development mode on this computer. Any other host is refused, so
    /// this can never send data across a network unencrypted.
    pub fn loopback_dev(base: &str) -> Result<Self, ClientError> {
        Self::loopback_dev_waiting(base, WAITS)
    }

    fn loopback_dev_waiting(base: &str, waits: Waits) -> Result<Self, ClientError> {
        let base = Url::parse(base).map_err(|e| ClientError::AddressRefused(e.to_string()))?;
        let loopback = match base.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
            None => false,
        };
        if base.scheme() != "http" || !loopback {
            return Err(ClientError::AddressRefused(
                "development mode only talks plain HTTP to 127.0.0.1, ::1 or localhost".into(),
            ));
        }
        let http = reqwest::Client::builder()
            // Plain HTTP only. TLS is configured to trust no key at all, so it can never succeed.
            .use_preconfigured_tls(pin::client_config(Vec::new()))
            .timeout(waits.total)
            .connect_timeout(waits.connect)
            .pool_idle_timeout(POOL_IDLE)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| ClientError::Unreachable(e.to_string()))?;
        Ok(Self { base, http })
    }

    /// HTTPS to a hub identified by the SHA-256 of its public key (one, or two during a key change).
    /// Any other server at `host` is refused before anything is sent.
    pub fn pinned(host: &str, port: u16, pins: Vec<[u8; 32]>) -> Result<Self, ClientError> {
        Self::pinned_waiting(host, port, pins, WAITS)
    }

    fn pinned_waiting(host: &str, port: u16, pins: Vec<[u8; 32]>, waits: Waits) -> Result<Self, ClientError> {
        let authority = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        let base = Url::parse(&format!("https://{authority}:{port}/"))
            .map_err(|e| ClientError::AddressRefused(e.to_string()))?;
        if base.host_str().is_none_or(|h| h.is_empty()) {
            return Err(ClientError::AddressRefused(format!(
                "{host:?} isn't a host name or address"
            )));
        }
        let http = reqwest::Client::builder()
            .use_preconfigured_tls(pin::client_config(pins))
            .https_only(true)
            .timeout(waits.total)
            .connect_timeout(waits.connect)
            .pool_idle_timeout(POOL_IDLE)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| ClientError::Unreachable(e.to_string()))?;
        Ok(Self { base, http })
    }

    pub fn base(&self) -> &Url {
        &self.base
    }

    fn url(&self, path: &str) -> Url {
        self.base.join(path).expect("relative API paths always join")
    }

    /// `GET /v1/device/snapshot`, read as a display would.
    pub async fn device_snapshot(&self, token: Option<&str>) -> Result<Snapshot, ClientError> {
        let mut req = self
            .http
            .get(self.url("v1/device/snapshot"))
            .header(PROTOCOL_HEADER, PROTOCOL_VERSION);
        if let Some(t) = token {
            req = req.bearer_auth(t);
        }
        let body = self.send(req, MAX_SNAPSHOT_BYTES).await?;
        Ok(hub_protocol::receive(&body)?)
    }

    /// `GET /v1/health`.
    pub async fn health(&self) -> Result<hub_protocol::Health, ClientError> {
        let body = self.send(self.http.get(self.url("v1/health")), 4096).await?;
        serde_json::from_slice(&body).map_err(|e| ClientError::Malformed(e.to_string()))
    }

    fn request(&self, method: Method, path: &str, token: Option<&str>) -> reqwest::RequestBuilder {
        let mut req = self
            .http
            .request(method, self.url(path))
            .header(PROTOCOL_HEADER, PROTOCOL_VERSION);
        if let Some(t) = token {
            req = req.bearer_auth(t);
        }
        req
    }

    async fn json<T: DeserializeOwned>(&self, req: reqwest::RequestBuilder) -> Result<T, ClientError> {
        let body = self.send(req, MAX_RESPONSE_BYTES).await?;
        serde_json::from_slice(&body).map_err(|e| ClientError::Malformed(e.to_string()))
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<&impl Serialize>,
    ) -> Result<T, ClientError> {
        let mut req = self.request(method, path, Some(token));
        if let Some(b) = body {
            req = req.json(b);
        }
        self.json(req).await
    }

    async fn call_empty(&self, method: Method, path: &str, token: &str) -> Result<(), ClientError> {
        self.send(self.request(method, path, Some(token)), 8192)
            .await
            .map(|_| ())
    }

    // ----- display -----

    /// `POST /v1/device/enrol`: the one-time secret from a provisioning bundle, for a device token.
    pub async fn enrol(&self, secret: &str, device: DeviceInfo) -> Result<EnrolResponse, ClientError> {
        let req = EnrolRequest {
            enrolment_secret: secret.to_string(),
            device,
        };
        self.json(self.request(Method::POST, "v1/device/enrol", None).json(&req))
            .await
    }

    /// `POST /v1/device/heartbeat`.
    pub async fn heartbeat(&self, token: &str, device: &DeviceInfo) -> Result<(), ClientError> {
        self.send(
            self.request(Method::POST, "v1/device/heartbeat", Some(token))
                .json(device),
            8192,
        )
        .await
        .map(|_| ())
    }

    // ----- admin -----

    /// `POST /v1/admin/pair`: the secret from a pairing string, for an admin token.
    pub async fn pair(&self, secret: &str, label: &str) -> Result<PairResponse, ClientError> {
        let req = PairRequest {
            secret: secret.to_string(),
            label: label.to_string(),
        };
        self.json(self.request(Method::POST, "v1/admin/pair", None).json(&req))
            .await
    }

    pub async fn status(&self, token: &str) -> Result<HubStatus, ClientError> {
        self.call(Method::GET, "v1/admin/status", token, None::<&()>)
            .await
    }

    // ----- pages -----

    pub async fn pages(&self, token: &str) -> Result<Vec<PageView>, ClientError> {
        self.call(Method::GET, "v1/admin/pages", token, None::<&()>).await
    }

    pub async fn page(&self, token: &str, id: &str) -> Result<PageView, ClientError> {
        self.call(
            Method::GET,
            &format!("v1/admin/pages/{}", seg(id)),
            token,
            None::<&()>,
        )
        .await
    }

    pub async fn add_page(&self, token: &str, new: &NewPage) -> Result<PageView, ClientError> {
        self.call(Method::POST, "v1/admin/pages", token, Some(new)).await
    }

    pub async fn change_page(
        &self,
        token: &str,
        id: &str,
        change: &PageChange,
    ) -> Result<PageView, ClientError> {
        self.call(
            Method::PATCH,
            &format!("v1/admin/pages/{}", seg(id)),
            token,
            Some(change),
        )
        .await
    }

    pub async fn remove_page(&self, token: &str, id: &str) -> Result<(), ClientError> {
        self.call_empty(Method::DELETE, &format!("v1/admin/pages/{}", seg(id)), token)
            .await
    }

    /// Sets the shared page order. `ids` must name every page exactly once.
    pub async fn reorder_pages(&self, token: &str, ids: Vec<String>) -> Result<Vec<PageView>, ClientError> {
        self.call(Method::PUT, "v1/admin/pages/order", token, Some(&Order { ids }))
            .await
    }

    /// Sets what a manual or demo page shows.
    pub async fn set_page_content(
        &self,
        token: &str,
        id: &str,
        content: &PageContentInput,
    ) -> Result<PageView, ClientError> {
        self.call(
            Method::PUT,
            &format!("v1/admin/pages/{}/content", seg(id)),
            token,
            Some(content),
        )
        .await
    }

    /// The pages a display shows, in page order.
    pub async fn display_pages(&self, token: &str, display: &str) -> Result<Vec<String>, ClientError> {
        let p: DisplayPages = self
            .call(
                Method::GET,
                &format!("v1/admin/devices/{}/pages", seg(display)),
                token,
                None::<&()>,
            )
            .await?;
        Ok(p.ids)
    }

    pub async fn set_display_pages(
        &self,
        token: &str,
        display: &str,
        ids: Vec<String>,
    ) -> Result<Vec<String>, ClientError> {
        let p: DisplayPages = self
            .call(
                Method::PUT,
                &format!("v1/admin/devices/{}/pages", seg(display)),
                token,
                Some(&DisplayPages { ids }),
            )
            .await?;
        Ok(p.ids)
    }

    /// Adds a page of any kind. A demo usage page is given its service's sample figures, which the
    /// hub doesn't make up itself. If that fails, the page is removed again so none is left with no
    /// figures; if removing fails too, the first error is the one reported.
    pub async fn add_page_with_samples(&self, token: &str, new: &NewPage) -> Result<PageView, ClientError> {
        let page = self.add_page(token, new).await?;
        let Some(samples) = sample_content(&page) else {
            return Ok(page);
        };
        match self.set_page_content(token, &page.id, &samples).await {
            Ok(view) => Ok(view),
            Err(e) => {
                let _ = self.remove_page(token, &page.id).await;
                Err(e)
            }
        }
    }

    /// Changes a page. One that becomes a demo usage page is given the sample figures; one that
    /// already was keeps what it has.
    pub async fn change_page_with_samples(
        &self,
        token: &str,
        id: &str,
        change: &PageChange,
    ) -> Result<PageView, ClientError> {
        let page = self.change_page(token, id, change).await?;
        match sample_content(&page) {
            Some(samples) => self.set_page_content(token, id, &samples).await,
            None => Ok(page),
        }
    }

    // ----- usage pages, as the manager shows them -----

    /// The usage pages (meter pages of a known service), in order. Other pages are left out.
    pub async fn subscriptions(&self, token: &str) -> Result<Vec<SubscriptionView>, ClientError> {
        Ok(self
            .pages(token)
            .await?
            .iter()
            .filter_map(SubscriptionView::from_page)
            .collect())
    }

    /// Adds a usage page. A demo one is given the service's sample figures.
    pub async fn add_subscription(
        &self,
        token: &str,
        new: &NewSubscription,
    ) -> Result<SubscriptionView, ClientError> {
        as_usage(self.add_page_with_samples(token, &new.to_new_page()).await?)
    }

    /// Gives a demo usage page its service's sample figures.
    async fn set_demo(
        &self,
        token: &str,
        id: &str,
        service: usage::Service,
    ) -> Result<SubscriptionView, ClientError> {
        as_usage(
            self.set_page_content(token, id, &usage::provider::demo_content(service))
                .await?,
        )
    }

    pub async fn change_subscription(
        &self,
        token: &str,
        id: &str,
        change: &SubscriptionChange,
    ) -> Result<SubscriptionView, ClientError> {
        let to_demo = change.source == Some(Source::Demo);
        let change = PageChange {
            title: change.title.clone(),
            source: change.source,
            stale_after_seconds: None,
            settings: None,
            design: None,
            template: None,
            content: None,
        };
        let page = self.change_page(token, id, &change).await?;
        let view = as_usage(page)?;
        // A page that becomes demo is given the sample figures; one that already was keeps them.
        if to_demo && view.data.is_none() {
            return self.set_demo(token, id, view.service).await;
        }
        Ok(view)
    }

    pub async fn remove_subscription(&self, token: &str, id: &str) -> Result<(), ClientError> {
        self.remove_page(token, id).await
    }

    /// Puts the usage pages in the order of `ids`. Other pages keep their places.
    pub async fn reorder(&self, token: &str, ids: Vec<String>) -> Result<Vec<SubscriptionView>, ClientError> {
        let all = self.pages(token).await?;
        let mut wanted = ids.into_iter();
        let mut order: Vec<String> = all
            .iter()
            .map(|p| match usage::usage_service(p) {
                Some(_) => wanted.next().unwrap_or_else(|| p.id.clone()),
                None => p.id.clone(),
            })
            .collect();
        // Anything left over makes the order wrong, and the hub says so.
        order.extend(wanted);
        Ok(self
            .reorder_pages(token, order)
            .await?
            .iter()
            .filter_map(SubscriptionView::from_page)
            .collect())
    }

    /// Typed-in figures for a usage page, as its meter. A window the service doesn't have, a window
    /// listed twice or a share out of range is refused before anything is sent, with a sentence
    /// saying which ([`usage::clean_figures`]).
    pub async fn set_manual(
        &self,
        token: &str,
        id: &str,
        figures: &ManualFigures,
    ) -> Result<SubscriptionView, ClientError> {
        let service = as_usage(self.page(token, id).await?)?.service;
        let content = figures.to_content(service).map_err(ClientError::Invalid)?;
        as_usage(self.set_page_content(token, id, &content).await?)
    }

    pub async fn displays(&self, token: &str) -> Result<Vec<DisplayView>, ClientError> {
        self.call(Method::GET, "v1/admin/devices", token, None::<&()>)
            .await
    }

    pub async fn revoke_display(&self, token: &str, id: &str) -> Result<(), ClientError> {
        self.call_empty(Method::DELETE, &format!("v1/admin/devices/{}", seg(id)), token)
            .await
    }

    /// `PUT /v1/admin/devices/{id}/name`.
    pub async fn rename_display(&self, token: &str, id: &str, name: &str) -> Result<(), ClientError> {
        let body = DisplayName {
            name: name.to_string(),
        };
        self.send(
            self.request(
                Method::PUT,
                &format!("v1/admin/devices/{}/name", seg(id)),
                Some(token),
            )
            .json(&body),
            8192,
        )
        .await
        .map(|_| ())
    }

    /// `POST /v1/admin/enrolments`. `replaces` is the id of a display that the new one takes the
    /// place of, once it has used the secret.
    pub async fn new_enrolment(
        &self,
        token: &str,
        name: &str,
        replaces: Option<&str>,
    ) -> Result<EnrolmentGrant, ClientError> {
        self.call(
            Method::POST,
            "v1/admin/enrolments",
            token,
            Some(&NewEnrolment {
                name: name.to_string(),
                replaces: replaces.map(str::to_string),
            }),
        )
        .await
    }

    /// `GET /v1/admin/enrolments/{id}`: which display used a grant's secret, by the grant's id.
    pub async fn enrolment(&self, token: &str, id: &str) -> Result<EnrolmentView, ClientError> {
        self.call(
            Method::GET,
            &format!("v1/admin/enrolments/{}", seg(id)),
            token,
            None::<&()>,
        )
        .await
    }

    /// The first pages of all, as a display that shows every page would receive them.
    pub async fn preview_snapshot(&self, token: &str) -> Result<Snapshot, ClientError> {
        self.call(Method::GET, "v1/admin/preview-snapshot", token, None::<&()>)
            .await
    }

    /// What one display receives now: its first ticked pages.
    pub async fn preview_display_snapshot(
        &self,
        token: &str,
        display: &str,
    ) -> Result<Snapshot, ClientError> {
        self.call(
            Method::GET,
            &format!("v1/admin/preview-snapshot?display={}", seg(display)),
            token,
            None::<&()>,
        )
        .await
    }

    pub async fn new_helper(&self, token: &str, new: &NewHelper) -> Result<HelperInvite, ClientError> {
        self.call(Method::POST, "v1/admin/helpers", token, Some(new))
            .await
    }

    pub async fn helpers(&self, token: &str) -> Result<Vec<HelperView>, ClientError> {
        self.call(Method::GET, "v1/admin/helpers", token, None::<&()>)
            .await
    }

    pub async fn revoke_helper(&self, token: &str, id: &str) -> Result<(), ClientError> {
        self.call_empty(Method::DELETE, &format!("v1/admin/helpers/{}", seg(id)), token)
            .await
    }

    // ----- helper -----

    /// `POST /v1/helper/pair`: the secret from a helper string, for a helper token.
    pub async fn helper_pair(&self, secret: &str) -> Result<HelperPairResponse, ClientError> {
        let req = HelperPairRequest {
            secret: secret.to_string(),
        };
        self.json(self.request(Method::POST, "v1/helper/pair", None).json(&req))
            .await
    }

    /// `PUT /v1/helper/feeds/{feed}`: a page body for the feed's helper pages.
    pub async fn put_feed(
        &self,
        token: &str,
        feed: &str,
        content: &FeedContent,
    ) -> Result<FeedAccepted, ClientError> {
        self.call(
            Method::PUT,
            &format!("v1/helper/feeds/{}", seg(feed)),
            token,
            Some(content),
        )
        .await
    }

    /// `GET /v1/helper/feeds/{feed}/settings`: the template and settings of the feed's helper pages.
    pub async fn feed_settings(&self, token: &str, feed: &str) -> Result<FeedSettings, ClientError> {
        self.call(
            Method::GET,
            &format!("v1/helper/feeds/{}/settings", seg(feed)),
            token,
            None::<&()>,
        )
        .await
    }

    // ----- firmware (`docs/firmware-updates.md`) -----

    /// Uploads a package, as an admin (`publisher` false) or a publisher. The hub checks it before
    /// keeping it. `true` with the package's description when it is new, `false` when the hub already
    /// had it (the same file, or the same release signed again). The description's `evicted` names
    /// the package the hub removed to make room, if it removed one.
    async fn upload_to(
        &self,
        path: &str,
        token: &str,
        package: Vec<u8>,
    ) -> Result<(FirmwarePackageView, bool), ClientError> {
        let req = self
            .request(Method::POST, path, Some(token))
            .timeout(FIRMWARE_TIMEOUT)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(package);
        let resp = req.send().await.map_err(classify)?;
        let status = resp.status();
        if !status.is_success() {
            let body = read_capped(resp, 8192).await.ok();
            return Err(ClientError::Status {
                status: status.as_u16(),
                body: body.and_then(|b| serde_json::from_slice::<ErrorBody>(&b).ok()),
            });
        }
        let body = read_capped(resp, MAX_RESPONSE_BYTES).await?;
        let view = serde_json::from_slice(&body).map_err(|e| ClientError::Malformed(e.to_string()))?;
        Ok((view, status == reqwest::StatusCode::CREATED))
    }

    /// `POST /v1/admin/firmware`.
    pub async fn upload_firmware(
        &self,
        token: &str,
        package: Vec<u8>,
    ) -> Result<(FirmwarePackageView, bool), ClientError> {
        self.upload_to("v1/admin/firmware", token, package).await
    }

    /// `GET /v1/admin/firmware`: every package, with the displays each is on offer to.
    pub async fn firmware_packages(&self, token: &str) -> Result<Vec<FirmwarePackageView>, ClientError> {
        self.call(Method::GET, "v1/admin/firmware", token, None::<&()>)
            .await
    }

    /// `GET /v1/admin/firmware/{package_id}/file`: the whole package, for a USB install.
    pub async fn firmware_file(&self, token: &str, package_id: &str) -> Result<Vec<u8>, ClientError> {
        let req = self
            .request(
                Method::GET,
                &format!("v1/admin/firmware/{}/file", seg(package_id)),
                Some(token),
            )
            .timeout(FIRMWARE_TIMEOUT);
        self.send(req, hub_protocol::limits::MAX_FIRMWARE_PACKAGE_BYTES as usize)
            .await
    }

    /// `DELETE /v1/admin/firmware/{package_id}`: also cancels its open offers.
    pub async fn delete_firmware(&self, token: &str, package_id: &str) -> Result<(), ClientError> {
        self.call_empty(
            Method::DELETE,
            &format!("v1/admin/firmware/{}", seg(package_id)),
            token,
        )
        .await
    }

    /// `PUT /v1/admin/devices/{id}/firmware-update`: the **Update** button. Replaces any open offer.
    pub async fn offer_firmware(
        &self,
        token: &str,
        display: &str,
        package_id: &str,
    ) -> Result<FirmwareOfferView, ClientError> {
        self.call(
            Method::PUT,
            &format!("v1/admin/devices/{}/firmware-update", seg(display)),
            token,
            Some(&FirmwareOfferRequest {
                package_id: package_id.to_string(),
            }),
        )
        .await
    }

    /// `DELETE /v1/admin/devices/{id}/firmware-update`.
    pub async fn cancel_firmware_offer(&self, token: &str, display: &str) -> Result<(), ClientError> {
        self.call_empty(
            Method::DELETE,
            &format!("v1/admin/devices/{}/firmware-update", seg(display)),
            token,
        )
        .await
    }

    /// `GET /v1/admin/firmware/signers`: the owner's labels for signing keys.
    pub async fn firmware_signers(&self, token: &str) -> Result<Vec<SignerView>, ClientError> {
        self.call(Method::GET, "v1/admin/firmware/signers", token, None::<&()>)
            .await
    }

    pub async fn set_signer_label(
        &self,
        token: &str,
        key_id: &str,
        label: &str,
    ) -> Result<SignerView, ClientError> {
        self.call(
            Method::PUT,
            &format!("v1/admin/firmware/signers/{}", seg(key_id)),
            token,
            Some(&SignerLabel {
                label: label.to_string(),
            }),
        )
        .await
    }

    pub async fn remove_signer_label(&self, token: &str, key_id: &str) -> Result<(), ClientError> {
        self.call_empty(
            Method::DELETE,
            &format!("v1/admin/firmware/signers/{}", seg(key_id)),
            token,
        )
        .await
    }

    pub async fn publishers(&self, token: &str) -> Result<Vec<PublisherView>, ClientError> {
        self.call(Method::GET, "v1/admin/publishers", token, None::<&()>)
            .await
    }

    /// `POST /v1/admin/publishers`: a one-time secret for `hub-firmware login`.
    pub async fn new_publisher(&self, token: &str, label: &str) -> Result<PublisherInvite, ClientError> {
        self.call(
            Method::POST,
            "v1/admin/publishers",
            token,
            Some(&NewPublisher {
                label: label.to_string(),
            }),
        )
        .await
    }

    pub async fn revoke_publisher(&self, token: &str, id: &str) -> Result<(), ClientError> {
        self.call_empty(Method::DELETE, &format!("v1/admin/publishers/{}", seg(id)), token)
            .await
    }

    // ----- publisher -----

    /// `POST /v1/publisher/pair`: the secret from a publisher string, for a publisher token.
    pub async fn publisher_pair(&self, secret: &str) -> Result<PublisherPairResponse, ClientError> {
        let req = PublisherPairRequest {
            secret: secret.to_string(),
        };
        self.json(self.request(Method::POST, "v1/publisher/pair", None).json(&req))
            .await
    }

    /// `POST /v1/publisher/firmware`.
    pub async fn publisher_upload(
        &self,
        token: &str,
        package: Vec<u8>,
    ) -> Result<(FirmwarePackageView, bool), ClientError> {
        self.upload_to("v1/publisher/firmware", token, package).await
    }

    /// `GET /v1/publisher/firmware`: the packages on the hub, without the displays they are offered to.
    pub async fn publisher_packages(&self, token: &str) -> Result<Vec<FirmwarePackageView>, ClientError> {
        self.call(Method::GET, "v1/publisher/firmware", token, None::<&()>)
            .await
    }

    // ----- display firmware -----

    /// `GET /v1/device/firmware/{package_id}`, as a display makes it: the update form, with what the
    /// hub said about its length and encoding.
    pub async fn firmware_download(
        &self,
        token: &str,
        package_id: &str,
    ) -> Result<FirmwareDownload, ClientError> {
        let req = self
            .request(
                Method::GET,
                &format!("v1/device/firmware/{}", seg(package_id)),
                Some(token),
            )
            .timeout(FIRMWARE_TIMEOUT);
        let resp = req.send().await.map_err(classify)?;
        let status = resp.status();
        if !status.is_success() {
            let body = read_capped(resp, 8192).await.ok();
            return Err(ClientError::Status {
                status: status.as_u16(),
                body: body.and_then(|b| serde_json::from_slice::<ErrorBody>(&b).ok()),
            });
        }
        let header = |name: reqwest::header::HeaderName| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let content_length = header(reqwest::header::CONTENT_LENGTH).and_then(|v| v.parse().ok());
        let transfer_encoding = header(reqwest::header::TRANSFER_ENCODING);
        let content_encoding = header(reqwest::header::CONTENT_ENCODING);
        let content_type = header(reqwest::header::CONTENT_TYPE);
        let bytes = read_capped(resp, hub_protocol::limits::MAX_FIRMWARE_UPDATE_BYTES as usize).await?;
        Ok(FirmwareDownload {
            bytes,
            content_length,
            transfer_encoding,
            content_encoding,
            content_type,
        })
    }

    /// `GET /v1/device/firmware/{package_id}`, read a piece at a time, as a display reads it: it checks
    /// the `Content-Length` before reading anything, and the header and manifest before it writes the
    /// image. Nothing is buffered here, and no limit is applied: the caller decides how much to read
    /// and how long to wait for each piece.
    pub async fn firmware_stream(
        &self,
        token: &str,
        package_id: &str,
    ) -> Result<FirmwareStream, ClientError> {
        let req = self
            .request(
                Method::GET,
                &format!("v1/device/firmware/{}", seg(package_id)),
                Some(token),
            )
            .timeout(FIRMWARE_TIMEOUT);
        let resp = req.send().await.map_err(classify)?;
        let status = resp.status();
        if !status.is_success() {
            let body = read_capped(resp, 8192).await.ok();
            return Err(ClientError::Status {
                status: status.as_u16(),
                body: body.and_then(|b| serde_json::from_slice::<ErrorBody>(&b).ok()),
            });
        }
        let content_length = resp
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok());
        Ok(FirmwareStream { resp, content_length })
    }

    /// `POST /v1/device/firmware/report`.
    pub async fn firmware_report(
        &self,
        token: &str,
        report: &hub_protocol::firmware::FirmwareReport,
    ) -> Result<(), ClientError> {
        self.send(
            self.request(Method::POST, "v1/device/firmware/report", Some(token))
                .json(report),
            8192,
        )
        .await
        .map(|_| ())
    }

    /// Sends a request, and a plain read (a GET with no body) is sent once more if its connection was
    /// lost on the way, as a VPN or Wi-Fi hiccup can do. A connection that failed is dropped, never
    /// reused, so the second try opens a new one. A read that got no answer in time is sent again
    /// only with the usual short timeout: a long download that stalled isn't made to wait twice.
    /// Nothing is sent again when nothing answers at the address (the connection ran out of time, was
    /// refused or found no way there), so a hub that is turned off costs one wait, not two. Anything
    /// else, a changed hub key and a refusal from the hub included, is reported as it was.
    async fn execute(&self, req: reqwest::RequestBuilder) -> Result<reqwest::Response, ClientError> {
        let req = req.build().map_err(classify)?;
        let short = req.timeout().is_none();
        let again = (req.method() == Method::GET && req.body().is_none())
            .then(|| req.try_clone())
            .flatten();
        match (self.http.execute(req).await, again) {
            (Err(e), Some(again)) if worth_retrying(&e, short) => {
                self.http.execute(again).await.map_err(classify)
            }
            (r, _) => r.map_err(classify),
        }
    }

    /// Sends a request and reads at most `cap` bytes of a successful body.
    async fn send(&self, req: reqwest::RequestBuilder, cap: usize) -> Result<Vec<u8>, ClientError> {
        let resp = self.execute(req).await?;
        let status = resp.status();
        if !status.is_success() {
            let body = read_capped(resp, 8192).await.ok();
            let parsed = body.and_then(|b| serde_json::from_slice::<ErrorBody>(&b).ok());
            return Err(ClientError::Status {
                status: status.as_u16(),
                body: parsed,
            });
        }
        read_capped(resp, cap).await
    }
}

/// A firmware download, with the headers a display checks.
#[derive(Clone, Debug)]
pub struct FirmwareDownload {
    pub bytes: Vec<u8>,
    pub content_length: Option<u64>,
    pub transfer_encoding: Option<String>,
    pub content_encoding: Option<String>,
    pub content_type: Option<String>,
}

/// A firmware download being read, from [`HubClient::firmware_stream`].
#[derive(Debug)]
pub struct FirmwareStream {
    resp: reqwest::Response,
    /// The response's `Content-Length`, if it had one.
    pub content_length: Option<u64>,
}

impl FirmwareStream {
    /// The next piece of the body, as it arrives, or `None` once the body has ended.
    pub async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
        Ok(self.resp.chunk().await.map_err(classify)?.map(|b| b.to_vec()))
    }
}

async fn read_capped(mut resp: reqwest::Response, cap: usize) -> Result<Vec<u8>, ClientError> {
    if resp.content_length().is_some_and(|n| n as usize > cap) {
        return Err(ClientError::TooLarge(cap));
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(classify)? {
        if out.len() + chunk.len() > cap {
            return Err(ClientError::TooLarge(cap));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Whether a plain read that failed is worth sending once more, on a new connection.
fn worth_retrying(e: &reqwest::Error, short: bool) -> bool {
    match class_of(e) {
        // Out of time while connecting means nothing answered: another try would only wait again.
        ClientError::Timeout => short && !e.is_connect(),
        ClientError::Unreachable(_) => !(e.is_connect() && nothing_there(e)),
        _ => false,
    }
}

/// Whether a connection failed because nothing at the address takes it: refused, or no way there.
/// A connection dropped part way through opening, as a VPN can do, isn't one of these.
fn nothing_there(e: &(dyn std::error::Error + 'static)) -> bool {
    use std::io::ErrorKind;
    let mut src = e.source();
    while let Some(s) = src {
        if let Some(io) = s.downcast_ref::<std::io::Error>() {
            if matches!(
                io.kind(),
                ErrorKind::ConnectionRefused
                    | ErrorKind::HostUnreachable
                    | ErrorKind::NetworkUnreachable
                    | ErrorKind::AddrNotAvailable
            ) {
                return true;
            }
        }
        src = s.source();
    }
    false
}

fn classify(e: reqwest::Error) -> ClientError {
    class_of(&e)
}

fn class_of(e: &reqwest::Error) -> ClientError {
    if e.is_timeout() {
        ClientError::Timeout
    } else {
        // reqwest's messages name the URL, which holds no credentials here (they go in headers).
        let mut msg = e.to_string();
        let dns = is_dns_failure(e);
        let mut src = std::error::Error::source(e);
        while let Some(s) = src {
            msg = format!("{msg}: {s}");
            src = s.source();
        }
        if msg.contains(pin::MISMATCH) {
            ClientError::IdentityMismatch
        } else if dns {
            let host = e
                .url()
                .and_then(|u| u.host_str())
                .unwrap_or("the hub")
                .to_string();
            ClientError::NameNotFound { host, detail: msg }
        } else {
            ClientError::Unreachable(msg)
        }
    }
}

/// Whether a failed lookup is in the error's chain. hyper-util wraps one as a connect error whose own
/// message is "dns error"; the cause under it is worded differently on Windows and Unix, so only that
/// wrapper is matched.
fn is_dns_failure(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut src = e.source();
    while let Some(s) = src {
        if s.to_string() == "dns error" {
            return true;
        }
        src = s.source();
    }
    false
}

/// The sample figures a page needs, if it is a demo usage page with nothing stored yet.
fn sample_content(page: &PageView) -> Option<PageContentInput> {
    if page.source != Source::Demo || page.content.is_some() {
        return None;
    }
    usage::usage_service(page).map(usage::provider::demo_content)
}

/// A page the hub answered with, as a usage page.
fn as_usage(page: PageView) -> Result<SubscriptionView, ClientError> {
    SubscriptionView::from_page(&page)
        .ok_or_else(|| ClientError::Malformed(format!("page {:?} isn't a usage page", page.id)))
}

/// A path segment, percent-encoded so an id can't change the path.
fn seg(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stands in for hyper-util's connect error, which wraps a failed lookup.
    #[derive(Debug)]
    struct Wrapper(&'static str, Option<Box<dyn std::error::Error + 'static>>);
    impl std::fmt::Display for Wrapper {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.0)
        }
    }
    impl std::error::Error for Wrapper {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.1.as_deref()
        }
    }

    #[test]
    fn a_failed_name_lookup_is_told_apart_from_other_connection_failures() {
        let io = |m: &str| Box::new(std::io::Error::other(m.to_string())) as Box<dyn std::error::Error>;
        // Unix and Windows word the cause differently; the wrapper is what counts.
        for cause in [
            "failed to lookup address information: Name or service not known",
            "No such host is known. (os error 11001)",
        ] {
            let chain = Wrapper(
                "client error (Connect)",
                Some(Box::new(Wrapper("dns error", Some(io(cause))))),
            );
            assert!(is_dns_failure(&chain), "{cause}");
        }
        let refused = Wrapper(
            "client error (Connect)",
            Some(Box::new(Wrapper(
                "tcp connect error",
                Some(io("Connection refused")),
            ))),
        );
        assert!(!is_dns_failure(&refused));
    }

    #[test]
    fn dev_mode_refuses_anything_but_loopback_http() {
        for ok in ["http://127.0.0.1:8080/", "http://localhost:1/", "http://[::1]:9/"] {
            assert!(HubClient::loopback_dev(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://192.168.1.5:8080/",
            "https://127.0.0.1/",
            "http://example.com/",
            "file:///x",
        ] {
            assert!(
                matches!(HubClient::loopback_dev(bad), Err(ClientError::AddressRefused(_))),
                "{bad}"
            );
        }
    }

    // ---- sending a read again ----------------------------------------------------------------------

    const QUICK: Waits = Waits {
        total: Duration::from_millis(400),
        connect: Duration::from_millis(400),
    };

    /// A server on this computer that answers `v1/health` in plain HTTP, but takes the first `hold`
    /// connections and never answers them. Returns its port and its count of connections.
    async fn server_that_holds(hold: usize) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::Ordering;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = seen.clone();
        tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let Ok((mut conn, _)) = listener.accept().await else {
                    return;
                };
                if count.fetch_add(1, Ordering::SeqCst) < hold {
                    held.push(conn);
                    continue;
                }
                tokio::spawn(async move {
                    let mut got = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                        match conn.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => got.extend_from_slice(&buf[..n]),
                        }
                    }
                    let body = br#"{"status":"ok","protocol_versions":[1]}"#;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = conn.write_all(head.as_bytes()).await;
                    let _ = conn.write_all(body).await;
                });
            }
        });
        (port, seen)
    }

    fn dev_client(port: u16) -> HubClient {
        HubClient::loopback_dev_waiting(&format!("http://127.0.0.1:{port}/"), QUICK).unwrap()
    }

    #[tokio::test]
    async fn a_read_that_got_no_answer_in_time_is_sent_once_more() {
        let (port, seen) = server_that_holds(1).await;
        let health = dev_client(port)
            .health()
            .await
            .expect("the second connection answers");
        assert_eq!(health.status, "ok");
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_read_that_gets_no_answer_twice_is_not_sent_a_third_time() {
        let (port, seen) = server_that_holds(usize::MAX).await;
        assert!(matches!(
            dev_client(port).health().await,
            Err(ClientError::Timeout)
        ));
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_read_with_its_own_long_timeout_is_not_sent_again_when_it_runs_out() {
        let (port, seen) = server_that_holds(usize::MAX).await;
        let c = dev_client(port);
        let req = c.http.get(c.url("v1/health")).timeout(Duration::from_millis(300));
        assert!(matches!(c.execute(req).await, Err(ClientError::Timeout)));
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_connection_that_runs_out_of_time_opening_is_not_tried_again() {
        // The server takes the connection but never answers the TLS greeting, so opening it runs
        // out of time, as it does for a hub that is turned off.
        let (port, seen) = server_that_holds(usize::MAX).await;
        let c = HubClient::pinned_waiting(
            "127.0.0.1",
            port,
            vec![[0; 32]],
            Waits {
                total: Duration::from_secs(5),
                connect: Duration::from_millis(300),
            },
        )
        .unwrap();
        let started = std::time::Instant::now();
        assert!(matches!(c.health().await, Err(ClientError::Timeout)));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "one wait, not the full timeout"
        );
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_refused_connection_is_not_tried_again() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        // As in the app, the connect wait is well under the wait for the whole call, so a
        // connect that runs out of time is always reported as one. With the two waits equal,
        // either could end first.
        let waits = Waits {
            total: Duration::from_secs(5),
            connect: Duration::from_millis(300),
        };
        let c = HubClient::loopback_dev_waiting(&format!("http://127.0.0.1:{port}/"), waits).unwrap();
        let e = c.http.get(c.url("v1/health")).send().await.unwrap_err();
        // Linux refuses at once. Windows tries a closed port again for about 2 s before it
        // refuses, so with this test's short connect wait the same thing ends as a connect
        // timeout. Neither is sent again.
        assert!(
            matches!(class_of(&e), ClientError::Unreachable(_))
                || (e.is_connect() && matches!(class_of(&e), ClientError::Timeout)),
            "{e:?}"
        );
        assert!(!worth_retrying(&e, true));
    }
}
