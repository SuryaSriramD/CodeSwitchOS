//! Real frozen source/identity/body publication, no activation or native IO.
use super::*;
use serde_json::json;
const KEY: [u8; 32] = [251; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    blobs: BlobStore,
    project: Uuid,
}
fn policy(receipts: &[(Uuid, bool)]) -> Value {
    let map=receipts.iter().enumerate().map(|(i,(id,enabled))|(id.to_string(),json!({"enabled":enabled,"expectedRevision":i,"result":{"enabled":enabled,"revision":i+1,"maxAutomaticAttempts":1}}))).collect::<serde_json::Map<_,_>>();
    json!({"policy":{"enabled":receipts.last().is_some_and(|(_,b)|*b),"revision":receipts.len(),"maxAutomaticAttempts":1},"receipts":map})
}
impl Fixture {
    /// Deliberate one-sided loss on a disposable raw connection. Keep the
    /// Store connection's constraints and every protected original/continuity
    /// row intact; this removes only the selected private mutable source head.
    fn remove_private_source_for_corruption(&self, source_key: &str) {
        let c = rusqlite::Connection::open(self.dir.path().join("aux.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        assert_eq!(
            c.execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [source_key]
            )
            .unwrap(),
            1
        );
        drop(c);
        let enabled: bool = self
            .store
            .lock()
            .unwrap()
            .pragma_query_value(None, "foreign_keys", |row| row.get(0))
            .unwrap();
        assert!(enabled, "production Store constraints must remain enabled");
    }
    fn new() -> Self {
        let project = Uuid::new_v4();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        Self::sources(
            project,
            vec![
                json!({"conversations":[],"failoverPolicies":{(project.to_string()):policy(&[(a,false)])}}),
                json!({"conversations":[],"failoverPolicies":{(project.to_string()):policy(&[(a,false),(b,false)])}}),
            ],
        )
    }
    fn sources(project: Uuid, values: Vec<Value>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("aux.db"), &KEY).unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &KEY).unwrap();
        for (i, value) in values.iter().enumerate() {
            store
                .commit(
                    SourceNamespace::Journal.key(),
                    i as u64,
                    &format!("source-{i}"),
                    value,
                    &[],
                )
                .unwrap();
        }
        let gate = store.dispatch_guard().unwrap();
        store
            .begin_archive_migration(&gate, &"e".repeat(64), 0)
            .unwrap();
        while !store
            .archive_identity_migration_progress(&gate)
            .unwrap()
            .identity_scan_complete
        {
            store.step_archive_migration_identities(&gate).unwrap();
        }
        while let Some(handle) = store.prepare_next_archive_body_item(&gate).unwrap() {
            let item = handle.item();
            let body = || blobs.put(item.canonical_body().unwrap()).unwrap();
            let mapped = match item.kind() {
                ArchiveMigrationItemKind::ConversationHeader {
                    project_id,
                    conversation_id,
                    first_turn,
                    last_turn_ordinal,
                    closed_through_ordinal,
                    title,
                    provider,
                    updated_at,
                    phase,
                } => ArchiveMappedBodyItem::Conversation(Box::new(IndexedConversationRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: *project_id,
                    conversation_id: *conversation_id,
                    body: body(),
                    catalog: CatalogMetadata {
                        title: title.clone(),
                        provider: *provider,
                        updated_at: *updated_at,
                        phase: *phase,
                        needs_attention: false,
                    },
                    last_turn_ordinal: *last_turn_ordinal,
                    first_turn: first_turn.clone(),
                    closed_through_ordinal: *closed_through_ordinal,
                    redaction_generation: 1,
                })),
                ArchiveMigrationItemKind::Turn {
                    identity,
                    ordinal,
                    closed,
                } => ArchiveMappedBodyItem::Turn(Box::new(IndexedTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    identity: identity.clone(),
                    body: body(),
                    ordinal: *ordinal,
                    closed: *closed,
                })),
                ArchiveMigrationItemKind::ActiveTurn { .. } => {
                    ArchiveMappedBodyItem::Quarantine(ArchiveBodyQuarantine::OwnerEvidenceRequired)
                }
                ArchiveMigrationItemKind::Domain {
                    kind,
                    project_id: Some(project_id),
                    record_id: Some(id),
                    ..
                } => ArchiveMappedBodyItem::Domain(Box::new(ArchiveDomainRecord {
                    format: INDEXED_RECORD_FORMAT,
                    kind: *kind,
                    project_id: *project_id,
                    id: *id,
                    body: body(),
                    legacy_source: None,
                })),
                _ => panic!("unexpected auxiliary fixture item"),
            };
            store
                .publish_archive_body_item(&gate, &blobs, &handle, &mapped)
                .unwrap();
        }
        drop(gate);
        Self {
            dir,
            store,
            blobs,
            project,
        }
    }
    fn intent(&self) -> ArchiveAuxiliaryOriginIntent {
        let gate = self.store.dispatch_guard().unwrap();
        let census = self
            .store
            .observe_archive_domain_origins(&gate, &self.blobs)
            .unwrap();
        let index = census
            .records()
            .iter()
            .position(|r| r.record().project_id == self.project)
            .unwrap();
        self.store
            .prepare_archive_auxiliary_origin(&gate, &self.blobs, census, index)
            .unwrap()
    }
    fn publish(
        &self,
        intent: &ArchiveAuxiliaryOriginIntent,
    ) -> Result<ArchiveAuxiliaryOriginReceipt> {
        let gate = self.store.dispatch_guard()?;
        self.store
            .publish_archive_auxiliary_origin(&gate, &self.blobs, intent, |_| Ok(()))
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}
#[test]
fn complete_policy_history_removes_only_forced_auxiliary_blocker_and_preserves_originals() {
    let f = Fixture::new();
    let intent = f.intent();
    let before = f.count();
    let old = intent.census.records()[intent.index]
        .canonical_body()
        .to_vec();
    assert!(intent.census.blockers().iter().any(|b| matches!(
        b,
        accounting::ArchiveDomainAccountingBlocker::AuxiliaryCommandAccountingRequired { .. }
    )));
    let value = f.publish(&intent).unwrap();
    assert!(!value.receipt.duplicate);
    assert_eq!(value.command_count, 2);
    // Two exact new originals, each with its protected Q and private footprint.
    assert_eq!(f.count(), before + 6);
    let gate = f.store.dispatch_guard().unwrap();
    let now = f
        .store
        .observe_archive_domain_origins(&gate, &f.blobs)
        .unwrap();
    assert!(now.blockers().is_empty());
    assert_eq!(now.records()[0].canonical_body(), old);
    assert!(now.records()[0].has_origin());
    assert!(f
        .store
        .read_archive_activation_with_dispatch(&gate)
        .unwrap()
        .is_none());
}
#[test]
fn committed_lost_reply_recovers_before_private_source_or_body_reads() {
    let f = Fixture::new();
    let intent = f.intent();
    let gate = f.store.dispatch_guard().unwrap();
    let mut calls = 0;
    assert!(f
        .store
        .publish_auxiliary_observed(
            &gate,
            &f.blobs,
            &intent,
            |_| {
                calls += 1;
                Ok(())
            },
            |boundary| {
                if boundary == observation::CommitBoundary::Committed {
                    Err(Error::IntegrityFailed)
                } else {
                    Ok(())
                }
            }
        )
        .is_err());
    assert_eq!(calls, 1);
    let count = f.count();
    let body = &intent.census.records()[intent.index].record().body;
    std::fs::remove_file(
        f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", body.hash)),
    )
    .unwrap();
    f.remove_private_source_for_corruption(&intent.origin.source_key());
    let duplicate = f
        .store
        .publish_archive_auxiliary_origin(&gate, &f.blobs, &intent, |_| {
            panic!("original receipt first")
        })
        .unwrap();
    assert!(duplicate.receipt.duplicate);
    assert_eq!(f.count(), count);
    let cold = f
        .store
        .read_archive_auxiliary_origin(
            &gate,
            f.project,
            ArchiveDomainKind::FailoverPolicy,
            f.project,
        )
        .unwrap();
    assert_eq!(
        cold.original_publication_id,
        duplicate.original_publication_id
    );
    assert!(f
        .store
        .observe_archive_domain_origins(&gate, &f.blobs)
        .is_err());
}
#[test]
fn precommit_failure_rolls_back_both_witnesses_and_same_intent_can_retry() {
    let f = Fixture::new();
    let intent = f.intent();
    let count = f.count();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .publish_auxiliary_observed(
            &gate,
            &f.blobs,
            &intent,
            |_| Ok(()),
            |b| if b == observation::CommitBoundary::BeforeCommit {
                Err(Error::IntegrityFailed)
            } else {
                Ok(())
            }
        )
        .is_err());
    assert_eq!(f.count(), count);
    drop(gate);
    assert!(!f.publish(&intent).unwrap().receipt.duplicate);
}
#[test]
fn native_dto_rejection_has_no_partial_witness_or_new_command() {
    let f = Fixture::new();
    let intent = f.intent();
    let count = f.count();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .publish_archive_auxiliary_origin(&gate, &f.blobs, &intent, |_| Err(Error::InvalidInput))
        .is_err());
    assert_eq!(f.count(), count);
}
#[test]
fn unrelated_commit_or_foreign_store_invalidates_original_census() {
    for foreign in [false, true] {
        let f = Fixture::new();
        let intent = f.intent();
        if foreign {
            let other = Fixture::new();
            let gate = other.store.dispatch_guard().unwrap();
            assert!(other
                .store
                .publish_archive_auxiliary_origin(&gate, &other.blobs, &intent, |_| Ok(()))
                .is_err());
        } else {
            f.store
                .commit("unrelated", 0, "unrelated", &json!({"v":1}), &[])
                .unwrap();
            assert!(f.publish(&intent).is_err());
        }
    }
}
#[test]
fn missing_original_parent_or_protected_original_never_republishes() {
    for protected in [false, true] {
        let f = Fixture::new();
        let intent = f.intent();
        f.publish(&intent).unwrap();
        let command = if protected {
            intent.origin.key()
        } else {
            intent.origin.first.command.clone()
        };
        {
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            c.execute("DELETE FROM commands WHERE command_id=?1", [command])
                .unwrap();
        }
        let count = f.count();
        assert!(f.publish(&intent).is_err());
        assert_eq!(f.count(), count);
    }
}
#[test]
fn cross_project_command_collision_and_missing_policy_receipt_are_not_accounted() {
    for partial in [false, true] {
        let project = Uuid::new_v4();
        let other = Uuid::new_v4();
        let id = Uuid::new_v4();
        let mut value = policy(&[(id, false)]);
        if partial {
            value["policy"]["revision"] = json!(2);
        }
        let mut policies = serde_json::Map::from_iter([(project.to_string(), value)]);
        if !partial {
            policies.insert(other.to_string(), policy(&[(id, false)]));
        }
        let f = Fixture::sources(
            project,
            vec![json!({"conversations":[],"failoverPolicies":policies})],
        );
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .observe_archive_domain_origins(&gate, &f.blobs)
            .is_err());
    }
}
#[test]
fn removed_or_changed_original_receipt_in_later_version_is_not_accepted() {
    for removed in [false, true] {
        let project = Uuid::new_v4();
        let id = Uuid::new_v4();
        let first = policy(&[(id, false)]);
        let second = if removed {
            policy(&[])
        } else {
            policy(&[(id, true)])
        };
        let f = Fixture::sources(
            project,
            vec![
                json!({"conversations":[],"failoverPolicies":{(project.to_string()):first}}),
                json!({"conversations":[],"failoverPolicies":{(project.to_string()):second}}),
            ],
        );
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .observe_archive_domain_origins(&gate, &f.blobs)
            .is_err());
    }
}
#[test]
fn retained_auxiliary_projection_only_is_not_a_known_control_or_empty_namespace() {
    let f = Fixture::new();
    let name = origin_key(f.project, ArchiveDomainKind::FailoverPolicy, f.project);
    f.store
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO projections(projection_key,revision,value_json) VALUES(?1,1,'{}')",
            [name],
        )
        .unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .observe_archive_domain_origins(&gate, &f.blobs)
        .is_err());
}
#[test]
fn auxiliary_ids_conflicting_with_occupied_ordinary_requests_refuse() {
    let f = Fixture::new();
    let intent = f.intent();
    let id = intent.origin.commands[0].id;
    assert!(global_commands(intent.census.records(), &BTreeSet::from([id])).is_err());
    assert!(global_commands(intent.census.records(), &BTreeSet::new()).is_ok());
}

#[test]
fn genuine_occupied_request_leaf_conflicting_with_historical_auxiliary_id_refuses() {
    let project = Uuid::new_v4();
    let request = Uuid::new_v4();
    let conversation = Uuid::new_v4();
    let turn = Uuid::new_v4();
    let f = Fixture::sources(
        project,
        vec![json!({
            "conversations":[{"id":conversation,"projectId":project,"title":"original",
                "updatedAt":1,"turns":[{"id":turn,"commandId":request,"phase":"interrupted","prompt":"retained"}]}],
            "failoverPolicies":{(project.to_string()):policy(&[(request,false)])}
        })],
    );
    let gate = f.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.store.inspect_request_claim(project, request).unwrap(),
        RequestClaimInspection::Occupied { .. }
    ));
    let count = f.count();
    assert!(f
        .store
        .observe_archive_domain_origins(&gate, &f.blobs)
        .is_err());
    assert_eq!(f.count(), count);
}
#[test]
fn full_handoff_command_history_accounts_while_first_observed_partial_set_refuses() {
    for partial in [false, true] {
        let project = Uuid::new_v4();
        let handoff = Uuid::new_v4();
        let command = Uuid::new_v4();
        let first = json!({"id":handoff,"projectId":project,"sourceId":Uuid::new_v4(),
            "targetProvider":"claude","digest":"c".repeat(64),"verification":{"commandId":null},
            "commands":{},"activatedConversation":null});
        let mut last = first.clone();
        last["commands"] = json!({(command.to_string()):"cancel"});
        let values = if partial {
            vec![last]
        } else {
            vec![first, last]
        };
        let f = Fixture::sources(
            project,
            values
                .into_iter()
                .map(|v| json!({"conversations":[],"handoffs":{(handoff.to_string()):v}}))
                .collect(),
        );
        let gate = f.store.dispatch_guard().unwrap();
        let census = f.store.observe_archive_domain_origins(&gate, &f.blobs);
        if partial {
            assert!(census.is_err());
            continue;
        }
        let census = census.unwrap();
        let intent = f
            .store
            .prepare_archive_auxiliary_origin(&gate, &f.blobs, census, 0)
            .unwrap();
        let original = f
            .store
            .publish_archive_auxiliary_origin(&gate, &f.blobs, &intent, |_| Ok(()))
            .unwrap();
        assert_eq!(original.command_count, 1);
        assert!(!original.receipt.duplicate);
        let complete = f
            .store
            .observe_archive_domain_origins(&gate, &f.blobs)
            .unwrap();
        assert!(complete.blockers().is_empty());
        assert!(complete.records()[0].has_origin());
    }
}

#[path = "ordinary_archive_auxiliary_backfill_driver_tests.rs"]
mod driver_tests;
