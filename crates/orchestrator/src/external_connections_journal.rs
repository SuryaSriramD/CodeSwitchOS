//! Per-connection original intent/result records. No credentials, event journal
//! replay or deserialized authority. Existing schema 9 inventoried commits only.
use super::{github::GithubReadConfiguration, persistence, unavailable, Result};
use crate::{
    execution::{CoreSession, ExecutionAuthority, KEY as CORE_KEY},
    service::CoordinatorService,
};
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, ProjectionGuard,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AccountBinding {
    pub connection: Uuid,
    pub account: Uuid,
    pub reference: Uuid,
    pub authorization_generation: u64,
    pub credential_generation: u64,
    pub configuration: GithubReadConfiguration,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum AccountState {
    PendingCredential,
    Registered,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Record {
    pub format: u32,
    pub revision: u64,
    pub request: Uuid,
    pub previous_digest: Option<String>,
    pub guards: Vec<ProjectionGuard>,
    pub binding: AccountBinding,
    pub state: AccountState,
}
pub(super) fn key(connection: Uuid) -> String {
    format!("external.connection.v1.{connection}")
}
fn command(request: Uuid, revision: u64) -> String {
    format!("external-connection:v1:{request}:record:{revision}")
}
fn inventory() -> CommitInventory {
    let a = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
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
fn value(record: &Record) -> Result<serde_json::Value> {
    let bytes = serde_json::to_vec(record).map_err(persistence)?;
    if bytes.len() > 16 * 1024 {
        return Err(unavailable());
    }
    serde_json::from_slice(&bytes).map_err(persistence)
}
fn digest(record: &Record) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(record).map_err(persistence)?)
    ))
}
fn valid(record: &Record) -> Result<()> {
    record.binding.configuration.validate()?;
    if record.format != 1
        || record.request.is_nil()
        || record.binding.connection.is_nil()
        || record.binding.account.is_nil()
        || record.binding.reference.is_nil()
        || record.binding.authorization_generation != 1
        || record.binding.credential_generation != 1
        || record.guards.len() != 1
        || record.guards[0].key != CORE_KEY
        || record.guards[0].expected_revision == 0
        || !matches!(
            (&record.state, record.revision, &record.previous_digest),
            (AccountState::PendingCredential, 1, None) | (AccountState::Registered, 2, Some(_))
        )
    {
        return Err(unavailable());
    }
    if record.previous_digest.as_ref().is_some_and(|d| {
        d.len() != 64
            || !d
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }) {
        return Err(unavailable());
    }
    Ok(())
}
pub(super) fn current_core(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    core: &CoreSession,
) -> Result<ProjectionGuard> {
    service
        .store
        .validate_dispatch_guard(gate)
        .map_err(persistence)?;
    let snapshot = ExecutionAuthority::new(&service.store).snapshot()?;
    if snapshot.core_instance != Some(core.instance())
        || snapshot.core_generation != core.generation()
    {
        return Err(unavailable());
    }
    Ok(ProjectionGuard {
        key: CORE_KEY.into(),
        expected_revision: snapshot.revision,
    })
}
pub(super) fn latest(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    connection: Uuid,
) -> Result<Option<Record>> {
    service
        .store
        .validate_dispatch_guard(gate)
        .map_err(persistence)?;
    service
        .store
        .authenticated_latest_projection(&key(connection))
        .map_err(persistence)?
        .map(|p| {
            let record: Record =
                serde_json::from_value(p.projection.clone()).map_err(persistence)?;
            valid(&record)?;
            if record.binding.connection != connection
                || record.revision != p.result.revision
                || p.command_id != command(record.request, record.revision)
                || p.ownership != inventory().primary.ownership
            {
                return Err(unavailable());
            }
            service
                .store
                .observe_inventoried_commit_with_dispatch(
                    gate,
                    &key(connection),
                    record.revision - 1,
                    &p.command_id,
                    &p.projection,
                    &[],
                    &record.guards,
                    &inventory(),
                )
                .map_err(persistence)?;
            Ok(record)
        })
        .transpose()
}
/// Authenticate the retained original registration independently of current
/// positive dispatch permission. This returns no credential or execution owner.
pub(super) fn observe_original(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    record: &Record,
) -> Result<()> {
    valid(record)?;
    service
        .store
        .observe_inventoried_commit_with_dispatch(
            gate,
            &key(record.binding.connection),
            record.revision - 1,
            &command(record.request, record.revision),
            &value(record)?,
            &[],
            &record.guards,
            &inventory(),
        )
        .map_err(persistence)?;
    Ok(())
}
/// Exact retained write owner. Spent before the Store call; lost acknowledgments
/// can inspect only this immutable recipe and cannot issue another commit.
pub(super) struct OriginalWrite {
    service: Arc<CoordinatorService>,
    pub record: Record,
    attempted: bool,
}
impl OriginalWrite {
    pub fn pending(
        service: &Arc<CoordinatorService>,
        core: &CoreSession,
        request: Uuid,
        binding: AccountBinding,
    ) -> Result<Self> {
        let gate = service.store.dispatch_guard().map_err(persistence)?;
        let guard = current_core(service, &gate, core)?;
        if latest(service, &gate, binding.connection)?.is_some() {
            return Err(unavailable());
        }
        let record = Record {
            format: 1,
            revision: 1,
            request,
            previous_digest: None,
            guards: vec![guard],
            binding,
            state: AccountState::PendingCredential,
        };
        valid(&record)?;
        Ok(Self {
            service: Arc::clone(service),
            record,
            attempted: false,
        })
    }
    pub fn registered(&self, core: &CoreSession) -> Result<Self> {
        let gate = self.service.store.dispatch_guard().map_err(persistence)?;
        let guard = current_core(&self.service, &gate, core)?;
        if latest(&self.service, &gate, self.record.binding.connection)?.as_ref()
            != Some(&self.record)
            || self.record.state != AccountState::PendingCredential
        {
            return Err(unavailable());
        }
        let mut record = self.record.clone();
        record.revision = 2;
        record.state = AccountState::Registered;
        record.previous_digest = Some(digest(&self.record)?);
        record.guards = vec![guard];
        valid(&record)?;
        Ok(Self {
            service: Arc::clone(&self.service),
            record,
            attempted: false,
        })
    }
    pub fn write(&mut self, core: &CoreSession) -> Result<()> {
        if self.attempted {
            return Err(unavailable());
        }
        self.attempted = true;
        let gate = self.service.store.dispatch_guard().map_err(persistence)?;
        if current_core(&self.service, &gate, core)? != self.record.guards[0] {
            return Err(unavailable());
        }
        let prior = latest(&self.service, &gate, self.record.binding.connection)?;
        match (&self.record.state, prior) {
            (AccountState::PendingCredential, None) => (),
            (AccountState::Registered, Some(previous))
                if previous.state == AccountState::PendingCredential
                    && previous.binding == self.record.binding
                    && previous.request == self.record.request
                    && Some(digest(&previous)?) == self.record.previous_digest => {}
            _ => return Err(unavailable()),
        }
        let receipt = self
            .service
            .store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(self.record.binding.connection),
                self.record.revision - 1,
                &command(self.record.request, self.record.revision),
                &value(&self.record)?,
                &[],
                &[],
                &self.record.guards,
                &inventory(),
            )
            .map_err(persistence)?;
        // Historical duplicate acknowledgment is readable evidence only. Even an
        // identical original recipe cannot substitute for this native write.
        if receipt.duplicate {
            return Err(unavailable());
        }
        Ok(())
    }
    pub fn inspect(&self) -> Result<bool> {
        let gate = self.service.store.dispatch_guard().map_err(persistence)?;
        let Some(p) = self
            .service
            .store
            .authenticated_command_projection(
                &key(self.record.binding.connection),
                &command(self.record.request, self.record.revision),
            )
            .map_err(persistence)?
        else {
            return if self.attempted {
                Err(unavailable())
            } else {
                Ok(false)
            };
        };
        if p.result.revision != self.record.revision
            || p.projection != value(&self.record)?
            || p.ownership != inventory().primary.ownership
        {
            return Err(unavailable());
        }
        self.service
            .store
            .observe_inventoried_commit_with_dispatch(
                &gate,
                &key(self.record.binding.connection),
                self.record.revision - 1,
                &command(self.record.request, self.record.revision),
                &p.projection,
                &[],
                &self.record.guards,
                &inventory(),
            )
            .map_err(persistence)?;
        Ok(true)
    }
}
