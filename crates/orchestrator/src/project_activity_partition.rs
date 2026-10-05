//! Test-only activity payload partition prototype; never startup/IPC authority.
//! The production module is deliberately not registered. Integration requires
//! the lead's schema compatibility fence and a native marker-validated permit.
use super::*;
use codeswitch_storage::{
    CommandEvidence, CommitInventory, InventoryAttribution, InventoryOwnership,
};

const HEAD: &str = "project.activity.registry.v2";
const RECEIPTS: &str = "project.activity.commit-head.v2";
const MIGRATION: &str = "project.activity.partition.v2";
const MAX_OWNERS: usize = 64;
const COMMIT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ShardRef {
    revision: u64,
    sha256: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Head {
    format: u8,
    layout_id: Uuid,
    registry_revision: u64,
    last_command_id: Uuid,
    limit: usize,
    order: u64,
    last_project: Option<Uuid>,
    runs: BTreeMap<Uuid, ProjectRun>,
    projects: BTreeMap<Uuid, ShardRef>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Shard {
    format: u8,
    layout_id: Uuid,
    project_id: Uuid,
    revision: u64,
    state: ProjectState,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum CommitKind {
    Activation,
    Mutation,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    format: u8,
    kind: CommitKind,
    registry_revision: u64,
    registry_head_revision: u64,
    registry_head_sha256: String,
    event_count: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum LegacyProof {
    Empty,
    Full {
        command_id: String,
        primary_revision: u64,
    },
    Compact {
        command_id: String,
        primary_revision: u64,
        receipt_sha256: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Source {
    registry_revision: u64,
    registry_sha256: String,
    proof: LegacyProof,
    project_count: usize,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum MigrationPhase {
    Copying,
    Ready,
    Active,
    Stale,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Migration {
    format: u8,
    revision: u64,
    migration_id: Uuid,
    phase: MigrationPhase,
    source: Source,
    after_project_id: Option<Uuid>,
    copied_count: usize,
    projects: BTreeMap<Uuid, ShardRef>,
    activation_command_id: Uuid,
    activated_head_sha256: Option<String>,
}
struct Legacy {
    state: Registry,
    source: Source,
    compact_revision: u64,
}
struct Active {
    state: Registry,
    head: Head,
    head_revision: u64,
    receipt_revision: u64,
    migration: Migration,
}
enum Snapshot {
    Legacy(Box<Legacy>),
    Active(Box<Active>),
}

fn value<T: Serialize>(v: &T) -> Result<serde_json::Value> {
    serde_json::to_value(v).map_err(persist)
}
fn sha(v: &serde_json::Value) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(v).map_err(persist)?)
    ))
}
fn digest<T: Serialize>(v: &T) -> Result<String> {
    sha(&value(v)?)
}
fn valid_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn bad() -> Error {
    invalid("Activity partition evidence is inconsistent; no migration or write was accepted.")
}
fn shard_key(layout: Uuid, project: Uuid) -> String {
    format!("project.activity.project.v2.{layout}.{project}")
}
fn migration_command(id: Uuid, step: &str) -> String {
    format!("activity-partition:{id}:{step}")
}

fn primary(store: &Store, key: &str) -> Result<Option<(u64, CommandEvidence)>> {
    let head = store.load_projection(key).map_err(persist)?;
    let latest = store.latest_command_id(key).map_err(persist)?;
    match (head, latest) {
        (None, None) => Ok(None),
        (Some(head), Some(id)) => {
            let original = store
                .load_command_evidence(key, &id)
                .map_err(persist)?
                .ok_or_else(bad)?;
            if original.result.revision != head.revision || original.projection != head.value {
                return Err(bad());
            }
            Ok(Some((head.revision, original)))
        }
        _ => Err(bad()),
    }
}
fn activity_events(evidence: &CommandEvidence, expected: usize) -> Result<()> {
    if evidence.events.len() != expected {
        return Err(bad());
    }
    let mut ids = BTreeSet::new();
    let mut sequences = BTreeMap::new();
    for event in &evidence.events {
        let activity: ProjectActivityEvent =
            serde_json::from_value(event.payload.clone()).map_err(persist)?;
        if event.kind != "projectActivity"
            || event.project_id != format!("project-activity:{}", activity.project_id)
            || activity.id.is_nil()
            || activity.project_id.is_nil()
            || activity.sequence == 0
            || !ids.insert(activity.id)
            || sequences
                .insert(activity.project_id, activity.sequence)
                .is_some_and(|old| old >= activity.sequence)
        {
            return Err(bad());
        }
    }
    Ok(())
}
fn validate_project(project: Uuid, state: &ProjectState) -> Result<()> {
    if project.is_nil()
        || state.events.len() > WINDOW
        || state.checkpoint.decisions_and_blockers.len() > 4096
        || state.checkpoint.through_sequence > state.sequence
        || state.checkpoint.archived_event_count > state.sequence
    {
        return Err(bad());
    }
    let mut ids = BTreeSet::new();
    for (events, checkpoint) in [
        (&state.checkpoint.decisions_and_blockers, true),
        (&state.events, false),
    ] {
        let mut sequence = 0;
        for e in events {
            if e.project_id != project
                || e.id.is_nil()
                || !ids.insert(e.id)
                || e.sequence <= sequence
                || e.sequence > state.sequence
                || checkpoint && e.sequence > state.checkpoint.through_sequence
                || !checkpoint && e.sequence <= state.checkpoint.through_sequence
            {
                return Err(bad());
            }
            sequence = e.sequence;
        }
    }
    Ok(())
}
fn only_fields(raw: &serde_json::Value, fields: &[&str]) -> Result<()> {
    if raw
        .as_object()
        .is_none_or(|object| object.keys().any(|key| !fields.contains(&key.as_str())))
    {
        return Err(bad());
    }
    Ok(())
}
fn owners(state: &Registry) -> Result<InventoryAttribution> {
    if !(1..=4).contains(&state.limit) || state.runs.len() > MAX_RUNS {
        return Err(bad());
    }
    let mut projects: BTreeSet<Uuid> = state.projects.keys().copied().collect();
    if let Some(project) = state.last_project {
        if project.is_nil() {
            return Err(bad());
        }
        projects.insert(project);
    }
    for (id, run) in &state.runs {
        if id.is_nil()
            || *id != run.run_id
            || run.project_id.is_nil()
            || run.working_copy.project_id != run.project_id
        {
            return Err(bad());
        }
        projects.insert(run.project_id);
    }
    for (id, project) in &state.projects {
        validate_project(*id, project)?;
    }
    if projects.len() > MAX_OWNERS {
        return Err(invalid("Activity partition requires at most 64 exact project owners; legacy data was preserved."));
    }
    Ok(InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: projects.into_iter().map(|id| id.to_string()).collect(),
        },
        resources: vec![],
    })
}

fn legacy(store: &Store) -> Result<Legacy> {
    let projection = store.load_projection(KEY).map_err(persist)?;
    let compact = primary(store, RECEIPT_KEY)?;
    let Some(projection) = projection else {
        if compact.is_some() || store.latest_command_id(KEY).map_err(persist)?.is_some() {
            return Err(bad());
        }
        let state = Registry::default();
        return Ok(Legacy {
            source: Source {
                registry_revision: 0,
                registry_sha256: digest(&state)?,
                proof: LegacyProof::Empty,
                project_count: 0,
            },
            state,
            compact_revision: 0,
        });
    };
    let state: Registry = serde_json::from_value(projection.value.clone()).map_err(persist)?;
    // The legacy containers predate deny_unknown_fields. Refuse an unknown
    // payload rather than dropping it while splitting the typed projection.
    only_fields(
        &projection.value,
        &[
            "revision",
            "limit",
            "order",
            "last_project",
            "runs",
            "projects",
        ],
    )?;
    for project in projection.value["projects"]
        .as_object()
        .ok_or_else(bad)?
        .values()
    {
        only_fields(project, &["sequence", "events", "checkpoint"])?;
    }
    if state.revision != projection.revision {
        return Err(bad());
    }
    owners(&state)?;
    let registry_sha256 = sha(&projection.value)?;
    let (proof, compact_revision) = if let Some((revision, evidence)) = compact {
        let receipt: ActivityCommitReceipt =
            serde_json::from_value(evidence.projection.clone()).map_err(persist)?;
        if receipt.registry_revision != projection.revision
            || receipt.registry_sha256 != registry_sha256
        {
            return Err(bad());
        }
        activity_events(&evidence, receipt.event_count)?;
        let command_id = store
            .latest_command_id(RECEIPT_KEY)
            .map_err(persist)?
            .ok_or_else(bad)?;
        (
            LegacyProof::Compact {
                command_id,
                primary_revision: revision,
                receipt_sha256: sha(&evidence.projection)?,
            },
            revision,
        )
    } else {
        let (_, evidence) = primary(store, KEY)?.ok_or_else(bad)?;
        activity_events(&evidence, evidence.events.len())?;
        let command_id = store
            .latest_command_id(KEY)
            .map_err(persist)?
            .ok_or_else(bad)?;
        (
            LegacyProof::Full {
                command_id,
                primary_revision: projection.revision,
            },
            0,
        )
    };
    Ok(Legacy {
        source: Source {
            registry_revision: state.revision,
            registry_sha256,
            proof,
            project_count: state.projects.len(),
        },
        state,
        compact_revision,
    })
}
fn read_receipt(store: &Store, command: Uuid) -> Result<Option<Receipt>> {
    let Some(evidence) = store
        .load_command_evidence(RECEIPTS, &command.to_string())
        .map_err(persist)?
    else {
        return Ok(None);
    };
    let receipt: Receipt = serde_json::from_value(evidence.projection.clone()).map_err(persist)?;
    if receipt.format != 2
        || receipt.registry_head_revision == 0
        || !valid_hash(&receipt.registry_head_sha256)
        || receipt.kind == CommitKind::Activation
            && (receipt.registry_head_revision != 1 || receipt.event_count != 0)
    {
        return Err(bad());
    }
    activity_events(&evidence, receipt.event_count)?;
    Ok(Some(receipt))
}
fn controller(store: &Store) -> Result<Option<Migration>> {
    let projection = store.load_projection(MIGRATION).map_err(persist)?;
    let latest = store.latest_command_id(MIGRATION).map_err(persist)?;
    let (Some(projection), Some(id)) = (projection.clone(), latest.clone()) else {
        return if projection.is_none() && latest.is_none() {
            Ok(None)
        } else {
            Err(bad())
        };
    };
    let record: Migration = serde_json::from_value(projection.value.clone()).map_err(persist)?;
    if record.format != 2
        || record.revision != projection.revision
        || record.migration_id.is_nil()
        || record.activation_command_id.is_nil()
        || record.copied_count != record.projects.len()
        || record.copied_count > record.source.project_count
        || record.phase == MigrationPhase::Copying
            && record.copied_count == record.source.project_count
        || record.source.project_count > MAX_OWNERS
        || !valid_hash(&record.source.registry_sha256)
        || record.after_project_id != record.projects.keys().next_back().copied()
        || record
            .projects
            .iter()
            .any(|(id, r)| id.is_nil() || r.revision != 1 || !valid_hash(&r.sha256))
    {
        return Err(bad());
    }
    let original = store
        .load_command_evidence(MIGRATION, &id)
        .map_err(persist)?
        .ok_or_else(bad)?;
    if !original.events.is_empty() {
        return Err(bad());
    }
    if record.phase == MigrationPhase::Active {
        let mut ready: Migration = serde_json::from_value(original.projection).map_err(persist)?;
        let receipt = read_receipt(store, record.activation_command_id)?.ok_or_else(bad)?;
        if ready.phase != MigrationPhase::Ready
            || ready.revision != original.result.revision
            || receipt.kind != CommitKind::Activation
            || receipt.registry_revision != ready.source.registry_revision
        {
            return Err(bad());
        }
        ready.revision = ready.revision.checked_add(1).ok_or_else(bad)?;
        ready.phase = MigrationPhase::Active;
        ready.activated_head_sha256 = Some(receipt.registry_head_sha256);
        if record != ready {
            return Err(bad());
        }
    } else if original.result.revision != projection.revision
        || original.projection != projection.value
        || record.activated_head_sha256.is_some()
    {
        return Err(bad());
    }
    if matches!(record.phase, MigrationPhase::Ready | MigrationPhase::Active)
        && record.copied_count != record.source.project_count
    {
        return Err(bad());
    }
    if store
        .projection_revision_with_ownership(MIGRATION)
        .map_err(persist)?
        .is_none_or(|(revision, ownership)| {
            revision != record.revision
                || !ownership.application
                || record
                    .projects
                    .keys()
                    .any(|id| !ownership.projects.contains(&id.to_string()))
        })
    {
        return Err(bad());
    }
    Ok(Some(record))
}
fn load_shard(
    store: &Store,
    layout: Uuid,
    project: Uuid,
    reference: &ShardRef,
) -> Result<ProjectState> {
    let key = shard_key(layout, project);
    let p = store
        .load_projection(&key)
        .map_err(persist)?
        .ok_or_else(bad)?;
    let shard: Shard = serde_json::from_value(p.value.clone()).map_err(persist)?;
    only_fields(&p.value["state"], &["sequence", "events", "checkpoint"])?;
    if shard.format != 2
        || shard.layout_id != layout
        || shard.project_id != project
        || shard.revision != p.revision
        || p.revision != reference.revision
        || sha(&p.value)? != reference.sha256
    {
        return Err(bad());
    }
    validate_project(project, &shard.state)?;
    if store
        .projection_revision_with_ownership(&key)
        .map_err(persist)?
        != Some((p.revision, InventoryOwnership::project(project.to_string())))
    {
        return Err(bad());
    }
    Ok(shard.state)
}
fn read_locked(store: &Store) -> Result<Snapshot> {
    let migration = controller(store)?;
    let p = store.load_projection(HEAD).map_err(persist)?;
    let receipt = primary(store, RECEIPTS)?;
    if p.is_none()
        && receipt.is_none()
        && !migration
            .as_ref()
            .is_some_and(|m| m.phase == MigrationPhase::Active)
    {
        return Ok(Snapshot::Legacy(Box::new(legacy(store)?)));
    }
    let p = p.ok_or_else(bad)?;
    let (receipt_revision, evidence) = receipt.ok_or_else(bad)?;
    let migration = migration
        .filter(|m| m.phase == MigrationPhase::Active)
        .ok_or_else(bad)?;
    let head: Head = serde_json::from_value(p.value.clone()).map_err(persist)?;
    let receipt: Receipt = serde_json::from_value(evidence.projection).map_err(persist)?;
    if p.revision == 0
        || head.format != 2
        || head.layout_id != migration.migration_id
        || head.last_command_id.is_nil()
        || store
            .latest_command_id(RECEIPTS)
            .map_err(persist)?
            .as_deref()
            != Some(head.last_command_id.to_string().as_str())
        || read_receipt(store, head.last_command_id)?.as_ref() != Some(&receipt)
        || receipt.registry_revision != head.registry_revision
        || receipt.registry_head_revision != p.revision
        || receipt.registry_head_sha256 != sha(&p.value)?
        || head.registry_revision
            != migration
                .source
                .registry_revision
                .checked_add(p.revision - 1)
                .ok_or_else(bad)?
    {
        return Err(bad());
    }
    let mut state = Registry {
        revision: head.registry_revision,
        limit: head.limit,
        order: head.order,
        last_project: head.last_project,
        runs: head.runs.clone(),
        projects: BTreeMap::new(),
        pending_events: vec![],
    };
    for (project, reference) in &head.projects {
        state.projects.insert(
            *project,
            load_shard(store, head.layout_id, *project, reference)?,
        );
    }
    let attribution = owners(&state)?;
    if store
        .projection_revision_with_ownership(HEAD)
        .map_err(persist)?
        != Some((p.revision, attribution.ownership.clone()))
        || store
            .projection_revision_with_ownership(RECEIPTS)
            .map_err(persist)?
            != Some((receipt_revision, attribution.ownership))
    {
        return Err(bad());
    }
    // K1 remains an immutable compatibility source after activation. A changed
    // source never silently becomes a second current writer.
    let frozen = legacy(store)?;
    if frozen.source != migration.source
        || store
            .projection_revision_with_ownership(MIGRATION)
            .map_err(persist)?
            != Some((migration.revision, owners(&frozen.state)?.ownership))
    {
        return Err(bad());
    }
    Ok(Snapshot::Active(Box::new(Active {
        state,
        head,
        head_revision: p.revision,
        receipt_revision,
        migration,
    })))
}

/// No production constructor. The lead must supply a non-forgeable native
/// permit after validating schema compatibility and activity_project_partition=2.
struct FormatPermit(());
impl FormatPermit {
    #[cfg(test)]
    fn fixture() -> Self {
        Self(())
    }
}
struct Partition<'a> {
    service: &'a CoordinatorService,
    session: &'a CoreSession,
    _permit: &'a FormatPermit,
}
impl<'a> Partition<'a> {
    fn new(
        service: &'a CoordinatorService,
        session: &'a CoreSession,
        permit: &'a FormatPermit,
    ) -> Self {
        Self {
            service,
            session,
            _permit: permit,
        }
    }
    fn read(&self) -> Result<Snapshot> {
        let _gate = self.service.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self.service, self.session)?;
        read_locked(&self.service.store)
    }

    fn begin(&self, migration_id: Uuid) -> Result<Migration> {
        if migration_id.is_nil() {
            return Err(bad());
        }
        let store = &self.service.store;
        let gate = store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self.service, self.session)?;
        let previous = controller(store)?;
        if let Some(previous) = &previous {
            if previous.migration_id == migration_id {
                return Ok(previous.clone());
            }
            if previous.phase != MigrationPhase::Stale {
                return Err(invalid(
                    "Inspect the existing activity partition migration first.",
                ));
            }
        }
        let command = migration_command(migration_id, "begin");
        if store
            .load_command_evidence(MIGRATION, &command)
            .map_err(persist)?
            .is_some()
        {
            return Err(bad());
        }
        let Snapshot::Legacy(source) = read_locked(store)? else {
            return Err(invalid("Activity partition is already active."));
        };
        let record = Migration {
            format: 2,
            revision: previous
                .as_ref()
                .map_or(Ok(1), |m| m.revision.checked_add(1).ok_or_else(bad))?,
            migration_id,
            phase: if source.state.projects.is_empty() {
                MigrationPhase::Ready
            } else {
                MigrationPhase::Copying
            },
            source: source.source.clone(),
            after_project_id: None,
            copied_count: 0,
            projects: BTreeMap::new(),
            activation_command_id: Uuid::new_v4(),
            activated_head_sha256: None,
        };
        save_migration(store, &gate, core, &source, &record, &command, &[])?;
        Ok(record)
    }

    /// Explicit bounded work: one source project at most. Ordinary reads never
    /// call this function and no native owner is settled, recreated or resumed.
    fn step(&self, migration_id: Uuid, expected_revision: u64) -> Result<Migration> {
        let store = &self.service.store;
        let gate = store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self.service, self.session)?;
        let command = migration_command(migration_id, &format!("step:{expected_revision}"));
        if let Some(original) = store
            .load_command_evidence(MIGRATION, &command)
            .map_err(persist)?
        {
            let result: Migration = serde_json::from_value(original.projection).map_err(persist)?;
            if result.migration_id != migration_id
                || result.revision != expected_revision.checked_add(1).ok_or_else(bad)?
                || result.revision != original.result.revision
                || !original.events.is_empty()
            {
                return Err(bad());
            }
            controller(store)?.ok_or_else(bad)?;
            return Ok(result);
        }
        let mut record = controller(store)?.ok_or_else(bad)?;
        if record.migration_id != migration_id
            || record.revision != expected_revision
            || !matches!(
                record.phase,
                MigrationPhase::Copying | MigrationPhase::Ready
            )
        {
            return Err(bad());
        }
        let source = legacy(store)?;
        if source.source != record.source {
            record.revision = record.revision.checked_add(1).ok_or_else(bad)?;
            record.phase = MigrationPhase::Stale;
            save_migration(store, &gate, core, &source, &record, &command, &[])?;
            return Ok(record);
        }
        // A completed copy can become stale before activation. This explicit
        // step is also its recovery path; an unchanged Ready observation has
        // no new receipt, and ordinary reads never mark a source stale.
        if record.phase == MigrationPhase::Ready {
            return Ok(record);
        }
        record.revision = record.revision.checked_add(1).ok_or_else(bad)?;
        let (project, state) = source
            .state
            .projects
            .iter()
            .find(|(id, _)| record.after_project_id.is_none_or(|after| **id > after))
            .ok_or_else(bad)?;
        let shard = Shard {
            format: 2,
            layout_id: migration_id,
            project_id: *project,
            revision: 1,
            state: state.clone(),
        };
        let reference = ShardRef {
            revision: 1,
            sha256: digest(&shard)?,
        };
        if record.projects.insert(*project, reference).is_some() {
            return Err(bad());
        }
        record.after_project_id = Some(*project);
        record.copied_count = record.projects.len();
        if record.copied_count == record.source.project_count {
            record.phase = MigrationPhase::Ready;
        }
        let update = ProjectionUpdate {
            key: shard_key(migration_id, *project),
            expected_revision: 0,
            value: value(&shard)?,
        };
        save_migration(
            store,
            &gate,
            core,
            &source,
            &record,
            &command,
            &[(*project, update)],
        )?;
        Ok(record)
    }

    fn activate(&self, migration_id: Uuid, expected_revision: u64) -> Result<Receipt> {
        let store = &self.service.store;
        let gate = store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self.service, self.session)?;
        let mut migration = controller(store)?.ok_or_else(bad)?;
        if migration.migration_id != migration_id {
            return Err(bad());
        }
        if migration.phase == MigrationPhase::Active {
            if expected_revision.checked_add(1) != Some(migration.revision) {
                return Err(bad());
            }
            read_locked(store)?;
            return read_receipt(store, migration.activation_command_id)?.ok_or_else(bad);
        }
        if migration.revision != expected_revision || migration.phase != MigrationPhase::Ready {
            return Err(bad());
        }
        let source = legacy(store)?;
        if source.source != migration.source
            || migration.projects.len() != source.state.projects.len()
        {
            return Err(bad());
        }
        if store.load_projection(HEAD).map_err(persist)?.is_some()
            || primary(store, RECEIPTS)?.is_some()
        {
            return Err(bad());
        }
        // The same dispatch guard covers all cooperating reads through commit.
        // Shards are never updated while staged. They are revalidated on every
        // active read, so missing or changed bytes cannot become usable state.
        for (project, reference) in &migration.projects {
            let staged = load_shard(store, migration_id, *project, reference)?;
            if value(&staged)? != value(source.state.projects.get(project).ok_or_else(bad)?)? {
                return Err(bad());
            }
        }
        let head = Head {
            format: 2,
            layout_id: migration_id,
            registry_revision: source.state.revision,
            last_command_id: migration.activation_command_id,
            limit: source.state.limit,
            order: source.state.order,
            last_project: source.state.last_project,
            runs: source.state.runs.clone(),
            projects: migration.projects.clone(),
        };
        let receipt = Receipt {
            format: 2,
            kind: CommitKind::Activation,
            registry_revision: source.state.revision,
            registry_head_revision: 1,
            registry_head_sha256: digest(&head)?,
            event_count: 0,
        };
        migration.revision = migration.revision.checked_add(1).ok_or_else(bad)?;
        migration.phase = MigrationPhase::Active;
        migration.activated_head_sha256 = Some(receipt.registry_head_sha256.clone());
        let updates = vec![
            ProjectionUpdate {
                key: HEAD.into(),
                expected_revision: 0,
                value: value(&head)?,
            },
            ProjectionUpdate {
                key: MIGRATION.into(),
                expected_revision,
                value: value(&migration)?,
            },
        ];
        let attribution = owners(&source.state)?;
        let inventory = inventory(&attribution, &updates, &[], &BTreeMap::new())?;
        let guards = legacy_guards(&source, core);
        preflight(&value(&receipt)?, &updates, &[], &guards, &inventory)?;
        store
            .commit_with_inventory_with_dispatch(
                &gate,
                RECEIPTS,
                0,
                &migration.activation_command_id.to_string(),
                &value(&receipt)?,
                &[],
                &updates,
                &guards,
                &inventory,
            )
            .map_err(persist)?;
        Ok(receipt)
    }

    /// Preparation is native/local and retains one immutable request envelope.
    /// A caller may re-submit that envelope, or inspect its original receipt,
    /// but must not re-run its closure to hide an uncertain prior result.
    fn prepare(
        &self,
        command_id: Uuid,
        expected_revision: u64,
        change: impl FnOnce(&mut Registry) -> Result<()>,
    ) -> Result<Prepared> {
        if command_id.is_nil() {
            return Err(bad());
        }
        let store = &self.service.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self.service, self.session)?;
        if read_receipt(store, command_id)?.is_some() {
            return Err(invalid(
                "Inspect the original activity command receipt; do not prepare it again.",
            ));
        }
        let Snapshot::Active(active) = read_locked(store)? else {
            return Err(invalid("Activity partition has not been activated."));
        };
        if active.state.revision != expected_revision {
            return Err(bad());
        }
        let mut state = active.state.clone();
        fence(&mut state, self.session);
        change(&mut state)?;
        state.revision = expected_revision.checked_add(1).ok_or_else(bad)?;
        let attribution = owners(&state)?;
        // Project erasure/removal is outside this component's contract.
        if active
            .state
            .projects
            .keys()
            .any(|id| !state.projects.contains_key(id))
        {
            return Err(bad());
        }
        let mut head = Head {
            format: 2,
            layout_id: active.head.layout_id,
            registry_revision: state.revision,
            last_command_id: command_id,
            limit: state.limit,
            order: state.order,
            last_project: state.last_project,
            runs: state.runs.clone(),
            projects: active.head.projects.clone(),
        };
        let mut updates = Vec::new();
        let mut project_updates = BTreeMap::new();
        for (project, next) in &state.projects {
            if active.state.projects.get(project).map(value).transpose()? == Some(value(next)?) {
                continue;
            }
            let previous = head.projects.get(project).map_or(0, |r| r.revision);
            let shard = Shard {
                format: 2,
                layout_id: head.layout_id,
                project_id: *project,
                revision: previous.checked_add(1).ok_or_else(bad)?,
                state: next.clone(),
            };
            head.projects.insert(
                *project,
                ShardRef {
                    revision: shard.revision,
                    sha256: digest(&shard)?,
                },
            );
            let key = shard_key(head.layout_id, *project);
            project_updates.insert(key.clone(), *project);
            updates.push(ProjectionUpdate {
                key,
                expected_revision: previous,
                value: value(&shard)?,
            });
        }
        let events: Vec<_> = state
            .pending_events
            .iter()
            .map(|event| {
                NewEvent::new(
                    format!("project-activity:{}", event.project_id),
                    "projectActivity",
                    value(event).expect("activity serializes"),
                )
            })
            .collect();
        for event in &state.pending_events {
            let project = state.projects.get(&event.project_id).ok_or_else(bad)?;
            let retained = project
                .events
                .iter()
                .chain(&project.checkpoint.decisions_and_blockers)
                .find(|stored| stored.id == event.id);
            if let Some(retained) = retained {
                if value(retained)? != value(event)? {
                    return Err(bad());
                }
            } else if event.sequence > project.checkpoint.through_sequence
                || matches!(
                    event.kind,
                    ActivityKind::Decision
                        | ActivityKind::Blocker
                        | ActivityKind::CheckResult
                        | ActivityKind::Result
                )
            {
                return Err(bad());
            }
        }
        let receipt = Receipt {
            format: 2,
            kind: CommitKind::Mutation,
            registry_revision: state.revision,
            registry_head_revision: active.head_revision.checked_add(1).ok_or_else(bad)?,
            registry_head_sha256: digest(&head)?,
            event_count: events.len(),
        };
        updates.push(ProjectionUpdate {
            key: HEAD.into(),
            expected_revision: active.head_revision,
            value: value(&head)?,
        });
        let guards = vec![
            ProjectionGuard {
                key: MIGRATION.into(),
                expected_revision: active.migration.revision,
            },
            ProjectionGuard {
                key: crate::execution::KEY.into(),
                expected_revision: core,
            },
        ];
        let inventory = inventory(&attribution, &updates, &events, &project_updates)?;
        preflight(&value(&receipt)?, &updates, &events, &guards, &inventory)?;
        Ok(Prepared {
            command_id,
            receipt_revision: active.receipt_revision,
            receipt,
            events,
            updates,
            guards,
            inventory,
        })
    }

    fn commit(&self, prepared: &Prepared) -> Result<Receipt> {
        let store = &self.service.store;
        let gate = store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self.service, self.session)?;
        if let Some(original) = store
            .load_command_evidence(RECEIPTS, &prepared.command_id.to_string())
            .map_err(persist)?
        {
            let events: Vec<_> = original
                .events
                .iter()
                .map(|e| NewEvent::new(e.project_id.clone(), e.kind.clone(), e.payload.clone()))
                .collect();
            if original.projection != value(&prepared.receipt)? || events != prepared.events {
                return Err(bad());
            }
            return read_receipt(store, prepared.command_id)?.ok_or_else(bad);
        }
        // An obsolete or corrupted layout cannot dispatch even a historical
        // bookkeeping write. Reading never repairs or activates it implicitly.
        let Snapshot::Active(_) = read_locked(store)? else {
            return Err(bad());
        };
        store
            .commit_with_inventory_with_dispatch(
                &gate,
                RECEIPTS,
                prepared.receipt_revision,
                &prepared.command_id.to_string(),
                &value(&prepared.receipt)?,
                &prepared.events,
                &prepared.updates,
                &prepared.guards,
                &prepared.inventory,
            )
            .map_err(persist)?;
        Ok(prepared.receipt.clone())
    }
}

#[derive(Clone)]
struct Prepared {
    command_id: Uuid,
    receipt_revision: u64,
    receipt: Receipt,
    events: Vec<NewEvent>,
    updates: Vec<ProjectionUpdate>,
    guards: Vec<ProjectionGuard>,
    inventory: CommitInventory,
}
fn legacy_guards(source: &Legacy, core: u64) -> Vec<ProjectionGuard> {
    vec![
        ProjectionGuard {
            key: KEY.into(),
            expected_revision: source.source.registry_revision,
        },
        ProjectionGuard {
            key: RECEIPT_KEY.into(),
            expected_revision: source.compact_revision,
        },
        ProjectionGuard {
            key: crate::execution::KEY.into(),
            expected_revision: core,
        },
    ]
}
fn inventory(
    shared: &InventoryAttribution,
    updates: &[ProjectionUpdate],
    events: &[NewEvent],
    project_updates: &BTreeMap<String, Uuid>,
) -> Result<CommitInventory> {
    let mut inventory = CommitInventory {
        primary: shared.clone(),
        command: shared.clone(),
        companions: BTreeMap::new(),
        events: vec![],
    };
    for update in updates {
        inventory.companions.insert(
            update.key.clone(),
            project_updates.get(&update.key).map_or_else(
                || shared.clone(),
                |id| InventoryAttribution::project(id.to_string()),
            ),
        );
    }
    for event in events {
        let activity: ProjectActivityEvent =
            serde_json::from_value(event.payload.clone()).map_err(persist)?;
        if event.kind != "projectActivity"
            || event.project_id != format!("project-activity:{}", activity.project_id)
            || !shared
                .ownership
                .projects
                .contains(&activity.project_id.to_string())
        {
            return Err(bad());
        }
        inventory.events.push(InventoryAttribution::project(
            activity.project_id.to_string(),
        ));
    }
    Ok(inventory)
}
fn preflight(
    primary: &serde_json::Value,
    updates: &[ProjectionUpdate],
    events: &[NewEvent],
    guards: &[ProjectionGuard],
    inventory: &CommitInventory,
) -> Result<()> {
    if updates.len() + guards.len() > 64
        || serde_json::to_vec(&(primary, updates, events, guards, inventory))
            .map_err(persist)?
            .len()
            > COMMIT_BYTES
    {
        return Err(invalid("Activity partition exceeds the existing commit bound; legacy records and migration progress were preserved."));
    }
    // Store additionally checks its exact canonical fingerprint plus inventory
    // proof bytes against the same existing bound, before any SQL effects.
    Ok(())
}
fn save_migration(
    store: &Store,
    gate: &DispatchGuard<'_>,
    core: u64,
    source: &Legacy,
    record: &Migration,
    command: &str,
    shard: &[(Uuid, ProjectionUpdate)],
) -> Result<()> {
    let updates: Vec<_> = shard.iter().map(|(_, update)| update.clone()).collect();
    let project_updates = shard
        .iter()
        .map(|(id, update)| (update.key.clone(), *id))
        .collect();
    let mut shared = owners(&source.state)?;
    // A stale controller still names its original source and copied shards.
    // Preserve their recorded owners when a later source adds/removes projects.
    if let Some((_, previous)) = store
        .projection_revision_with_ownership(MIGRATION)
        .map_err(persist)?
    {
        let mut projects: BTreeSet<_> = shared.ownership.projects.into_iter().collect();
        projects.extend(previous.projects);
        if projects.len() > MAX_OWNERS {
            return Err(bad());
        }
        shared.ownership.projects = projects.into_iter().collect();
    }
    let inventory = inventory(&shared, &updates, &[], &project_updates)?;
    let guards = legacy_guards(source, core);
    preflight(&value(record)?, &updates, &[], &guards, &inventory)?;
    store
        .commit_with_inventory_with_dispatch(
            gate,
            MIGRATION,
            record.revision - 1,
            command,
            &value(record)?,
            &[],
            &updates,
            &guards,
            &inventory,
        )
        .map_err(persist)?;
    Ok(())
}

#[cfg(test)]
#[path = "project_activity_partition_tests.rs"]
mod tests;
