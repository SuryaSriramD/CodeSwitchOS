//! Exact positive reviewer state. Absence never proves an unused job or quota.
use super::*;
use std::time::Instant;

impl Store {
    /// Read only the reserved review families, authenticating the original
    /// protected commit and private footprint. A companion may originate in a
    /// fresh project registration or a review transaction. Missing state is
    /// unavailable; callers must not turn None into execution eligibility.
    pub fn read_learning_review_projection_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        project: Uuid,
        name: &str,
    ) -> Result<Option<Projection>> {
        self.validate_dispatch_guard(gate)?;
        if project.is_nil() || !review_key(project, name) {
            return Err(Error::InvalidInput);
        }
        let at = Instant::now();
        let mut bytes = 0usize;
        let mut charge = |next: usize| -> Result<()> {
            bytes = bytes.checked_add(next).ok_or(Error::InvalidInput)?;
            if bytes > 8 * 1024 * 1024 || at.elapsed() > Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            evidence_read_budget::charge(next).map_err(Into::into)
        };
        let mut connection = self.lock()?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let metadata = tx.query_row(
            "SELECT revision,length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",
            [name], |r| Ok((r.get::<_,u64>(0)?, r.get::<_,usize>(1)?)),
        ).optional()?;
        let original = crate::latest_command::latest_command_id_in(&tx, name)?;
        let Some((revision, length)) = metadata else {
            if original.is_some() {
                return Err(Error::IntegrityFailed);
            }
            return Ok(None);
        };
        if length > 1024 * 1024 {
            return Err(Error::InvalidInput);
        }
        charge(length)?;
        let bytes = tx.query_row(
            "SELECT value_json FROM projections WHERE projection_key=?1",
            [name],
            |r| bounded(r, 0, 1024 * 1024),
        )?;
        let projection = Projection {
            revision,
            value: serde_json::from_str(&bytes)?,
        };
        if inventory::projection_revision_with_ownership_in(&tx, name)?
            != Some((revision, InventoryOwnership::project(project.to_string())))
        {
            return Err(Error::IntegrityFailed);
        }
        if let Some(command) = original {
            original_companion::authenticate_primary(
                &tx,
                &self.key,
                name,
                &command,
                &projection,
                &mut charge,
            )?;
        } else {
            let command: String = tx.query_row(
                "SELECT origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",
                [name], |r| bounded(r,0,256),
            ).optional()?.ok_or(Error::IntegrityFailed)?;
            let primary: String = tx
                .query_row(
                    "SELECT projection_key FROM commands WHERE command_id=?1",
                    [&command],
                    |r| bounded(r, 0, 256),
                )
                .optional()?
                .ok_or(Error::IntegrityFailed)?;
            if !matches!(
                primary.as_str(),
                "desktop.active-project.v1" | "desktop.project-catalog.v1"
            ) && !review_key(project, &primary)
            {
                return Err(Error::IntegrityFailed);
            }
            original_companion::authenticate(
                &tx,
                &self.key,
                &primary,
                &command,
                name,
                &projection,
                &mut charge,
            )?;
        }
        charge(0)?;
        tx.commit()?;
        self.validate_dispatch_guard(gate)?;
        Ok(Some(projection))
    }
    /// Historical read of one fixed reviewer submission transition. The native
    /// attempt UUID and revision derive both locators; this cannot mint a
    /// scheduler owner, fresh claim, current proof, or input permission.
    pub fn read_learning_review_submission_original_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        project: Uuid,
        attempt: Uuid,
        revision: u64,
    ) -> Result<Option<Projection>> {
        self.validate_dispatch_guard(gate)?;
        if project.is_nil() || attempt.is_nil() || revision == 0 || revision > 1024 {
            return Err(Error::InvalidInput);
        }
        let name = format!("learning.review.submission.v1.{attempt}");
        let command = format!("learning-review-submission:{attempt}:{revision}");
        let at = Instant::now();
        let mut bytes = 0usize;
        let mut charge = |next: usize| -> Result<()> {
            bytes = bytes.checked_add(next).ok_or(Error::InvalidInput)?;
            if bytes > 8 * 1024 * 1024 || at.elapsed() > Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            evidence_read_budget::charge(next).map_err(Into::into)
        };
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        if !command_evidence_present(&tx, &command, &mut charge)? {
            // Restriction-only locator observation. A fresh write still needs
            // its actual one-use typed global reviewer claim and guarded commit.
            tx.commit()?;
            self.validate_dispatch_guard(gate)?;
            return Ok(None);
        }
        original_companion::charge_original(&tx, &name, &command, &mut charge)?;
        let proof = inventory::authenticated_command_projection_in(&tx, &name, &command)?
            .ok_or(Error::IntegrityFailed)?;
        if proof.ownership != InventoryOwnership::project(project.to_string())
            || proof.result.revision != revision
            || proof.projection.get("revision").and_then(Value::as_u64) != Some(revision)
            || proof.result.first_sequence.is_some()
            || proof.result.last_sequence.is_some()
            || proof.projection.get("project") != Some(&Value::from(project.to_string()))
            || proof.projection.get("attempt") != Some(&Value::from(attempt.to_string()))
        {
            return Err(Error::IntegrityFailed);
        }
        let projection = Projection {
            revision,
            value: proof.projection,
        };
        original_companion::authenticate_primary(
            &tx,
            &self.key,
            &name,
            &command,
            &projection,
            &mut charge,
        )?;
        charge(0)?;
        tx.commit()?;
        self.validate_dispatch_guard(gate)?;
        Ok(Some(projection))
    }
    /// A known original UUID is a lookup locator, never a dispatch capability.
    /// Surviving protected witnesses make a missing public original an error.
    pub fn read_learning_review_original_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        project: Uuid,
        name: &str,
        original: Uuid,
    ) -> Result<Option<Projection>> {
        self.validate_dispatch_guard(gate)?;
        if project.is_nil() || original.is_nil() || !review_key(project, name) {
            return Err(Error::InvalidInput);
        }
        let command = original.to_string();
        let mut connection = self.lock()?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let at = Instant::now();
        let mut bytes = 0usize;
        let mut charge = |next: usize| -> Result<()> {
            bytes = bytes.checked_add(next).ok_or(Error::InvalidInput)?;
            if bytes > 8 * 1024 * 1024 || at.elapsed() > Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            evidence_read_budget::charge(next).map_err(Into::into)
        };
        let retained: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
            [&command],
            |r| r.get(0),
        )?;
        if retained {
            original_companion::charge_original(&tx, name, &command, &mut charge)?;
        }
        charge(0)?;
        let proof = inventory::authenticated_command_projection_in(&tx, name, &command)?;
        let Some(proof) = proof else {
            for id in [
                command.clone(),
                receipt_command(&command),
                footprint::command(&command),
                content_command(&command),
            ] {
                let retained:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE record_kind='command' AND record_id=?1) OR EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1)",[&id],|r|r.get(0))?;
                if retained {
                    return Err(Error::IntegrityFailed);
                }
            }
            for key in [footprint::key(&command), content_key(&command)] {
                let retained: bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM projections WHERE projection_key=?1) OR EXISTS(SELECT 1 FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1)",[&key],|r|r.get(0))?;
                if retained {
                    return Err(Error::IntegrityFailed);
                }
            }
            // No claim of global absence. A subsequent native commit must still
            // perform its own atomic guarded/protected original admission.
            tx.commit()?;
            return Ok(None);
        };
        if proof.ownership != InventoryOwnership::project(project.to_string()) {
            return Err(Error::IntegrityFailed);
        }
        let projection = Projection {
            revision: proof.result.revision,
            value: proof.projection,
        };
        original_companion::authenticate_primary(
            &tx,
            &self.key,
            name,
            &command,
            &projection,
            &mut charge,
        )?;
        tx.commit()?;
        self.validate_dispatch_guard(gate)?;
        Ok(Some(projection))
    }
}
fn review_key(project: Uuid, name: &str) -> bool {
    if let Some(id) = name.strip_prefix("learning.review.job.v1.") {
        return Uuid::parse_str(id)
            .is_ok_and(|parsed| !parsed.is_nil() && parsed.to_string() == id);
    }
    ["settings", "quota"]
        .iter()
        .any(|family| name == format!("learning.review.{family}.v1.{project}"))
        || name == format!("learning.review.catalog.v1.{project}.head")
        || name
            .strip_prefix(&format!("learning.review.catalog.v1.{project}.page."))
            .is_some_and(|n| {
                !n.is_empty() && n.len() <= 16 && n.bytes().all(|b| b.is_ascii_digit())
            })
        || name
            .strip_prefix(&format!("learning.review.evidence.v1.{project}."))
            .is_some_and(|d| {
                d.len() == 64
                    && d.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
}

#[cfg(test)]
#[path = "execution_receipts_learning_review_tests.rs"]
mod submission_tests;
