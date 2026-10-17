use super::*;
use crate::{chat_evidence::*, learning::LearningScope, Actor, Command, Operation};
use codeswitch_storage::BlobStore;
use std::os::unix::fs::PermissionsExt;
struct Fixture {
    dir: tempfile::TempDir,
    _application_lock: codeswitch_storage::RetainedApplicationLock,
    service: CoordinatorService,
    core: CoreSession,
    project: Uuid,
    blobs: BlobStore,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let (mut service, core, application_lock) =
            crate::connections::current::tests::fixture_service(dir.path(), &[79; 32]);
        service.runtime_policy_trust = crate::runtime_policy::PRODUCTION_TRUST;
        crate::admission::initialization::initialize_fixture(&service, &core);
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Review source fixture".into(),
                    root_path: dir.path().to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[79; 32]).unwrap();
        Self {
            dir,
            _application_lock: application_lock,
            service,
            core,
            project,
            blobs,
        }
    }
    fn scope(&self) -> LearningScope {
        LearningScope {
            expected_project_id: self.project,
            expected_project_revision: self.service.snapshot().unwrap().revision,
        }
    }
    fn enable(&self) -> ReviewSettings {
        let settings = self
            .service
            .set_learning_review_settings(
                &self.core,
                &ReviewSettingsRequest {
                    scope: self.scope(),
                    command_id: Uuid::new_v4(),
                    expected_revision: 1,
                    enabled: true,
                },
            )
            .unwrap();
        let gate = self.service.store.dispatch_guard().unwrap();
        let mut lifecycle = self
            .service
            .store
            .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, self.project)
            .unwrap();
        for _ in 0..1000 {
            if lifecycle.progress().complete {
                break;
            }
            self.service
                .store
                .advance_native_project_lifecycle_inspection_with_dispatch(&gate, &mut lifecycle)
                .unwrap();
        }
        assert!(lifecycle.progress().complete);
        let mut owner = self
            .service
            .store
            .prepare_native_namespace_current_with_dispatch(
                &gate,
                codeswitch_storage::NativeNamespaceSelection::LearningReviewSettings {
                    project: self.project,
                },
            )
            .unwrap()
            .unwrap();
        let mut complete = owner.progress().complete;
        for _ in 0..1000 {
            if complete {
                break;
            }
            complete = self
                .service
                .store
                .advance_native_namespace_current_with_dispatch(&gate, &mut owner)
                .unwrap()
                .complete;
        }
        assert!(
            complete,
            "genuine current opt-in inspection did not complete"
        );
        settings
    }
    fn page(&self, after: u64, upper_bound: Option<u64>, limit: usize) -> ReviewQueue {
        self.service
            .learning_review_queue(
                &self.core,
                &ReviewQueueRequest {
                    project: self.project,
                    after,
                    upper_bound,
                    limit,
                },
            )
            .unwrap()
    }
    fn chat(&self, text: &str) -> LearningNativePin {
        let request = AppendChatEvidence {
            command_id: Uuid::new_v4(),
            expected_revision: 0,
            identity: ChatEvidenceIdentity {
                project_id: self.project,
                conversation_id: Uuid::new_v4(),
                turn_id: Uuid::new_v4(),
                originating_request_id: Uuid::new_v4(),
                run_id: None,
                provider: crate::Provider::Codex,
                native_session_id: None,
                account_binding: None,
                runtime_version: None,
                runtime_fingerprint: None,
                requested_model: None,
                effective_model: None,
                requested_effort: None,
                effective_effort: None,
                admission_id: None,
            },
            observations: vec![ChatObservationInput {
                event_id: Uuid::new_v4(),
                source_event_id: None,
                data: ChatEvidenceData::AssistantMessage {
                    text: text.into(),
                    complete: true,
                },
                normalized_pre_redacted: false,
                raw: RawChatEvidenceInput::Unavailable {
                    reason: "No provider execution in fixture".into(),
                },
            }],
        };
        self.service
            .append_chat_evidence(&self.core, &self.blobs, &request)
            .unwrap();
        LearningNativePin::OrdinaryChat {
            conversation_id: request.identity.conversation_id,
            command_id: request.command_id,
            event_id: request.observations[0].event_id,
        }
    }
    fn sql(&self) -> rusqlite::Connection {
        let sql = rusqlite::Connection::open(self.dir.path().join("projects.db")).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "4f".repeat(32)))
            .unwrap();
        sql.pragma_update(None, "foreign_keys", false).unwrap();
        sql
    }
    fn commands(&self) -> u64 {
        self.sql()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}
#[test]
fn fresh_disabled_producer_never_reads_invalid_evidence_or_creates_a_job() {
    let f = Fixture::new();
    let before = f.commands();
    let pin = LearningNativePin::OrdinaryChat {
        conversation_id: Uuid::nil(),
        command_id: Uuid::nil(),
        event_id: Uuid::nil(),
    };
    let omitted = f
        .service
        .enqueue_learning_review(&f.core, f.project, &pin)
        .unwrap();
    assert!(omitted.original.is_none());
    assert!(omitted.omitted.unwrap().contains("disabled"));
    assert_eq!(f.commands(), before);
    let page = f.page(0, None, 16);
    assert!(!page.settings.unwrap().enabled);
    assert!(page.jobs.is_empty());
    assert_eq!(page.quota_remaining, Some(3));
    assert!(!page.execution_available);
}
#[test]
fn authenticated_sources_deduplicate_and_cancellation_recovers_original_after_restart() {
    let mut f = Fixture::new();
    let setting = f.enable();
    assert_eq!(setting.revision, 2);
    let pin = f.chat("Original provider claim, never a native success observation.");
    let receipt = f
        .service
        .enqueue_learning_review(&f.core, f.project, &pin)
        .unwrap();
    let original = receipt.original.unwrap();
    assert_eq!(original.get_version_num(), 8);
    assert_eq!(original.get_variant(), uuid::Variant::RFC4122);
    let count = f.commands();
    let duplicate = f
        .service
        .enqueue_learning_review(&f.core, f.project, &pin)
        .unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(duplicate.original, Some(original));
    assert_eq!(f.commands(), count);
    let job = f.page(0, None, 1).jobs.remove(0);
    assert_eq!(job.attempts, 0);
    assert_eq!(job.deadline_seconds, 120);
    assert!(!job.execution_available);
    assert!(job.evidence.omissions.iter().any(|v| v.contains("claims")));
    let cancel = ReviewCancelRequest {
        project: f.project,
        original,
        expected_revision: 1,
        command_id: Uuid::new_v4(),
    };
    assert_eq!(
        f.service
            .cancel_learning_review(&f.core, &cancel)
            .unwrap()
            .phase,
        ReviewPhase::Cancelled
    );
    f.core = f.service.begin_execution_lifecycle().unwrap();
    let count = f.commands();
    assert_eq!(
        f.service
            .cancel_learning_review(&f.core, &cancel)
            .unwrap()
            .phase,
        ReviewPhase::Cancelled
    );
    assert_eq!(f.commands(), count);
    let again = f
        .service
        .enqueue_learning_review(&f.core, f.project, &pin)
        .unwrap();
    assert!(again.duplicate);
    assert_eq!(again.phase, Some(ReviewPhase::Cancelled));
    assert_eq!(f.commands(), count);
}
#[test]
fn paged_queue_exceeds_one_catalog_page_without_rehydrating_all_jobs() {
    let f = Fixture::new();
    f.enable();
    for n in 0..65 {
        let pin = f.chat(&format!("Retained claim {n}"));
        f.service
            .enqueue_learning_review(&f.core, f.project, &pin)
            .unwrap();
    }
    let first = f.page(0, None, 64);
    assert_eq!(first.jobs.len(), 64);
    assert_eq!(first.after, 64);
    assert!(first.has_more);
    let last = f.page(first.after, Some(first.upper_bound), 64);
    assert_eq!(last.jobs.len(), 1);
    assert!(!last.has_more);
    assert_eq!(last.jobs[0].sequence, 64);
    assert!(first
        .jobs
        .iter()
        .chain(&last.jobs)
        .all(|j| j.attempts == 0 && j.phase == ReviewPhase::Queued));
    assert_eq!(
        last.quota_remaining,
        Some(3),
        "queued, unqualified reviews spend no inference quota"
    );
}
#[test]
fn deleted_source_or_protected_original_never_creates_a_replacement_job() {
    for protected in [false, true] {
        let f = Fixture::new();
        f.enable();
        let pin = f.chat("Exact retained evidence.");
        let receipt = f
            .service
            .enqueue_learning_review(&f.core, f.project, &pin)
            .unwrap();
        let original = receipt.original.unwrap();
        if protected {
            let sql = f.sql();
            let command:String=sql.query_row("SELECT command_id FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1",[original.to_string()],|r|r.get(0)).unwrap();
            assert_eq!(
                sql.execute("DELETE FROM commands WHERE command_id=?1", [command])
                    .unwrap(),
                1
            );
        } else if let LearningNativePin::OrdinaryChat { command_id, .. } = pin.clone() {
            assert_eq!(
                f.sql()
                    .execute(
                        "DELETE FROM commands WHERE command_id=?1",
                        [crate::chat_evidence::command_key(command_id)]
                    )
                    .unwrap(),
                1
            );
        }
        let before = f.commands();
        assert!(f
            .service
            .enqueue_learning_review(&f.core, f.project, &pin)
            .is_err());
        assert_eq!(f.commands(), before);
    }
}
#[test]
fn missing_public_settings_is_unavailable_and_cannot_reset_an_enabled_project() {
    let f = Fixture::new();
    f.enable();
    let sql = f.sql();
    let name = key("settings", f.project);
    assert_eq!(
        sql.execute("DELETE FROM projections WHERE projection_key=?1", [&name])
            .unwrap(),
        1
    );
    sql.execute("DELETE FROM commands WHERE projection_key=?1", [&name])
        .unwrap();
    drop(sql);
    let before = f.commands();
    let page = f.page(0, None, 16);
    assert!(page.settings.is_none());
    assert!(page.quota_remaining.is_none());
    assert!(f
        .service
        .set_learning_review_settings(
            &f.core,
            &ReviewSettingsRequest {
                scope: f.scope(),
                command_id: Uuid::new_v4(),
                expected_revision: 1,
                enabled: true
            }
        )
        .is_err());
    assert_eq!(f.commands(), before);
}
#[test]
fn quota_clock_rollback_and_unknown_submissions_never_recycle_a_reservation() {
    let project = Uuid::new_v4();
    let mut q = Quota {
        format: 1,
        project,
        revision: 1,
        clock_high_water_ms: 2 * WINDOW_MS,
        reservations: (0..3)
            .map(|_| Reservation {
                original: Uuid::new_v4(),
                reserved_at_ms: 2 * WINDOW_MS,
                unknown: false,
            })
            .collect(),
    };
    q.validate(project, 1).unwrap();
    assert_eq!(q.available(1), 0);
    assert_eq!(q.available(2 * WINDOW_MS + WINDOW_MS - 1), 0);
    assert_eq!(q.available(3 * WINDOW_MS), 3);
    q.reservations[0].unknown = true;
    assert_eq!(q.available(10 * WINDOW_MS), 2);
}
#[test]
fn duplicate_settings_original_does_not_change_newer_policy() {
    let f = Fixture::new();
    let enable = ReviewSettingsRequest {
        scope: f.scope(),
        command_id: Uuid::new_v4(),
        expected_revision: 1,
        enabled: true,
    };
    f.service
        .set_learning_review_settings(&f.core, &enable)
        .unwrap();
    f.service
        .set_learning_review_settings(
            &f.core,
            &ReviewSettingsRequest {
                scope: f.scope(),
                command_id: Uuid::new_v4(),
                expected_revision: 2,
                enabled: false,
            },
        )
        .unwrap();
    let before = f.commands();
    let observed = f
        .service
        .set_learning_review_settings(&f.core, &enable)
        .unwrap();
    assert!(observed.enabled);
    assert_eq!(observed.revision, 2);
    assert_eq!(f.commands(), before);
    assert!(!f.page(0, None, 1).settings.unwrap().enabled);
}

#[test]
fn original_native_terminal_observation_produces_only_an_opted_in_queue_job() {
    use crate::native_process_evidence::*;
    for enabled in [false, true] {
        let f = Fixture::new();
        if enabled {
            f.enable();
        }
        let copy = f
            .service
            .resolve_working_copy(&f.core, f.project, "original")
            .unwrap();
        let original = f
            .service
            .prepare_native_process(
                &f.core,
                &PrepareNativeProcess {
                    request_id: Uuid::new_v4(),
                    project_id: f.project,
                    original_project_revision: f.scope().expected_project_revision,
                    binding: copy.binding,
                    kind: NativeProcessKind::PtyShell,
                    canonical_cwd: copy.root.to_string_lossy().into(),
                    program: "/bin/sh".into(),
                    args: vec![],
                    definition: None,
                    native_service_session_id: None,
                },
            )
            .unwrap();
        let terminal = AppendNativeProcessObservation {
            event_id: Uuid::new_v4(),
            project_id: f.project,
            process_run_id: original.receipt.process_run_id,
            expected_revision: 1,
            observed_at_ms: now_ms().unwrap(),
            data: NativeProcessData::LaunchNotStarted {
                detail: "Disposable bookkeeping fixture; no process was launched".into(),
            },
        };
        let receipt = f
            .service
            .append_native_launcher_observation(&f.core, &terminal)
            .unwrap();
        assert_eq!(receipt.revision, 2);
        assert!(
            f.page(0, None, 16).jobs.is_empty(),
            "process persistence must not synchronously prepare optional reviews"
        );
        // Drive the actual retained preparation owner separately from process
        // persistence. Both the opted-in and disabled paths keep the same pin.
        let Fixture {
            dir: _dir,
            _application_lock,
            service,
            core,
            project,
            blobs: _blobs,
        } = f;
        let service = std::sync::Arc::new(service);
        let core = std::sync::Arc::new(core);
        let mut preparation = LearningReviewEnqueuePreparation::begin(
            std::sync::Arc::clone(&service),
            std::sync::Arc::clone(&core),
            crate::native_process_evidence_query::NativeProcessEvidenceRef {
                project_id: receipt.project_id,
                process_run_id: receipt.process_run_id,
                command_id: receipt.command_id,
                project_sequence: receipt.project_sequence,
                revision: receipt.revision,
                event_id: receipt.event_id,
                request_digest: receipt.request_digest.clone(),
            },
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            std::time::Instant::now() + std::time::Duration::from_secs(REVIEW_DEADLINE_SECONDS),
        )
        .unwrap();
        for _ in 0..1000 {
            if preparation.ready() {
                break;
            }
            preparation.advance().unwrap();
        }
        assert!(preparation.ready(), "actual source pages must complete");
        let prepared = preparation.finish().unwrap();
        assert_eq!(prepared.original.is_some(), enabled);
        assert!(!prepared.execution_available);
        let page = service
            .learning_review_queue(
                &core,
                &ReviewQueueRequest {
                    project,
                    after: 0,
                    upper_bound: None,
                    limit: 16,
                },
            )
            .unwrap();
        assert_eq!(page.jobs.len(), usize::from(enabled));
        if enabled {
            let job = &page.jobs[0];
            assert_eq!(job.phase, ReviewPhase::Queued);
            assert_eq!(job.attempts, 0);
            let LearningNativePin::Process { reference } = &job.evidence.pin else {
                panic!("actual process evidence required")
            };
            assert_eq!(reference.command_id, terminal.event_id);
            assert_eq!(reference.process_run_id, original.receipt.process_run_id);
        }
        assert!(!page.execution_available);
        assert_eq!(page.quota_remaining, Some(3));
    }
}

#[test]
fn fixed_metadata_submission_retains_store_and_can_execute_only_once() {
    let f = Fixture::new();
    let request = ReviewSettingsRequest {
        scope: f.scope(),
        command_id: Uuid::new_v4(),
        expected_revision: 1,
        enabled: true,
    };
    let mut submission = f
        .service
        .prepare_learning_review_metadata(
            &f.core,
            ReviewMetadataOperation::Settings(request.clone()),
        )
        .unwrap();
    assert!(
        matches!(submission.execute().unwrap(), ReviewMetadataResult::Settings(ref s) if s.revision == 2 && s.original_request.as_ref() == Some(&request))
    );
    assert!(submission.execute().is_err());
    drop(submission);
    assert_eq!(f.page(0, None, 1).settings.unwrap().revision, 2);
}

#[test]
fn actual_reviewer_reservation_disabled_or_unqualified_does_not_spend_quota_or_create_attempt() {
    use crate::admission::{
        reviewer::LearningReview, AdmissionRole, AdmissionService, NativeExecutionProfile,
        RegisteredExecutionProfile,
    };
    use crate::execution::{ConnectionBinding, PhysicalScope};
    use codeswitch_providers::{ChargeExposure, ProviderKind};
    let f = Fixture::new();
    let connection = ConnectionBinding {
        id: Uuid::new_v4(),
        generation: 1,
        provider: ProviderKind::Codex,
        account_fingerprint: "a".repeat(64),
        runtime_version: "fixture".into(),
        configuration_digest: "b".repeat(64),
    };
    let mut selection = LearningReview {
        project_id: f.project,
        job_id: Uuid::nil(),
        expected_job_revision: 1,
        settings_revision: 1,
        lifecycle_generation: 0,
        manifest_digest: "c".repeat(64),
        profile_id: Uuid::new_v4(),
        policy_revision: 1,
        connection: connection.clone(),
    };
    let before = f.commands();
    assert!(f
        .service
        .reserve_learning_review_attempt(&f.core, &selection)
        .is_err());
    assert_eq!(f.commands(), before);
    let settings = f.enable();
    let pin = f.chat("Retained native evidence, no provider in fixture");
    let enqueued = f
        .service
        .enqueue_learning_review(&f.core, f.project, &pin)
        .unwrap();
    let job = f.page(0, None, 5).jobs.remove(0);
    selection.job_id = enqueued.original.unwrap();
    selection.settings_revision = settings.revision;
    selection.lifecycle_generation = job.lifecycle_generation;
    selection.manifest_digest = job.evidence_digest;
    // This fixture has the genuine empty admission original at revision one.
    // Inspect its actual current proof rather than replacing it with revision
    // zero or borrowing authority from the synthetic profile below.
    crate::admission::initialization::inspect_current_fixture(&f.service, &f.core);
    let gate = f.service.store.dispatch_guard().unwrap();
    let mut snapshot = AdmissionService::new(&f.service.store).snapshot().unwrap();
    let previous = snapshot.revision;
    snapshot.revision = previous.checked_add(1).unwrap();
    snapshot.last_command_digest = hash(&("reviewer-unqualified-fixture", previous)).unwrap();
    snapshot.profiles.insert(
        selection.profile_id,
        RegisteredExecutionProfile {
            profile: NativeExecutionProfile {
                id: selection.profile_id,
                connection,
                role: AdmissionRole::LearningReview,
                profile_hash: "d".repeat(64),
                charge_exposure: ChargeExposure::SubscriptionOnly,
                expires_at_ms: u64::MAX,
                credential_precedence_evidence: Uuid::new_v4(),
                containment_evidence: Uuid::new_v4(),
                runtime_profile_evidence: Uuid::new_v4(),
                revoked: false,
            },
            working_directory: PhysicalScope::observe(f.dir.path()).unwrap(),
            workspace_write: false,
            launch_command_digest: Some("e".repeat(64)),
            qualification: None,
        },
    );
    // Synthetic metadata is deliberately not genuine restricted qualification.
    let owner = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    f.service
        .store
        .commit_with_inventory_with_dispatch(
            &gate,
            crate::admission::KEY,
            previous,
            "reviewer-unqualified-fixture",
            &serde_json::to_value(snapshot).unwrap(),
            &[],
            &[],
            &registered(&f.service, &f.core, f.project).unwrap(),
            &CommitInventory {
                primary: owner.clone(),
                command: owner,
                events: vec![],
                companions: Default::default(),
            },
        )
        .unwrap();
    drop(gate);
    let before = f.commands();
    let error = match f
        .service
        .reserve_learning_review_attempt(&f.core, &selection)
    {
        Ok(_) => panic!("synthetic metadata cannot qualify an actual reviewer"),
        Err(error) => error,
    };
    assert!(
        matches!(error, Error::Permission(ref message) if message == "A genuine restricted reviewer qualification is required")
    );
    assert_eq!(f.commands(), before);
    let queue = f.page(0, None, 5);
    assert_eq!(queue.jobs[0].attempt, None);
    assert_eq!(queue.quota_remaining, Some(3));
}
