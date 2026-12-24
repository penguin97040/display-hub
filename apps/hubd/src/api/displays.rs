//! Setting up a display and naming it: enrolment secrets, which display used one, and renaming.

use super::*;

impl Hub {
    /// Enrols a display with the code whose hash is `code`, or answers a display that never
    /// received its first answer again. The record of recent enrolments stays locked throughout,
    /// so two retries at once can't both be answered.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn enrol(
        &self,
        s: &Store,
        code: &[u8; 32],
        id: &str,
        token_hash: &[u8; 32],
        info: &DeviceInfo,
        ip: IpAddr,
        now: Timestamp,
    ) -> Result<Enrolment, StoreError> {
        let mut grace = self.enrol_grace();
        grace.retain(|_, g| within_window(g.first_used, now));
        // Check-ins reach the database only now and then, so the latest are in memory.
        let last_seen = |display: &str| self.seen().get(display).map(|seen| seen.at);
        match s
            .enrol_device_seen(code, id, token_hash, info, ip, now, last_seen)?
            .0
        {
            CodeUse::Accepted => {
                grace.insert(
                    *code,
                    EnrolGrace {
                        device: id.to_string(),
                        token_hash: *token_hash,
                        ip,
                        device_type: info.device_type.clone(),
                        hardware_revision: info.hardware_revision.clone(),
                        first_used: now,
                        reissues: 0,
                    },
                );
                Ok(Enrolment::New(id.to_string()))
            }
            CodeUse::Unknown => Ok(Enrolment::Unknown),
            CodeUse::AlreadyUsed => {
                let Some(first) = grace.get_mut(code) else {
                    return Ok(Enrolment::Used);
                };
                if may_reissue(first, ip, info, now)
                    && s.reissue_device(&first.device, &first.token_hash, token_hash, info, ip, now)?
                {
                    first.token_hash = *token_hash;
                    first.reissues += 1;
                    return Ok(Enrolment::Reissued(first.device.clone()));
                }
                // Refused, and the alarm is raised. The record stays: whoever was refused couldn't
                // have been answered anyway, and the display may still retry from its own address.
                Ok(Enrolment::Used)
            }
        }
    }

    /// Issues a one-time enrolment secret for a new display, for the manager or `hubd display-bundle`.
    /// `replaces` is the display it takes the place of, if any: see [`Store::enrol_device`].
    pub fn new_enrolment_grant(
        &self,
        name: &str,
        replaces: Option<&str>,
        by: &str,
    ) -> Result<EnrolmentGrant, StoreError> {
        let name = clean_title(name).unwrap_or_else(|| "Display".into());
        let (_, code) = new_code();
        let now = self.clock.now();
        let expires = now.plus_seconds(CODE_LIFETIME_SECONDS);
        let id = new_id("e");
        let will_replace =
            self.store
                .add_enrolment(&hash(code.expose()), &id, &name, replaces, now, expires)?;
        let to_replace = match replaces {
            Some(old) if will_replace => format!(" to replace {old}"),
            _ => String::new(),
        };
        self.store.audit(
            now,
            "enrolment_issued",
            &format!("{id}: {name} by {by}{to_replace}"),
        )?;
        Ok(EnrolmentGrant {
            id: Some(id),
            secret: code.expose().to_string(),
            expires_at: expires,
            identity: self.identity.info(),
        })
    }
}

pub(super) async fn new_enrolment(
    State(hub): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    body: SignedInJson<NewEnrolment>,
) -> Result<(StatusCode, Json<EnrolmentGrant>), ApiError> {
    let (admin, req) = body.open(&hub, peer.ip(), Role::Admin).await?;
    let h = hub.clone();
    let grant = db(&hub, move |_| {
        h.new_enrolment_grant(&req.name, req.replaces.as_deref(), &admin)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(grant)))
}

/// `GET /v1/admin/enrolments/{id}`: which display used a grant's secret.
pub(super) async fn enrolment(
    State(hub): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<EnrolmentView>, ApiError> {
    authenticate(&hub, &headers, peer.ip(), Role::Admin).await?;
    let grant = id.clone();
    let used_by = db(&hub, move |s| s.enrolment_used_by(&grant))
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(EnrolmentView { id, used_by }))
}

/// `PUT /v1/admin/devices/{id}/name`.
pub(super) async fn rename(
    State(hub): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    body: SignedInJson<DisplayName>,
) -> Result<StatusCode, ApiError> {
    let (admin, req) = body.open(&hub, peer.ip(), Role::Admin).await?;
    let name =
        clean_title(&req.name).ok_or_else(|| ApiError::bad_request("The name needs some printable text."))?;
    let now = hub.clock.now();
    let found = db(&hub, move |s| {
        let found = s.rename_device(&id, &name)?;
        if found {
            s.audit(now, "device_renamed", &format!("{id} as {name} by {admin}"))?;
        }
        Ok(found)
    })
    .await?;
    if found {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found())
    }
}

/// A hub over real HTTPS on loopback, for the tests here and in [`super::firmware`].
#[cfg(test)]
pub(super) mod test_hub {
    use std::path::Path;

    use hub_client::HubClient;
    use hub_core::FakeClock;
    use hub_protocol::pairing::PairingString;
    use tokio::sync::oneshot;

    use super::super::*;

    pub const NOW: &str = "2026-11-17T09:00:00Z";

    pub struct Running {
        pub hub: Arc<Hub>,
        pub port: u16,
        pub client: HubClient,
        pub admin: String,
        stop: oneshot::Sender<()>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Running {
        /// Starts a hub in `dir` and pairs with it.
        pub async fn start(dir: &Path, clock: &FakeClock) -> Running {
            let config = Config {
                data_dir: dir.to_path_buf(),
                ..Config::default()
            };
            let hub = crate::open_hub(config, Arc::new(clock.clone())).unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (stop, stopped) = oneshot::channel();
            let served = hub.clone();
            let task = tokio::spawn(async move {
                crate::serve_https(served, listener, async {
                    let _ = stopped.await;
                })
                .await
                .unwrap();
            });
            let client = HubClient::pinned("127.0.0.1", port, vec![hub.identity.spki_sha256]).unwrap();
            let pairing = PairingString {
                host: "127.0.0.1".into(),
                port,
                spki_sha256: hub.identity.spki_sha256,
                secret: hub.new_admin_pairing("Test computer").unwrap(),
            };
            let admin = client
                .pair(&pairing.secret_text(), "Test computer")
                .await
                .unwrap()
                .admin_token;
            Running {
                hub,
                port,
                client,
                admin,
                stop,
                task,
            }
        }

        /// Enrols a display and returns its id and token.
        pub async fn display(&self, name: &str, info: &DeviceInfo) -> (String, String) {
            let grant = self.client.new_enrolment(&self.admin, name, None).await.unwrap();
            let e = self.client.enrol(&grant.secret, info.clone()).await.unwrap();
            (e.device_id, e.device_token)
        }

        pub async fn stop(self) {
            let _ = self.stop.send(());
            self.task.await.unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use hub_client::ClientError;
    use hub_core::FakeClock;

    use super::super::*;
    use super::test_hub::{Running, NOW};

    fn info() -> DeviceInfo {
        DeviceInfo {
            device_type: "test-display".into(),
            firmware_version: "0.0.0-test".into(),
            hardware_revision: "simulated".into(),
            protocol_version: 1,
            firmware: None,
        }
    }

    fn status<T: std::fmt::Debug>(r: Result<T, ClientError>) -> u16 {
        match r {
            Err(ClientError::Status { status, .. }) => status,
            other => panic!("not a refusal: {other:?}"),
        }
    }

    async fn add_page(r: &Running, title: &str) -> String {
        let new: NewPage = serde_json::from_value(serde_json::json!({
            "title": title, "kind": "text", "source": "manual",
        }))
        .unwrap();
        r.client.add_page(&r.admin, &new).await.unwrap().id
    }

    async fn names(r: &Running) -> Vec<(String, String)> {
        let shown = r.client.displays(&r.admin).await.unwrap();
        shown.into_iter().map(|d| (d.id, d.name)).collect()
    }

    fn audited(r: &Running, event: &str) -> Vec<String> {
        let all = r.hub.store.audit_events(500).unwrap();
        all.into_iter()
            .filter(|(_, e, _)| e == event)
            .map(|(_, _, d)| d)
            .collect()
    }

    #[tokio::test]
    async fn displays_and_helpers_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let r = Running::start(dir.path(), &FakeClock::parse(NOW)).await;
        let c = &r.client;
        let (desk, display) = r.display("Desk", &info()).await;
        let invite = c
            .new_helper(
                &r.admin,
                &NewHelper {
                    label: "Helper".into(),
                    feeds: vec!["weather".into()],
                },
            )
            .await
            .unwrap();
        let helper = c.helper_pair(&invite.secret).await.unwrap().helper_token;
        let maker = r.hub.new_publisher_invite("Maker", "a-1").unwrap();
        let publisher = c.publisher_pair(&maker.secret).await.unwrap().publisher_token;
        let grant = c.new_enrolment(&r.admin, "New", None).await.unwrap().id.unwrap();
        let grants = audited(&r, "enrolment_issued").len();

        for token in [&display, &helper, &publisher] {
            assert_eq!(status(c.rename_display(token, &desk, "Mine").await), 403);
            assert_eq!(status(c.enrolment(token, &grant).await), 403);
            assert_eq!(status(c.new_enrolment(token, "Mine", Some(&desk)).await), 403);
        }
        assert_eq!(status(c.rename_display("nobody", &desk, "Mine").await), 401);
        assert_eq!(status(c.enrolment("nobody", &grant).await), 401);
        assert_eq!(status(c.new_enrolment("nobody", "Mine", Some(&desk)).await), 401);
        assert_eq!(names(&r).await, [(desk, "Desk".to_string())]);
        assert_eq!(audited(&r, "enrolment_issued").len(), grants);
        r.stop().await;
    }

    #[tokio::test]
    async fn a_display_can_be_renamed() {
        let dir = tempfile::tempdir().unwrap();
        let r = Running::start(dir.path(), &FakeClock::parse(NOW)).await;
        let c = &r.client;
        let (desk, token) = r.display("Desk", &info()).await;
        c.rename_display(&r.admin, &desk, "  Kitchen\u{7}  ")
            .await
            .unwrap();
        assert_eq!(names(&r).await, [(desk.clone(), "Kitchen".to_string())]);
        assert_eq!(audited(&r, "device_renamed").len(), 1);
        c.device_snapshot(Some(&token)).await.unwrap();

        assert_eq!(status(c.rename_display(&r.admin, &desk, " \u{7} ").await), 400);
        assert_eq!(status(c.rename_display(&r.admin, "d-none", "Hall").await), 404);
        c.revoke_display(&r.admin, &desk).await.unwrap();
        assert_eq!(status(c.rename_display(&r.admin, &desk, "Hall").await), 404);
        r.stop().await;
    }

    #[tokio::test]
    async fn a_grant_says_which_display_used_it() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::parse(NOW);
        let r = Running::start(dir.path(), &clock).await;
        let c = &r.client;
        let first = c.new_enrolment(&r.admin, "One", None).await.unwrap();
        let second = c.new_enrolment(&r.admin, "Two", None).await.unwrap();
        let (first_id, second_id) = (first.id.unwrap(), second.id.unwrap());
        assert_ne!(first_id, second_id);
        assert_eq!(c.enrolment(&r.admin, &first_id).await.unwrap().used_by, None);

        let e = c.enrol(&first.secret, info()).await.unwrap();
        let view = c.enrolment(&r.admin, &first_id).await.unwrap();
        assert_eq!(
            (view.id, view.used_by),
            (first_id.clone(), Some(e.device_id.clone()))
        );
        // The answer was lost and the display asks again: it is still the same display.
        let again = c.enrol(&first.secret, info()).await.unwrap();
        assert_eq!(again.device_id, e.device_id);
        let view = c.enrolment(&r.admin, &first_id).await.unwrap();
        assert_eq!(view.used_by, Some(e.device_id));

        // One that expired was used by none.
        clock.advance(CODE_LIFETIME_SECONDS);
        assert_eq!(status(c.enrol(&second.secret, info()).await), 401);
        assert_eq!(c.enrolment(&r.admin, &second_id).await.unwrap().used_by, None);
        assert_eq!(status(c.enrolment(&r.admin, "e-none").await), 404);
        // The secret is no id.
        assert_eq!(status(c.enrolment(&r.admin, &first.secret).await), 404);
        r.stop().await;
    }

    #[tokio::test]
    async fn a_replaced_display_goes_only_when_the_new_one_joins() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::parse(NOW);
        let r = Running::start(dir.path(), &clock).await;
        let c = &r.client;
        let (a, b) = (add_page(&r, "A").await, add_page(&r, "B").await);
        let (old, old_token) = r.display("Desk", &info()).await;
        let (other, _) = r.display("Hall", &info()).await;
        c.set_display_pages(&r.admin, &old, vec![b.clone()])
            .await
            .unwrap();

        // Its last check-in, before its firmware is installed again.
        assert_eq!(c.device_snapshot(Some(&old_token)).await.unwrap().pages.len(), 1);
        clock.advance(1);
        let grant = c.new_enrolment(&r.admin, "Whatever", Some(&old)).await.unwrap();
        // Nothing happens to it yet, and it can still be changed. The code is used in the same second.
        assert_eq!(names(&r).await.len(), 2);
        c.rename_display(&r.admin, &old, "Study").await.unwrap();

        let new = c.enrol(&grant.secret, info()).await.unwrap();
        assert_ne!(new.device_id, old);
        assert_eq!(
            names(&r).await,
            [
                (other.clone(), "Hall".to_string()),
                (new.device_id.clone(), "Study".to_string())
            ],
            "the old one is gone, and the new one has the name it had at that moment"
        );
        assert_eq!(
            c.display_pages(&r.admin, &new.device_id).await.unwrap(),
            std::slice::from_ref(&b)
        );
        assert_eq!(c.display_pages(&r.admin, &other).await.unwrap(), [a, b]);
        let e = c.device_snapshot(Some(&old_token)).await.unwrap_err();
        assert_eq!(e.code(), Some(ErrorCode::TokenRevoked));
        assert_eq!(
            audited(&r, "device_replaced"),
            [format!("{old} by {}", new.device_id)]
        );

        // A second try with the code, as when its answer was lost, replaces nothing more.
        let again = c.enrol(&grant.secret, info()).await.unwrap();
        assert_eq!(again.device_id, new.device_id);
        assert_eq!(names(&r).await.len(), 2);
        r.stop().await;
    }

    #[tokio::test]
    async fn a_display_that_checked_in_since_the_code_was_made_is_kept() {
        // When it checked in after the code was made (at once, or later), and whether that check-in
        // had been written to the database by the time the code was used.
        for (after, written) in [(0, false), (0, true), (20, false), (20, true)] {
            let dir = tempfile::tempdir().unwrap();
            let clock = FakeClock::parse(NOW);
            let r = Running::start(dir.path(), &clock).await;
            let c = &r.client;
            let (a, b) = (add_page(&r, "A").await, add_page(&r, "B").await);
            let (old, token) = r.display("Desk", &info()).await;
            c.set_display_pages(&r.admin, &old, vec![b.clone()])
                .await
                .unwrap();
            clock.advance(60);
            let grant = c.new_enrolment(&r.admin, "New", Some(&old)).await.unwrap();
            clock.advance(after);
            c.device_snapshot(Some(&token)).await.unwrap();
            if written {
                r.hub.flush_seen().unwrap();
            }

            let new = c.enrol(&grant.secret, info()).await.unwrap();
            let mut shown = names(&r).await;
            shown.sort_by(|x, y| x.1.cmp(&y.1));
            assert_eq!(
                shown,
                [
                    (old.clone(), "Desk".to_string()),
                    (new.device_id.clone(), "New".to_string())
                ],
                "{after} s after, written: {written}"
            );
            assert_eq!(
                c.device_snapshot(Some(&token)).await.unwrap().pages.len(),
                1,
                "it keeps its access and its page"
            );
            assert_eq!(
                c.display_pages(&r.admin, &old).await.unwrap(),
                std::slice::from_ref(&b)
            );
            assert_eq!(c.display_pages(&r.admin, &new.device_id).await.unwrap(), [a, b]);
            let used = c.enrolment(&r.admin, &grant.id.unwrap()).await.unwrap().used_by;
            assert_eq!(used, Some(new.device_id));
            assert!(audited(&r, "device_replaced").is_empty());
            assert_eq!(audited(&r, "device_kept").len(), 1);
            r.stop().await;
        }
    }

    #[tokio::test]
    async fn a_code_that_expires_changes_nothing_about_the_old_display() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::parse(NOW);
        let r = Running::start(dir.path(), &clock).await;
        let c = &r.client;
        let page = add_page(&r, "A").await;
        let (old, token) = r.display("Desk", &info()).await;
        let grant = c.new_enrolment(&r.admin, "New", Some(&old)).await.unwrap();
        clock.advance(CODE_LIFETIME_SECONDS);
        assert_eq!(status(c.enrol(&grant.secret, info()).await), 401);
        assert_eq!(names(&r).await, [(old.clone(), "Desk".to_string())]);
        assert_eq!(c.display_pages(&r.admin, &old).await.unwrap(), [page]);
        c.device_snapshot(Some(&token)).await.unwrap();
        assert!(audited(&r, "device_replaced").is_empty());
        r.stop().await;
    }

    #[tokio::test]
    async fn a_display_can_join_in_place_of_one_already_removed() {
        let dir = tempfile::tempdir().unwrap();
        let r = Running::start(dir.path(), &FakeClock::parse(NOW)).await;
        let c = &r.client;
        let page = add_page(&r, "A").await;
        let (old, _) = r.display("Desk", &info()).await;
        c.set_display_pages(&r.admin, &old, vec![]).await.unwrap();
        // Removed after the code was made, then before another is.
        let before = c.new_enrolment(&r.admin, "New", Some(&old)).await.unwrap();
        c.revoke_display(&r.admin, &old).await.unwrap();
        let after = c.new_enrolment(&r.admin, "New", Some(&old)).await.unwrap();
        for grant in [before, after] {
            let e = c.enrol(&grant.secret, info()).await.unwrap();
            assert!(names(&r).await.contains(&(e.device_id.clone(), "New".into())));
            assert_eq!(
                c.display_pages(&r.admin, &e.device_id).await.unwrap(),
                std::slice::from_ref(&page)
            );
        }
        r.stop().await;
    }

    #[test]
    fn a_replacement_that_fails_part_way_changes_nothing() {
        let clock = FakeClock::parse(NOW);
        let hub = Hub::new(
            Store::in_memory().unwrap(),
            Arc::new(Identity::generate().unwrap()),
            Arc::new(clock.clone()),
            Config::default(),
        );
        let (s, joined) = (&hub.store, clock.now());
        clock.advance(1);
        let now = clock.now();
        let ip: IpAddr = "192.168.1.20".parse().unwrap();
        s.add_device("d-old", "Desk", &info(), joined).unwrap();
        s.add_device("d-taken", "Hall", &info(), now).unwrap();
        let grant = hub.new_enrolment_grant("New", Some("d-old"), "a-1").unwrap();
        let code = hash(&grant.secret);
        assert!(s
            .enrol_device(&code, "d-taken", &[1; 32], &info(), ip, now)
            .is_err());
        assert!(s.device_active("d-old").unwrap());
        assert_eq!(s.enrolment_used_by(&grant.id.unwrap()).unwrap(), Some(None));
        // The code is still good.
        assert_eq!(
            s.enrol_device(&code, "d-new", &[1; 32], &info(), ip, now)
                .unwrap()
                .0,
            CodeUse::Accepted
        );
        assert!(!s.device_active("d-old").unwrap());
        assert_eq!(s.device("d-new").unwrap().unwrap().name, "Desk");
    }
}
