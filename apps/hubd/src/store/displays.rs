//! Setting up, naming and removing displays: one-time codes, enrolment, and taking a display off the
//! hub.

use hub_protocol::device::DeviceInfo;
use hub_protocol::Timestamp;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use super::{firmware, insert_audit, insert_credential, CodeUse, Store, StoreError};
use crate::secret::Role;

/// Marks a code used, within the caller's transaction: see [`Store::use_code`].
fn take_code(
    conn: &Connection,
    hash: &[u8; 32],
    purpose: &str,
    now: Timestamp,
) -> Result<(CodeUse, Option<String>), StoreError> {
    let row: Option<(i64, Option<i64>, String)> = conn
        .query_row(
            "SELECT expires_at, used_at, label FROM one_time_codes WHERE code_hash = ?1 AND purpose = ?2",
            params![&hash[..], purpose],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(match row {
        None => (CodeUse::Unknown, None),
        Some((_, Some(_), _)) => (CodeUse::AlreadyUsed, None),
        Some((expires, None, _)) if expires <= now.unix() => (CodeUse::Unknown, None),
        Some((_, None, label)) => {
            conn.execute(
                "UPDATE one_time_codes SET used_at = ?1 WHERE code_hash = ?2",
                params![now.unix(), &hash[..]],
            )?;
            (CodeUse::Accepted, Some(label))
        }
    })
}

pub(super) fn insert_device(
    conn: &Connection,
    id: &str,
    name: &str,
    info: &DeviceInfo,
    now: Timestamp,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO devices (id, name, enrolled_at, last_seen_at, info) VALUES (?1, ?2, ?3, ?3, ?4)",
        params![
            id,
            name,
            now.unix(),
            serde_json::to_string(info).expect("serialises")
        ],
    )?;
    // A new display shows every page.
    conn.execute(
        "INSERT INTO display_pages (device_id, page_id) SELECT ?1, id FROM pages",
        params![id],
    )?;
    Ok(())
}

/// Takes a display off the hub, within the caller's transaction: its access, its ticks and its open
/// offer end. False if there was no such active display.
fn remove_device(conn: &Connection, id: &str, now: Timestamp) -> Result<bool, StoreError> {
    let n = conn.execute(
        "UPDATE devices SET revoked_at = ?1 WHERE id = ?2 AND revoked_at IS NULL",
        params![now.unix(), id],
    )?;
    conn.execute(
        "UPDATE credentials SET revoked_at = ?1 WHERE role = 'device' AND subject = ?2 AND revoked_at IS NULL",
        params![now.unix(), id],
    )?;
    conn.execute("DELETE FROM display_pages WHERE device_id = ?1", params![id])?;
    firmware::cancel_for_removed_display(conn, id, now)?;
    Ok(n > 0)
}

/// The name of a display that hasn't been removed.
fn active_name(conn: &Connection, id: &str) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT name FROM devices WHERE id = ?1 AND revoked_at IS NULL",
            params![id],
            |r| r.get(0),
        )
        .optional()?)
}

impl Store {
    // ----- one-time codes -----

    pub fn add_code(
        &self,
        hash: &[u8; 32],
        purpose: &str,
        label: &str,
        now: Timestamp,
        expires: Timestamp,
    ) -> Result<(), StoreError> {
        let conn = self.conn();
        conn.execute(
            "DELETE FROM one_time_codes WHERE expires_at < ?1",
            params![now.unix() - 86_400],
        )?;
        conn.execute(
            "INSERT INTO one_time_codes (code_hash, purpose, label, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![&hash[..], purpose, label, now.unix(), expires.unix()],
        )?;
        Ok(())
    }

    /// Adds a display's enrolment code, with the id to ask about it by. `replaces` is the display it is
    /// to take the place of. One that isn't on the hub any more is left out, so the new display joins
    /// as any other does: its firmware may already have been installed again, and it needs a code.
    /// Returns whether it will replace one.
    pub fn add_enrolment(
        &self,
        hash: &[u8; 32],
        grant_id: &str,
        name: &str,
        replaces: Option<&str>,
        now: Timestamp,
        expires: Timestamp,
    ) -> Result<bool, StoreError> {
        self.add_code(hash, "device-enrol", name, now, expires)?;
        let conn = self.conn();
        conn.execute(
            "UPDATE one_time_codes SET grant_id = ?2, \
             replaces = (SELECT id FROM devices WHERE id = ?3 AND revoked_at IS NULL) WHERE code_hash = ?1",
            params![&hash[..], grant_id, replaces],
        )?;
        Ok(conn.query_row(
            "SELECT replaces IS NOT NULL FROM one_time_codes WHERE code_hash = ?1",
            params![&hash[..]],
            |r| r.get(0),
        )?)
    }

    /// The display that used an enrolment code, by the code's id: `None` if the hub has no such code
    /// (it keeps them for a day after they expire), and `Some(None)` if no display has used it.
    pub fn enrolment_used_by(&self, grant_id: &str) -> Result<Option<Option<String>>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT device_id FROM one_time_codes WHERE grant_id = ?1 AND purpose = 'device-enrol'",
                params![grant_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Marks a code used, if it exists, is for `purpose`, is unexpired and unused. Atomic, so two
    /// requests with the same code can't both succeed. Returns the code's label when accepted.
    pub fn use_code(
        &self,
        hash: &[u8; 32],
        purpose: &str,
        now: Timestamp,
    ) -> Result<(CodeUse, Option<String>), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let outcome = take_code(&tx, hash, purpose, now)?;
        tx.commit()?;
        Ok(outcome)
    }

    /// Uses a display's enrolment code and enrols it in one transaction: the code is marked used,
    /// and the display, its credential and the audit row are added, or nothing is. Returns the
    /// code's label when accepted.
    ///
    /// A code made to replace a display acts on it here and nowhere else, in the same transaction:
    /// the new display takes the old one's name and ticks as they are now, and the old one is removed.
    /// If the old one was removed meanwhile, or has checked in since the code was made, it is left as
    /// it is and the new display joins as any other does: a display whose firmware was installed again
    /// has lost its access, so one that checks in is another board, still in use.
    ///
    /// This knows only the check-ins in the database, which are written now and then:
    /// [`enrol_device_seen`](Self::enrol_device_seen) takes the hub's latest too.
    pub fn enrol_device(
        &self,
        code_hash: &[u8; 32],
        id: &str,
        token_hash: &[u8; 32],
        info: &DeviceInfo,
        from: std::net::IpAddr,
        now: Timestamp,
    ) -> Result<(CodeUse, Option<String>), StoreError> {
        self.enrol_device_seen(code_hash, id, token_hash, info, from, now, |_| None)
    }

    /// [`enrol_device`](Self::enrol_device), where `last_seen` gives a display's last check-in that
    /// may not be in the database yet. It is asked inside the transaction, and must not use the store.
    #[allow(clippy::too_many_arguments)]
    pub fn enrol_device_seen(
        &self,
        code_hash: &[u8; 32],
        id: &str,
        token_hash: &[u8; 32],
        info: &DeviceInfo,
        from: std::net::IpAddr,
        now: Timestamp,
        last_seen: impl FnOnce(&str) -> Option<Timestamp>,
    ) -> Result<(CodeUse, Option<String>), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (outcome, label) = take_code(&tx, code_hash, "device-enrol", now)?;
        if outcome == CodeUse::Accepted {
            // The display to replace, if it is still on the hub, with its name and last stored check-in.
            let old: Option<(String, String, Option<i64>, i64)> = tx
                .query_row(
                    "SELECT d.id, d.name, d.last_seen_at, c.created_at FROM one_time_codes c \
                     JOIN devices d ON d.id = c.replaces AND d.revoked_at IS NULL WHERE c.code_hash = ?1",
                    params![&code_hash[..]],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let old = match old {
                Some((old, name, stored, made)) => {
                    let seen = last_seen(&old).map(|t| t.unix()).max(stored);
                    // Times are whole seconds. A check-in in the second the code was made counts as
                    // since: keeping a display too many does no harm, and removing one in use does.
                    if seen.is_some_and(|t| t >= made) {
                        insert_audit(
                            &tx,
                            now,
                            "device_kept",
                            &format!("{old} still checks in, so {id} joins beside it"),
                        )?;
                        None
                    } else {
                        Some((old, name))
                    }
                }
                None => None,
            };
            let name = match &old {
                Some((_, name)) => name.clone(),
                None => label.clone().unwrap_or_else(|| "Display".into()),
            };
            insert_device(&tx, id, &name, info, now)?;
            insert_credential(&tx, token_hash, Role::Device, id, &name, now)?;
            insert_audit(&tx, now, "device_enrolled", &format!("{id} from {from}"))?;
            if let Some((old, _)) = &old {
                tx.execute("DELETE FROM display_pages WHERE device_id = ?1", params![id])?;
                tx.execute(
                    "INSERT INTO display_pages (device_id, page_id) \
                     SELECT ?1, page_id FROM display_pages WHERE device_id = ?2",
                    params![id, old],
                )?;
                remove_device(&tx, old, now)?;
                insert_audit(&tx, now, "device_replaced", &format!("{old} by {id}"))?;
            }
            tx.execute(
                "UPDATE one_time_codes SET device_id = ?2 WHERE code_hash = ?1",
                params![&code_hash[..], id],
            )?;
        }
        tx.commit()?;
        Ok((outcome, label))
    }

    /// Answers a display's enrolment again, for a display that never received the first answer:
    /// in one transaction, revokes its credentials, adds a new one, records what it reported and
    /// audits it. False, changing nothing, if the display has been removed or the credential last
    /// issued to it is no longer active.
    pub fn reissue_device(
        &self,
        id: &str,
        old_token_hash: &[u8; 32],
        token_hash: &[u8; 32],
        info: &DeviceInfo,
        from: std::net::IpAddr,
        now: Timestamp,
    ) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let name = active_name(&tx, id)?;
        let issued: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM credentials WHERE token_hash = ?1 AND role = 'device' AND subject = ?2 AND revoked_at IS NULL)",
            params![&old_token_hash[..], id],
            |r| r.get(0),
        )?;
        let Some(name) = name.filter(|_| issued) else {
            return Ok(false);
        };
        tx.execute(
            "UPDATE credentials SET revoked_at = ?1 WHERE role = 'device' AND subject = ?2 AND revoked_at IS NULL",
            params![now.unix(), id],
        )?;
        insert_credential(&tx, token_hash, Role::Device, id, &name, now)?;
        tx.execute(
            "UPDATE devices SET info = ?1 WHERE id = ?2",
            params![serde_json::to_string(info).expect("serialises"), id],
        )?;
        insert_audit(&tx, now, "enrolment_reissued", &format!("{id} from {from}"))?;
        tx.commit()?;
        Ok(true)
    }

    /// Revokes a display and its credentials. False if there was no such active display.
    pub fn revoke_device(&self, id: &str, now: Timestamp) -> Result<bool, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let found = remove_device(&tx, id, now)?;
        tx.commit()?;
        Ok(found)
    }

    /// Renames a display. False if there is no such active display.
    pub fn rename_device(&self, id: &str, name: &str) -> Result<bool, StoreError> {
        Ok(self.conn().execute(
            "UPDATE devices SET name = ?2 WHERE id = ?1 AND revoked_at IS NULL",
            params![id, name],
        )? > 0)
    }
}
