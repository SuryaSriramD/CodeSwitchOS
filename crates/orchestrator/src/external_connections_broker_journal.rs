//! Original broker stages. Exact protected commit witnesses are required for
//! recovery; missing history never proves an action is safe to submit again.
use super::{
    broker::{ActionPhase, BrokerFailure},
    grant::BrokerSource,
    journal::AccountBinding,
    persistence, protocol, unavailable, Result,
};
use crate::service::CoordinatorService;
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, ProjectionGuard,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Binding {
    pub(super) project: Uuid,
    pub(super) session: Uuid,
    pub(super) setup: Uuid,
    pub(super) approval: Uuid,
    pub(super) account: AccountBinding,
    pub(super) consent_digest: String,
    pub(super) catalog_digest: String,
    pub(super) tool: String,
    pub(super) arguments: Value,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Record {
    pub(super) format: u32,
    pub(super) original: Uuid,
    pub(super) stage: u64,
    pub(super) previous_digest: Option<String>,
    pub(super) binding: Binding,
    pub(super) guards: Vec<ProjectionGuard>,
    pub(super) phase: ActionPhase,
    pub(super) request_id: Option<Value>,
    pub(super) wire_digest: Option<String>,
    pub(super) result: Option<Value>,
    pub(super) failure: Option<BrokerFailure>,
}
pub(super) fn digest<T: Serialize>(v: &T) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(v).map_err(persistence)?)
    ))
}
fn inventory(project: Option<Uuid>) -> CommitInventory {
    let a = InventoryAttribution {
        ownership: InventoryOwnership {
            application: project.is_none(),
            projects: project.map(|p| vec![p.to_string()]).unwrap_or_default(),
        },
        resources: vec![],
    };
    CommitInventory {
        primary: a.clone(),
        command: a,
        companions: Default::default(),
        events: vec![],
    }
}
pub(super) fn key(project: Uuid, original: Uuid) -> String {
    format!("project.external.action.v1.{project}.{original}")
}
fn command(original: Uuid, stage: u64) -> String {
    format!("external-action:v1:{original}:stage:{stage}")
}
fn value(r: &Record) -> Result<Value> {
    let bytes = serde_json::to_vec(r).map_err(persistence)?;
    if bytes.len() > 512 * 1024 {
        return Err(unavailable());
    }
    serde_json::from_slice(&bytes).map_err(persistence)
}
fn valid(r: &Record) -> Result<()> {
    if r.format != 1
        || r.original.is_nil()
        || r.binding.project.is_nil()
        || r.binding.session.is_nil()
        || r.guards.is_empty()
        || r.guards.len() > 20
        || r.guards.windows(2).any(|w| w[0].key >= w[1].key)
        || !matches!(
            (r.stage, r.phase),
            (1, ActionPhase::Prepared)
                | (2, ActionPhase::DispatchClaimed)
                | (2, ActionPhase::RejectedBeforeDispatch)
                | (3, ActionPhase::Completed)
                | (3, ActionPhase::StoppedBeforeDispatch)
                | (3, ActionPhase::FailedBeforeDispatch)
                | (3, ActionPhase::Uncertain)
        )
        || (r.stage == 1) != r.previous_digest.is_none()
        || (r.stage == 1 && (r.request_id.is_some() || r.wire_digest.is_some()))
        || (r.stage == 2
            && r.phase == ActionPhase::DispatchClaimed
            && (r.request_id.as_ref().is_none_or(Value::is_null) || r.wire_digest.is_none()))
        || (r.stage == 2
            && r.phase == ActionPhase::RejectedBeforeDispatch
            && (r.request_id.is_some() || r.wire_digest.is_some()))
        || (r.stage != 3 && (r.result.is_some() || r.failure.is_some()))
    {
        return Err(unavailable());
    }
    r.binding.account.configuration.validate()?;
    Ok(())
}
fn authenticate(service: &CoordinatorService, gate: &DispatchGuard<'_>, r: &Record) -> Result<()> {
    valid(r)?;
    service
        .store
        .observe_inventoried_commit_with_dispatch(
            gate,
            &key(r.binding.project, r.original),
            r.stage - 1,
            &command(r.original, r.stage),
            &value(r)?,
            &[],
            &r.guards,
            &inventory(Some(r.binding.project)),
        )
        .map_err(persistence)?;
    Ok(())
}
/// Spent state belongs to the original retained action even when an ack is lost.
pub(super) struct ActionJournal {
    record: Record,
    attempted: [bool; 3],
}
impl ActionJournal {
    pub(super) fn new(original: Uuid, binding: Binding, guards: Vec<ProjectionGuard>) -> Self {
        Self {
            record: Record {
                format: 1,
                original,
                stage: 1,
                previous_digest: None,
                binding,
                guards,
                phase: ActionPhase::Prepared,
                request_id: None,
                wire_digest: None,
                result: None,
                failure: None,
            },
            attempted: [false; 3],
        }
    }
    pub(super) fn record(&self) -> &Record {
        &self.record
    }
    pub(super) fn write(
        &mut self,
        service: &CoordinatorService,
        gate: &DispatchGuard<'_>,
    ) -> Result<()> {
        let stage = self.record.stage as usize - 1;
        if self.attempted[stage] {
            return Err(unavailable());
        }
        self.attempted[stage] = true;
        valid(&self.record)?;
        let result = service
            .store
            .commit_with_inventory_with_dispatch(
                gate,
                &key(self.record.binding.project, self.record.original),
                self.record.stage - 1,
                &command(self.record.original, self.record.stage),
                &value(&self.record)?,
                &[],
                &[],
                &self.record.guards,
                &inventory(Some(self.record.binding.project)),
            )
            .map_err(persistence)?;
        if result.duplicate {
            return Err(unavailable());
        }
        Ok(())
    }
    pub(super) fn claim(
        &mut self,
        source: &BrokerSource,
        gate: &DispatchGuard<'_>,
        id: Value,
        wire_digest: String,
    ) -> Result<()> {
        if self.record.stage != 1 || !self.attempted[0] {
            return Err(unavailable());
        }
        let current = read(
            &source.service,
            gate,
            self.record.binding.project,
            self.record.original,
        )?;
        if current != self.record {
            return Err(unavailable());
        }
        let guards = source.current(gate)?;
        self.record.previous_digest = Some(digest(&self.record)?);
        self.record.stage = 2;
        self.record.guards = guards;
        self.record.phase = ActionPhase::DispatchClaimed;
        self.record.request_id = Some(id);
        self.record.wire_digest = Some(wire_digest);
        self.write(&source.service, gate)
    }
    fn observe_retained(&self, source: &BrokerSource, gate: &DispatchGuard<'_>) -> Result<()> {
        if !(1..=2).contains(&self.record.stage)
            || !self.attempted[self.record.stage as usize - 1]
            || self.record.binding.project != source.project()
            || self.record.binding.setup != source.setup_original()
            || self.record.binding.approval != source.approval_original()
            || &self.record.binding.account != source.account()
            || self.record.binding.consent_digest != source.consent_digest()?
        {
            return Err(unavailable());
        }
        if read(
            &source.service,
            gate,
            self.record.binding.project,
            self.record.original,
        )? != self.record
        {
            return Err(unavailable());
        }
        Ok(())
    }
    pub(super) fn finish(
        &mut self,
        source: &BrokerSource,
        gate: &DispatchGuard<'_>,
        phase: ActionPhase,
        result: Option<Value>,
        failure: Option<BrokerFailure>,
    ) -> Result<ActionPhase> {
        if phase != ActionPhase::Completed {
            if result.is_some()
                || !matches!(
                    phase,
                    ActionPhase::StoppedBeforeDispatch
                        | ActionPhase::FailedBeforeDispatch
                        | ActionPhase::Uncertain
                )
            {
                return Err(unavailable());
            }
            return self.finish_negative(source, gate, failure.ok_or_else(unavailable)?);
        }
        self.observe_retained(source, gate)?;
        if self.record.stage != 2
            || self.record.phase != ActionPhase::DispatchClaimed
            || result.is_none()
            || failure.is_some()
        {
            return Err(unavailable());
        }
        // Check positive permission before changing the retained stage. A
        // revocation can then preserve only a separately guarded negative receipt.
        let guards = source.current(gate)?;
        self.record.previous_digest = Some(digest(&self.record)?);
        self.record.stage = 3;
        self.record.guards = guards;
        self.record.phase = ActionPhase::Completed;
        self.record.result = result;
        self.record.failure = None;
        self.write(&source.service, gate)?;
        Ok(ActionPhase::Completed)
    }
    /// No result, caller-selected phase, new request or positive capability can
    /// enter this path. Durable original claim evidence determines uncertainty.
    pub(super) fn finish_negative(
        &mut self,
        source: &BrokerSource,
        gate: &DispatchGuard<'_>,
        failure: BrokerFailure,
    ) -> Result<ActionPhase> {
        self.observe_retained(source, gate)?;
        let guards = source.negative_receipt_guards(gate)?;
        if self.record.stage == 1 {
            self.record.previous_digest = Some(digest(&self.record)?);
            self.record.stage = 2;
            self.record.guards = guards.clone();
            self.record.phase = ActionPhase::RejectedBeforeDispatch;
            self.record.request_id = None;
            self.record.wire_digest = None;
            self.write(&source.service, gate)?;
        }
        self.observe_retained(source, gate)?;
        let phase = if self.record.phase == ActionPhase::DispatchClaimed {
            ActionPhase::Uncertain
        } else if self.record.phase == ActionPhase::RejectedBeforeDispatch {
            if failure == BrokerFailure::Stopped {
                ActionPhase::StoppedBeforeDispatch
            } else {
                ActionPhase::FailedBeforeDispatch
            }
        } else {
            return Err(unavailable());
        };
        self.record.previous_digest = Some(digest(&self.record)?);
        self.record.stage = 3;
        self.record.guards = guards;
        self.record.phase = phase;
        self.record.result = None;
        self.record.failure = Some(failure);
        self.write(&source.service, gate)?;
        Ok(phase)
    }
}
pub(super) fn read(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    original: Uuid,
) -> Result<Record> {
    let key = key(project, original);
    // Original global command is checked before the scoped head is considered.
    let first = service
        .store
        .authenticated_command_projection(&key, &command(original, 1))
        .map_err(persistence)?
        .ok_or_else(unavailable)?;
    let mut previous: Record = serde_json::from_value(first.projection).map_err(persistence)?;
    if previous.stage != 1 || previous.original != original || previous.binding.project != project {
        return Err(unavailable());
    }
    authenticate(service, gate, &previous)?;
    let head = service
        .store
        .authenticated_latest_projection(&key)
        .map_err(persistence)?
        .ok_or_else(unavailable)?;
    if !(1..=3).contains(&head.result.revision) {
        return Err(unavailable());
    }
    for stage in 2..=head.result.revision {
        let proof = service
            .store
            .authenticated_command_projection(&key, &command(original, stage))
            .map_err(persistence)?
            .ok_or_else(unavailable)?;
        let current: Record = serde_json::from_value(proof.projection).map_err(persistence)?;
        if current.original != original
            || current.stage != stage
            || current.binding != previous.binding
            || current.previous_digest != Some(digest(&previous)?)
        {
            return Err(unavailable());
        }
        authenticate(service, gate, &current)?;
        previous = current;
    }
    if head.projection != value(&previous)?
        || head.command_id != command(original, previous.stage)
        || head.ownership != inventory(Some(project)).primary.ownership
    {
        return Err(unavailable());
    }
    Ok(previous)
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogRecord {
    format: u32,
    account: AccountBinding,
    declarations: Vec<Value>,
}
pub(super) struct CapturedCatalog {
    pub(super) digest: String,
    pub(super) tools: Vec<String>,
    key: String,
    command: String,
    value: Value,
}
pub(super) fn retain_catalog(
    source: &BrokerSource,
    gate: &DispatchGuard<'_>,
    body: &[u8],
) -> Result<CapturedCatalog> {
    source.current(gate)?;
    let capture = protocol::Catalog::capture(body).map_err(|_| unavailable())?;
    let record = CatalogRecord {
        format: 1,
        account: source.account().clone(),
        declarations: capture.declarations,
    };
    let digest = digest(&record)?;
    let key = format!(
        "external.catalog.v1.{}.{digest}",
        source.account().connection
    );
    let command = format!(
        "external-catalog:v1:{}:{digest}:record:1",
        source.account().connection
    );
    let value = serde_json::to_value(&record).map_err(persistence)?;
    let inv = inventory(None);
    if let Some(proof) = source
        .service
        .store
        .authenticated_command_projection(&key, &command)
        .map_err(persistence)?
    {
        if proof.projection != value || proof.ownership != inv.primary.ownership {
            return Err(unavailable());
        }
    } else {
        let receipt = source
            .service
            .store
            .commit_with_inventory_with_dispatch(
                gate,
                &key,
                0,
                &command,
                &value,
                &[],
                &[],
                &[],
                &inv,
            )
            .map_err(persistence)?;
        if receipt.duplicate {
            return Err(unavailable());
        }
    }
    source
        .service
        .store
        .observe_inventoried_commit_with_dispatch(gate, &key, 0, &command, &value, &[], &[], &inv)
        .map_err(persistence)?;
    let head = source
        .service
        .store
        .authenticated_latest_projection(&key)
        .map_err(persistence)?
        .ok_or_else(unavailable)?;
    if head.projection != value || head.command_id != command {
        return Err(unavailable());
    }
    Ok(CapturedCatalog {
        digest,
        key,
        command,
        value,
        tools: record
            .declarations
            .iter()
            .map(|v| v["name"].as_str().expect("validated native capture").into())
            .collect(),
    })
}

pub(super) fn verify_catalog(
    source: &BrokerSource,
    gate: &DispatchGuard<'_>,
    catalog: &CapturedCatalog,
) -> Result<()> {
    source.current(gate)?;
    let record: CatalogRecord =
        serde_json::from_value(catalog.value.clone()).map_err(persistence)?;
    if record.account != *source.account() || digest(&record)? != catalog.digest {
        return Err(unavailable());
    }
    source
        .service
        .store
        .observe_inventoried_commit_with_dispatch(
            gate,
            &catalog.key,
            0,
            &catalog.command,
            &catalog.value,
            &[],
            &[],
            &inventory(None),
        )
        .map_err(persistence)?;
    let head = source
        .service
        .store
        .authenticated_latest_projection(&catalog.key)
        .map_err(persistence)?
        .ok_or_else(unavailable)?;
    if head.projection != catalog.value || head.command_id != catalog.command {
        return Err(unavailable());
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn test_completed_issue(
    service: &std::sync::Arc<CoordinatorService>,
    core: &std::sync::Arc<crate::execution::CoreSession>,
    project: Uuid,
    failed: bool,
) -> Uuid {
    // Authenticated historical fixture only: no vault, broker, runtime
    // activation or executable action is constructed by these stored bytes.
    let source = super::setup::ConsentSource::test_registered(service, core);
    let original = Uuid::new_v4();
    let gate = service.store.dispatch_guard().unwrap();
    let guards = vec![super::journal::current_core(service, &gate, core).unwrap()];
    let binding = Binding {
        project,
        session: Uuid::new_v4(),
        setup: source.record.request,
        approval: Uuid::new_v4(),
        account: source.record.binding.clone(),
        consent_digest: "a".repeat(64),
        catalog_digest: "b".repeat(64),
        tool: "issue_read".into(),
        arguments: source
            .record
            .binding
            .configuration
            .read_arguments(
                "issue_read",
                &serde_json::json!({"method":"get","issue_number":42}),
            )
            .unwrap(),
    };
    let mut journal = ActionJournal::new(original, binding, guards);
    journal.write(service, &gate).unwrap();
    journal.record.previous_digest = Some(digest(&journal.record).unwrap());
    journal.record.stage = 2;
    journal.record.phase = ActionPhase::DispatchClaimed;
    journal.record.request_id = Some(serde_json::json!(4));
    journal.record.wire_digest = Some("c".repeat(64));
    journal.write(service, &gate).unwrap();
    journal.record.previous_digest = Some(digest(&journal.record).unwrap());
    journal.record.stage = 3;
    journal.record.phase = ActionPhase::Completed;
    journal.record.result = Some(
        serde_json::json!({"isError":failed,"content":[{"type":"text","text":"Synthetic issue evidence; not independently verified"}]}),
    );
    journal.write(service, &gate).unwrap();
    original
}
