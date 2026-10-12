//! Exact positive learning-ledger reads. Missing public locators remain
//! unavailable: this API has no arbitrary-key negative-occupancy proof.
use super::*;
use std::time::Instant;

impl Store {
    /// Authenticate the latest retained learning PRIMARY through its original
    /// protected Q and private footprint in one read snapshot. Historical guard
    /// revisions need not remain current. No original recipe or authority is
    /// recreated. None means unavailable, never a proven empty selection.
    ///
    /// Every selector is exact or uses the existing primary/revision index;
    /// this does not scan global history to infer absence. The actual dispatch
    /// guard must be held by the caller through its eventual source decision.
    pub fn read_learning_evaluation_projection_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        project: Uuid,
    ) -> Result<Option<Projection>> {
        self.validate_dispatch_guard(gate)?;
        if project.is_nil() {
            return Err(Error::InvalidInput);
        }
        let name = format!("project.learning-evaluations.v1.{project}");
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
            [&name], |row| Ok((row.get::<_,u64>(0)?, row.get::<_,usize>(1)?)),
        ).optional()?;
        let projection = if let Some((revision, length)) = metadata {
            if length > 1024 * 1024 {
                return Err(Error::InvalidInput);
            }
            charge(length)?; // Precharge actual bytes before copying or parsing JSON.
            let value = tx.query_row(
                "SELECT value_json FROM projections WHERE projection_key=?1",
                [&name],
                |row| bounded(row, 0, 1024 * 1024),
            )?;
            Some((revision, value))
        } else {
            None
        };
        let original = crate::latest_command::latest_command_id_in(&tx, &name)?;
        let projection = match (projection, original) {
            (None, None) => None,
            (Some((revision, value)), Some(command)) => {
                let projection = Projection {
                    revision,
                    value: serde_json::from_str(&value)?,
                };
                original_companion::authenticate_primary(
                    &tx,
                    &self.key,
                    &name,
                    &command,
                    &projection,
                    &mut charge,
                )?;
                Some(projection)
            }
            (Some((revision, value)), None) => {
                // Revision one may be the atomic companion of an actual new
                // project registration. Its inventory selects the exact parent;
                // the protected original footprint authenticates these bytes.
                if revision != 1 {
                    return Err(Error::IntegrityFailed);
                }
                let command: String = tx.query_row(
                    "SELECT origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",
                    [&name], |row| bounded(row, 0, 256),
                ).optional()?.ok_or(Error::IntegrityFailed)?;
                let primary: String = tx
                    .query_row(
                        "SELECT projection_key FROM commands WHERE command_id=?1",
                        [&command],
                        |row| bounded(row, 0, 256),
                    )
                    .optional()?
                    .ok_or(Error::IntegrityFailed)?;
                if !matches!(
                    primary.as_str(),
                    "desktop.active-project.v1" | "desktop.project-catalog.v1"
                ) {
                    return Err(Error::IntegrityFailed);
                }
                let projection = Projection {
                    revision,
                    value: serde_json::from_str(&value)?,
                };
                if projection.value
                    != serde_json::json!({"revision":1,"records":[],"active":null,"previous":[]})
                    || inventory::projection_revision_with_ownership_in(&tx, &name)?
                        != Some((1, InventoryOwnership::project(project.to_string())))
                {
                    return Err(Error::IntegrityFailed);
                }
                original_companion::authenticate(
                    &tx,
                    &self.key,
                    &primary,
                    &command,
                    &name,
                    &projection,
                    &mut charge,
                )?;
                Some(projection)
            }
            _ => return Err(Error::IntegrityFailed),
        };
        charge(0)?;
        tx.commit()?;
        self.validate_dispatch_guard(gate)?;
        Ok(projection)
    }
}
