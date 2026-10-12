//! Shared commit preparation and transaction-local receipt engine.
use super::*;
#[path = "execution_receipts.rs"]
pub(super) mod execution_receipts;

pub(super) struct PreparedCommit<'a> {
    pub(super) key: &'a str,
    expected_revision: u64,
    pub(super) command_id: &'a str,
    projection_json: String,
    new_events: &'a [NewEvent],
    updates: Vec<&'a ProjectionUpdate>,
    guards: Vec<ProjectionGuard>,
    inventory: Option<&'a CommitInventory>,
    base_request_hash: String,
    fingerprint: String,
    projection_bindings: Option<std::collections::BTreeMap<String, String>>,
    pub(super) commit_bytes: usize,
    continuity: bool,
    continuity_projection_count: usize,
    additional_commit_bytes: usize,
    reviewer: Option<request_claims::reviewer_queue::WritePermit>,
    namespace: Option<crate::namespace_initialization::Permit>,
    canonical: Option<crate::canonical_chat_evidence::Permit>,
    provider_connections:
        Option<crate::namespace_initialization::provider_connections::WritePermit>,
}
impl<'a> PreparedCommit<'a> {
    pub(super) fn namespace_fingerprint(&self) -> &str {
        &self.fingerprint
    }
    pub(super) fn with_namespace(
        mut self,
        permit: crate::namespace_initialization::Permit,
    ) -> Self {
        self.namespace = Some(permit);
        self
    }
    pub(super) fn with_canonical(mut self, permit: crate::canonical_chat_evidence::Permit) -> Self {
        self.canonical = Some(permit);
        self
    }
    pub(super) fn with_provider_connections(
        mut self,
        permit: crate::namespace_initialization::provider_connections::WritePermit,
    ) -> Self {
        self.provider_connections = Some(permit);
        self
    }
    pub(super) fn dependent_count(&self) -> usize {
        self.updates.len() + self.guards.len() + self.continuity_projection_count
    }
    /// Count every distinct touched/read projection in a multi-original
    /// transaction, including storage-generated continuity records. The first
    /// primary is the publication root; all other primary keys are dependents.
    pub(super) fn check_batch_dependencies(&self, others: &[&PreparedCommit<'_>]) -> Result<()> {
        let mut keys = std::collections::BTreeSet::new();
        for prepared in std::iter::once(self).chain(others.iter().copied()) {
            keys.insert(prepared.key.to_owned());
            keys.extend(prepared.updates.iter().map(|v| v.key.clone()));
            keys.extend(prepared.guards.iter().map(|v| v.key.clone()));
            if prepared.continuity {
                execution_receipts::add_projection_keys(prepared, &mut keys);
            }
        }
        keys.remove(self.key);
        if keys.len() > MAX_DEPENDENT_PROJECTIONS {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        key: &'a str,
        expected_revision: u64,
        command_id: &'a str,
        new_projection: &Value,
        new_events: &'a [NewEvent],
        updates: &'a [ProjectionUpdate],
        guards: &[ProjectionGuard],
        inventory: Option<&'a CommitInventory>,
        additional_commit_bytes: usize,
    ) -> Result<Self> {
        Self::new_internal(
            key,
            expected_revision,
            command_id,
            new_projection,
            new_events,
            updates,
            guards,
            inventory,
            additional_commit_bytes,
            true,
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn new_internal(
        key: &'a str,
        expected_revision: u64,
        command_id: &'a str,
        new_projection: &Value,
        new_events: &'a [NewEvent],
        updates: &'a [ProjectionUpdate],
        guards: &[ProjectionGuard],
        inventory: Option<&'a CommitInventory>,
        additional_commit_bytes: usize,
        continuity: bool,
    ) -> Result<Self> {
        validate_id(key)?;
        validate_id(command_id)?;
        if expected_revision >= i64::MAX as u64
            || new_events.len() > MAX_PAGE_SIZE
            || updates.len() > MAX_DEPENDENT_PROJECTIONS
            || guards.len() > MAX_DEPENDENT_PROJECTIONS - updates.len()
        {
            return Err(Error::InvalidInput);
        }
        let mut updates: Vec<_> = updates.iter().collect();
        updates.sort_by(|a, b| a.key.cmp(&b.key));
        for (index, update) in updates.iter().enumerate() {
            validate_id(&update.key)?;
            if update.key == key
                || update.expected_revision >= i64::MAX as u64
                || (index > 0 && updates[index - 1].key == update.key)
            {
                return Err(Error::InvalidInput);
            }
        }
        let mut guards = guards.to_vec();
        guards.sort_by(|a, b| a.key.cmp(&b.key));
        for (index, guard) in guards.iter().enumerate() {
            validate_id(&guard.key)?;
            if guard.key == key
                || guard.expected_revision > i64::MAX as u64
                || (index > 0 && guards[index - 1].key == guard.key)
                || updates
                    .binary_search_by(|update| update.key.cmp(&guard.key))
                    .is_ok()
            {
                return Err(Error::InvalidInput);
            }
        }
        for event in new_events {
            validate_id(&event.project_id)?;
            validate_id(&event.kind)?;
        }
        if let Some(inventory) = inventory {
            inventory::validate_commit(inventory, &updates, new_events.len())?;
        }
        let projection_json = serde_json::to_string(new_projection)?;
        // Preserve both existing commit and commit_guarded fingerprints when updates are absent.
        let request_value = canonical_value(&if !updates.is_empty() {
            serde_json::to_value((
                "companionCommitV1",
                key,
                expected_revision,
                new_projection,
                new_events,
                &updates,
                &guards,
            ))?
        } else if guards.is_empty() {
            serde_json::to_value((key, expected_revision, new_projection, new_events))?
        } else {
            serde_json::to_value((
                "guardedCommitV1",
                key,
                expected_revision,
                new_projection,
                new_events,
                &guards,
            ))?
        });
        let base_request_bytes = Zeroizing::new(serde_json::to_vec(&request_value)?);
        if base_request_bytes.len() > MAX_COMMIT_BYTES {
            return Err(Error::InvalidInput);
        }
        let base_request_hash = hex::encode(Sha256::digest(base_request_bytes.as_slice()));
        let projection_bindings = inventory
            .map(|_| {
                inventory::projection_bindings(key, expected_revision, &projection_json, &updates)
            })
            .transpose()?;
        let request_value = if let Some(inventory) = inventory {
            canonical_value(&serde_json::to_value((
                "inventoriedCommitV1",
                &base_request_hash,
                inventory,
                projection_bindings.as_ref().ok_or(Error::IntegrityFailed)?,
            ))?)
        } else {
            request_value
        };
        let request = Zeroizing::new(serde_json::to_vec(&request_value)?);
        if request.len() > MAX_COMMIT_BYTES
            || (inventory.is_some()
                && base_request_bytes
                    .len()
                    .checked_add(request.len())
                    .is_none_or(|bytes| bytes > MAX_COMMIT_BYTES))
        {
            return Err(Error::InvalidInput);
        }
        let commit_bytes = request.len()
            + if inventory.is_some() {
                base_request_bytes.len()
            } else {
                0
            };
        if commit_bytes
            .checked_add(additional_commit_bytes)
            .is_none_or(|bytes| bytes > MAX_COMMIT_BYTES)
        {
            return Err(Error::InvalidInput);
        }
        if redact_value(new_projection) != *new_projection
            || updates
                .iter()
                .any(|update| redact_value(&update.value) != update.value)
            || new_events
                .iter()
                .any(|event| redact_value(&event.payload) != event.payload)
            || redaction::contains_sensitive(
                std::str::from_utf8(&request).map_err(|_| Error::InvalidInput)?,
            )
            || redaction::contains_sensitive(
                std::str::from_utf8(&base_request_bytes).map_err(|_| Error::InvalidInput)?,
            )
        {
            return Err(Error::SensitiveData);
        }
        let fingerprint = hex::encode(Sha256::digest(request.as_slice()));
        // This reserve is computed before any transaction effects and joins
        // every existing batch aggregate. Original request bytes are unchanged.
        // Apply checks the combined bound only after original duplicate lookup.
        let commit_bytes = if continuity {
            commit_bytes
                .checked_add(execution_receipts::budget(
                    key,
                    command_id,
                    new_projection,
                    &updates,
                )?)
                .ok_or(Error::InvalidInput)?
        } else {
            commit_bytes
        };
        let continuity_projection_count = if continuity {
            execution_receipts::dependent_count(key, new_projection, &updates)
        } else {
            0
        };
        Ok(Self {
            key,
            expected_revision,
            command_id,
            projection_json,
            new_events,
            updates,
            guards,
            inventory,
            base_request_hash,
            fingerprint,
            projection_bindings,
            commit_bytes,
            continuity,
            continuity_projection_count,
            additional_commit_bytes,
            reviewer: None,
            namespace: None,
            canonical: None,
            provider_connections: None,
        })
    }

    pub(super) fn reviewer_fingerprint(&self) -> &str {
        &self.fingerprint
    }
    pub(super) fn with_reviewer(
        mut self,
        permit: request_claims::reviewer_queue::WritePermit,
    ) -> Self {
        self.reviewer = Some(permit);
        self
    }

    /// Apply only inside the caller's single transaction. Legacy and bounded
    /// archive batches share exactly the same request bytes and receipt engine.
    pub(super) fn apply(
        &self,
        transaction: &rusqlite::Transaction<'_>,
        key_material: &[u8; 32],
        observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        if self.continuity {
            execution_receipts::reject_reserved(self)?;
        }
        crate::namespace_initialization::check_reserved(
            self.key,
            &self.updates,
            &self.fingerprint,
            self.namespace.as_ref(),
        )?;
        crate::canonical_chat_evidence::check_reserved(
            self.key,
            self.command_id,
            self.new_events,
            &self.updates,
            &self.fingerprint,
            self.canonical.as_ref(),
        )?;
        let key = self.key;
        let expected_revision = self.expected_revision;
        let command_id = self.command_id;
        let guards = &self.guards;
        let updates = &self.updates;
        let new_events = self.new_events;
        let projection_json = &self.projection_json;
        let fingerprint = self.fingerprint.as_str();
        let inventory = self.inventory;
        let base_request_hash = self.base_request_hash.as_str();
        let projection_bindings = &self.projection_bindings;
        for guard in guards {
            let actual: u64 = transaction
                .query_row(
                    "SELECT revision FROM projections WHERE projection_key = ?1",
                    [&guard.key],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0);
            if actual != guard.expected_revision {
                return Err(Error::GuardConflict {
                    key: guard.key.clone(),
                    expected: guard.expected_revision,
                    actual,
                });
            }
        }
        let previous: Option<(String, String)> = transaction
            .query_row(
                "SELECT request_hash, result_json FROM commands WHERE command_id = ?1",
                [command_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((stored_hash, result_json)) = previous {
            if stored_hash != fingerprint {
                return Err(Error::IdempotencyConflict);
            }
            if self.continuity {
                execution_receipts::authenticate_duplicate(transaction, key_material, self)?;
            }
            let mut result: CommitResult = serde_json::from_str(&result_json)?;
            result.duplicate = true;
            return Ok(result);
        }
        crate::namespace_initialization::provider_connections::guard_write(
            transaction,
            key_material,
            self.key,
            &self.updates,
            fingerprint,
            self.provider_connections.as_ref(),
        )?;
        // Receipt recovery above never publishes again. Every new reviewer
        // job write after format2 must share its fixed typed tree transaction.
        request_claims::reviewer_queue::guard_write(
            transaction,
            key_material,
            self.key,
            updates.iter().map(|u| u.key.as_str()),
            &self.fingerprint,
            self.reviewer.as_ref(),
        )?;
        if self.dependent_count() > MAX_DEPENDENT_PROJECTIONS {
            return Err(Error::InvalidInput);
        }
        if self
            .commit_bytes
            .checked_add(self.additional_commit_bytes)
            .is_none_or(|bytes| bytes > MAX_COMMIT_BYTES)
        {
            return Err(Error::InvalidInput);
        }
        let continuity = if self.continuity {
            Some(execution_receipts::prepare(
                transaction,
                key_material,
                self,
            )?)
        } else {
            None
        };
        // Exact receipt recovery above is read-only. Every new primary or
        // companion legacy-source mutation must respect the durable freeze.
        ordinary_archive::guard_legacy_writes(
            transaction,
            key_material,
            std::iter::once(key).chain(updates.iter().map(|update| update.key.as_str())),
        )?;
        let actual: u64 = transaction
            .query_row(
                "SELECT revision FROM projections WHERE projection_key = ?1",
                [key],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        if actual != expected_revision {
            return Err(Error::RevisionConflict {
                expected: expected_revision,
                actual,
            });
        }
        // Validate every companion before the first event or projection is written.
        // Duplicate commands returned above intentionally do not compare these historical
        // revisions or replay their writes.
        for update in updates {
            let actual: u64 = transaction
                .query_row(
                    "SELECT revision FROM projections WHERE projection_key = ?1",
                    [&update.key],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0);
            if actual != update.expected_revision {
                return Err(Error::GuardConflict {
                    key: update.key.clone(),
                    expected: update.expected_revision,
                    actual,
                });
            }
        }
        let revision = actual + 1;
        let now = Utc::now().to_rfc3339();
        let mut first_sequence = None;
        let mut last_sequence = None;
        for event in new_events {
            let id = Uuid::new_v4().to_string();
            let json = serde_json::to_string(&event.payload)?;
            transaction.execute(
                "INSERT INTO events(event_id, project_id, kind, payload_json, recorded_at, schema_version) VALUES (?1, ?2, ?3, ?4, ?5, 1)",
                params![id, event.project_id, event.kind, json, now],
            )?;
            let sequence = transaction.last_insert_rowid() as u64;
            observer(observation::CommitBoundary::EventStaged)?;
            first_sequence.get_or_insert(sequence);
            last_sequence = Some(sequence);
            transaction.execute(
                "INSERT INTO event_search(rowid, project_id, kind, body) VALUES (?1, ?2, ?3, ?4)",
                params![sequence, event.project_id, event.kind, json],
            )?;
            transaction.execute(
                "INSERT INTO outbox(delivery_id, event_sequence) VALUES (?1, ?2)",
                params![id, sequence],
            )?;
        }
        observer(observation::CommitBoundary::EventsStaged)?;
        transaction.execute(
            "INSERT INTO projections(projection_key, revision, value_json) VALUES (?1, ?2, ?3) ON CONFLICT(projection_key) DO UPDATE SET revision=excluded.revision, value_json=excluded.value_json",
            params![key, revision, projection_json],
        )?;
        observer(observation::CommitBoundary::ProjectionStaged)?;
        for update in updates {
            transaction.execute(
                "INSERT INTO projections(projection_key, revision, value_json) VALUES (?1, ?2, ?3) ON CONFLICT(projection_key) DO UPDATE SET revision=excluded.revision, value_json=excluded.value_json",
                params![update.key, update.expected_revision + 1, serde_json::to_string(&update.value)?],
            )?;
            observer(observation::CommitBoundary::ProjectionStaged)?;
        }
        let result = CommitResult {
            revision,
            first_sequence,
            last_sequence,
            duplicate: false,
        };
        transaction.execute(
            "INSERT INTO commands(command_id, projection_key, request_hash, result_json, projection_json, recorded_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![command_id, key, fingerprint, serde_json::to_string(&result)?, projection_json, now],
        )?;
        if let Some(inventory) = inventory {
            inventory::publish(
                transaction,
                key,
                command_id,
                &result,
                inventory,
                base_request_hash,
                projection_bindings.as_ref().ok_or(Error::IntegrityFailed)?,
            )?;
        } else {
            // An unclassified overwrite cannot inherit an older mapping.
            inventory::invalidate(transaction, key)?;
            for update in updates {
                inventory::invalidate(transaction, &update.key)?;
            }
        }
        if let Some(continuity) = continuity {
            execution_receipts::publish(
                transaction,
                key_material,
                self,
                &result,
                continuity,
                observer,
            )?;
        }
        Ok(result)
    }
}

#[cfg(test)]
#[path = "legacy_fixture.rs"]
pub(crate) mod legacy_fixture;
