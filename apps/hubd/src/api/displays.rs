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
        match s.enrol_device(code, id, token_hash, info, ip, now)?.0 {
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
    /// `replaces` is the display it takes the place of, if any.
    pub fn new_enrolment_grant(
        &self,
        name: &str,
        replaces: Option<&str>,
        by: &str,
    ) -> Result<EnrolmentGrant, StoreError> {
        // Not kept yet.
        let _ = replaces;
        let name = clean_title(name).unwrap_or_else(|| "Display".into());
        let (_, code) = new_code();
        let now = self.clock.now();
        let expires = now.plus_seconds(CODE_LIFETIME_SECONDS);
        self.store
            .add_code(&hash(code.expose()), "device-enrol", &name, now, expires)?;
        self.store
            .audit(now, "enrolment_issued", &format!("{name} by {by}"))?;
        Ok(EnrolmentGrant {
            id: None,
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
    Path(_id): Path<String>,
) -> Result<Json<EnrolmentView>, ApiError> {
    authenticate(&hub, &headers, peer.ip(), Role::Admin).await?;
    // Not written yet: no grant has an id.
    Err(ApiError::not_found())
}

/// `PUT /v1/admin/devices/{id}/name`.
pub(super) async fn rename(
    State(hub): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(_id): Path<String>,
    body: SignedInJson<DisplayName>,
) -> Result<StatusCode, ApiError> {
    let _ = body.open(&hub, peer.ip(), Role::Admin).await?;
    // Not written yet: as from a hub without this route.
    Err(ApiError::not_found())
}
