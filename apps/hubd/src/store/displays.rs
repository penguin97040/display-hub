//! Setting up and removing displays: one-time codes, enrolment, and taking a display off the hub.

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
    pub fn enrol_device(
        &self,
        code_hash: &[u8; 32],
        id: &str,
        token_hash: &[u8; 32],
        info: &DeviceInfo,
        from: std::net::IpAddr,
        now: Timestamp,
    ) -> Result<(CodeUse, Option<String>), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (outcome, label) = take_code(&tx, code_hash, "device-enrol", now)?;
        if outcome == CodeUse::Accepted {
            let name = label.clone().unwrap_or_else(|| "Display".into());
            insert_device(&tx, id, &name, info, now)?;
            insert_credential(&tx, token_hash, Role::Device, id, &name, now)?;
            insert_audit(&tx, now, "device_enrolled", &format!("{id} from {from}"))?;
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
        let name: Option<String> = tx
            .query_row(
                "SELECT name FROM devices WHERE id = ?1 AND revoked_at IS NULL",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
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
        let n = tx.execute(
            "UPDATE devices SET revoked_at = ?1 WHERE id = ?2 AND revoked_at IS NULL",
            params![now.unix(), id],
        )?;
        tx.execute(
            "UPDATE credentials SET revoked_at = ?1 WHERE role = 'device' AND subject = ?2 AND revoked_at IS NULL",
            params![now.unix(), id],
        )?;
        tx.execute("DELETE FROM display_pages WHERE device_id = ?1", params![id])?;
        firmware::cancel_for_removed_display(&tx, id, now)?;
        tx.commit()?;
        Ok(n > 0)
    }
}
