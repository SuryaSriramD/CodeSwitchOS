//! Closed provider-current compatibility activation. A source-bound live backup
//! and completed native source proof precede the one atomic format transition.
//! Historical activation metadata is never a current registry or dispatch grant.
use super::*;
pub(super) const KEY: &str = "native.provider-connections.current.v1";
const COMMAND: &str = "native-provider-connections:v1:activation";
const SELECTED: &str = "providers.connections.v1";
const FORMAT: &str = "conversation_admission";
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Activation {
    format: u32,
    registry_original: String,
    registry_revision: u64,
    registry_digest: String,
    source_digest: String,
    recovery: Recovery,
    guards: Vec<ProjectionGuard>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Recovery {
    Backup {
        request: Uuid,
        package_digest: String,
    },
    Fresh {
        creation_instance: Uuid,
        anchor_digest: String,
        creation_digest: String,
        original: Uuid,
        cohort_request: Uuid,
        core_original: String,
        directory_binding: String,
        closed_source_digest: String,
    },
}
/// Constructed only while borrowing the live backup and exact dispatch owner.
/// The parent initializer cannot construct fields or substitute a saved record.
pub(super) struct Authority {
    stamp: (u64, u64),
    source_digest: String,
    marker: i64,
    recovery: Recovery,
    #[cfg(unix)]
    fresh_files: Option<crate::blobs::inventory::Inventory>,
}
fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|v| v.is_ascii_hexdigit() && !v.is_ascii_uppercase())
}
fn marker(c: &Connection) -> Result<i64> {
    Ok(c.query_row(
        "SELECT version FROM storage_format_versions WHERE format=?1",
        [FORMAT],
        |r| r.get(0),
    )?)
}
fn inventory() -> CommitInventory {
    CommitInventory {
        primary: app(),
        command: app(),
        companions: Default::default(),
        events: vec![],
    }
}
fn valid_guards(guards: &[ProjectionGuard]) -> bool {
    !guards.is_empty()
        && guards.len() <= 16
        && guards
            .iter()
            .any(|g| g.key == CORE && g.expected_revision > 0)
        && !guards.windows(2).any(|w| w[0].key >= w[1].key)
}
fn empty(original: Uuid, source: &str) -> Result<Value> {
    if original.is_nil() || original.get_version_num() != 4 || !digest(source) {
        return Err(Error::InvalidInput);
    }
    Ok(
        serde_json::json!({"registry":{"revision":1,"connections":[]},"digest":hash(&serde_json::to_vec(&("CodeSwitchOS/native-provider-connections-bootstrap/v1", original, source))?)}),
    )
}
fn validate_registry(revision: u64, value: &Value) -> Result<()> {
    if revision == 0
        || value.pointer("/registry/revision").and_then(Value::as_u64) != Some(revision)
        || !value
            .pointer("/registry/connections")
            .is_some_and(Value::is_array)
        || !value
            .get("digest")
            .and_then(Value::as_str)
            .is_some_and(digest)
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
impl Authority {
    fn backup(
        store: &Store,
        gate: &DispatchGuard<'_>,
        backup: &VerifiedUpgradeBackup<'_, '_>,
        source_digest: String,
        expected_stamp: (u64, u64),
    ) -> Result<Self> {
        if !digest(&source_digest) {
            return Err(Error::InvalidInput);
        }
        // The callback borrows genuine native quiescence. Do not call it while
        // holding Store: a legitimate callback may inspect retained metadata.
        backup
            .revalidate_with_dispatch(store, gate)
            .map_err(|_| Error::IntegrityFailed)?;
        let package_digest = backup
            .package_binding_digest()
            .map_err(|_| Error::IntegrityFailed)?;
        let request = backup.request_id();
        let marker = backup
            .conversation_admission_format()
            .ok_or(Error::IntegrityFailed)?;
        if request.is_nil() || !digest(&package_digest) || !matches!(marker, 1 | 2) {
            return Err(Error::IntegrityFailed);
        }
        store.validate_dispatch_guard(gate)?;
        // The subsequent Immediate transaction rechecks this exact completed
        // census/cache stamp. No write between backup validation and publication
        // can become an accepted new source cut.
        Ok(Self {
            stamp: expected_stamp,
            source_digest,
            marker,
            recovery: Recovery::Backup {
                request,
                package_digest,
            },
            #[cfg(unix)]
            fresh_files: None,
        })
    }
    pub(super) fn validate_initialization(
        &self,
        c: &Connection,
        key: &[u8; 32],
        run: &NativeNamespaceCensus,
        value: &Value,
    ) -> Result<()> {
        self.validate(c, key)?;
        if run.selection != NativeNamespaceSelection::ProviderConnections
            || self.stamp != run.stamp
            || self.source_digest != run.scan.digest()
            || *value != empty(run.original, run.scan.digest())?
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    fn validate_files(&self) -> Result<()> {
        #[cfg(unix)]
        match (&self.recovery, &self.fresh_files) {
            (
                Recovery::Fresh {
                    directory_binding, ..
                },
                Some(files),
            ) if files.binding()? == *directory_binding => {}
            (Recovery::Backup { .. }, None) => {}
            _ => return Err(Error::IntegrityFailed),
        }
        Ok(())
    }
    fn validate(&self, c: &Connection, key: &[u8; 32]) -> Result<()> {
        if stamp(c)? != self.stamp || marker(c)? != self.marker || verify(c, key)? {
            return Err(Error::IntegrityFailed);
        }
        self.validate_files()?;
        // Memory's independent witness must agree with the other marker bit.
        memory_activation::verify(c, key)?;
        Ok(())
    }
}
/// Formats 1/2 require absence of every fixed activation witness. Formats 3/4
/// authenticate the exact first activation and original registry independently
/// of any later public registry head. This is compatibility, not latestness.
pub(crate) fn verify(c: &Connection, key: &[u8; 32]) -> Result<bool> {
    let mut b = Budget::new();
    b.charge(4096)?;
    let format = marker(c)?;
    if matches!(format, 1 | 2) {
        if execution_receipts::fixed_original_evidence_present(c, KEY, COMMAND, &mut |n| {
            b.charge(n)
        })? {
            return Err(Error::IntegrityFailed);
        }
        return Ok(false);
    }
    if !matches!(format, 3 | 4) {
        return Err(Error::IntegrityFailed);
    }
    original_companion::charge_original(c, KEY, COMMAND, &mut |n| b.charge(n))?;
    let original = inventory::authenticated_command_projection_in(c, KEY, COMMAND)?
        .ok_or(Error::IntegrityFailed)?;
    let saved: Activation = serde_json::from_value(original.projection.clone())?;
    if saved.format != 1
        || original.result.revision != 1
        || original.ownership != app().ownership
        || saved.registry_original.is_empty()
        || saved.registry_original.len() > 256
        || !digest(&saved.registry_digest)
        || !digest(&saved.source_digest)
        || !valid_guards(&saved.guards)
        || !saved
            .guards
            .iter()
            .any(|g| g.key == SELECTED && g.expected_revision == saved.registry_revision)
    {
        return Err(Error::IntegrityFailed);
    }
    match &saved.recovery {
        Recovery::Backup {
            request,
            package_digest,
        } => {
            if request.is_nil() || !digest(package_digest) {
                return Err(Error::IntegrityFailed);
            }
        }
        Recovery::Fresh {
            creation_instance,
            anchor_digest,
            creation_digest,
            original,
            cohort_request,
            core_original,
            directory_binding,
            closed_source_digest,
        } => {
            if creation_instance.is_nil()
                || original.is_nil()
                || original.get_version_num() != 4
                || cohort_request.is_nil()
                || core_original.is_empty()
                || core_original.len() > 256
                || [
                    anchor_digest,
                    creation_digest,
                    directory_binding,
                    closed_source_digest,
                ]
                .iter()
                .any(|v| !digest(v))
                || saved.registry_original
                    != NativeNamespaceSelection::ProviderConnections.command(*original)?
                || saved.registry_revision != 1
            {
                return Err(Error::IntegrityFailed);
            }
        }
    }
    original_companion::charge_original(c, SELECTED, &saved.registry_original, &mut |n| {
        b.charge(n)
    })?;
    let registry =
        inventory::authenticated_command_projection_in(c, SELECTED, &saved.registry_original)?
            .ok_or(Error::IntegrityFailed)?;
    if registry.result.revision != saved.registry_revision
        || registry.ownership != app().ownership
        || hash(&serde_json::to_vec(&registry.projection)?) != saved.registry_digest
    {
        return Err(Error::IntegrityFailed);
    }
    validate_registry(saved.registry_revision, &registry.projection)?;
    if let Recovery::Fresh { original, .. } = &saved.recovery {
        if registry.projection != empty(*original, &saved.source_digest)? {
            return Err(Error::IntegrityFailed);
        }
    }
    original_companion::authenticate_primary(
        c,
        key,
        SELECTED,
        &saved.registry_original,
        &Projection {
            revision: saved.registry_revision,
            value: registry.projection,
        },
        &mut |n| b.charge(n),
    )?;
    let value = serde_json::to_value(&saved)?;
    let inventory = inventory();
    let prepared = PreparedCommit::new(
        KEY,
        0,
        COMMAND,
        &value,
        &[],
        &[],
        &saved.guards,
        Some(&inventory),
        0,
    )?;
    b.charge(prepared.commit_bytes)?;
    execution_receipts::authenticate_guarded_witness_charged(c, key, &prepared, &mut |n| {
        b.charge(n)
    })?;
    let head: Option<(u64, String)> = c
        .query_row(
            "SELECT revision,value_json FROM projections WHERE projection_key=?1",
            [KEY],
            |r| Ok((r.get(0)?, bounded_text(r, 1, 16384)?)),
        )
        .optional()?;
    let Some((revision, json)) = head else {
        return Err(Error::IntegrityFailed);
    };
    if revision != 1 || serde_json::from_str::<Value>(&json)? != value {
        return Err(Error::IntegrityFailed);
    }
    b.charge(0)?;
    Ok(true)
}
#[allow(clippy::too_many_arguments)]
pub(super) fn publish(
    c: &rusqlite::Transaction<'_>,
    key: &[u8; 32],
    original: &str,
    revision: u64,
    value: &Value,
    guards: &[ProjectionGuard],
    authority: &Authority,
    observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
) -> Result<Projection> {
    // For initialization the selected original was just written in this outer
    // transaction, so stamp validation happened before that fixed first write.
    if marker(c)? != authority.marker || verify(c, key)? || !valid_guards(guards) {
        return Err(Error::IntegrityFailed);
    }
    validate_registry(revision, value)?;
    let mut fixed_guards = guards.to_vec();
    if fixed_guards.iter().any(|g| g.key == SELECTED) {
        return Err(Error::InvalidInput);
    }
    fixed_guards.push(ProjectionGuard {
        key: SELECTED.into(),
        expected_revision: revision,
    });
    fixed_guards.sort_by(|a, b| a.key.cmp(&b.key));
    if fixed_guards.len() > 16 {
        return Err(Error::InvalidInput);
    }
    authority.validate_files()?;
    let saved = Activation {
        format: 1,
        registry_original: original.into(),
        registry_revision: revision,
        registry_digest: hash(&serde_json::to_vec(value)?),
        source_digest: authority.source_digest.clone(),
        recovery: authority.recovery.clone(),
        guards: fixed_guards,
    };
    let value = serde_json::to_value(&saved)?;
    let inventory = inventory();
    let prepared = PreparedCommit::new(
        KEY,
        0,
        COMMAND,
        &value,
        &[],
        &[],
        &saved.guards,
        Some(&inventory),
        0,
    )?;
    let permit = Permit {
        fingerprint: prepared.namespace_fingerprint().into(),
    };
    if prepared
        .with_namespace(permit)
        .apply(c, key, observer)?
        .duplicate
    {
        return Err(Error::IntegrityFailed);
    }
    if c.execute("UPDATE storage_format_versions SET version=CASE version WHEN 1 THEN 3 WHEN 2 THEN 4 END WHERE format=?1 AND version=?2",rusqlite::params![FORMAT,authority.marker])? != 1 { return Err(Error::IntegrityFailed); }
    if !verify(c, key)? {
        return Err(Error::IntegrityFailed);
    }
    memory_activation::verify(c, key)?;
    authority.validate_files()?;
    Ok(Projection { revision: 1, value })
}
impl Store {
    /// Historical format observation only. A true result cannot replace a
    /// completed current namespace proof at preparation or the outbound gate.
    pub fn provider_connections_current_activated_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
    ) -> Result<bool> {
        self.validate_dispatch_guard(gate)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let activated = verify(&tx, &self.key)?;
        tx.commit()?;
        Ok(activated)
    }
    /// Fixed empty metadata initialization. Existing stores require the actual
    /// live backup even when the complete protected namespace is empty.
    pub fn initialize_empty_provider_connections_with_backup_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        run: &mut NativeNamespaceCensus,
        backup: &VerifiedUpgradeBackup<'_, '_>,
        guards: &[ProjectionGuard],
    ) -> Result<NativeNamespaceReceipt> {
        if run.selection != NativeNamespaceSelection::ProviderConnections
            || !run.progress()?.complete
            || run.scan.namespace_writes() != 0
        {
            return Err(Error::InvalidInput);
        }
        let authority = Authority::backup(self, gate, backup, run.scan.digest().into(), run.stamp)?;
        let value = empty(run.original, run.scan.digest())?;
        self.initialize_native_namespace_with_provider(
            gate,
            run,
            &value,
            guards,
            Some(authority),
            &mut |_| Ok(()),
        )
    }
    /// Activates only an already owned and completely proven current registry.
    /// No absent or legacy-unowned head is adopted; the backup stays borrowed
    /// through this guarded transaction and is invalidated by the commit.
    pub fn activate_provider_connections_with_backup_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        backup: &VerifiedUpgradeBackup<'_, '_>,
        guards: &[ProjectionGuard],
    ) -> Result<Projection> {
        self.validate_dispatch_guard(gate)?;
        if !valid_guards(guards) {
            return Err(Error::InvalidInput);
        }
        let (before, value, original, source) = {
            let c = self.lock()?;
            let mut b = Budget::new();
            let (value, original, source) =
                self.provider_connections_source_in(&c, &mut |n| b.charge(n))?;
            (stamp(&c)?, value, original, source)
        };
        let authority = Authority::backup(self, gate, backup, source, before)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        authority.validate(&tx, &self.key)?;
        let mut b = Budget::new();
        let (current, current_original, current_source) =
            self.provider_connections_source_in(&tx, &mut |n| b.charge(n))?;
        if current != value
            || current_original != original
            || current_source != authority.source_digest
        {
            return Err(Error::IntegrityFailed);
        }
        let projection = publish(
            &tx,
            &self.key,
            &original,
            value.revision,
            &value.value,
            guards,
            &authority,
            &mut |_| Ok(()),
        )?;
        tx.commit()?;
        self.advance_namespace_cache_after_native_commit(&c, before, COMMAND);
        Ok(projection)
    }
}
#[cfg(test)]
#[path = "namespace_provider_connections_tests.rs"]
mod tests;

#[cfg(unix)]
#[path = "namespace_provider_connections_fresh.rs"]
pub(crate) mod fresh;

/// Only the fixed transaction below can mint a provider write permit. A public
/// JSON receipt or generic caller cannot bypass the completed current source.
pub(crate) struct WritePermit {
    fingerprint: String,
}
pub(crate) fn guard_write(
    c: &Connection,
    key: &[u8; 32],
    primary: &str,
    updates: &[&ProjectionUpdate],
    fingerprint: &str,
    permit: Option<&WritePermit>,
) -> Result<()> {
    let selected = primary == SELECTED || updates.iter().any(|u| u.key == SELECTED);
    if !selected {
        return if permit.is_none() {
            Ok(())
        } else {
            Err(Error::InvalidInput)
        };
    }
    if !verify(c, key)? {
        // Historical format1/2 writers remain readable, but positive consumers
        // are unavailable until activation. A closed permit always needs3/4.
        return if permit.is_none() {
            Ok(())
        } else {
            Err(Error::InvalidInput)
        };
    }
    if primary != SELECTED
        || !updates.is_empty()
        || !permit.is_some_and(|p| p.fingerprint == fingerprint)
    {
        return Err(Error::InvalidInput);
    }
    Ok(())
}
impl Store {
    /// One Store transaction authenticates both compatibility and latestness.
    /// This metadata read performs no scan; cold/unproven state is unavailable.
    pub fn read_provider_connections_current(&self) -> Result<Projection> {
        self.read_provider_connections_current_observed(|| Ok(()))
    }
    fn read_provider_connections_current_observed(
        &self,
        observed: impl FnOnce() -> Result<()>,
    ) -> Result<Projection> {
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        if !verify(&tx, &self.key)? {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let mut b = Budget::new();
        let result = self.require_native_namespace_current_in(
            &tx,
            NativeNamespaceSelection::ProviderConnections,
            &mut |n| b.charge(n),
        )?;
        validate_registry(result.revision, &result.value)?;
        observed()?;
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        Ok(result)
    }
    pub fn read_provider_connections_current_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
    ) -> Result<Projection> {
        self.validate_dispatch_guard(gate)?;
        let projection = self.read_provider_connections_current()?;
        self.validate_dispatch_guard(gate)?;
        Ok(projection)
    }
    /// Fixed application registry writer. Exact historical duplicate recovery
    /// precedes current-source requirements; every fresh write checks the actual
    /// protected namespace inside the same Immediate transaction as publication.
    pub fn commit_provider_connections_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        expected_revision: u64,
        command: &str,
        value: &Value,
        event: &NewEvent,
    ) -> Result<CommitResult> {
        self.validate_dispatch_guard(gate)?;
        validate_registry(
            expected_revision
                .checked_add(1)
                .ok_or(Error::InvalidInput)?,
            value,
        )?;
        if expected_revision == 0
            || event.project_id != "application:connections"
            || !matches!(
                event.kind.as_str(),
                "providerConnectionBound" | "providerConnectionDisconnected"
            )
        {
            return Err(Error::InvalidInput);
        }
        let events = std::slice::from_ref(event);
        let mut inventory = inventory();
        inventory.events.push(app());
        let prepared = PreparedCommit::new(
            SELECTED,
            expected_revision,
            command,
            value,
            events,
            &[],
            &[],
            Some(&inventory),
            0,
        )?;
        let permit = WritePermit {
            fingerprint: prepared.namespace_fingerprint().into(),
        };
        let prepared = prepared.with_provider_connections(permit);
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
            [command],
            |r| r.get::<_, bool>(0),
        )?;
        if exists {
            let result = prepared.apply(&tx, &self.key, &mut |_| Ok(()))?;
            if !result.duplicate {
                return Err(Error::IntegrityFailed);
            }
            return Ok(result);
        }
        if !verify(&tx, &self.key)? {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let mut b = Budget::new();
        let current = self.require_native_namespace_current_in(
            &tx,
            NativeNamespaceSelection::ProviderConnections,
            &mut |n| b.charge(n),
        )?;
        if current.revision != expected_revision {
            return Err(Error::RevisionConflict {
                expected: expected_revision,
                actual: current.revision,
            });
        }
        let result = prepared.apply(&tx, &self.key, &mut |_| Ok(()))?;
        if result.duplicate {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        self.advance_namespace_cache_after_native_commit(&c, before, command);
        Ok(result)
    }
}

#[cfg(unix)]
#[path = "namespace_provider_connections_metadata.rs"]
pub(crate) mod metadata;
