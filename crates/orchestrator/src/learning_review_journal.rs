//! Protected original identity and atomic project-owned reviewer records.
use super::*;
pub(super) fn identity(project: Uuid, digest: &str) -> Uuid {
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/automatic-review/evidence-request/v1\0");
    hash.update(project.as_bytes());
    hash.update(digest.as_bytes());
    let full = hash.finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&full[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x80; // RFC 9562 version 8, fixed native hash domain.
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC variant, not a caller-chosen UUID.
    Uuid::from_bytes(bytes)
}
type ReadProjection<T> = Option<(u64, T)>;
pub(super) fn read<T: DeserializeOwned>(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    key: &str,
) -> Result<ReadProjection<T>> {
    service
        .store
        .read_learning_review_projection_with_dispatch(gate, project, key)
        .map_err(fail)?
        .map(|p| Ok((p.revision, serde_json::from_value(p.value).map_err(fail)?)))
        .transpose()
}
pub(super) fn original<T: DeserializeOwned>(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    key: &str,
    command: Uuid,
) -> Result<Option<T>> {
    service
        .store
        .read_learning_review_original_with_dispatch(gate, project, key, command)
        .map_err(fail)?
        .map(|p| serde_json::from_value(p.value).map_err(fail))
        .transpose()
}
pub(super) struct Write<'a, T> {
    pub(super) key: &'a str,
    pub(super) revision: u64,
    pub(super) command: Uuid,
    pub(super) value: &'a T,
    pub(super) updates: &'a [ProjectionUpdate],
    pub(super) guards: &'a [ProjectionGuard],
}
pub(super) fn commit<T: Serialize>(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    write: Write<'_, T>,
) -> Result<()> {
    commit_controlled(service, gate, project, write, None)
}
pub(super) fn commit_controlled<T: Serialize>(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    write: Write<'_, T>,
    control: Option<&codeswitch_storage::ReviewerEnqueueControl<'_>>,
) -> Result<()> {
    let Write {
        key,
        revision,
        command,
        value,
        updates,
        guards,
    } = write;
    let bytes = serde_json::to_vec(value).map_err(fail)?;
    if bytes.len() > 64 * 1024 || command.is_nil() {
        return Err(unavailable());
    }
    codeswitch_storage::screen_bytes(&bytes).map_err(fail)?;
    let value = serde_json::from_slice(&bytes).map_err(fail)?;
    let attribution = InventoryAttribution {
        ownership: InventoryOwnership::project(project.to_string()),
        resources: vec![],
    };
    let inventory = CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        companions: updates
            .iter()
            .map(|u| (u.key.clone(), attribution.clone()))
            .collect::<BTreeMap<_, _>>(),
        events: vec![],
    };
    let mut guards = guards.to_vec();
    guards.sort_by(|a, b| a.key.cmp(&b.key));
    if guards.windows(2).any(|w| w[0].key == w[1].key) {
        return Err(unavailable());
    }
    let receipt = if key.starts_with("learning.review.job.v1.") {
        if let Some(control) = control {
            service.store.commit_reviewer_job_controlled_with_dispatch(
                gate,
                codeswitch_storage::ReviewerJobWrite {
                    project,
                    name: key,
                    revision,
                    command,
                    value: &value,
                    updates,
                    guards: &guards,
                    inventory: &inventory,
                },
                control,
            )
        } else {
            service.store.commit_reviewer_job_with_dispatch(
                gate, project, key, revision, command, &value, updates, &guards, &inventory,
            )
        }
    } else {
        service.store.commit_with_inventory_with_dispatch(
            gate,
            key,
            revision,
            &command.to_string(),
            &value,
            &[],
            updates,
            &guards,
            &inventory,
        )
    }
    .map_err(fail)?;
    if receipt.duplicate {
        return Err(unavailable());
    }
    Ok(())
}
