//! Application bindings are separate from provider authentication and execution eligibility.
//! Disconnecting here never logs out an official runtime or deletes its history.
use crate::{service::CoordinatorService, Actor, Error, Result};
use codeswitch_providers::{
    AuthenticationState, ConnectionAuthMode, ConnectionObservation, ProviderKind,
};
use codeswitch_storage::{
    redact_text, CommitInventory, InventoryAttribution, InventoryOwnership, NewEvent,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub(crate) const KEY: &str = "providers.connections.v1";
const EVENTS_SCOPE: &str = "application:connections";

#[path = "provider_submission.rs"]
mod submission;
pub use submission::ProviderSubmissionBinding;
#[path = "connections_history.rs"]
mod history;
pub use history::{ConnectionHistoryPage, ConnectionHistoryRequest};
#[path = "connections_current.rs"]
pub(crate) mod current;
pub use current::{ProviderConnectionInitialization, ProviderConnectionInspection};
#[cfg(unix)]
#[path = "connections_metadata_upgrade.rs"]
mod metadata_upgrade;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConnection {
    pub id: String,
    pub provider: ProviderKind,
    pub account_fingerprint: String,
    pub account_label: Option<String>,
    pub auth_mode: ConnectionAuthMode,
    pub version: String,
    pub connected_at: String,
    pub last_observed_at: String,
    pub status: ConnectionStatus,
    pub generation: u64,
    pub execution_eligible: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionStatus {
    Connected,
    Disconnected,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionRegistry {
    pub revision: u64,
    pub connections: Vec<ProviderConnection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ConnectionOperation {
    Connect {
        provider: ProviderKind,
        expected_fingerprint: String,
        expected_runtime_version: String,
    },
    Disconnect {
        provider: ProviderKind,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionCommand {
    pub command_id: String,
    pub expected_revision: u64,
    pub actor: Actor,
    pub operation: ConnectionOperation,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    registry: ConnectionRegistry,
    digest: String,
}

fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

impl CoordinatorService {
    pub fn connections(&self) -> Result<ConnectionRegistry> {
        load_registry(&self.store)
    }

    /// Preflight a local user's command before the broker performs any runtime status call.
    /// Recheck again at commit: a status process is outside the store transaction.
    pub fn preflight_connection(
        &self,
        command: &ConnectionCommand,
    ) -> Result<Option<ConnectionRegistry>> {
        validate_request(command)?;
        if let Some(previous) = self.connection_receipt(command)? {
            return Ok(Some(previous));
        }
        let current = match self.connection_current_or_original(command)? {
            CurrentOrOriginal::Current(current) => current,
            CurrentOrOriginal::Original(original) => return Ok(Some(original)),
        };
        if current.revision != command.expected_revision {
            // An identical concurrent request may have committed after the first receipt lookup.
            if let Some(previous) = self.connection_receipt(command)? {
                return Ok(Some(previous));
            }
            return Err(Error::StaleRevision {
                expected: command.expected_revision,
                actual: current.revision,
            });
        }
        Ok(None)
    }
}

enum CurrentOrOriginal {
    Current(ConnectionRegistry),
    Original(ConnectionRegistry),
}

pub(crate) fn load_registry(store: &codeswitch_storage::Store) -> Result<ConnectionRegistry> {
    let projection = store.read_provider_connections_current().map_err(|error| {
        Error::Persistence(format!("Current provider connections are unavailable; preserved history requires native recovery: {error}"))
    })?;
    decode_registry(projection)
}
fn decode_registry(projection: codeswitch_storage::Projection) -> Result<ConnectionRegistry> {
    let receipt: Receipt = serde_json::from_value(projection.value).map_err(persistence)?;
    if receipt.registry.revision != projection.revision || projection.revision == 0 {
        return Err(Error::Persistence(
            "Connection registry revision is inconsistent".into(),
        ));
    }
    Ok(receipt.registry)
}

impl CoordinatorService {
    /// Observation is supplied only by the trusted native broker, never accepted from IPC JSON.
    pub fn update_connection(
        &self,
        command: &ConnectionCommand,
        observation: Option<&ConnectionObservation>,
    ) -> Result<ConnectionRegistry> {
        if let Some(previous) = self.preflight_connection(command)? {
            return Ok(previous);
        }
        let mut registry = match self.connection_current_or_original(command)? {
            CurrentOrOriginal::Current(current) => current,
            CurrentOrOriginal::Original(original) => return Ok(original),
        };
        // A concurrent different command may have committed between the two reads.
        if registry.revision != command.expected_revision {
            if let Some(previous) = self.connection_receipt(command)? {
                return Ok(previous);
            }
            return Err(Error::StaleRevision {
                expected: command.expected_revision,
                actual: registry.revision,
            });
        }
        let (kind, payload) = match &command.operation {
            ConnectionOperation::Connect {
                provider,
                expected_fingerprint,
                expected_runtime_version,
            } => {
                let observed = observation.ok_or_else(|| {
                    Error::InvalidInput(
                        "A fresh official-runtime account observation is required".into(),
                    )
                })?;
                if observed.provider != *provider
                    || !observed.installed
                    || observed.authentication != AuthenticationState::Authenticated
                    || observed.auth_mode != ConnectionAuthMode::Subscription
                {
                    return Err(Error::Permission(
                        "The official runtime must report a signed-in subscription account".into(),
                    ));
                }
                if observed.account_fingerprint.as_deref() != Some(expected_fingerprint)
                    || observed.version.as_deref() != Some(expected_runtime_version)
                {
                    return Err(Error::Permission("The account or runtime changed since the preview. Check the native account again.".into()));
                }
                // Validate timestamps rather than accepting arbitrary status payload text.
                let observed_at = chrono::DateTime::parse_from_rfc3339(&observed.observed_at)
                    .map_err(|_| {
                        Error::InvalidInput("Invalid account observation timestamp".into())
                    })?;
                let age = chrono::Utc::now()
                    .signed_duration_since(observed_at.with_timezone(&chrono::Utc));
                if age.num_seconds() < -30 || age.num_seconds() > 120 {
                    return Err(Error::Permission(
                        "The account preview is no longer fresh. Check the native account again."
                            .into(),
                    ));
                }
                let previous = registry
                    .connections
                    .iter()
                    .find(|binding| binding.provider == *provider)
                    .cloned();
                let generation = previous
                    .as_ref()
                    .map_or(Some(1), |binding| binding.generation.checked_add(1))
                    .ok_or_else(|| Error::InvalidState("Account generation exhausted".into()))?;
                let connection = ProviderConnection {
                    id: Uuid::new_v4().to_string(), provider: *provider, account_fingerprint: expected_fingerprint.clone(),
                    account_label: observed.account_label.as_deref().map(redact_text).map(|label| label.chars().take(200).collect()),
                    auth_mode: ConnectionAuthMode::Subscription, version: expected_runtime_version.clone(),
                    connected_at: chrono::Utc::now().to_rfc3339(), last_observed_at: observed.observed_at.clone(),
                    status: ConnectionStatus::Connected, generation, execution_eligible: false,
                    detail: "Application binding saved. Billing precedence, sandbox controls and native execution remain unqualified.".into(),
                };
                registry
                    .connections
                    .retain(|binding| binding.provider != *provider);
                registry.connections.push(connection.clone());
                (
                    "providerConnectionBound",
                    serde_json::json!({"previous": previous, "connection": connection, "inferenceCalls": 0, "historyImported": 0}),
                )
            }
            ConnectionOperation::Disconnect { provider } => {
                let connection = registry
                    .connections
                    .iter_mut()
                    .find(|binding| {
                        binding.provider == *provider
                            && binding.status == ConnectionStatus::Connected
                    })
                    .ok_or_else(|| {
                        Error::InvalidState(
                            "No active application connection exists for this provider".into(),
                        )
                    })?;
                let previous = connection.clone();
                connection.generation = connection
                    .generation
                    .checked_add(1)
                    .ok_or_else(|| Error::InvalidState("Account generation exhausted".into()))?;
                connection.status = ConnectionStatus::Disconnected;
                connection.execution_eligible = false;
                connection.detail = "Disconnected from CodeSwitchOS. Official runtime login and history were not changed.".into();
                (
                    "providerConnectionDisconnected",
                    serde_json::json!({"previous":previous,"connection":connection,"providerLogout":false,"inferenceCalls":0}),
                )
            }
        };
        registry.revision = registry
            .revision
            .checked_add(1)
            .ok_or_else(|| Error::InvalidState("Connection revision exhausted".into()))?;
        let receipt = serde_json::to_value(Receipt {
            registry: registry.clone(),
            digest: command_digest(command)?,
        })
        .map_err(persistence)?;
        let events = [NewEvent::new(EVENTS_SCOPE, kind, payload)];
        let committed = {
            let gate = self.store.dispatch_guard().map_err(persistence)?;
            self.store.commit_provider_connections_with_dispatch(
                &gate,
                command.expected_revision,
                &command.command_id,
                &receipt,
                &events[0],
            )
        };
        if let Err(error) = committed {
            if let Some(previous) = self.connection_receipt(command)? {
                return Ok(previous);
            }
            return Err(persistence(error));
        }
        Ok(registry)
    }

    /// Another Store may commit this exact original between preflight and the
    /// next current read. A cold/stale proof never permits another write: only
    /// the already authenticated original can be returned from this branch.
    fn connection_current_or_original(
        &self,
        command: &ConnectionCommand,
    ) -> Result<CurrentOrOriginal> {
        match self.connections() {
            Ok(current) => Ok(CurrentOrOriginal::Current(current)),
            Err(error) => self
                .connection_receipt(command)?
                .map(CurrentOrOriginal::Original)
                .ok_or(error),
        }
    }

    fn connection_receipt(
        &self,
        command: &ConnectionCommand,
    ) -> Result<Option<ConnectionRegistry>> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let budget = self
            .store
            .evidence_read_budget(&gate)
            .map_err(persistence)?;
        let Some(original) = self
            .store
            .load_command_evidence(KEY, &command.command_id)
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let receipt: Receipt =
            serde_json::from_value(original.projection.clone()).map_err(persistence)?;
        if receipt.digest != command_digest(command)? {
            return Err(Error::InvalidInput(
                "Command identity was already used for a different request".into(),
            ));
        }
        if command.expected_revision.checked_add(1) != Some(original.result.revision)
            || receipt.registry.revision != original.result.revision
            || original.events.len() != 1
            || original.events[0].project_id != EVENTS_SCOPE
        {
            return Err(Error::Persistence(
                "Connection original receipt is inconsistent".into(),
            ));
        }
        let events: Vec<_> = original
            .events
            .into_iter()
            .map(|event| NewEvent {
                project_id: event.project_id,
                kind: event.kind,
                payload: event.payload,
            })
            .collect();
        // Exact historical recipes only. A later public head does not change
        // the original ownership recipe, and neither path can publish a write.
        if let Err(error) = self.store.observe_inventoried_commit_with_dispatch(
            &gate,
            KEY,
            command.expected_revision,
            &command.command_id,
            &original.projection,
            &events,
            &[],
            &connection_inventory(),
        ) {
            self.store
                .observe_guarded_commit_with_dispatch(
                    &gate,
                    KEY,
                    command.expected_revision,
                    &command.command_id,
                    &original.projection,
                    &events,
                    &[],
                )
                .map_err(|_| persistence(error))?;
        }
        budget.check().map_err(persistence)?;
        Ok(Some(receipt.registry))
    }
}

// Provider bindings and their redacted account events are application data.
// This attribution neither enrolls a project nor authorizes deletion or input.
fn connection_inventory() -> CommitInventory {
    let application = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    CommitInventory {
        primary: application.clone(),
        command: application.clone(),
        events: vec![application],
        companions: Default::default(),
    }
}

fn command_digest(command: &ConnectionCommand) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(command).map_err(persistence)?)
    ))
}

fn validate_request(command: &ConnectionCommand) -> Result<()> {
    if command.actor != Actor::User {
        return Err(Error::Permission(
            "Only the user can change account connections".into(),
        ));
    }
    if command.command_id.is_empty() || command.command_id.len() > 128 {
        return Err(Error::InvalidInput(
            "A bounded command identity is required".into(),
        ));
    }
    if let ConnectionOperation::Connect {
        expected_fingerprint,
        expected_runtime_version,
        ..
    } = &command.operation
    {
        if expected_fingerprint.len() != 64
            || !expected_fingerprint
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || expected_runtime_version.is_empty()
            || expected_runtime_version.len() > 256
        {
            return Err(Error::InvalidInput(
                "Check the native account before connecting".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "connections_ownership_tests.rs"]
mod ownership_tests;
