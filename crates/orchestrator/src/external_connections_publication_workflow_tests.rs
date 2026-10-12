use super::*;
/// Journal-only data fixture: real saved preview/SQL receipts, with explicit
/// inert approval/check metadata. It never constructs NativePublicationWorkflow,
/// QualifiedPublicationRuntime, a native response, credential, or dispatch.
struct Fixture {
    directory: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    preview: PublicationPreview,
    bundle: NativePublicationGitData,
    binding: Binding,
}
impl Fixture {
    fn new() -> Self {
        let (directory, service, core, preview, bundle) = publication::test_workflow_fixture();
        let rest = preview.rest_plan.as_ref().unwrap();
        let binding = Binding {
            project: preview.project,
            workflow: preview.original,
            approval: Uuid::new_v4(),
            approval_generation: 1,
            preview_digest: preview.content_digest.clone(),
            rest_digest: rest.digest.clone(),
            git_data_digest: rest.git_data_digest.clone(),
            request_count: rest.object_requests + 2,
            source: PublicationSourceBinding {
                setup: Uuid::new_v4(),
                consent: Uuid::new_v4(),
                generation: 1,
                digest: "a".repeat(64),
                connection: Uuid::new_v4(),
                account: Uuid::new_v4(),
                authorization_generation: 1,
                credential_generation: 1,
                configuration_digest: rest.configuration_digest.clone(),
                lifecycle_generation: active_project_fence(&service.store, preview.project)
                    .unwrap()
                    .generation,
                working_copy: preview.working_copy.clone(),
            },
            check: NativeCheckEvidenceRef {
                format: 1,
                project_id: preview.project,
                batch_id: Uuid::new_v4(),
                command_id: "inert-journal-fixture".into(),
                event_id: Uuid::new_v4(),
                event_sequence: 1,
                revision: 1,
                source_digest: "b".repeat(64),
            },
            check_record_digest: "c".repeat(64),
            check_evidence_digest: "d".repeat(64),
        };
        Self {
            directory,
            service,
            core,
            preview,
            bundle,
            binding,
        }
    }
    fn guards(&self, gate: &DispatchGuard<'_>) -> Vec<ProjectionGuard> {
        let mut guards = vec![
            journal::current_core(&self.service, gate, &self.core).unwrap(),
            active_project_fence(&self.service.store, self.binding.project)
                .unwrap()
                .projection_guard,
        ];
        guards.sort_by(|a, b| a.key.cmp(&b.key));
        guards
    }
    fn approval(&self, gate: &DispatchGuard<'_>) -> Record {
        Record {
            format: 1,
            revision: 2,
            previous_digest: self.preview.content_digest.clone(),
            binding: self.binding.clone(),
            guards: self.guards(gate),
            phase: PublicationWorkflowPhase::Approved,
            request: None,
            observation: None,
            stopped: false,
        }
    }
    fn intent(&self, prior: &Record, index: usize, gate: &DispatchGuard<'_>) -> Record {
        let request = publication_rest::frozen_request(&self.bundle, &self.preview, index).unwrap();
        Record {
            format: 1,
            revision: prior.revision + 1,
            previous_digest: digest(prior).unwrap(),
            binding: self.binding.clone(),
            guards: self.guards(gate),
            phase: PublicationWorkflowPhase::Intent,
            request: Some(PublicationRequestIdentity {
                index,
                kind: request.kind(),
                digest: request.digest().into(),
                expected_oid: request.expected_oid().into(),
            }),
            observation: None,
            stopped: false,
        }
    }
    fn sql(&self) -> rusqlite::Connection {
        let sql = rusqlite::Connection::open(self.directory.path().join("state.db")).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "5b".repeat(32)))
            .unwrap();
        sql
    }
    fn count(&self) -> u64 {
        self.sql()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}
#[test]
fn exact_intent_survives_restart_but_never_reconstructs_another_dispatch() {
    let f = Fixture::new();
    let mut owner = OriginalJournal::default();
    let gate = f.service.store.dispatch_guard().unwrap();
    owner.write(&f.service, &gate, f.approval(&gate)).unwrap();
    let intent = f.intent(owner.last.as_ref().unwrap(), 0, &gate);
    owner.write(&f.service, &gate, intent.clone()).unwrap();
    assert!(owner.next_index().is_err());
    assert_eq!(
        read(&f.service, &gate, f.binding.project, f.binding.workflow, 3).unwrap(),
        intent
    );
    drop(gate);
    let restarted = f.service.begin_execution_lifecycle().unwrap();
    let before = f.count();
    let value = f
        .service
        .publish_github_publication_record(
            &restarted,
            f.binding.project,
            f.binding.workflow,
            3,
            |value| value,
        )
        .unwrap();
    assert_eq!(value.phase, PublicationWorkflowPhase::Intent);
    assert_eq!(
        value.request.unwrap().digest,
        intent.request.unwrap().digest
    );
    assert!(f
        .service
        .publish_github_publication_record(
            &restarted,
            Uuid::new_v4(),
            f.binding.workflow,
            3,
            |value| value
        )
        .is_err());
    assert!(f
        .service
        .publish_github_publication_record(
            &restarted,
            f.binding.project,
            f.binding.workflow,
            4,
            |value| value
        )
        .is_err());
    assert_eq!(f.count(), before);
}
#[test]
fn lost_intent_ack_and_duplicate_original_stay_spent_after_exact_inspection() {
    let f = Fixture::new();
    let mut owner = OriginalJournal::default();
    let gate = f.service.store.dispatch_guard().unwrap();
    owner.write(&f.service, &gate, f.approval(&gate)).unwrap();
    let intent = f.intent(owner.last.as_ref().unwrap(), 0, &gate);
    // Capture the actual pre-ACK native state; the exact original transaction is
    // committed by the first owner while its caller's retained reply is lost.
    let interrupted = OriginalJournal {
        last: owner.last.clone(),
        pending: Some(intent.clone()),
    };
    owner.write(&f.service, &gate, intent.clone()).unwrap();
    let before = f.count();
    assert!(interrupted.next_index().is_err());
    assert!(interrupted.observe_last(&f.service, &gate).is_err());
    assert_eq!(
        read(&f.service, &gate, f.binding.project, f.binding.workflow, 3).unwrap(),
        intent
    );
    assert!(interrupted.next_index().is_err());
    let mut duplicate = OriginalJournal {
        last: Some(f.approval(&gate)),
        pending: None,
    };
    assert!(duplicate.write(&f.service, &gate, intent).is_err());
    assert!(duplicate.pending.is_some());
    assert!(duplicate.next_index().is_err());
    assert_eq!(f.count(), before);
}
#[test]
fn empty_reconciliation_never_advances_and_stop_is_monotonic() {
    for stop in [false, true] {
        let f = Fixture::new();
        let mut owner = OriginalJournal::default();
        let gate = f.service.store.dispatch_guard().unwrap();
        owner.write(&f.service, &gate, f.approval(&gate)).unwrap();
        owner
            .write(
                &f.service,
                &gate,
                f.intent(owner.last.as_ref().unwrap(), 0, &gate),
            )
            .unwrap();
        owner
            .observation(
                &f.service,
                &gate,
                f.guards(&gate),
                PublicationRemoteObservation::Unresolved,
                stop,
            )
            .unwrap();
        assert!(owner.next_index().is_err());
        // Another read-only unresolved observation remains an observation of
        // that exact request, not a second request with a new identity.
        owner
            .observation(
                &f.service,
                &gate,
                f.guards(&gate),
                PublicationRemoteObservation::Unresolved,
                stop,
            )
            .unwrap();
        assert!(owner.next_index().is_err());
        let oid = owner
            .last
            .as_ref()
            .unwrap()
            .request
            .as_ref()
            .unwrap()
            .expected_oid
            .clone();
        owner
            .observation(
                &f.service,
                &gate,
                f.guards(&gate),
                PublicationRemoteObservation::Object { oid },
                stop,
            )
            .unwrap();
        if stop {
            assert!(owner.next_index().is_err());
        } else {
            assert_eq!(owner.next_index().unwrap(), 1);
        }
        let saved = owner.last.as_ref().unwrap();
        assert_eq!(
            read(
                &f.service,
                &gate,
                f.binding.project,
                f.binding.workflow,
                saved.revision
            )
            .unwrap(),
            *saved
        );
    }
}
#[test]
fn conflict_wrong_observation_and_changed_approval_never_advance_original() {
    let f = Fixture::new();
    let mut owner = OriginalJournal::default();
    let gate = f.service.store.dispatch_guard().unwrap();
    owner.write(&f.service, &gate, f.approval(&gate)).unwrap();
    owner
        .write(
            &f.service,
            &gate,
            f.intent(owner.last.as_ref().unwrap(), 0, &gate),
        )
        .unwrap();
    let before = f.count();
    assert!(owner
        .observation(
            &f.service,
            &gate,
            f.guards(&gate),
            PublicationRemoteObservation::Branch {
                oid: "a".repeat(40)
            },
            false
        )
        .is_err());
    assert_eq!(f.count(), before);
    owner
        .observation(
            &f.service,
            &gate,
            f.guards(&gate),
            PublicationRemoteObservation::Conflict,
            false,
        )
        .unwrap();
    assert!(owner.next_index().is_err());
    let mut replacement = f.intent(owner.last.as_ref().unwrap(), 1, &gate);
    replacement.binding.approval = Uuid::new_v4();
    assert!(owner.write(&f.service, &gate, replacement).is_err());
}
#[test]
fn missing_private_approval_or_intent_refuses_original_read_without_new_writes() {
    use sha2::{Digest, Sha256};
    for revision in [2, 3] {
        let f = Fixture::new();
        let mut owner = OriginalJournal::default();
        let gate = f.service.store.dispatch_guard().unwrap();
        owner.write(&f.service, &gate, f.approval(&gate)).unwrap();
        owner
            .write(
                &f.service,
                &gate,
                f.intent(owner.last.as_ref().unwrap(), 0, &gate),
            )
            .unwrap();
        let private = format!(
            "execution-continuity:footprint:v1:{:x}",
            Sha256::digest(publication::command(f.binding.workflow, revision).as_bytes())
        );
        // Deliberate disposable-store corruption: leave every surviving
        // original/inventory witness in place so the exact reader must refuse.
        let corruption = f.sql();
        corruption.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        assert_eq!(
            corruption
                .execute("DELETE FROM commands WHERE command_id=?1", [private])
                .unwrap(),
            1
        );
        let before = f.count();
        assert!(read(&f.service, &gate, f.binding.project, f.binding.workflow, 3).is_err());
        assert!(owner.observe_last(&f.service, &gate).is_err());
        assert_eq!(f.count(), before);
    }
}
#[test]
fn competing_content_approvals_cannot_replace_the_first_original() {
    let f = Fixture::new();
    let mut first = OriginalJournal::default();
    let mut second = OriginalJournal::default();
    let gate = f.service.store.dispatch_guard().unwrap();
    let approved = f.approval(&gate);
    first.write(&f.service, &gate, approved.clone()).unwrap();
    let mut changed = approved.clone();
    changed.binding.approval = Uuid::new_v4();
    let before = f.count();
    assert!(second.write(&f.service, &gate, changed).is_err());
    assert!(second.next_index().is_err());
    assert_eq!(
        read(&f.service, &gate, f.binding.project, f.binding.workflow, 2).unwrap(),
        approved
    );
    assert_eq!(f.count(), before);
}

#[test]
fn retained_history_route_reads_only_the_exact_original_publication_revision() {
    let f = Fixture::new();
    let gate = f.service.store.dispatch_guard().unwrap();
    let mut journal = OriginalJournal::default();
    journal.write(&f.service, &gate, f.approval(&gate)).unwrap();
    drop(gate);
    let before = f.count();
    let request = super::super::history::HistoryRequest::PublicationWorkflow {
        project: f.binding.project,
        original: f.binding.workflow,
        revision: 2,
    };
    let value = f
        .service
        .publish_external_history(&f.core, &request, |value| value)
        .unwrap();
    let super::super::history::HistoryValue::PublicationWorkflow { outcome } = value else {
        panic!("exact publication outcome expected")
    };
    assert_eq!(outcome.original, f.binding.workflow);
    assert_eq!(outcome.revision, 2);
    assert_eq!(outcome.approval, f.binding.approval);
    assert!(outcome.request.is_none());
    assert!(outcome.observation.is_none());
    for (project, original, revision) in [
        (f.binding.project, f.binding.workflow, 3),
        (Uuid::new_v4(), f.binding.workflow, 2),
        (f.binding.project, Uuid::new_v4(), 2),
        (f.binding.project, f.binding.workflow, 1),
    ] {
        let wrong = super::super::history::HistoryRequest::PublicationWorkflow {
            project,
            original,
            revision,
        };
        assert!(f
            .service
            .publish_external_history(&f.core, &wrong, |_| ())
            .is_err());
    }
    assert_eq!(
        f.count(),
        before,
        "historical inspection must not create another intent"
    );
}
