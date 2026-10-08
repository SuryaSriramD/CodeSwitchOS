use super::*;
use serde_json::json;
pub(super) const KEY: [u8; 32] = [229; 32];
pub(super) struct Fixture {
    _dir: tempfile::TempDir,
    pub(super) store: Store,
    pub(super) blobs: BlobStore,
    pub(super) original: ProtectedRequestRecord,
}
impl Fixture {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("origin.db"), &KEY).unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &KEY).unwrap();
        let epoch = Uuid::new_v4();
        request_claims::tests::seed_empty_fixture(&store, epoch);
        let app = InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        };
        store
            .commit_with_inventory(
                ACTIVATION_KEY,
                0,
                "private-origin-fixture-activation",
                &serde_json::to_value(Activation {
                    format: INDEXED_RECORD_FORMAT,
                    epoch,
                    manifest_digest: "a".repeat(64),
                    checkpoint_digest: "b".repeat(64),
                    migration: None,
                })
                .unwrap(),
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: app.clone(),
                    command: app,
                    companions: BTreeMap::new(),
                    events: vec![],
                },
            )
            .unwrap();
        let identity = RequestIdentity {
            request_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            descriptor_digest: "c".repeat(64),
        };
        let request = ProtectedRequestRecord {
            format: 1,
            identity: identity.clone(),
            provenance: RequestProvenance::Live,
            publication_digest: None,
        };
        let header = IndexedConversationRecord {
            format: INDEXED_RECORD_FORMAT,
            project_id: identity.project_id,
            conversation_id: identity.conversation_id,
            body: blobs.put(br#"{"title":"fixture"}"#).unwrap(),
            catalog: CatalogMetadata {
                title: "fixture".into(),
                provider: ArchiveProvider::Codex,
                updated_at: 1,
                phase: Some(ArchivePhase::Queued),
                needs_attention: false,
            },
            last_turn_ordinal: 1,
            first_turn: Some(identity.clone()),
            closed_through_ordinal: 0,
            redaction_generation: 1,
        };
        let turn = IndexedTurnRecord {
            format: INDEXED_RECORD_FORMAT,
            identity: identity.clone(),
            body: blobs.put(br#"{"prompt":"fixture"}"#).unwrap(),
            ordinal: 1,
            closed: false,
        };
        let active = ActiveTurnRecord {
            format: INDEXED_RECORD_FORMAT,
            project_id: identity.project_id,
            conversation_id: identity.conversation_id,
            identity: Some(identity.clone()),
        };
        let spec = RequestClaimSpec {
            epoch,
            expected_root_revision: 1,
            request_id: identity.request_id,
            project_id: identity.project_id,
            conversation_id: identity.conversation_id,
            turn_id: identity.turn_id,
            descriptor_digest: identity.descriptor_digest.clone(),
            lifecycle_guard: ProjectionGuard {
                key: format!("project.lifecycle.v1.{}", identity.project_id),
                expected_revision: 0,
            },
        };
        let gate = store.dispatch_guard().unwrap();
        store
            .publish_fresh_archive_request(
                &gate,
                &blobs,
                &spec,
                &request,
                &[
                    ArchiveRecordChange::Conversation {
                        expected_revision: 0,
                        record: header,
                    },
                    ArchiveRecordChange::Turn {
                        expected_revision: 0,
                        record: turn,
                    },
                    ArchiveRecordChange::ActiveTurn {
                        expected_revision: 0,
                        record: active,
                    },
                ],
                &[],
            )
            .unwrap();
        drop(gate);
        let original = metadata_in(
            &store.lock().unwrap(),
            &KEY,
            identity.project_id,
            identity.request_id,
        )
        .unwrap()
        .unwrap();
        Self {
            _dir: dir,
            store,
            blobs,
            original,
        }
    }
    fn recipe(&self, locator: &DomainOriginLocator) -> (Batch, PreparedDomainOrigin) {
        let (kind, id, _) = locator.source(&self.original.identity).unwrap();
        let record = ArchiveDomainRecord {
            format: INDEXED_RECORD_FORMAT,
            kind,
            project_id: self.original.identity.project_id,
            id,
            body: self.blobs.put(br#"{"private":"source bytes"}"#).unwrap(),
            legacy_source: None,
        };
        let c = self.store.lock().unwrap();
        let batch = Batch::new(
            &c,
            &KEY,
            record.project_id,
            Uuid::new_v4(),
            Some(self.original.identity.request_id),
            &[ArchiveRecordChange::Domain {
                expected_revision: 0,
                record,
            }],
        )
        .unwrap();
        let recipe = prepare_native(&c, &KEY, &self.original, locator, &batch).unwrap();
        (batch, recipe)
    }
    pub(super) fn counts(&self) -> (u64, u64, u64) {
        self.store.lock().unwrap().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM request_claim_roots)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
    fn publish(
        &self,
        batch: &Batch,
        recipe: &PreparedDomainOrigin,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        let _gate = self.store.dispatch_guard()?;
        let mut c = self.store.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(receipt) = recipe.recover_original(&tx)? {
            return Ok(receipt);
        }
        observer(observation::CommitBoundary::TransactionOpened)?;
        batch.authenticate_bodies(&self.blobs)?;
        batch.validate_heads(&tx, &KEY)?;
        let lifecycle = ProjectionGuard {
            key: format!("project.lifecycle.v1.{}", self.original.identity.project_id),
            expected_revision: 0,
        };
        request_claims::active_lifecycle(&tx, &lifecycle)?;
        let value = serde_json::to_value(UpdateRecord {
            format: INDEXED_RECORD_FORMAT,
            publication_id: batch.binding.publication_id,
            originating_request_id: self.original.identity.request_id,
            project_id: self.original.identity.project_id,
            binding_digest: batch.digest()?,
            inputs_digest: "e".repeat(64),
            native_settlement: None,
        })?;
        let name = publication_key(batch.binding.publication_id);
        let events = [batch.event.clone()];
        let inventory = CommitInventory {
            primary: protected(self.original.identity.project_id),
            command: protected(self.original.identity.project_id),
            companions: BTreeMap::new(),
            events: vec![batch.event_attribution.clone()],
        };
        let parent = commit_engine::PreparedCommit::new(
            &name,
            0,
            &name,
            &value,
            &events,
            &[],
            &[lifecycle],
            Some(&inventory),
            0,
        )?;
        let children = batch.prepared()?;
        batch.check_budget(&parent, &children, recipe.commit_bytes()?)?;
        parent.apply(&tx, &KEY, &mut observer)?;
        for child in &children {
            child.apply(&tx, &KEY, &mut observer)?;
        }
        let receipt = recipe.apply_in(&tx, &KEY, &mut observer)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        observer(observation::CommitBoundary::Committed)?;
        Ok(receipt)
    }
    pub(super) fn corrupt(&self, sql: &str) {
        let c = self.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute_batch(sql).unwrap();
    }
}

#[test]
fn first_origin_retains_full_private_suffix_and_fixed_protected_occupancy() {
    let f = Fixture::new();
    let suffix = "opaque:segment/Case unchanged";
    let locator = DomainOriginLocator::ParallelProposal {
        native_request_id: suffix.into(),
    };
    let (batch, recipe) = f.recipe(&locator);
    let before = f.counts();
    assert!(!f.publish(&batch, &recipe, |_| Ok(())).unwrap().duplicate);
    let after = f.counts();
    assert_eq!(after.2, before.2); // No new global request claim.
    let c = f.store.lock().unwrap();
    let DomainOriginRead::Present { origin, source } =
        read_in(&c, &KEY, &f.original.identity, &locator).unwrap()
    else {
        panic!("present")
    };
    assert_eq!(origin.first_publication, batch.binding.publication_id);
    assert_eq!(
        source["originalKey"],
        format!("{}:{suffix}", f.original.identity.turn_id)
    );
    let protected_bytes = serde_json::to_string(&origin).unwrap();
    assert!(!protected_bytes.contains(suffix));
    assert!(!protected_bytes.contains("source bytes"));
    assert_eq!(
        inventory::retained_attribution_in(&c, InventoryRecordKind::Command, &origin.key())
            .unwrap(),
        protected(f.original.identity.project_id)
    );
    assert_eq!(
        inventory::retained_attribution_in(&c, InventoryRecordKind::Command, &origin.source_key())
            .unwrap(),
        InventoryAttribution::project(f.original.identity.project_id.to_string())
    );
}
#[test]
fn every_transaction_stage_rolls_back_both_origin_records_with_domain() {
    use observation::CommitBoundary::*;
    for (boundary, nth) in [
        (EventStaged, 1),
        (ProjectionStaged, 1),
        (ProjectionStaged, 2),
        (ProjectionStaged, 3),
        (ProjectionStaged, 4),
        (BeforeCommit, 1),
    ] {
        let f = Fixture::new();
        let locator = DomainOriginLocator::SourceSettlement;
        let (batch, recipe) = f.recipe(&locator);
        let before = f.counts();
        let mut seen = 0;
        assert!(f
            .publish(&batch, &recipe, |point| {
                if point == boundary {
                    seen += 1;
                    if seen == nth {
                        return Err(Error::IntegrityFailed);
                    }
                }
                Ok(())
            })
            .is_err());
        assert_eq!(f.counts(), before);
        let c = f.store.lock().unwrap();
        assert!(matches!(
            read_in(&c, &KEY, &f.original.identity, &locator).unwrap(),
            DomainOriginRead::Vacant
        ));
        assert!(recipe.recover_original(&c).unwrap().is_none());
        drop(c);
        assert!(!f.publish(&batch, &recipe, |_| Ok(())).unwrap().duplicate);
    }
}
#[test]
fn lost_ack_recovers_only_the_original_without_replaying_domain_or_claim() {
    let f = Fixture::new();
    let locator = DomainOriginLocator::SourceSettlement;
    let (batch, mut recipe) = f.recipe(&locator);
    assert!(f
        .publish(&batch, &recipe, |point| {
            if point == observation::CommitBoundary::Committed {
                Err(Error::IntegrityFailed)
            } else {
                Ok(())
            }
        })
        .is_err());
    let after = f.counts();
    let receipt = f
        .publish(&batch, &recipe, |_| {
            panic!("historical receipt must precede effects")
        })
        .unwrap();
    assert!(receipt.duplicate);
    assert_eq!(f.counts(), after);
    recipe.origin.first_publication = Uuid::new_v4();
    recipe.origin.first_domain_command =
        format!("ordinary-record:{}:0", recipe.origin.first_publication);
    assert!(recipe.recover_original(&f.store.lock().unwrap()).is_err());
}
#[test]
fn deleted_private_source_remains_occupied_and_original_receipt_readable() {
    let f = Fixture::new();
    let locator = DomainOriginLocator::ParallelProposal {
        native_request_id: "private:opaque".into(),
    };
    let (batch, recipe) = f.recipe(&locator);
    f.publish(&batch, &recipe, |_| Ok(())).unwrap();
    let source = recipe.origin.source_key();
    f.corrupt(&format!("DELETE FROM projections WHERE projection_key='{source}'; DELETE FROM commands WHERE command_id='{source}'; DELETE FROM data_inventory_records WHERE origin_command_id='{source}'; DELETE FROM data_inventory_commits WHERE command_id='{source}';"));
    let before = f.counts();
    let c = f.store.lock().unwrap();
    assert!(matches!(
        read_in(&c, &KEY, &f.original.identity, &locator).unwrap(),
        DomainOriginRead::RecoveryRequired { origin: Some(_) }
    ));
    assert!(recipe.recover_original(&c).unwrap().unwrap().duplicate);
    assert!(prepare_native(&c, &KEY, &f.original, &locator, &batch).is_err());
    drop(c);
    assert_eq!(f.counts(), before);
}
#[test]
fn retained_fixed_command_inventory_or_commit_cannot_become_vacant() {
    for inventory_only in [false, true] {
        let f = Fixture::new();
        let locator = DomainOriginLocator::SourceSettlement;
        let (batch, recipe) = f.recipe(&locator);
        f.publish(&batch, &recipe, |_| Ok(())).unwrap();
        let name = recipe.origin.key();
        f.corrupt(&format!("DELETE FROM projections WHERE projection_key='{name}'; DELETE FROM commands WHERE command_id='{name}'; DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='{name}';"));
        if inventory_only {
            f.corrupt(&format!(
                "DELETE FROM data_inventory_commits WHERE command_id='{name}'"
            ));
        } else {
            f.corrupt(&format!("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id='{name}'"));
        }
        let c = f.store.lock().unwrap();
        assert!(read_in(&c, &KEY, &f.original.identity, &locator).is_err());
        assert!(recipe.recover_original(&c).is_err());
    }
}
#[test]
fn wrong_identity_kind_locator_and_first_body_cannot_publish_origin() {
    let f = Fixture::new();
    let locator = DomainOriginLocator::SourceSettlement;
    let (batch, recipe) = f.recipe(&locator);
    let c = f.store.lock().unwrap();
    for field in ["project", "turn", "request"] {
        let mut original = f.original.clone();
        match field {
            "project" => original.identity.project_id = Uuid::new_v4(),
            "turn" => original.identity.turn_id = Uuid::new_v4(),
            _ => original.identity.request_id = Uuid::new_v4(),
        };
        assert!(prepare_native(&c, &KEY, &original, &locator, &batch).is_err());
    }
    assert!(prepare_native(
        &c,
        &KEY,
        &f.original,
        &DomainOriginLocator::ParallelProposal {
            native_request_id: "x:y".into()
        },
        &batch
    )
    .is_err());
    drop(c);
    let mut wrong = recipe;
    wrong.origin.first_domain_digest = "0".repeat(64);
    let before = f.counts();
    assert!(f.publish(&batch, &wrong, |_| Ok(())).is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn unanchored_existing_domain_is_recovery_never_first_create_vacancy() {
    let f = Fixture::new();
    let locator = DomainOriginLocator::SourceSettlement;
    let (batch, recipe) = f.recipe(&locator);
    f.publish(&batch, &recipe, |_| Ok(())).unwrap();
    for name in [recipe.origin.key(), recipe.origin.source_key()] {
        f.corrupt(&format!("DELETE FROM projections WHERE projection_key='{name}'; DELETE FROM commands WHERE command_id='{name}'; DELETE FROM data_inventory_records WHERE origin_command_id='{name}'; DELETE FROM data_inventory_commits WHERE command_id='{name}';"));
    }
    let c = f.store.lock().unwrap();
    assert!(matches!(
        read_in(&c, &KEY, &f.original.identity, &locator).unwrap(),
        DomainOriginRead::RecoveryRequired { origin: None }
    ));
    assert!(prepare_native(&c, &KEY, &f.original, &locator, &batch).is_err());
}

#[test]
fn sealed_legacy_source_preserves_exact_locator_body_and_original_request() {
    for proposal in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("legacy.db"), &KEY).unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &KEY).unwrap();
        let project = Uuid::new_v4();
        let conversation = Uuid::new_v4();
        let turn = Uuid::new_v4();
        let request = Uuid::new_v4();
        let locator = if proposal {
            DomainOriginLocator::ParallelProposal {
                native_request_id: "opaque: Legacy / Key".into(),
            }
        } else {
            DomainOriginLocator::SourceSettlement
        };
        let mut source = json!({"conversations":[{"id":conversation,"projectId":project,"title":"legacy","updatedAt":1,"turns":[{"id":turn,"commandId":request,"phase":"interrupted","prompt":"legacy"}]}]});
        let full = if proposal {
            format!("{turn}:opaque: Legacy / Key")
        } else {
            turn.to_string()
        };
        source[if proposal {
            "proposals"
        } else {
            "sourceSettlements"
        }] = json!({full.clone():if proposal {json!({"phase":"preparing","digest":"a".repeat(64),"children":[]})}else{json!({"runId":turn,"workingCopy":{"projectId":project},"settled":false})}});
        store
            .commit(
                SourceNamespace::Journal.key(),
                0,
                "legacy-source-original",
                &source,
                &[],
            )
            .unwrap();
        let gate = store.dispatch_guard().unwrap();
        store
            .begin_archive_migration(&gate, &"f".repeat(64), 0)
            .unwrap();
        while !store
            .archive_identity_migration_progress(&gate)
            .unwrap()
            .identity_scan_complete
        {
            store.step_archive_migration_identities(&gate).unwrap();
        }
        let item = store.open_archive_migration_item(&gate, 1, 3).unwrap();
        let c = store.lock().unwrap();
        let original = metadata_in(&c, &KEY, project, request).unwrap().unwrap();
        let (kind, id, key) = locator.source(&original.identity).unwrap();
        assert_eq!(key, full);
        let record = ArchiveDomainRecord {
            format: INDEXED_RECORD_FORMAT,
            kind,
            project_id: project,
            id,
            body: blobs.put(item.canonical_body().unwrap()).unwrap(),
            legacy_source: Some(ArchiveLegacyDomainSource {
                manifest_digest: item.manifest_digest().into(),
                source: item.source().clone(),
                item_ordinal: item.ordinal(),
                original_key: full.clone(),
            }),
        };
        let batch = Batch::new(
            &c,
            &KEY,
            project,
            Uuid::new_v4(),
            None,
            &[ArchiveRecordChange::Domain {
                expected_revision: 0,
                record: record.clone(),
            }],
        )
        .unwrap();
        let prepared = prepare_legacy(&c, &KEY, &original, &locator, &batch, &item).unwrap();
        assert_eq!(prepared.source.original_key, full);
        assert_eq!(prepared.source.legacy_source, record.legacy_source);
        assert!(prepared.commit_bytes().unwrap() > 0);
        assert!(!serde_json::to_string(&prepared.origin)
            .unwrap()
            .contains("opaque"));
        assert_eq!(prepared.origin.identity, original.identity);
        assert!(prepare_native(&c, &KEY, &original, &locator, &batch).is_err());
        let mut wrong_record = record.clone();
        wrong_record.body = blobs.put(br#"{"different":"body"}"#).unwrap();
        let wrong = Batch::new(
            &c,
            &KEY,
            project,
            Uuid::new_v4(),
            None,
            &[ArchiveRecordChange::Domain {
                expected_revision: 0,
                record: wrong_record,
            }],
        )
        .unwrap();
        assert!(prepare_legacy(&c, &KEY, &original, &locator, &wrong, &item).is_err());
        let mut wrong_record = record.clone();
        wrong_record
            .legacy_source
            .as_mut()
            .unwrap()
            .source
            .observed_request_hash = "0".repeat(64);
        let wrong = Batch::new(
            &c,
            &KEY,
            project,
            Uuid::new_v4(),
            None,
            &[ArchiveRecordChange::Domain {
                expected_revision: 0,
                record: wrong_record,
            }],
        )
        .unwrap();
        assert!(prepare_legacy(&c, &KEY, &original, &locator, &wrong, &item).is_err());
        let mut wrong_original = original.clone();
        wrong_original.provenance = RequestProvenance::Live;
        assert!(prepare_legacy(&c, &KEY, &wrong_original, &locator, &batch, &item).is_err());
        // Preparation observes existing occupied history without changing the
        // original claim/root or retroactively inventing inventoried legacy bytes.
        assert_eq!(
            metadata_in(&c, &KEY, project, request).unwrap().unwrap(),
            original
        );
    }
}

#[test]
fn origin_rejects_mismatched_first_parent_even_when_child_projection_matches() {
    let f = Fixture::new();
    let locator = DomainOriginLocator::SourceSettlement;
    let (batch, mut recipe) = f.recipe(&locator);
    recipe.origin.publication_digest = "0".repeat(64);
    let before = f.counts();
    assert!(f.publish(&batch, &recipe, |_| Ok(())).is_err());
    assert_eq!(f.counts(), before);
}

#[test]
fn changed_lifecycle_after_preparation_blocks_every_new_origin_write() {
    let f = Fixture::new();
    let locator = DomainOriginLocator::SourceSettlement;
    let (batch, recipe) = f.recipe(&locator);
    f.store.commit_with_inventory(&recipe.lifecycle.key,0,"origin-project-deleting",&json!({"schema_version":1,"project_id":f.original.identity.project_id,"generation":1,"state":"deleting"}),&[],&[],&[],&CommitInventory::project(&f.original.identity.project_id.to_string(),0)).unwrap();
    let before = f.counts();
    assert!(f.publish(&batch, &recipe, |_| Ok(())).is_err());
    assert_eq!(f.counts(), before);
    assert!(recipe
        .recover_original(&f.store.lock().unwrap())
        .unwrap()
        .is_none());
}
