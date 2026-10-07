use super::*;
use serde_json::json;

const KEY: [u8; 32] = [116; 32]; // Shared synthetic request-root fixture key.
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    blobs: BlobStore,
    epoch: Uuid,
    request: ProtectedRequestRecord,
    turn: TurnRecord,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("archive.db"), &KEY).unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &KEY).unwrap();
        let epoch = Uuid::new_v4();
        crate::request_claims::tests::seed_empty_fixture(&store, epoch);
        let identity = RequestIdentity {
            request_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            descriptor_digest: hex::encode(Sha256::digest(b"original request descriptor")),
        };
        let request = ProtectedRequestRecord {
            format: FORMAT,
            identity: identity.clone(),
            provenance: RequestProvenance::Live,
            publication_digest: None,
        };
        let turn = TurnRecord {
            format: FORMAT,
            identity,
            body: blobs
                .put(br#"{"prompt":"private request","events":["private response"]}"#)
                .unwrap(),
        };
        Self {
            dir,
            store,
            blobs,
            epoch,
            request,
            turn,
        }
    }
    fn project(&self) -> Uuid {
        self.request.identity.project_id
    }
    fn request_id(&self) -> Uuid {
        self.request.identity.request_id
    }
    fn claim(&self) -> RequestClaimCommit {
        let spec = RequestClaimSpec {
            epoch: self.epoch,
            expected_root_revision: 1,
            request_id: self.request_id(),
            project_id: self.project(),
            conversation_id: self.request.identity.conversation_id,
            turn_id: self.request.identity.turn_id,
            descriptor_digest: self.request.identity.descriptor_digest.clone(),
            lifecycle_guard: ProjectionGuard {
                key: format!("project.lifecycle.v1.{}", self.project()),
                expected_revision: 0,
            },
        };
        let gate = self.store.dispatch_guard().unwrap();
        let attribution = self.request.attribution();
        self.store
            .commit_with_request_claim_with_dispatch(
                &gate,
                &spec,
                &self.request.identity.request_key(),
                0,
                &serde_json::to_value(&self.request).unwrap(),
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: attribution.clone(),
                    command: attribution,
                    companions: Default::default(),
                    events: vec![],
                },
            )
            .unwrap()
    }
    fn save_turn(&self, revision: u64, command: &str) {
        let attribution = self.turn.attribution();
        self.store
            .commit_with_inventory(
                &self.turn.key(),
                revision,
                command,
                &serde_json::to_value(&self.turn).unwrap(),
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: attribution.clone(),
                    command: attribution,
                    companions: Default::default(),
                    events: vec![],
                },
            )
            .unwrap();
    }
    fn lifecycle(&self, state: &str, inventoried: bool) {
        let key = format!("project.lifecycle.v1.{}", self.project());
        let revision = self.store.projection_revision(&key).unwrap().unwrap_or(0);
        let value =
            json!({"schema_version":1,"project_id":self.project(),"generation":7,"state":state});
        let command = format!("lifecycle-{state}-{revision}");
        if inventoried {
            self.store
                .commit_with_inventory(
                    &key,
                    revision,
                    &command,
                    &value,
                    &[],
                    &[],
                    &[],
                    &CommitInventory::project(&self.project().to_string(), 0),
                )
                .unwrap();
        } else {
            self.store
                .commit(&key, revision, &command, &value, &[])
                .unwrap();
        }
    }
    fn read(&self) -> Result<ExactRequestRead> {
        self.store
            .read_ordinary_archive_request(&self.blobs, self.project(), self.request_id())
    }
}

#[test]
fn dormant_and_unused_exact_reads_never_grant_admission() {
    let f = Fixture::new();
    assert!(matches!(
        f.read().unwrap(),
        ExactRequestRead::RecoveryRequired {
            reason: RecoveryReason::RequestNotOccupied
        }
    ));
    let dormant = Store::open(f.dir.path().join("dormant.db"), &KEY).unwrap();
    assert!(matches!(
        dormant
            .read_ordinary_archive_request(&f.blobs, f.project(), f.request_id())
            .unwrap(),
        ExactRequestRead::RecoveryRequired {
            reason: RecoveryReason::ArchiveUnavailable
        }
    ));
}

#[test]
fn occupied_identity_authenticates_content_and_protected_ownership_separately() {
    let f = Fixture::new();
    assert!(matches!(f.claim(), RequestClaimCommit::Fresh { .. }));
    f.save_turn(0, "turn-created");
    let ExactRequestRead::Present {
        request,
        turn,
        body,
    } = f.read().unwrap()
    else {
        panic!("present")
    };
    assert_eq!(request, f.request);
    assert_eq!(turn, f.turn);
    assert!(String::from_utf8(body)
        .unwrap()
        .contains("private response"));
    let protected_json = serde_json::to_string(&request).unwrap();
    assert!(!protected_json.contains("private request"));
    assert!(!protected_json.contains(&turn.body.hash));
    assert!(request.attribution().ownership.application);
    assert!(request.attribution().resources.is_empty());
    assert!(!turn.attribution().ownership.application);
    assert_eq!(
        turn.attribution().resources,
        vec![InventoryResource::blob(&turn.body)]
    );
    assert!(f
        .store
        .read_ordinary_archive_request(&f.blobs, Uuid::new_v4(), f.request_id())
        .is_err());
}

#[test]
fn missing_body_or_both_content_locators_remains_occupied_recovery() {
    for remove_both in [false, true] {
        let f = Fixture::new();
        f.claim();
        f.save_turn(0, "turn-created");
        if remove_both {
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            c.execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [f.turn.key()],
            )
            .unwrap();
            c.execute(
                "DELETE FROM commands WHERE projection_key=?1",
                [f.turn.key()],
            )
            .unwrap();
        } else {
            std::fs::remove_file(
                f.dir
                    .path()
                    .join("blobs")
                    .join(format!("{}.blob", f.turn.body.hash)),
            )
            .unwrap();
        }
        let expected = if remove_both {
            RecoveryReason::AuthenticationUnavailable
        } else {
            RecoveryReason::ContentUnavailable
        };
        assert!(
            matches!(f.read().unwrap(), ExactRequestRead::RecoveryRequired { reason } if reason == expected)
        );
        assert!(matches!(
            f.store
                .inspect_request_claim(f.project(), f.request_id())
                .unwrap(),
            RequestClaimInspection::Occupied { .. }
        ));
    }
}

#[test]
fn rolled_back_or_removed_current_content_and_forged_bytes_fail_closed() {
    for corruption in 0..3 {
        let f = Fixture::new();
        f.claim();
        f.save_turn(0, "turn-created");
        if corruption == 0 {
            let connection = f.store.lock().unwrap();
            connection
                .pragma_update(None, "foreign_keys", "OFF")
                .unwrap();
            connection
                .execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [f.turn.key()],
                )
                .unwrap();
        } else if corruption == 1 {
            let original = f.store.load_projection(&f.turn.key()).unwrap().unwrap();
            f.save_turn(1, "turn-updated");
            f.store
                .lock()
                .unwrap()
                .execute(
                    "UPDATE projections SET revision=?2,value_json=?3 WHERE projection_key=?1",
                    params![
                        f.turn.key(),
                        original.revision,
                        serde_json::to_string(&original.value).unwrap()
                    ],
                )
                .unwrap();
        } else {
            let path = f
                .dir
                .path()
                .join("blobs")
                .join(format!("{}.blob", f.turn.body.hash));
            let mut bytes = std::fs::read(&path).unwrap();
            *bytes.last_mut().unwrap() ^= 1;
            std::fs::write(path, bytes).unwrap();
        }
        assert!(matches!(
            f.read().unwrap(),
            ExactRequestRead::RecoveryRequired {
                reason: RecoveryReason::AuthenticationUnavailable
            }
        ));
    }
}

#[test]
fn lost_protected_receipt_and_head_leave_surviving_tree_recovery_only() {
    let f = Fixture::new();
    f.claim();
    f.save_turn(0, "turn-created");
    let c = f.store.lock().unwrap();
    // Deliberately corrupt the retained authority, including its FK locator.
    c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    c.execute(
        "DELETE FROM projections WHERE projection_key=?1",
        [f.request.identity.request_key()],
    )
    .unwrap();
    c.execute(
        "DELETE FROM commands WHERE command_id=?1",
        [f.request_id().to_string()],
    )
    .unwrap();
    assert!(
        c.query_row("SELECT count(*) FROM request_claim_nodes", [], |r| r
            .get::<_, u64>(0))
            .unwrap()
            > 0
    );
    drop(c);
    assert!(matches!(
        f.read().unwrap(),
        ExactRequestRead::RecoveryRequired {
            reason: RecoveryReason::AuthenticationUnavailable
        }
    ));
}

#[test]
fn retained_input_is_history_only_even_with_an_available_turn_body() {
    let mut f = Fixture::new();
    f.request.provenance = RequestProvenance::RetainedInput {
        manifest_digest: "a".repeat(64),
        stage_revision: 1,
        source_digest: "b".repeat(64),
    };
    f.claim();
    f.save_turn(0, "orphan-body");
    assert!(matches!(
        f.read().unwrap(),
        ExactRequestRead::RecoveryRequired {
            reason: RecoveryReason::RetainedInputNotAccepted
        }
    ));
}

#[test]
fn tombstone_requires_original_native_lifecycle_authentication() {
    for (state, inventoried) in [("active", true), ("deleting", false), ("deleted", true)] {
        let f = Fixture::new();
        f.claim();
        f.save_turn(0, "turn-created");
        f.lifecycle(state, inventoried);
        assert!(f
            .store
            .tombstone_ordinary_archive_request(f.project(), f.request_id())
            .is_err());
        assert!(f
            .store
            .load_projection(&redaction_key(f.request_id()))
            .unwrap()
            .is_none());
    }
}

#[test]
fn lifecycle_authority_with_private_resource_references_cannot_be_retained_as_tombstone_proof() {
    for on_command in [false, true] {
        let f = Fixture::new();
        f.claim();
        let mut inventory = CommitInventory::project(&f.project().to_string(), 0);
        let resource = InventoryResource::blob(&f.turn.body);
        if on_command {
            inventory.command.resources.push(resource);
        } else {
            inventory.primary.resources.push(resource);
        }
        f.store.commit_with_inventory(&format!("project.lifecycle.v1.{}", f.project()), 0, "private-lifecycle-inventory", &json!({"schema_version":1,"project_id":f.project(),"generation":1,"state":"deleting"}), &[], &[], &[], &inventory).unwrap();
        assert!(f
            .store
            .tombstone_ordinary_archive_request(f.project(), f.request_id())
            .is_err());
        assert!(f
            .store
            .load_projection(&redaction_key(f.request_id()))
            .unwrap()
            .is_none());
    }
}

#[test]
fn redaction_precedes_cleanup_and_remains_history_only_after_reopen() {
    let f = Fixture::new();
    f.claim();
    f.save_turn(0, "turn-created");
    f.lifecycle("deleting", true);
    assert!(matches!(
        f.read().unwrap(),
        ExactRequestRead::RecoveryRequired {
            reason: RecoveryReason::LifecycleClosed
        }
    ));
    let receipt = f
        .store
        .tombstone_ordinary_archive_request(f.project(), f.request_id())
        .unwrap();
    assert!(!receipt.duplicate);
    // Publishing a tombstone does not delete any physical content.
    assert!(f.blobs.get(&f.turn.body).is_ok());
    assert!(f.store.load_projection(&f.turn.key()).unwrap().is_some());
    let retry = f
        .store
        .tombstone_ordinary_archive_request(f.project(), f.request_id())
        .unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.revision, receipt.revision);
    f.lifecycle("deleted", true);
    std::fs::remove_file(
        f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", f.turn.body.hash)),
    )
    .unwrap();
    let connection = f.store.lock().unwrap();
    connection
        .pragma_update(None, "foreign_keys", "OFF")
        .unwrap();
    connection
        .execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [f.turn.key()],
        )
        .unwrap();
    // Simulate missing mutable heads, not an authorized cleanup operation.
    // The original metadata-only deleting command/proof is still retained.
    connection
        .execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [format!("project.lifecycle.v1.{}", f.project())],
        )
        .unwrap();
    drop(connection);
    let reopened = Store::open(f.dir.path().join("archive.db"), &KEY).unwrap();
    let ExactRequestRead::Redacted { request, tombstone } = reopened
        .read_ordinary_archive_request(&f.blobs, f.project(), f.request_id())
        .unwrap()
    else {
        panic!("redacted")
    };
    assert_eq!(request.identity, tombstone.identity);
    assert_eq!(tombstone.lifecycle_generation, 7);
    assert!(matches!(
        reopened
            .inspect_request_claim(f.project(), f.request_id())
            .unwrap(),
        RequestClaimInspection::Occupied { .. }
    ));
}

#[test]
fn interrupted_tombstone_publication_is_atomic_and_lost_ack_replays_history() {
    for boundary in [
        observation::CommitBoundary::TransactionOpened,
        observation::CommitBoundary::ProjectionStaged,
        observation::CommitBoundary::BeforeCommit,
        observation::CommitBoundary::Committed,
    ] {
        let f = Fixture::new();
        f.claim();
        f.save_turn(0, "turn-created");
        f.lifecycle("deleting", true);
        let boundary_name = format!("{boundary:?}");
        let result =
            f.store
                .tombstone_ordinary_archive_observed(f.project(), f.request_id(), |seen| {
                    if format!("{seen:?}") == boundary_name {
                        Err(Error::InvalidInput)
                    } else {
                        Ok(())
                    }
                });
        assert!(result.is_err());
        let committed = matches!(boundary, observation::CommitBoundary::Committed);
        assert_eq!(
            f.store
                .load_projection(&redaction_key(f.request_id()))
                .unwrap()
                .is_some(),
            committed
        );
        let retry = f
            .store
            .tombstone_ordinary_archive_request(f.project(), f.request_id())
            .unwrap();
        assert_eq!(retry.duplicate, committed);
        assert!(matches!(
            f.read().unwrap(),
            ExactRequestRead::Redacted { .. }
        ));
    }
}

#[test]
fn damaged_redaction_or_lifecycle_proof_never_exposes_retained_content() {
    for remove_lifecycle in [false, true] {
        let f = Fixture::new();
        f.claim();
        f.save_turn(0, "turn-created");
        f.lifecycle("deleting", true);
        f.store
            .tombstone_ordinary_archive_request(f.project(), f.request_id())
            .unwrap();
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        if remove_lifecycle {
            c.execute(
                "DELETE FROM commands WHERE command_id='lifecycle-deleting-0'",
                [],
            )
            .unwrap();
        } else {
            c.execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [redaction_key(f.request_id())],
            )
            .unwrap();
        }
        drop(c);
        assert!(matches!(
            f.read().unwrap(),
            ExactRequestRead::RecoveryRequired {
                reason: RecoveryReason::AuthenticationUnavailable
            }
        ));
        assert!(f.blobs.get(&f.turn.body).is_ok());
    }
}

#[test]
fn encrypted_restore_preserves_redaction_original_receipts_and_replay_fence() {
    let f = Fixture::new();
    f.claim();
    f.save_turn(0, "turn-created");
    let original = f
        .store
        .load_command_evidence(
            &f.request.identity.request_key(),
            &f.request_id().to_string(),
        )
        .unwrap();
    f.lifecycle("deleting", true);
    f.store
        .tombstone_ordinary_archive_request(f.project(), f.request_id())
        .unwrap();
    assert!(matches!(f.claim(), RequestClaimCommit::Existing { .. }));
    let backup = f.dir.path().join("archive.backup");
    f.store.backup_to(&backup).unwrap();
    let before = Sha256::digest(std::fs::read(&backup).unwrap());
    let restored = Store::restore_from(&backup, f.dir.path().join("restored.db"), &KEY).unwrap();
    assert!(matches!(
        restored
            .read_ordinary_archive_request(&f.blobs, f.project(), f.request_id())
            .unwrap(),
        ExactRequestRead::Redacted { .. }
    ));
    assert_eq!(
        restored
            .load_command_evidence(
                &f.request.identity.request_key(),
                &f.request_id().to_string()
            )
            .unwrap(),
        original
    );
    assert_eq!(Sha256::digest(std::fs::read(&backup).unwrap()), before);
    assert!(
        restored
            .tombstone_ordinary_archive_request(f.project(), f.request_id())
            .unwrap()
            .duplicate
    );
}

#[test]
fn manifests_bind_exact_watermarks_and_restore_quarantine_without_activation() {
    let manifest = MigrationManifest {
        format: FORMAT,
        epoch: Uuid::new_v4(),
        restore_policy: RestorePolicy::HistoricalOnlyUntilNativeFreshness,
        journal: FrozenSource {
            namespace: SourceNamespace::Journal,
            through_revision: 8,
            last_command_id: Some("direct-chat-journal:fixture".into()),
            last_projection_digest: Some("c".repeat(64)),
        },
        outbox_stages: FrozenSource {
            namespace: SourceNamespace::OutboxStages,
            through_revision: 3,
            last_command_id: Some("ordinary-chat.outbox-stage:fixture".into()),
            last_projection_digest: Some("d".repeat(64)),
        },
        evidence_backfill_through_journal_revision: 6,
        legacy_import_digest: "e".repeat(64),
    };
    let checkpoint = MigrationCheckpoint {
        format: FORMAT,
        manifest_digest: manifest.digest().unwrap(),
        journal_after_revision: 4,
        outbox_after_revision: 3,
        copied_records: 5,
        validated_records: 4,
    };
    checkpoint.validate(&manifest).unwrap();
    let mut changed = manifest.clone();
    changed.journal.through_revision += 1;
    assert!(checkpoint.validate(&changed).is_err());
    let mut changed = checkpoint.clone();
    changed.validated_records = 6;
    assert!(changed.validate(&manifest).is_err());
    let mut changed = manifest.clone();
    changed.evidence_backfill_through_journal_revision = 9;
    assert!(changed.validate().is_err());
    let mut value = serde_json::to_value(&manifest).unwrap();
    value["restorePolicy"] = json!("freshDispatchAllowed");
    assert!(serde_json::from_value::<MigrationManifest>(value).is_err());
    assert_eq!(
        SourceNamespace::Journal.key(),
        "desktop.direct-chat-journal.v1"
    );
    assert_eq!(
        SourceNamespace::OutboxStages.key(),
        "ordinary-chat.outbox-stage.v1"
    );
}

#[test]
fn closed_shapes_reject_private_fields_invalid_ids_and_oversized_bodies() {
    let mut f = Fixture::new();
    let mut metadata = serde_json::to_value(&f.request).unwrap();
    metadata["prompt"] = json!("private");
    assert!(serde_json::from_value::<ProtectedRequestRecord>(metadata).is_err());
    f.request.identity.request_id = Uuid::nil();
    assert!(f.request.validate().is_err());
    f.turn.body.size = MAX_BODY_BYTES + 1;
    assert!(f.turn.validate().is_err());
    let c = ConversationRecord {
        format: FORMAT,
        project_id: f.project(),
        conversation_id: Uuid::new_v4(),
        body: f.turn.body.clone(),
    };
    assert!(c.validate().is_err());
}
