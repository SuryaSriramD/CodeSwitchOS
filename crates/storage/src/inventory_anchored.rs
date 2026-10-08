//! Exact companion evidence anchored to an independently latest primary receipt.
//! This is not global latest-companion discovery across unrelated primary keys.
use super::*;
use hmac::{Hmac, Mac};

/// Opaque process-local read observation. No clone/deserialization constructor,
/// execution capability, or missing-proof-to-empty conversion is provided.
pub struct AuthenticatedAnchoredProjection {
    primary_key: String,
    companion_key: String,
    anchor: AuthenticatedLatestProjection,
    projection: Projection,
    ownership: InventoryOwnership,
    seal: Vec<u8>,
}
impl AuthenticatedAnchoredProjection {
    pub(crate) fn observation_seal(&self) -> &[u8] {
        &self.seal
    }
    pub fn primary_key(&self) -> &str {
        &self.primary_key
    }
    pub fn companion_key(&self) -> &str {
        &self.companion_key
    }
    pub fn anchor(&self) -> &AuthenticatedLatestProjection {
        &self.anchor
    }
    pub fn projection(&self) -> &Projection {
        &self.projection
    }
    pub fn ownership(&self) -> &InventoryOwnership {
        &self.ownership
    }
    fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/anchored-companion-observation/v1\0");
        mac.update(&serde_json::to_vec(&(
            &self.primary_key,
            &self.companion_key,
            &self.anchor.command_id,
            &self.anchor.projection,
            &self.anchor.result,
            &self.anchor.ownership,
            &self.projection,
            &self.ownership,
        ))?);
        Ok(mac)
    }
}
fn observe(
    tx: &Connection,
    key: &[u8; 32],
    primary_key: &str,
    companion_key: &str,
) -> Result<AuthenticatedAnchoredProjection> {
    validate_id(primary_key)?;
    validate_id(companion_key)?;
    if primary_key == companion_key {
        return Err(Error::InvalidInput);
    }
    let anchor =
        authenticated_latest_projection_in(tx, primary_key)?.ok_or(Error::IntegrityFailed)?;
    let current = tx
        .query_row(
            "SELECT revision,value_json FROM projections WHERE projection_key=?1",
            [companion_key],
            |r| Ok((r.get::<_, u64>(0)?, bounded_text(r, 1, METADATA_BYTES)?)),
        )
        .optional()?
        .ok_or(Error::IntegrityFailed)?;
    let origin = tx.query_row(
        "SELECT origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",
        [companion_key], |r| bounded_text(r, 0, 256),
    ).optional()?.ok_or(Error::IntegrityFailed)?;
    if origin != anchor.command_id {
        return Err(Error::IntegrityFailed);
    }
    let mut budget = ReadBudget::new();
    let proof = authenticate_inventory_proof(tx, &anchor.command_id, &mut budget)?;
    let attribution = proof
        .inventory
        .companions
        .get(companion_key)
        .ok_or(Error::IntegrityFailed)?;
    validate_attribution(attribution)?;
    if proof.projection_key != primary_key
        || proof.bindings.get(companion_key)
            != Some(&projection_hash(companion_key, current.0, &current.1))
        || projection_revision_with_ownership_in(tx, companion_key)?
            != Some((current.0, attribution.ownership.clone()))
    {
        return Err(Error::IntegrityFailed);
    }
    budget.add(current.1.len())?;
    budget.check()?;
    let mut result = AuthenticatedAnchoredProjection {
        primary_key: primary_key.into(),
        companion_key: companion_key.into(),
        anchor,
        projection: Projection {
            revision: current.0,
            value: serde_json::from_str(&current.1)?,
        },
        ownership: attribution.ownership.clone(),
        seal: vec![],
    };
    result.seal = result.mac(key)?.finalize().into_bytes().to_vec();
    Ok(result)
}
/// Used by later atomic native publication after its domain validator has
/// interpreted the captured original/current values. It performs no mutation.
pub(crate) fn validate_anchored_projection_in(
    tx: &Connection,
    key: &[u8; 32],
    observation: &AuthenticatedAnchoredProjection,
) -> Result<()> {
    observation
        .mac(key)?
        .verify_slice(&observation.seal)
        .map_err(|_| Error::IntegrityFailed)?;
    let current = observe(
        tx,
        key,
        observation.primary_key(),
        observation.companion_key(),
    )?;
    // The keyed digest binds every exact observation, including both ownerships
    // and the primary command identity; equal revisions alone are insufficient.
    if current.seal != observation.seal {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
impl Store {
    /// Authenticate a companion produced by this exact latest primary command.
    /// Each primary/companion body is bounded to 1 MiB. No lifetime scan occurs.
    /// Missing/uninventoried proof is an error, never proof of an empty domain.
    pub fn authenticated_projection_from_latest_primary(
        &self,
        primary_key: &str,
        companion_key: &str,
    ) -> Result<AuthenticatedAnchoredProjection> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let value = observe(&tx, &self.key, primary_key, companion_key)?;
        tx.commit()?;
        Ok(value)
    }
    /// Same proof while a native audit retains dispatch exclusion across its
    /// reads. Callers may not replace independent complete domain coverage with
    /// this one originating primary receipt.
    pub fn authenticated_projection_from_latest_primary_with_dispatch(
        &self,
        dispatch: &DispatchGuard<'_>,
        primary_key: &str,
        companion_key: &str,
    ) -> Result<AuthenticatedAnchoredProjection> {
        self.dispatch_gate.validate(dispatch)?;
        self.authenticated_projection_from_latest_primary(primary_key, companion_key)
    }
    pub fn validate_authenticated_anchored_projection(
        &self,
        dispatch: &DispatchGuard<'_>,
        observation: &AuthenticatedAnchoredProjection,
    ) -> Result<()> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        validate_anchored_projection_in(&tx, &self.key, observation)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "inventory_anchored_tests.rs"]
mod tests;
