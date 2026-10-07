use super::*;
use serde_json::json;
const KEY: [u8; 32] = [201; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    project: Uuid,
    conversation: Uuid,
    turn: Uuid,
    request: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("items.db"), &KEY).unwrap();
        Self {
            _dir: dir,
            store,
            project: Uuid::new_v4(),
            conversation: Uuid::new_v4(),
            turn: Uuid::new_v4(),
            request: Uuid::new_v4(),
        }
    }
    fn source(&self) -> Value {
        json!({"conversations":[{"id":self.conversation,"projectId":self.project,"title":"original title","updatedAt":19,"turns":[{"id":self.turn,"commandId":self.request,"phase":"interrupted","prompt":"exact prompt","events":[],"usage":null,"error":null}]}]})
    }
    fn append(&self, revision: u64, value: &Value) {
        self.store
            .commit(
                SourceNamespace::Journal.key(),
                revision - 1,
                &format!("item-source-{revision}"),
                value,
                &[],
            )
            .unwrap();
    }
    fn freeze(&self) {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .begin_archive_migration(&gate, &"a".repeat(64), 0)
            .unwrap();
    }
    fn reserve(&self) {
        let gate = self.store.dispatch_guard().unwrap();
        while !self
            .store
            .archive_identity_migration_progress(&gate)
            .unwrap()
            .identity_scan_complete
        {
            self.store.step_archive_migration_identities(&gate).unwrap();
        }
    }
    fn open(&self, revision: u64, ordinal: u64) -> Result<ArchiveMigrationItem> {
        let gate = self.store.dispatch_guard()?;
        self.store
            .open_archive_migration_item(&gate, revision, ordinal)
    }
}
#[test]
fn exact_items_preserve_absent_defaults_and_independent_active_owner_requirement() {
    let f = Fixture::new();
    let value = f.source();
    f.append(1, &value);
    f.freeze();
    assert!(matches!(
        f.open(1, 0),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    f.reserve();
    let header = f.open(1, 0).unwrap();
    assert_eq!(header.total_items(), 3);
    let ArchiveMigrationItemKind::ConversationHeader {
        first_turn,
        last_turn_ordinal,
        closed_through_ordinal,
        provider,
        ..
    } = header.kind()
    else {
        panic!("header")
    };
    assert_eq!(*provider, ArchiveProvider::Codex);
    assert_eq!((*last_turn_ordinal, *closed_through_ordinal), (1, 1));
    assert_eq!(first_turn.as_ref().unwrap().request_id, f.request);
    let mut expected = value["conversations"][0].clone();
    expected.as_object_mut().unwrap().remove("turns");
    assert_eq!(header.canonical_body().unwrap(), body(&expected).unwrap());
    assert!(expected.get("provider").is_none());
    let turn = f.open(1, 1).unwrap();
    assert_eq!(
        turn.canonical_body().unwrap(),
        body(&value["conversations"][0]["turns"][0]).unwrap()
    );
    assert!(
        serde_json::from_slice::<Value>(turn.canonical_body().unwrap())
            .unwrap()
            .get("requestedSettings")
            .is_none()
    );
    let active = f.open(1, 2).unwrap();
    assert_eq!(
        active.kind(),
        &ArchiveMigrationItemKind::ActiveTurn {
            project_id: f.project,
            conversation_id: f.conversation
        }
    );
    assert!(active.canonical_body().is_none());
    let gate = f.store.dispatch_guard().unwrap();
    f.store
        .validate_archive_migration_item(&gate, &turn)
        .unwrap();
    assert!(matches!(
        publication::activation(&f.store.lock().unwrap()),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}
#[test]
fn exact_source_items_cover_all_five_collections_without_inventing_proposal_owner() {
    let f = Fixture::new();
    let mut value = f.source();
    let handoff = Uuid::new_v4();
    let unknown = Uuid::new_v4();
    let known_key = format!("{}:opaque:provider/request", f.turn);
    let unknown_key = format!("{unknown}:opaque");
    value["handoffs"] =
        json!({handoff.to_string():{"id":handoff,"projectId":f.project,"sourceId":f.conversation}});
    value["sourceSettlements"] =
        json!({f.turn.to_string():{"workingCopy":{"projectId":f.project},"runId":f.turn}});
    value["failoverPolicies"] = json!({f.project.to_string():{"mode":"disabled"}});
    value["proposals"] = json!({known_key.clone():{"digest":"b".repeat(64),"phase":"prepared","children":[]},unknown_key.clone():{"digest":"c".repeat(64),"phase":"prepared","children":[]}});
    let digest = "a".repeat(64);
    let mut domains = vec![];
    for ordinal in 0..8 {
        let item = select(&value, &digest, ordinal).unwrap();
        assert_eq!(item.total_items, 8);
        if let ArchiveMigrationItemKind::Domain {
            kind,
            project_id,
            record_id,
            parent_turn_id,
        } = item.kind
        {
            domains.push((item.locator, kind, project_id, record_id, parent_turn_id));
        }
    }
    assert_eq!(domains.len(), 5);
    assert_eq!(domains[0].1, ArchiveDomainKind::Handoff);
    assert_eq!(domains[1].1, ArchiveDomainKind::SourceSettlement);
    assert_eq!(domains[2].1, ArchiveDomainKind::FailoverPolicy);
    let known=domains.iter().find(|(locator,..)|matches!(locator,ArchiveMigrationItemLocator::Domain{map_key,..} if map_key==&known_key)).unwrap();
    assert_eq!(
        (known.2, known.3, known.4),
        (
            Some(f.project),
            Some(legacy_proposal_domain_id(f.project, &known_key).unwrap()),
            Some(f.turn)
        )
    );
    let unknown=domains.iter().find(|(locator,..)|matches!(locator,ArchiveMigrationItemLocator::Domain{map_key,..} if map_key==&unknown_key)).unwrap();
    assert_eq!((unknown.2, unknown.3), (None, None));
    assert!(select(&value, &digest, 8).is_err());
}
#[test]
fn empty_source_and_empty_conversation_are_distinct_explicit_items() {
    let digest = "a".repeat(64);
    let empty = select(&json!({"conversations":[]}), &digest, 0).unwrap();
    assert_eq!(empty.kind, ArchiveMigrationItemKind::EmptySource);
    assert_eq!(empty.total_items, 1);
    let f = Fixture::new();
    let mut value = f.source();
    value["conversations"][0]["turns"] = json!([]);
    let header = select(&value, &digest, 0).unwrap();
    assert!(matches!(
        header.kind,
        ArchiveMigrationItemKind::ConversationHeader {
            first_turn: None,
            last_turn_ordinal: 0,
            closed_through_ordinal: 0,
            phase: None,
            ..
        }
    ));
    assert_eq!(header.total_items, 2);
    assert!(matches!(
        select(&value, &digest, 1).unwrap().kind,
        ArchiveMigrationItemKind::ActiveTurn { .. }
    ));
}
#[test]
fn source_item_seal_and_original_source_observation_cannot_be_substituted() {
    let f = Fixture::new();
    f.append(1, &f.source());
    f.freeze();
    f.reserve();
    let mut item = f.open(1, 1).unwrap();
    item.selected.canonical_body.as_mut().unwrap().push(b' ');
    let gate = f.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.store.validate_archive_migration_item(&gate, &item),
        Err(Error::IntegrityFailed)
    ));
    drop(gate);
    let item = f.open(1, 1).unwrap();
    let other = Fixture::new();
    other.append(1, &other.source());
    other.freeze();
    other.reserve();
    let gate = other.store.dispatch_guard().unwrap();
    assert!(other
        .store
        .validate_archive_migration_item(&gate, &item)
        .is_err());
    drop(gate);
    f.store
        .lock()
        .unwrap()
        .execute(
            "UPDATE commands SET request_hash=?1 WHERE command_id='item-source-1'",
            ["b".repeat(64)],
        )
        .unwrap();
    assert!(f.open(1, 1).is_err());
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .validate_archive_migration_item(&gate, &item)
        .is_err());
}
#[test]
fn missing_source_or_retained_observation_never_skips_an_item() {
    for missing_observation in [false, true] {
        let f = Fixture::new();
        f.append(1, &f.source());
        f.freeze();
        f.reserve();
        let item = f.open(1, 1).unwrap();
        let c = f.store.lock().unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        if missing_observation {
            c.execute("DELETE FROM projections WHERE projection_key LIKE 'ordinary.archive.v1.migration-source.%'",[]).unwrap();
        } else {
            c.execute("DELETE FROM commands WHERE command_id='item-source-1'", [])
                .unwrap();
        }
        drop(c);
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .validate_archive_migration_item(&gate, &item)
            .is_err());
    }
}
#[test]
fn source_item_mapping_refuses_malformed_identity_phase_and_conflicting_domain_owner() {
    let f = Fixture::new();
    let digest = "a".repeat(64);
    for mode in 0..4 {
        let mut value = f.source();
        match mode {
            0 => value["conversations"][0]["turns"][0]["phase"] = json!("unknown"),
            1 => value["conversations"][0]["id"] = json!(Uuid::nil()),
            2 => value["conversations"][0]["provider"] = json!("unknown"),
            _ => value["unexpected"] = json!({}),
        };
        assert!(select(&value, &digest, 0).is_err());
    }
    let mut value = f.source();
    value["sourceSettlements"] =
        json!({f.turn.to_string():{"workingCopy":{"projectId":Uuid::new_v4()}}});
    assert!(select(&value, &digest, 3).is_err());
    let mut value = f.source();
    value["proposals"] = json!({format!("{}:",f.turn):{}});
    assert!(select(&value, &digest, 3).is_err());
}
