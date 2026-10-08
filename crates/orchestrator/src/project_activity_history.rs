//! Native activity provenance for the historical owner audit. Original
//! registration and current registry observations are separate, non-authority
//! facts. In particular, a current row cannot substitute for a missing original.
#![allow(dead_code)] // Consumed by the separately wired complete ownership audit.
use super::*;
use codeswitch_storage::{
    AuthenticatedAnchoredProjection, AuthenticatedCommandProjection, CommandEvidence,
    InventoryOwnership,
};

pub(crate) struct OriginalRunAssociation {
    value: association::OriginalAssociation,
    proof: AuthenticatedCommandProjection,
    evidence: CommandEvidence,
}
impl OriginalRunAssociation {
    pub(crate) fn value(&self) -> &association::OriginalAssociation {
        &self.value
    }
    pub(crate) fn proof(&self) -> &AuthenticatedCommandProjection {
        &self.proof
    }
    pub(crate) fn evidence(&self) -> &CommandEvidence {
        &self.evidence
    }
}
pub(crate) struct CurrentRunAssociations {
    anchor: AuthenticatedAnchoredProjection,
    values: BTreeMap<Uuid, association::OriginalAssociation>,
}
impl CurrentRunAssociations {
    pub(crate) fn anchor(&self) -> &AuthenticatedAnchoredProjection {
        &self.anchor
    }
    pub(crate) fn values(&self) -> &BTreeMap<Uuid, association::OriginalAssociation> {
        &self.values
    }
}
fn application_owner(owner: &InventoryOwnership) -> bool {
    owner.application && owner.projects.is_empty()
}

pub(crate) fn original(
    captured: &codeswitch_storage::CapturedNativeCommand,
    run: Uuid,
) -> Result<OriginalRunAssociation> {
    if run.is_nil() || captured.command_id() != association::command(run) {
        return Err(invalid("Invalid native run identity."));
    }
    let proof = captured.proof();
    let receipt: ActivityCommitReceipt =
        serde_json::from_value(proof.projection.clone()).map_err(persist)?;
    if !application_owner(&proof.ownership)
        || !application_owner(captured.projection_ownership())
        || receipt.registry_revision == 0
        || receipt.event_count != captured.events().len()
        || captured.events().len() != 2
    {
        return Err(invalid(
            "Original native registration receipt does not match.",
        ));
    }
    let mut found = None;
    let mut activity = None;
    for captured_event in captured.events() {
        if captured_event.schema_version() != 1 {
            return Err(invalid("Original native event schema is unavailable."));
        }
        let event = captured_event.event();
        if event.kind == association::EVENT_KIND {
            let value = association::decode_event(&NewEvent::new(
                &event.project_id,
                &event.kind,
                event.payload.clone(),
            ))?;
            if value.run_id != run || found.replace(value).is_some() {
                return Err(invalid(
                    "Original native registration identity is ambiguous.",
                ));
            }
        } else {
            let value: ProjectActivityEvent =
                serde_json::from_value(event.payload.clone()).map_err(persist)?;
            if event.kind != "projectActivity"
                || event.project_id != format!("project-activity:{}", value.project_id)
                || value.run_id != Some(run)
                || activity.replace(value).is_some()
            {
                return Err(invalid("Original native registration event is invalid."));
            }
        }
    }
    let value = found.ok_or_else(|| invalid("Original native registration is missing."))?;
    if activity.as_ref().map(|event| event.project_id) != Some(value.project_id) {
        return Err(invalid("Original native registration project differs."));
    }
    let expected = InventoryOwnership::project(value.project_id.to_string());
    if captured
        .events()
        .iter()
        .any(|event| event.ownership() != Some(&expected))
    {
        return Err(invalid(
            "Original native registration ownership is unavailable.",
        ));
    }
    let evidence = CommandEvidence {
        projection: proof.projection.clone(),
        result: proof.result.clone(),
        events: captured
            .events()
            .iter()
            .map(|event| event.event().clone())
            .collect(),
    };
    Ok(OriginalRunAssociation {
        value,
        proof: proof.clone(),
        evidence,
    })
}

pub(crate) fn current(store: &Store, gate: &DispatchGuard<'_>) -> Result<CurrentRunAssociations> {
    let anchor = store
        .authenticated_projection_from_latest_primary_with_dispatch(gate, RECEIPT_KEY, KEY)
        .map_err(persist)?;
    let values = values_from_anchor(&anchor)?;
    Ok(CurrentRunAssociations { anchor, values })
}

/// Pure decoding of the exact anchored bytes rechecked by a Store transaction.
/// No registry load, filesystem read, or mutation occurs in this callback seam.
pub(crate) fn values_from_anchor(
    anchor: &AuthenticatedAnchoredProjection,
) -> Result<BTreeMap<Uuid, association::OriginalAssociation>> {
    let receipt: ActivityCommitReceipt =
        serde_json::from_value(anchor.anchor().projection.clone()).map_err(persist)?;
    let registry: Registry =
        serde_json::from_value(anchor.projection().value.clone()).map_err(persist)?;
    let hash = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&anchor.projection().value).map_err(persist)?)
    );
    if anchor.primary_key() != RECEIPT_KEY
        || anchor.companion_key() != KEY
        || !application_owner(&anchor.anchor().ownership)
        || !application_owner(anchor.ownership())
        || registry.revision != anchor.projection().revision
        || registry.revision != receipt.registry_revision
        || receipt.registry_sha256 != hash
        || registry.runs.len() > MAX_RUNS
    {
        return Err(invalid(
            "Current native registry provenance is unavailable.",
        ));
    }
    let mut values = BTreeMap::new();
    for (id, run) in registry.runs {
        if id != run.run_id {
            return Err(invalid(
                "Native run index differs from its original identity.",
            ));
        }
        let value = association::decode_event(&association::event(&run)?)?;
        values.insert(id, value);
    }
    Ok(values)
}
