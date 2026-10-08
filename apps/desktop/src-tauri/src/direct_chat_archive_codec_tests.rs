use super::*;
use codeswitch_storage::ordinary_archive::{
    legacy_proposal_domain_id, ArchiveBodyView, CatalogMetadata, IndexedConversationRecord,
    IndexedTurnRecord, SourceNamespace, INDEXED_RECORD_FORMAT,
};
use serde_json::json;

struct Case {
    identity: RequestIdentity,
    header: Value,
    turn: Value,
    facts: HeaderFacts,
}
impl Case {
    fn new() -> Self {
        let identity = RequestIdentity {
            request_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            descriptor_digest: "a".repeat(64),
        };
        let header = json!({"id":identity.conversation_id,"projectId":identity.project_id,"title":"Historical title","updatedAt":17});
        let turn = json!({"id":identity.turn_id,"commandId":identity.request_id,"prompt":"Original prompt","phase":"completed","events":[],"usage":null,"error":null});
        let facts = HeaderFacts {
            project_id: identity.project_id,
            conversation_id: identity.conversation_id,
            metadata: HeaderMetadata {
                title: "Historical title".into(),
                provider: ArchiveProvider::Codex,
                updated_at: 17,
                phase: Some(ArchivePhase::Completed),
            },
            first_turn: Some(identity.clone()),
            last_turn_ordinal: 1,
            closed_through_ordinal: 1,
        };
        Self {
            identity,
            header,
            turn,
            facts,
        }
    }
    fn source(&self) -> Value {
        let mut header = self.header.clone();
        header["turns"] = json!([self.turn]);
        json!({"conversations":[header]})
    }
    fn header_view(&self) -> ArchiveConversationView {
        let body = bytes(&self.header).unwrap();
        ArchiveBodyView {
            record: IndexedConversationRecord {
                format: INDEXED_RECORD_FORMAT,
                project_id: self.identity.project_id,
                conversation_id: self.identity.conversation_id,
                body: blob(&body),
                catalog: CatalogMetadata {
                    title: self.facts.metadata.title.clone(),
                    provider: self.facts.metadata.provider,
                    updated_at: self.facts.metadata.updated_at,
                    phase: self.facts.metadata.phase,
                    needs_attention: false,
                },
                first_turn: self.facts.first_turn.clone(),
                last_turn_ordinal: 1,
                closed_through_ordinal: 1,
                redaction_generation: 1,
            },
            body,
            revision: 1,
            epoch: Uuid::new_v4(),
            lifecycle_revision: 0,
        }
    }
    fn turn_view(&self) -> ArchiveTurnView {
        let body = bytes(&self.turn).unwrap();
        ArchiveTurnView {
            record: IndexedTurnRecord {
                format: INDEXED_RECORD_FORMAT,
                identity: self.identity.clone(),
                body: blob(&body),
                ordinal: 1,
                closed: true,
            },
            body,
            revision: 1,
        }
    }
}
fn blob(body: &[u8]) -> codeswitch_storage::BlobRef {
    codeswitch_storage::BlobRef {
        hash: format!("{:x}", Sha256::digest(body)),
        size: body.len() as u64,
    }
}
fn working_copy(project: Uuid) -> Value {
    json!({"projectId":project,"workingCopyId":"original","rootGeneration":"original-generation"})
}
fn settlement(project: Uuid, run: Uuid) -> Value {
    json!({"scope":"processGroupOnly","launched":true,"submitted":true,"failureClass":null,"settled":true,"runId":run,"workingCopy":working_copy(project)})
}
fn proposal() -> Value {
    json!({"digest":"b".repeat(64),"phase":"recorded","children":[{"id":"child","command_id":Uuid::new_v4(),"run_id":Uuid::new_v4(),"task_id":Uuid::new_v4(),"depends_on":[],"conversation_id":Uuid::new_v4(),"error":null,"accepted":true}]})
}
fn handoff(project: Uuid, record: Uuid) -> Value {
    json!({"id":record,"projectId":project,"sourceId":Uuid::new_v4(),"sourceProvider":"codex","sourceUpdatedAt":1,"sourceDigest":"a".repeat(64),"targetProvider":"claude","binding":working_copy(project),"snapshot":{"hash":"c".repeat(64),"size":0},"repositoryId":"repository","stateToken":"state","content":"checkpoint","digest":"b".repeat(64),"omittedTurns":0,"verification":{"state":"required","reason":null,"commandId":null},"omissions":[],"blockedReasons":[],"denials":{"commands":true,"fileWrites":true},"sourceSettlement":null,"targetIdentity":null,"commands":{},"activatedConversation":null})
}
#[test]
fn absent_legacy_defaults_are_interpreted_without_rewriting_original_bytes() {
    let case = Case::new();
    let header = bytes(&case.header).unwrap();
    let decoded = header_body(&header, &case.facts).unwrap();
    assert_eq!(decoded.original_bytes(), header);
    let conversation = decoded.decoded().conversation_without_turns();
    assert!(conversation.turns.is_empty());
    assert_eq!(conversation.provider, ChatProvider::Codex);
    assert!(conversation.native_session.is_none());
    assert!(conversation.checkpoint.is_none());
    assert_eq!(conversation.settings, ModelSettings::default());
    let body = bytes(&case.turn).unwrap();
    let decoded = turn_body(&body, &case.identity, 1, true).unwrap();
    assert_eq!(decoded.original_bytes(), body);
    assert!(decoded.decoded().requests.is_empty());
    assert!(decoded.decoded().message_events.is_empty());
    assert!(!decoded.decoded().parallel_enabled);
    assert_eq!(
        decoded.decoded().requested_settings,
        ModelSettings::default()
    );
    assert_ne!(
        bytes(&serde_json::to_value(decoded.decoded()).unwrap()).unwrap(),
        body
    );
}
#[test]
fn header_rejects_embedded_turns_unknown_fields_wrong_scope_and_metadata() {
    let case = Case::new();
    for (key, value) in [
        ("turns", json!([])),
        ("futureGrant", json!(true)),
        ("id", json!(Uuid::new_v4())),
        ("projectId", json!(Uuid::new_v4())),
        ("title", json!("changed")),
        ("updatedAt", json!(18)),
        ("provider", json!("claude")),
    ] {
        let mut changed = case.header.clone();
        changed[key] = value;
        assert!(
            header_body(&bytes(&changed).unwrap(), &case.facts).is_err(),
            "{key}"
        );
    }
    let mut changed = case.header.clone();
    changed["workingCopy"] = working_copy(Uuid::new_v4());
    assert!(header_body(&bytes(&changed).unwrap(), &case.facts).is_err());
}
#[test]
fn first_last_closed_and_phase_bounds_are_checked_without_owner_inference() {
    let case = Case::new();
    let decoded = turn_body(&bytes(&case.turn).unwrap(), &case.identity, 1, true).unwrap();
    assert!(turn_in_header(&case.facts, &case.identity, 1, true, decoded.decoded()).is_ok());
    assert!(turn_in_header(&case.facts, &case.identity, 0, true, decoded.decoded()).is_err());
    assert!(turn_in_header(&case.facts, &case.identity, 2, true, decoded.decoded()).is_err());
    let mut facts = case.facts.clone();
    facts.first_turn.as_mut().unwrap().request_id = Uuid::new_v4();
    assert!(turn_in_header(&facts, &case.identity, 1, true, decoded.decoded()).is_err());
    let mut facts = case.facts.clone();
    facts.metadata.phase = Some(ArchivePhase::Running);
    assert!(turn_in_header(&facts, &case.identity, 1, true, decoded.decoded()).is_err());
    let mut facts = case.facts.clone();
    facts.closed_through_ordinal = 2;
    assert!(header_body(&bytes(&case.header).unwrap(), &facts).is_err());
    let mut facts = case.facts.clone();
    facts.first_turn = None;
    assert!(header_body(&bytes(&case.header).unwrap(), &facts).is_err());
}
#[test]
fn empty_header_is_only_content_and_active_item_still_requires_owner_evidence() {
    let mut case = Case::new();
    case.facts.first_turn = None;
    case.facts.last_turn_ordinal = 0;
    case.facts.closed_through_ordinal = 0;
    case.facts.metadata.phase = None;
    assert!(header_body(&bytes(&case.header).unwrap(), &case.facts).is_ok());
    let kind = ItemKind::ActiveTurn {
        project_id: case.identity.project_id,
        conversation_id: case.identity.conversation_id,
    };
    let locator = Locator::ActiveTurn {
        conversation_index: 0,
    };
    assert!(matches!(
        map_body(&kind, &locator, None).unwrap(),
        DecodedItem::OwnerEvidenceRequired(NativeEvidenceRequired::ActiveOwner { .. })
    ));
    assert!(map_body(&kind, &locator, Some(b"{}")).is_err());
}
#[test]
fn turn_rejects_cross_request_scope_closed_mismatch_and_noncanonical_body() {
    let case = Case::new();
    for (key, value) in [
        ("id", json!(Uuid::new_v4())),
        ("commandId", json!(Uuid::new_v4())),
        ("phase", json!("running")),
        ("futureField", json!(0)),
    ] {
        let mut turn = case.turn.clone();
        turn[key] = value;
        assert!(
            turn_body(&bytes(&turn).unwrap(), &case.identity, 1, true).is_err(),
            "{key}"
        );
    }
    let duplicate = br#"{"x":1,"x":1}"#;
    assert!(source_value(duplicate).is_err());
    let mut whitespace = bytes(&case.turn).unwrap();
    whitespace.push(b' ');
    assert!(turn_body(&whitespace, &case.identity, 1, true).is_err());
    let kind = ItemKind::Turn {
        identity: case.identity,
        ordinal: 2,
        closed: true,
    };
    assert!(map_body(
        &kind,
        &Locator::Turn {
            conversation_index: 0,
            turn_index: 0
        },
        Some(&bytes(&case.turn).unwrap())
    )
    .is_err());
}
#[test]
fn actual_pending_request_and_model_dtos_are_preserved_without_reopening_requests() {
    let mut case = Case::new();
    case.turn["requests"] = json!([{"id":"native-request","kind":"command","text":"Run command?","questions":[],"state":"expired","response":null,"commandId":Uuid::new_v4()}]);
    case.turn["requestedSettings"] = json!({"model":"historical-model","effort":"high"});
    case.turn["messageEvents"] = json!({"native-message":7});
    case.turn["events"] = json!([{"sequence":7,"kind":"message","text":"historical"}]);
    let body = bytes(&case.turn).unwrap();
    let decoded = turn_body(&body, &case.identity, 1, true).unwrap();
    assert_eq!(decoded.original_bytes(), body);
    assert_eq!(decoded.decoded().requests[0].state, RequestState::Expired);
    assert_eq!(decoded.decoded().message_events["native-message"], 7);
    assert_eq!(
        decoded.decoded().requested_settings.model.as_deref(),
        Some("historical-model")
    );
    case.turn["requests"][0]["unknown"] = json!(true);
    assert!(turn_body(&bytes(&case.turn).unwrap(), &case.identity, 1, true).is_err());
}
#[test]
fn archived_read_codec_checks_blob_reference_and_index_identity() {
    let case = Case::new();
    let header = case.header_view();
    let turn = case.turn_view();
    assert!(decode_turn(&turn, &header).is_ok());
    let mut changed = case.turn_view();
    changed.body.push(b' ');
    assert!(decode_turn(&changed, &header).is_err());
    let mut changed = case.turn_view();
    changed.record.identity.conversation_id = Uuid::new_v4();
    assert!(decode_turn(&changed, &header).is_err());
    let mut changed = case.header_view();
    changed.record.catalog.title = "changed".into();
    assert!(decode_conversation(&changed).is_err());
}
#[test]
fn handoff_uses_actual_legacy_defaults_and_rejects_nested_cross_project_binding() {
    let (project, record) = (Uuid::new_v4(), Uuid::new_v4());
    let value = handoff(project, record);
    let body = bytes(&value).unwrap();
    let mapped = domains::map(
        ArchiveDomainKind::Handoff,
        &record.to_string(),
        Some(project),
        Some(record),
        None,
        &body,
    )
    .unwrap();
    let DecodedItem::Domain { body: observed, .. } = mapped else {
        panic!("handoff")
    };
    assert_eq!(observed.original_bytes(), body);
    let HistoricalDomain::Handoff(dto) = observed.decoded() else {
        panic!("DTO")
    };
    assert_eq!(
        serde_json::to_value(dto).unwrap()["verificationOwnerSettled"],
        false
    );
    assert!(value.get("verificationOwnerSettled").is_none());
    let mut changed = value;
    changed["binding"] = working_copy(Uuid::new_v4());
    assert!(domains::map(
        ArchiveDomainKind::Handoff,
        &record.to_string(),
        Some(project),
        Some(record),
        None,
        &bytes(&changed).unwrap()
    )
    .is_err());
}
#[test]
fn settlement_is_typed_history_and_exact_parent_project_are_required() {
    let (project, run) = (Uuid::new_v4(), Uuid::new_v4());
    let body = bytes(&settlement(project, run)).unwrap();
    let mapped = domains::map(
        ArchiveDomainKind::SourceSettlement,
        &run.to_string(),
        Some(project),
        Some(run),
        Some(run),
        &body,
    )
    .unwrap();
    assert!(matches!(
        mapped,
        DecodedItem::Domain {
            body: HistoricalBody {
                decoded: HistoricalDomain::SourceSettlement(_),
                ..
            },
            ..
        }
    ));
    assert!(domains::map(
        ArchiveDomainKind::SourceSettlement,
        &run.to_string(),
        Some(Uuid::new_v4()),
        Some(run),
        Some(run),
        &body
    )
    .is_err());
    assert!(domains::map(
        ArchiveDomainKind::SourceSettlement,
        &run.to_string(),
        Some(project),
        Some(run),
        Some(Uuid::new_v4()),
        &body
    )
    .is_err());
}
#[test]
fn finite_policy_and_exact_receipt_revision_are_required_without_enabling_failover() {
    let project = Uuid::new_v4();
    let command = Uuid::new_v4().to_string();
    let policy = json!({"enabled":false,"revision":1,"maxAutomaticAttempts":1});
    let mut value = json!({"policy":policy,"receipts":{command.clone():{"enabled":false,"expectedRevision":0,"result":policy}}});
    let map = |value: &Value| {
        domains::map(
            ArchiveDomainKind::FailoverPolicy,
            &project.to_string(),
            Some(project),
            Some(project),
            None,
            &bytes(value).unwrap(),
        )
    };
    assert!(map(&value).is_ok());
    value["receipts"][&command]["expectedRevision"] = json!(1);
    assert!(map(&value).is_err());
    value["receipts"][&command]["expectedRevision"] = json!(0);
    value["policy"]["maxAutomaticAttempts"] = json!(255);
    assert!(map(&value).is_err());
}
#[test]
fn proposal_full_opaque_key_is_preserved_and_native_parent_evidence_remains_required() {
    let (project, parent) = (Uuid::new_v4(), Uuid::new_v4());
    let key = format!("{parent}:opaque:native:request");
    let record = legacy_proposal_domain_id(project, &key).unwrap();
    let body = bytes(&proposal()).unwrap();
    let mapped = domains::map(
        ArchiveDomainKind::ParallelProposal,
        &key,
        Some(project),
        Some(record),
        Some(parent),
        &body,
    )
    .unwrap();
    let DecodedItem::Domain {
        body: observed,
        evidence:
            Some(NativeEvidenceRequired::ProposalParentRun {
                project_id,
                parent_run_id,
            }),
        ..
    } = mapped
    else {
        panic!("native parent evidence required")
    };
    assert_eq!((project_id, parent_run_id), (project, parent));
    assert_eq!(observed.original_bytes(), body);
    let truncated = format!("{parent}:opaque");
    assert!(domains::map(
        ArchiveDomainKind::ParallelProposal,
        &truncated,
        Some(project),
        Some(record),
        Some(parent),
        &body
    )
    .is_err());
    assert!(domains::map(
        ArchiveDomainKind::ParallelProposal,
        &key,
        None,
        None,
        Some(parent),
        &body
    )
    .is_err());
    assert!(domains::map(
        ArchiveDomainKind::ParallelProposal,
        &key,
        Some(project),
        Some(record),
        Some(Uuid::new_v4()),
        &body
    )
    .is_err());
}
#[test]
fn proposal_legacy_snake_case_does_not_silently_drop_unknown_or_cyclic_children() {
    let (project, parent) = (Uuid::new_v4(), Uuid::new_v4());
    let key = format!("{parent}:request");
    let record = legacy_proposal_domain_id(project, &key).unwrap();
    let map = |value: &Value| {
        domains::map(
            ArchiveDomainKind::ParallelProposal,
            &key,
            Some(project),
            Some(record),
            Some(parent),
            &bytes(value).unwrap(),
        )
    };
    let mut value = proposal();
    value["children"][0]["futureField"] = json!(true);
    assert!(map(&value).is_err());
    let mut value = proposal();
    value["children"][0]["depends_on"] = json!([value["children"][0]["run_id"]]);
    assert!(map(&value).is_err());
}

struct StoreFixture {
    _dir: tempfile::TempDir,
    store: Store,
    case: Case,
}
impl StoreFixture {
    fn new(revisions: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("codec.db"), &[217; 32]).unwrap();
        let case = Case::new();
        for revision in 1..=revisions {
            store
                .commit(
                    SourceNamespace::Journal.key(),
                    revision - 1,
                    &format!("codec-source-{revision}"),
                    &case.source(),
                    &[],
                )
                .unwrap();
        }
        {
            let gate = store.dispatch_guard().unwrap();
            store
                .begin_archive_migration(&gate, &"a".repeat(64), 0)
                .unwrap();
            while !store
                .archive_identity_migration_progress(&gate)
                .unwrap()
                .identity_scan_complete
            {
                store.step_archive_migration_identities(&gate).unwrap();
            }
        }
        Self {
            _dir: dir,
            store,
            case,
        }
    }
}
#[test]
fn sealed_items_revalidate_and_only_same_source_header_turn_can_pair() {
    let fixture = StoreFixture::new(2);
    let gate = fixture.store.dispatch_guard().unwrap();
    let header = fixture
        .store
        .open_archive_migration_item(&gate, 1, 0)
        .unwrap();
    let turn = fixture
        .store
        .open_archive_migration_item(&gate, 1, 1)
        .unwrap();
    let later = fixture
        .store
        .open_archive_migration_item(&gate, 2, 1)
        .unwrap();
    let header = map_observed_item(&fixture.store, &gate, &header).unwrap();
    let turn = map_observed_item(&fixture.store, &gate, &turn).unwrap();
    let later = map_observed_item(&fixture.store, &gate, &later).unwrap();
    validate_header_turn(&header, &turn).unwrap();
    assert!(validate_header_turn(&header, &later).is_err());
    assert_eq!(
        turn.source().canonical_body().unwrap(),
        bytes(&fixture.case.turn).unwrap()
    );
    let other = StoreFixture::new(1);
    let other_gate = other.store.dispatch_guard().unwrap();
    assert!(map_observed_item(&other.store, &other_gate, turn.source()).is_err());
}
#[test]
fn retained_item_cannot_be_mapped_after_original_frozen_source_changes() {
    let fixture = StoreFixture::new(1);
    let item = {
        let gate = fixture.store.dispatch_guard().unwrap();
        fixture
            .store
            .open_archive_migration_item(&gate, 1, 0)
            .unwrap()
    };
    assert!(matches!(
        fixture.store.commit(
            SourceNamespace::Journal.key(),
            1,
            "codec-changed",
            &fixture.case.source(),
            &[],
        ),
        Err(codeswitch_storage::Error::LegacyArchiveSourceFrozen)
    ));
    // The production writer now prevents this change. Corrupt only this
    // isolated test database to retain the independent exact-source check.
    let tamper = rusqlite::Connection::open(fixture._dir.path().join("codec.db")).unwrap();
    tamper
        .pragma_update(None, "key", format!("x'{}'", "d9".repeat(32)))
        .unwrap();
    assert_eq!(
        tamper
            .execute(
                "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
                rusqlite::params![
                    serde_json::to_string(&json!({"conversations":[]})).unwrap(),
                    SourceNamespace::Journal.key()
                ],
            )
            .unwrap(),
        1
    );
    let gate = fixture.store.dispatch_guard().unwrap();
    assert!(map_observed_item(&fixture.store, &gate, &item).is_err());
}

#[test]
fn latest_turn_requires_exact_snapshot_correlation_and_never_infers_empty_from_missing() {
    let case = Case::new();
    let header = case.header_view();
    let mut latest = ArchiveLatestTurnView {
        turn: Some(case.turn_view()),
        epoch: header.epoch,
        lifecycle_revision: header.lifecycle_revision,
        conversation_revision: header.revision,
    };
    assert!(decode_latest_turn(&latest, &header).unwrap().is_some());
    latest.epoch = Uuid::new_v4();
    assert!(decode_latest_turn(&latest, &header).is_err());
    latest.epoch = header.epoch;
    latest.lifecycle_revision += 1;
    assert!(decode_latest_turn(&latest, &header).is_err());
    latest.lifecycle_revision = header.lifecycle_revision;
    latest.conversation_revision += 1;
    assert!(decode_latest_turn(&latest, &header).is_err());
    latest.conversation_revision = header.revision;
    latest.turn = None;
    assert!(decode_latest_turn(&latest, &header).is_err());
}
#[test]
fn checkpoint_and_skill_dtos_keep_defaults_and_exact_scope_without_new_permissions() {
    let mut case = Case::new();
    case.header["provider"] = json!("claude");
    case.facts.metadata.provider = ArchiveProvider::Claude;
    case.header["checkpoint"] = json!({"commandId":Uuid::new_v4(),"sourceConversationId":Uuid::new_v4(),"sourceProvider":"codex","sourceUpdatedAt":5,"targetProvider":"claude","content":"Historical context","digest":"e".repeat(64),"omittedTurns":0});
    let original = bytes(&case.header).unwrap();
    let decoded = header_body(&original, &case.facts).unwrap();
    let checkpoint = decoded
        .decoded()
        .conversation_without_turns()
        .checkpoint
        .as_ref()
        .unwrap();
    assert_eq!(checkpoint.schema_version, 0);
    assert!(checkpoint.verified_account.is_none());
    assert!(checkpoint.handoff_id.is_none());
    assert_eq!(decoded.original_bytes(), original);
    let reference = json!({"namespace":"native","name":"historical","version":"1.0.0","bundleHash":"d".repeat(64)});
    case.turn["selectedSkill"] = reference.clone();
    case.turn["skillDelivery"] = json!({"reference":reference,"scopeCommandId":case.identity.request_id,"registryRevision":1,"dependencyVersions":[],"instructionSha256":"c".repeat(64),"state":"pending"});
    let original = bytes(&case.turn).unwrap();
    let decoded = turn_body(&original, &case.identity, 1, true).unwrap();
    assert_eq!(decoded.original_bytes(), original);
    assert_eq!(
        decoded.decoded().skill_delivery.as_ref().unwrap().state,
        "pending"
    );
    case.turn["skillDelivery"]["scopeCommandId"] = json!(Uuid::new_v4());
    assert!(turn_body(&bytes(&case.turn).unwrap(), &case.identity, 1, true).is_err());
}
