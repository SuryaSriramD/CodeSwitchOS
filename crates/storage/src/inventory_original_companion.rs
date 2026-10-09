//! Immutable original-primary companion evidence. This authenticates one exact
//! retained original; it does not assert global latest state or source absence.
use super::*;

/// Opaque read observation. Not an execution grant, replacement writer or
/// serialized selection capability. Missing proof is always an error.
pub struct AuthenticatedOriginalCompanion {
    original: AuthenticatedCommandProjection,
    projection: Projection,
    ownership: InventoryOwnership,
}
impl AuthenticatedOriginalCompanion {
    pub fn original(&self) -> &AuthenticatedCommandProjection {
        &self.original
    }
    pub fn projection(&self) -> &Projection {
        &self.projection
    }
    pub fn ownership(&self) -> &InventoryOwnership {
        &self.ownership
    }
}
impl Store {
    /// Read one current companion only if its exact original inventoried parent,
    /// protected P/Q, complete private footprint and original attribution agree.
    /// Later parent/execution changes do not reinterpret this historical proof.
    pub fn authenticated_projection_from_original_primary(
        &self,
        dispatch: &DispatchGuard<'_>,
        primary_key: &str,
        original_command: &str,
        companion_key: &str,
    ) -> Result<AuthenticatedOriginalCompanion> {
        self.dispatch_gate.validate(dispatch)?;
        validate_id(primary_key)?;
        validate_id(original_command)?;
        validate_id(companion_key)?;
        if primary_key == companion_key {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = ReadBudget::new();
        let original = authenticated_command_projection_in(&tx, primary_key, original_command)?
            .ok_or(Error::IntegrityFailed)?;
        let (revision, bytes) = tx
            .query_row(
                "SELECT revision,value_json FROM projections WHERE projection_key=?1",
                [companion_key],
                |r| Ok((r.get::<_, u64>(0)?, bounded_text(r, 1, METADATA_BYTES)?)),
            )
            .optional()?
            .ok_or(Error::IntegrityFailed)?;
        budget.add(bytes.len())?;
        let origin = tx.query_row(
            "SELECT origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",
            [companion_key], |r| bounded_text(r,0,256),
        ).optional()?.ok_or(Error::IntegrityFailed)?;
        if origin != original_command {
            return Err(Error::IntegrityFailed);
        }
        let proof = authenticate_inventory_proof(&tx, original_command, &mut budget)?;
        let attribution = proof
            .inventory
            .companions
            .get(companion_key)
            .ok_or(Error::IntegrityFailed)?;
        validate_attribution(attribution)?;
        if proof.projection_key != primary_key
            || proof.bindings.get(companion_key)
                != Some(&projection_hash(companion_key, revision, &bytes))
            || projection_revision_with_ownership_in(&tx, companion_key)?
                != Some((revision, attribution.ownership.clone()))
        {
            return Err(Error::IntegrityFailed);
        }
        let projection = Projection {
            revision,
            value: serde_json::from_str(&bytes)?,
        };
        crate::commit_engine::execution_receipts::original_companion::authenticate(
            &tx,
            &self.key,
            primary_key,
            original_command,
            companion_key,
            &projection,
            &mut |n| {
                budget.add(n)?;
                budget.check()
            },
        )?;
        let result = AuthenticatedOriginalCompanion {
            original,
            projection,
            ownership: attribution.ownership.clone(),
        };
        budget.check()?;
        tx.commit()?;
        Ok(result)
    }
}
#[cfg(test)]
#[path = "inventory_original_companion_tests.rs"]
mod tests;
