//! Metadata-only fixtures. No image, mount, copy, backup, launch or publication
//! worker runs. Serializable fixture facts never become native capabilities.
use super::*;
use codeswitch_storage::{NewEvent, ProjectionUpdate};
const DB_KEY: [u8; 32] = [94; 32];
struct Fixture {
    directory: tempfile::TempDir,
    store: Store,
    core: CoreSession,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("workspace.db"), &DB_KEY).unwrap();
        let core = ExecutionAuthority::new(&store)
            .begin_core("workspace-fixture-core", 0)
            .unwrap()
            .session;
        Self {
            directory,
            store,
            core,
        }
    }
    fn observe(&self) -> Result<WorkspaceReservationCensus> {
        let guard = self.store.dispatch_guard().map_err(persistence)?;
        let continuity = self
            .store
            .observe_execution_continuity(&guard)
            .map_err(persistence)?;
        let heads = self
            .store
            .observe_workspace_heads(&guard)
            .map_err(persistence)?;
        let result = authenticate(&continuity, &heads, &self.core)?;
        self.store
            .validate_execution_continuity(&guard, &continuity)
            .map_err(persistence)?;
        self.store
            .validate_workspace_heads(&guard, &heads)
            .map_err(persistence)?;
        Ok(result)
    }
    fn corrupt(&self, sql: &str) {
        let connection =
            rusqlite::Connection::open(self.directory.path().join("workspace.db")).unwrap();
        connection
            .pragma_update(None, "key", format!("x'{}'", "5e".repeat(32)))
            .unwrap();
        connection
            .pragma_update(None, "foreign_keys", "OFF")
            .unwrap();
        connection.execute_batch(sql).unwrap();
    }
    fn blocked(&self) {
        if let Ok(census) = self.observe() {
            assert_ne!(
                census.continuity(),
                SharedExecutionContinuityState::Complete
            );
        }
    }
    fn capture_intent(&self) -> (Uuid, Value) {
        let project = Uuid::new_v4();
        let command = "capture-metadata-only";
        let request = crate::capture_archive::CaptureRequest {
            command_id: command.into(),
            expected_project_id: project,
            expected_selection_revision: 0,
            selected_paths: vec!["src.txt".into()],
            limits: codeswitch_workspace::SnapshotLimits {
                max_file_bytes: 1024,
                max_total_bytes: 4096,
                max_files: 4,
            },
        };
        let id = derived_id(&format!("CodeSwitchOS/capture/v1/{project}/{command}"));
        let value = json!({"revision":1,"captureId":id,"request":request,"requestDigest":hash(&request).unwrap(),"project":{"id":project,"name":"Metadata only","rootPath":"/not-opened","createdAt":"2026-10-08T00:00:00Z"},"projectGuard":{"key":crate::service::PROJECTION_KEY,"expected_revision":1},"phase":{"state":"preparing"}});
        self.store
            .commit_with_updates(
                &format!("workspace.capture-intent.v1.{id}"),
                0,
                &format!("capture-journal:{id}:intent"),
                &value,
                &[],
                &[ProjectionUpdate {
                    key: "workspace.capture-pending.v1".into(),
                    expected_revision: 0,
                    value: json!({"revision":1,"captures":[id]}),
                }],
                &[],
            )
            .unwrap();
        (id, value)
    }
    fn volume(&self) -> (String, Value) {
        let volume = Uuid::new_v4();
        let key = format!("workspace.storage.volume.v1:{volume}");
        let value = json!({"snapshot":{"revision":1,"volumeId":volume,"appOwnedRoot":"/not-opened","sizeMib":64,"phase":"enrollmentIntent","keyEnrolled":false,"creationMayHaveStarted":false,"volumeState":null,"volumeUuid":null,"blockage":null,"executionEligible":false},"bindingFingerprint":null,"createIntentRecorded":false,"activeCommand":{"id":"metadata-enroll","digest":"a".repeat(64)},"lastCommandDigest":"a".repeat(64)});
        self.store.commit(&key,0,&format!("_workspace-storage:{}:admission",text_hash("metadata-enroll")),&value,&[NewEvent::new("application:workspace-storage","workspace.storage.enrollmentIntent",json!({"volumeId":volume,"revision":1,"phase":"enrollmentIntent","blockage":null,"executionEligible":false}))]).unwrap();
        (key, value)
    }
}
#[test]
fn empty_fresh_source_is_accounted_but_does_not_issue_quiescence() {
    let f = Fixture::new();
    let census = f.observe().unwrap();
    assert_eq!(
        census.continuity(),
        SharedExecutionContinuityState::Complete
    );
    assert!(census.reservations().is_empty());
    assert!(census.original_write_coverage_complete());
}
#[test]
fn actual_observation_only_lifecycle_intent_retains_original_anchor_and_guard() {
    let f = Fixture::new();
    let service = crate::workspace_lifecycle::WorkspaceLifecycleService::new(&f.store);
    let permit = service
        .begin(
            &f.core,
            &crate::workspace_lifecycle::LifecycleRequest {
                command_id: "metadata-lifecycle-observation".into(),
                expected_revision: 0,
                target: crate::workspace_lifecycle::LifecycleTarget::Volume {
                    volume_id: Uuid::new_v4(),
                },
                kind: crate::workspace_lifecycle::LifecycleKind::RecoverStorage,
                operation_digest: "a".repeat(64),
            },
        )
        .unwrap();
    // No permit callback/child is invoked. Dropping this original metadata
    // owner still does not establish physical settlement or release.
    let first = f.observe().unwrap();
    assert_eq!(first.reservations().len(), 1);
    assert_eq!(
        first.reservations()[0].state,
        WorkspaceReservationState::RecoveryRequired
    );
    drop(permit);
    assert_eq!(f.observe().unwrap(), first);
}
#[test]
fn other_primary_missing_companion_remains_visible_in_original_write_footprint() {
    let f = Fixture::new();
    f.store
        .commit_with_updates(
            "fixture.other.primary",
            0,
            "original-other-primary",
            &json!({"revision":1}),
            &[],
            &[ProjectionUpdate {
                key: "workspace.future-hidden-companion".into(),
                expected_revision: 0,
                value: json!({"retainedPhysicalEffect":true}),
            }],
            &[],
        )
        .unwrap();
    assert!(
        f.observe().is_err(),
        "a visible unknown companion is never skipped"
    );
    f.corrupt("DELETE FROM projections WHERE projection_key='workspace.future-hidden-companion'; DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='workspace.future-hidden-companion';");
    // The mandatory private footprint now reveals this old companion even
    // after all mutable fixed-head locators have disappeared.
    f.blocked();
}
#[test]
fn capture_stage_and_publication_replay_exact_three_companions_without_blob_io() {
    let f = Fixture::new();
    let (id, mut journal) = f.capture_intent();
    let request: crate::capture_archive::CaptureRequest = canonical(&journal["request"]).unwrap();
    let capture = crate::capture_archive::CaptureRecord {
        revision: 1,
        capture_id: id,
        project_id: request.expected_project_id,
        source_root: "/not-opened".into(),
        source_head: None,
        selected_paths: vec!["src.txt".into()],
        snapshot_id: "a".repeat(64),
        capture_digest: "b".repeat(64),
        archive_digest: "c".repeat(64),
        encoded_bytes: 128,
        raw_bytes: 5,
        file_count: 1,
        limits: request.limits,
        chunks: vec![codeswitch_storage::BlobRef {
            hash: "d".repeat(64),
            size: 128,
        }],
        format_version: codeswitch_workspace::SNAPSHOT_ARCHIVE_VERSION,
    };
    let selection = crate::capture_archive::BaselineSelection {
        revision: 1,
        project_id: capture.project_id,
        capture_id: id,
        snapshot_id: capture.snapshot_id.clone(),
        capture_digest: capture.capture_digest.clone(),
    };
    let publication =
        json!({"capture":capture,"selection":selection,"requestDigest":journal["requestDigest"]});
    journal["revision"] = json!(2);
    journal["phase"] = json!({"state":"publishing","publication":publication});
    let key = format!("workspace.capture-intent.v1.{id}");
    f.store
        .commit(
            &key,
            1,
            &format!("capture-journal:{id}:stage"),
            &journal,
            &[],
        )
        .unwrap();
    assert_eq!(f.observe().unwrap().reservations().len(), 1);
    journal["revision"] = json!(3);
    journal["phase"] = json!({"state":"committed"});
    f.store.commit_with_updates(&format!("workspace.capture.v1.{id}"),0,&request.command_id,&publication,&[NewEvent::new(capture.project_id.to_string(),"baselineCaptured",json!({"captureId":id,"snapshotId":capture.snapshot_id,"captureDigest":capture.capture_digest,"selectionRevision":1,"fileCount":1,"rawBytes":5}))],&[
        ProjectionUpdate{key,expected_revision:2,value:journal},
        ProjectionUpdate{key:"workspace.capture-pending.v1".into(),expected_revision:1,value:json!({"revision":2,"captures":[]})},
        ProjectionUpdate{key:format!("workspace.baseline-selection.v1.{}",capture.project_id),expected_revision:0,value:encoded(&selection).unwrap()},
    ],&[]).unwrap();
    let census = f.observe().unwrap();
    assert_eq!(census.reservations().len(), 2);
    assert!(census
        .reservations()
        .iter()
        .all(|r| r.state == WorkspaceReservationState::RecoveryRequired));
    f.corrupt(&format!(
        "DELETE FROM projections WHERE projection_key='workspace.baseline-selection.v1.{}';",
        capture.project_id
    ));
    f.blocked();
}
#[test]
fn original_volume_and_terminal_display_are_both_recovery_obligations() {
    let f = Fixture::new();
    let (key, mut v) = f.volume();
    let first = f.observe().unwrap();
    assert_eq!(first.reservations().len(), 1);
    assert_eq!(
        first.reservations()[0].state,
        WorkspaceReservationState::RecoveryRequired
    );
    v["snapshot"]["revision"] = json!(2);
    v["snapshot"]["phase"] = json!("ready");
    v["activeCommand"] = Value::Null;
    // A forged display still cannot release anything, even if the generic
    // authenticated metadata envelope itself is internally consistent.
    f.store.commit(&key,1,"metadata-enroll",&v,&[NewEvent::new("application:workspace-storage","workspace.storage.commandCompleted",json!({"volumeId":v["snapshot"]["volumeId"],"revision":2,"phase":"ready","blockage":null,"executionEligible":false}))]).unwrap();
    let census = f.observe().unwrap();
    assert_eq!(
        census.reservations()[0].state,
        WorkspaceReservationState::RecoveryRequired
    );
    assert_eq!(census.reservations()[0].latest_revision, 2);
}
#[test]
fn publication_intent_and_interrupted_pending_removal_remain_accounted() {
    let f = Fixture::new();
    let (id, mut v) = f.capture_intent();
    assert_eq!(f.observe().unwrap().reservations().len(), 1);
    v["revision"] = json!(2);
    v["phase"] = json!({"state":"interrupted","publication":null});
    f.store
        .commit_with_updates(
            &format!("workspace.capture-intent.v1.{id}"),
            1,
            &format!("capture-journal:{id}:interrupt"),
            &v,
            &[],
            &[ProjectionUpdate {
                key: "workspace.capture-pending.v1".into(),
                expected_revision: 1,
                value: json!({"revision":2,"captures":[]}),
            }],
            &[],
        )
        .unwrap();
    let census = f.observe().unwrap();
    assert_eq!(
        census.reservations()[0].state,
        WorkspaceReservationState::RecoveryRequired
    );
    assert_eq!(census.reservations()[0].latest_revision, 2);
}
#[test]
fn missing_publication_companion_never_becomes_empty() {
    let f = Fixture::new();
    f.capture_intent();
    f.corrupt("DELETE FROM projections WHERE projection_key='workspace.capture-pending.v1'; DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='workspace.capture-pending.v1';");
    f.blocked();
}
#[test]
fn unexpected_inventory_only_head_cannot_balance_missing_expected_head() {
    let f = Fixture::new();
    let (key, _) = f.volume();
    // Keep a structurally real inventory record but place its locator under a
    // different fixed-family key. None==None must never count as a match.
    f.corrupt(&format!("DELETE FROM projections WHERE projection_key='{key}'; DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='{key}'; INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json) VALUES('projection','workspace.future.orphan','_workspace-storage:{}:admission','{}','{{\"application\":true,\"projects\":[]}}');",text_hash("metadata-enroll"),"a".repeat(64)));
    f.blocked();
}
#[test]
fn unknown_primary_and_fixed_event_under_foreign_primary_are_refused() {
    let f = Fixture::new();
    f.store
        .commit(
            "workspace.future.resource",
            0,
            "unknown-native-family",
            &json!({"revision":1}),
            &[],
        )
        .unwrap();
    f.blocked();
    let f = Fixture::new();
    f.store
        .commit(
            "fixture.foreign",
            0,
            "foreign-event",
            &json!({"revision":1}),
            &[NewEvent::new(
                "application:workspace",
                "lifecycleObserved",
                json!({"phase":"settled"}),
            )],
        )
        .unwrap();
    f.blocked();
}
#[test]
fn removed_original_or_current_head_and_reopen_never_adopt_absence() {
    for original in [false, true] {
        let f = Fixture::new();
        let (key, _) = f.volume();
        if original {
            f.corrupt(&format!(
                "DELETE FROM commands WHERE projection_key='{key}';"
            ));
        } else {
            f.corrupt(&format!(
                "DELETE FROM projections WHERE projection_key='{key}';"
            ));
        }
        let directory = f.directory;
        drop(f.store);
        let store = Store::open(directory.path().join("workspace.db"), &DB_KEY).unwrap();
        let authority = ExecutionAuthority::new(&store);
        let revision = authority.snapshot().unwrap().revision;
        let core = authority
            .begin_core("reopened-source-census", revision)
            .unwrap()
            .session;
        Fixture {
            directory,
            store,
            core,
        }
        .blocked();
    }
}
#[test]
fn later_core_revokes_original_read_scope_without_ending_resources() {
    let f = Fixture::new();
    f.volume();
    let authority = ExecutionAuthority::new(&f.store);
    authority
        .begin_core("new-source-core", authority.snapshot().unwrap().revision)
        .unwrap();
    assert!(f.observe().is_err());
}
#[test]
fn skipped_capture_stage_and_unsupported_event_schema_are_refused() {
    let f = Fixture::new();
    let (id, mut v) = f.capture_intent();
    v["revision"] = json!(2);
    v["phase"] = json!({"state":"committed"});
    f.store
        .commit(
            &format!("workspace.capture-intent.v1.{id}"),
            1,
            &format!("capture-journal:{id}:stage"),
            &v,
            &[],
        )
        .unwrap();
    f.blocked();
    let f = Fixture::new();
    f.volume();
    f.corrupt(
        "PRAGMA ignore_check_constraints=ON;
         UPDATE events SET schema_version=2 WHERE kind='workspace.storage.enrollmentIntent';
         PRAGMA ignore_check_constraints=OFF;",
    );
    f.blocked();
}
