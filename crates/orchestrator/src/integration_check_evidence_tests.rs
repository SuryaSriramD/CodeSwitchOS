//! Real native check ledger and fixed local child; synthetic runtime/mount only.
use super::*;
use crate::integration_check_evidence::*;
use codeswitch_storage::CommitInventory;
use serde_json::json;

fn with_observation(test: impl FnOnce(&Fixture, &BeginIntegrationChecks, &IntegrationCheckRecord)) {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let program = script(&f, "printf 'actual check evidence output'");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    let final_record = drive(&mut checks);
    assert_eq!(
        final_record.results[0].outcome,
        CheckCommandOutcome::ExitZero
    );
    test(&f, &request, &final_record);
}
fn query(f: &Fixture) -> NativeCheckEvidenceSearchRequest {
    NativeCheckEvidenceSearchRequest {
        recorded_dates: None,
        project_id: f.requests[0].selection.expected_project_id,
        query: "merged".into(),
        batch_id: None,
        outcome: None,
        limit: 20,
    }
}
fn search(f: &Fixture) -> NativeCheckEvidenceSearchResult {
    f.service
        .search_native_check_evidence(&f.session, &query(f))
        .unwrap()
}
fn selected(f: &Fixture) -> NativeCheckEvidenceReadRequest {
    let found = search(f);
    assert_eq!(found.matches.len(), 1);
    assert!(!found.has_more);
    NativeCheckEvidenceReadRequest {
        reference: found.matches[0].reference.clone(),
    }
}

#[test]
fn observed_original_survives_finished_head_and_reopen_without_another_effect() {
    with_observation(|f, request, finished| {
        let selected = selected(f);
        assert_eq!(selected.reference.revision, 3);
        assert_eq!(finished.revision, 4);
        assert_eq!(selected.reference.batch_id, request.command_id);
        let before = f
            .service
            .store
            .project_deletion_inventory(&query(f).project_id.to_string())
            .unwrap();
        let exact = f
            .service
            .read_native_check_evidence(&f.session, &selected)
            .unwrap();
        assert_eq!(exact.result.exit_code, Some(0));
        assert_eq!(exact.result.action_id, finished.results[0].action_id);
        assert!(exact.synthetic_runtime);
        assert!(!exact.execution_available && !exact.result.candidate_validated);
        assert!(!exact.result.workspace_reconciled && !exact.result.descendant_quiescence_verified);
        assert_eq!(exact.reference, selected.reference);
        let reopened =
            crate::service::CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
        let again = reopened
            .read_native_check_evidence(&f.session, &selected)
            .unwrap();
        assert_eq!(again.reference, exact.reference);
        assert_eq!(
            before,
            f.service
                .store
                .project_deletion_inventory(&query(f).project_id.to_string())
                .unwrap()
        );
        assert_eq!(stored(f, request).revision, 4);
    });
}

#[test]
fn exact_reference_drift_wrong_project_and_changed_core_refuse_without_latest_fallback() {
    with_observation(|f, _, _| {
        let original = selected(f);
        for index in 0..8 {
            let mut reference = original.reference.clone();
            match index {
                0 => reference.project_id = Uuid::new_v4(),
                1 => reference.batch_id = Uuid::new_v4(),
                2 => reference.event_id = Uuid::new_v4(),
                3 => reference.event_sequence += 1,
                4 => reference.revision += 1,
                5 => reference.command_id.push('x'),
                6 => reference.source_digest = "a".repeat(64),
                _ => reference.format += 1,
            }
            assert!(f
                .service
                .read_native_check_evidence(
                    &f.session,
                    &NativeCheckEvidenceReadRequest { reference }
                )
                .is_err());
        }
        let mut scoped = query(f);
        scoped.outcome = Some(CheckCommandOutcome::ExitNonzero);
        assert!(f
            .service
            .search_native_check_evidence(&f.session, &scoped)
            .unwrap()
            .matches
            .is_empty());
        scoped.outcome = None;
        scoped.batch_id = Some(Uuid::new_v4());
        assert!(f
            .service
            .search_native_check_evidence(&f.session, &scoped)
            .unwrap()
            .matches
            .is_empty());
        let current = f.service.begin_execution_lifecycle().unwrap();
        assert!(f
            .service
            .read_native_check_evidence(&f.session, &original)
            .is_err());
        assert!(f
            .service
            .search_native_check_evidence(&f.session, &query(f))
            .is_err());
        assert_eq!(
            f.service
                .read_native_check_evidence(&current, &original)
                .unwrap()
                .reference,
            original.reference
        );
    });
}

#[test]
fn missing_output_remains_explicitly_omitted_and_deletion_blocks_both_reads() {
    with_observation(|f, _, finished| {
        let selected = selected(f);
        let output = finished.results[0].output.as_ref().unwrap();
        let path = f
            ._temp
            .path()
            .join("blobs")
            .join(format!("{}.blob", output.hash));
        fs::remove_file(&path).unwrap();
        let read = f
            .service
            .read_native_check_evidence(&f.session, &selected)
            .unwrap();
        assert_eq!(read.result.output.as_ref(), Some(output));
        assert_eq!(read.omissions.len(), 1);
        assert!(read.omissions[0].contains("not output bodies"));
        assert!(!path.exists());
        let project = query(f).project_id;
        f.service
            .store
            .commit_with_inventory(
                &crate::project_lifecycle::project_lifecycle_key(project),
                0,
                "query-deletion-fence",
                &json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),
                &[],
                &[],
                &[],
                &CommitInventory::project(&project.to_string(), 0),
            )
            .unwrap();
        assert!(f
            .service
            .read_native_check_evidence(&f.session, &selected)
            .is_err());
        assert!(f
            .service
            .search_native_check_evidence(&f.session, &query(f))
            .is_err());
    });
}

#[test]
fn changed_ledger_head_cannot_be_replaced_with_an_intact_search_event() {
    with_observation(|f, request, _| {
        let selected = selected(f);
        let key = format!("integration.check.batch.v1.{}", request.command_id);
        f.service
            .store
            .commit(
                &key,
                4,
                "query-corrupt-check-head",
                &json!({"unproven":true}),
                &[],
            )
            .unwrap();
        assert!(f
            .service
            .read_native_check_evidence(&f.session, &selected)
            .is_err());
        assert!(f
            .service
            .search_native_check_evidence(&f.session, &query(f))
            .is_err());
    });
}

#[test]
fn oversized_nonselected_head_original_or_event_cannot_escape_the_read_budget() {
    for part in ["head", "original", "event"] {
        with_observation(|f, request, _| {
            let selected = selected(f);
            let db = rusqlite::Connection::open(&f.database).unwrap();
            db.pragma_update(
                None,
                "key",
                format!(
                    "x'{}'",
                    KEY.iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<String>()
                ),
            )
            .unwrap();
            let oversized = json!({"padding":"x".repeat(2 * 1024 * 1024)}).to_string();
            match part {
                "head" => {
                    db.execute(
                        "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
                        rusqlite::params![
                            oversized,
                            format!("integration.check.batch.v1.{}", request.command_id)
                        ],
                    )
                    .unwrap();
                }
                "original" => {
                    db.execute(
                        "UPDATE commands SET projection_json=?1 WHERE command_id=?2",
                        rusqlite::params![
                            oversized,
                            format!("integration-check:{}:001", request.command_id)
                        ],
                    )
                    .unwrap();
                }
                _ => {
                    let original = f
                        .service
                        .store
                        .load_command_evidence(
                            &format!("integration.check.batch.v1.{}", request.command_id),
                            &format!("integration-check:{}:001", request.command_id),
                        )
                        .unwrap()
                        .unwrap();
                    db.execute(
                        "UPDATE events SET payload_json=?1 WHERE sequence=?2",
                        rusqlite::params![oversized, original.events[0].sequence],
                    )
                    .unwrap();
                }
            }
            drop(db);
            assert!(
                f.service
                    .read_native_check_evidence(&f.session, &selected)
                    .is_err(),
                "oversized {part}"
            );
            assert!(
                f.service
                    .search_native_check_evidence(&f.session, &query(f))
                    .is_err(),
                "oversized {part}"
            );
            // Refusal is caused by the corrupted required ledger material;
            // the selected immutable observation remains present and authentic.
            assert!(f
                .service
                .store
                .authenticated_command_projection(
                    &format!("integration.check.batch.v1.{}", request.command_id),
                    &selected.reference.command_id,
                )
                .unwrap()
                .is_some());
        });
    }
}

#[test]
fn native_check_export_retains_observation_provenance_and_explicit_output_omission() {
    with_observation(|f, request, finished| {
        use crate::chat_export::*;
        let project = query(f).project_id;
        let preview = f
            .service
            .prepare_chat_export_preview(
                &f.session,
                &ArchiveExportPreviewRequest {
                    request_id: Uuid::new_v4(),
                    expected_revision: 0,
                    project_id: project,
                    expected_lifecycle_generation: 0,
                },
            )
            .unwrap();
        let work = preview.work.unwrap();
        let mut found = vec![];
        loop {
            let chunk = f
                .service
                .read_chat_export_chunk(&f.session, &f.blobs, &work)
                .unwrap();
            for row in &chunk.rows {
                if matches!(
                    &row.source,
                    ArchiveExportSource::Native {
                        domain: "nativeCheckObservation",
                        ..
                    }
                ) {
                    assert!(row.raw.is_none());
                    found.push(
                        serde_json::from_slice::<serde_json::Value>(&row.normalized).unwrap(),
                    );
                }
            }
            let done = chunk.final_chunk;
            f.service
                .acknowledge_chat_export_chunk(
                    &f.session,
                    &work,
                    chunk,
                    ArchiveExportWriteProgress::default(),
                )
                .unwrap();
            if done {
                break;
            }
        }
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0]["originalRequestId"],
            request.command_id.to_string()
        );
        assert_eq!(
            found[0]["observation"]["result"]["actionId"],
            finished.results[0].action_id.to_string()
        );
        assert_eq!(found[0]["observation"]["syntheticRuntime"], true);
        assert_eq!(found[0]["observation"]["result"]["exitCode"], 0);
        assert!(!found[0]["omissions"].as_array().unwrap().is_empty());
        assert_eq!(stored(f, request).revision, 4);
    });
}

#[test]
fn original_native_check_can_be_selected_for_a_user_proposal_without_reexecution() {
    use crate::learning::*;
    with_observation(|f, request, finished| {
        let selected = selected(f);
        let project = query(f).project_id;
        let revision = f
            .service
            .project_catalog(&f.session)
            .unwrap()
            .project_revision;
        let draft = LearningDraft {
            scope: LearningScope {
                expected_project_id: project,
                expected_project_revision: revision,
            },
            proposal_id: Uuid::new_v4(),
            expected_version: 0,
            previous: None,
            title: "Retain original check observation".into(),
            rationale: "Explicit evidence for later evaluation.".into(),
            confidence_basis_points: 2000,
            risk: LearningRisk::Low,
            content: LearningContent::MemoryAdd {
                text: "Review the original observed check before choosing the next step.".into(),
            },
            evidence: vec![LearningEvidenceRequest::NativeObservation {
                pin: LearningNativePin::Check {
                    reference: selected.reference.clone(),
                },
            }],
        };
        let prepared = f
            .service
            .learning()
            .prepare_user(&f.session, &draft, None, &f.blobs)
            .unwrap();
        let preview = prepared.view();
        let LearningEvidence::NativeObservation { observation } = &preview.candidate.evidence[0]
        else {
            panic!("wrong evidence")
        };
        let context: serde_json::Value = serde_json::from_str(&observation.context).unwrap();
        assert_eq!(
            context["result"]["actionId"],
            finished.results[0].action_id.to_string()
        );
        assert_eq!(context["result"]["exitCode"], 0);
        assert_eq!(context["syntheticRuntime"], true);
        assert_eq!(context["result"]["candidateValidated"], false);
        assert!(!observation.execution_available);
        let staged = f
            .service
            .learning()
            .stage_user(
                &f.session,
                &StageLearningRequest {
                    command_id: Uuid::new_v4(),
                    scope: draft.scope,
                    preview_id: preview.preview_id,
                    reference: preview.reference,
                    expected_version: 0,
                },
                Some(&prepared),
                &f.blobs,
            )
            .unwrap();
        let inspected = f
            .service
            .learning()
            .inspect(&f.session, &staged.request.reference, &f.blobs)
            .unwrap();
        assert_eq!(
            inspected.evidence[0].availability,
            LearningAvailability::Intact
        );
        assert_eq!(stored(f, request).revision, 4);
    });
}

#[test]
fn publication_compares_complete_authenticated_candidate_but_keeps_unqualified_checks_blocked() {
    use crate::external_connections::{
        history::{HistoryRequest, HistoryValue},
        publication::{NativePublicationAllocation, PublicationSelection},
        publication_checks::PublicationCheckBlocker,
    };
    with_observation(|f, _, record| {
        let project = query(f).project_id;
        let candidate = f
            .service
            .integration_candidates()
            .open(
                &f.session,
                project,
                record.preparation.source_candidate.candidate_id,
                &f.blobs,
                &VolumeCancellation::default(),
            )
            .unwrap();
        let repo = git2::Repository::open(&f.source).unwrap();
        let commit = || {
            let mut index = repo.index().unwrap();
            index.clear().unwrap();
            index
                .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
                .unwrap();
            index.write().unwrap();
            let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
            let who = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
            let parent = repo.head().ok().map(|h| h.peel_to_commit().unwrap());
            repo.commit(
                Some("HEAD"),
                &who,
                &who,
                "Local publication fixture",
                &tree,
                &parent.iter().collect::<Vec<_>>(),
            )
            .unwrap()
            .to_string()
        };
        let base = commit();
        for (path, bytes, executable) in candidate.merge().candidate().unwrap().files() {
            let path = f.source.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            fs::set_permissions(
                path,
                fs::Permissions::from_mode(if executable { 0o755 } else { 0o644 }),
            )
            .unwrap();
        }
        commit();
        let issue = crate::external_connections::publication::test_issue_source(
            &f.service, &f.session, project,
        );
        let mut allocation = NativePublicationAllocation::new(PublicationSelection {
            project,
            project_revision: f
                .service
                .project_catalog(&f.session)
                .unwrap()
                .project_revision,
            issue_action: issue,
            working_copy_id: "original".into(),
            base_commit: base,
            base_branch: "main".into(),
            title: "Recorded implementation".into(),
            body: "Local review".into(),
        })
        .unwrap();
        let preview = allocation
            .prepare(&f.service, &f.session)
            .unwrap()
            .commit()
            .unwrap();
        let request = HistoryRequest::PublicationChecks {
            project,
            original: preview.original,
            check: selected(f).reference,
        };
        let before = f
            .service
            .store
            .project_deletion_inventory(&project.to_string())
            .unwrap();
        let value = f
            .service
            .publish_external_history_with_blobs(
                &f.session,
                &request,
                &f.blobs,
                &VolumeCancellation::default(),
                |v| v,
            )
            .unwrap();
        let HistoryValue::PublicationChecks { evidence } = value else {
            panic!("check evidence expected")
        };
        assert!(evidence.tree_matches);
        assert_eq!(
            evidence.native_check.result.outcome,
            CheckCommandOutcome::ExitZero
        );
        for blocked in [
            PublicationCheckBlocker::SyntheticCheckRuntime,
            PublicationCheckBlocker::DescendantsUnverified,
            PublicationCheckBlocker::WorkspaceUnreconciled,
            PublicationCheckBlocker::CandidateUnvalidated,
            PublicationCheckBlocker::PublicationReviewRequired,
            PublicationCheckBlocker::PublicationApprovalRequired,
            PublicationCheckBlocker::QualifiedPublicationRuntimeRequired,
        ] {
            assert!(evidence.blockers.contains(&blocked));
        }
        let after = f
            .service
            .store
            .project_deletion_inventory(&project.to_string())
            .unwrap();
        assert_eq!(before, after);
        fs::write(f.source.join("app.txt"), b"changed after review").unwrap();
        let called = std::cell::Cell::new(false);
        assert!(f
            .service
            .publish_external_history_with_blobs(
                &f.session,
                &request,
                &f.blobs,
                &VolumeCancellation::default(),
                |_| called.set(true)
            )
            .is_err());
        assert!(!called.get());
    });
}

#[test]
fn publication_required_status_cannot_hide_another_failed_or_unknown_check() {
    use crate::external_connections::publication_checks::{required_status, RequiredCheckStatus};
    with_observation(|_, _, actual| {
        assert_eq!(required_status(actual), RequiredCheckStatus::Unverified);
        // Classification-only copies; they are never persisted or accepted by
        // the original ledger and never construct check/publication authority.
        for outcome in [
            CheckCommandOutcome::ExitNonzero,
            CheckCommandOutcome::Unknown,
        ] {
            let mut classification = actual.clone();
            classification
                .definitions
                .push(classification.definitions[0].clone());
            classification
                .request
                .checks
                .push(classification.request.checks[0].clone());
            let mut other = classification.results[0].clone();
            other.index = 1;
            other.outcome = outcome;
            other.exit_code = if outcome == CheckCommandOutcome::ExitNonzero {
                Some(2)
            } else {
                None
            };
            classification.results.push(other);
            assert_eq!(
                classification.results[0].outcome,
                CheckCommandOutcome::ExitZero
            );
            assert_eq!(
                required_status(&classification),
                RequiredCheckStatus::Failed
            );
        }
    });
}
