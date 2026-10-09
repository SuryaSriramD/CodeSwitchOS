//! Actual encrypted source/candidate/check journals and fixed child commands.
//! Synthetic mount/runtime qualification only; no production provider authority.
use super::*;
use crate::supervisor_review_selection::SupervisorReviewSelectionRequest;
use crate::supervisor_triggers::{SupervisorTriggerReason, SupervisorTriggerService};
use crate::team_context_preview::{
    TeamContextPreviewService, TeamEvidenceDetailAccess, TeamEvidenceReadRequest,
};
use crate::team_inbox::{
    self, CheckInboxDisposition, InboxAuthor, InboxRole, InboxSourceDetailScope, TeamInboxService,
};
use crate::team_inbox_pump::{CheckDiscoveryIssue, TeamInboxPump, TeamInboxScan};

#[derive(Clone, Copy)]
enum Mode {
    Exit,
    Stop,
    TransportFailure,
}
fn run(
    f: &Fixture,
    body: &str,
    mode: Mode,
    two: bool,
) -> (BeginIntegrationChecks, IntegrationCheckRecord) {
    let candidate = input(f);
    let command = command(&candidate);
    let (volume, _) = destination(f);
    let program = script(f, body);
    let mut pins = vec![approve(f, &program, 10000, vec![], vec![])];
    if two {
        pins.push(approve(f, &program, 10000, vec![], vec![]));
        pins[0].catalog_revision = pins[1].catalog_revision;
    }
    let selected = if two {
        Some(
            f.service
                .integration_candidates()
                .select_required_checks_user(
                    &f.session,
                    &crate::integration_candidate::SelectIntegrationChecks {
                        command_id: Uuid::new_v4(),
                        selection: candidate.record.request.selection.clone(),
                        expected_project_revision: f
                            .service
                            .project_catalog(&f.session)
                            .unwrap()
                            .project_revision,
                        expected_team_revision: candidate.record.request.expected_team_revision,
                        candidate_id: candidate.record.candidate_id,
                        expected_candidate_revision: 1,
                        expected_merge_digest: candidate.record.merge_digest.clone(),
                        expected_selection_revision: 0,
                        checks: pins.clone(),
                    },
                )
                .unwrap(),
        )
    } else {
        None
    };
    let runner = if matches!(mode, Mode::TransportFailure) {
        // A fixed real child that cannot speak the helper protocol. This is a
        // transport-failure fixture, never native runtime qualification.
        PathBuf::from("/usr/bin/false").canonicalize().unwrap()
    } else {
        helper()
    };
    let runtime = QualifiedCheckRuntime::fixture(&runner, &[&program], BTreeMap::new());
    let mut prepared = owner(f, &command, &volume, VolumeOperationOptions::default());
    let record = finish_integration(&mut prepared);
    let request = check_request(&record, pins);
    crate::native_check_runtime::diagnostics::reset();
    let mut checks = if let Some(selected) = &selected {
        prepared
            .begin_selected_checks_user(&request, &selected.binding, &runtime)
            .unwrap()
    } else {
        prepared
            .begin_checks_user(&request, &runtime)
            .unwrap_or_else(|_| {
                panic!(
                    "begin_checks_user failed; runtime_rejection={:?}",
                    crate::native_check_runtime::diagnostics::first()
                )
            })
    };
    checks.advance().unwrap(); // original reservation
    checks.advance().unwrap(); // exact single launch claim
    let launch = checks.advance();
    if matches!(mode, Mode::TransportFailure) {
        // A client may retain the EOF child before observing the protocol loss.
        // Either launch error or the following real poll supplies the failure.
        if launch.is_ok() {
            assert!(checks.progress().process_retained);
        }
    } else {
        launch.unwrap();
    }
    if matches!(mode, Mode::Stop) {
        assert!(checks.progress().process_retained);
        checks.request_stop();
    }
    let record = drive(&mut checks);
    (request, record)
}
fn team(f: &Fixture) -> Uuid {
    f.requests[0].selection.expected_team_id
}
fn inbox(f: &Fixture) -> TeamInboxService<'_> {
    TeamInboxService::new(&f.service.store)
}
fn recipient(f: &Fixture) -> team_inbox::InboxRecipient {
    inbox(f)
        .recipients(&f.session, team(f))
        .unwrap()
        .recipients
        .into_iter()
        .find(|r| r.role == InboxRole::Supervisor)
        .unwrap()
}
fn check_entries(
    f: &Fixture,
    r: &team_inbox::InboxRecipient,
) -> Vec<team_inbox::RecipientInboxEntry> {
    (1..=inbox(f).context_queued(r).unwrap())
        .map(|n| inbox(f).context_entry(r, n).unwrap())
        .filter(|e| e.update.source_detail_scope == InboxSourceDetailScope::IntegrationCheck)
        .collect()
}
fn evidence_read(
    f: &Fixture,
    entry: &team_inbox::RecipientInboxEntry,
) -> crate::team_context_preview::TeamEvidenceRead {
    let team_revision = PlanRegistry::new(&f.service.store)
        .snapshot(team(f))
        .unwrap()
        .unwrap()
        .revision;
    TeamContextPreviewService::new(&f.service.store)
        .read_evidence(
            &f.session,
            &TeamEvidenceReadRequest {
                recipient: entry.recipient.clone(),
                expected_team_revision: team_revision,
                sequence: entry.sequence,
                update_id: entry.update.update_id.clone(),
            },
        )
        .unwrap()
}
fn pump(f: &Fixture, scan: &mut TeamInboxScan) -> crate::team_inbox_pump::TeamInboxPoll {
    TeamInboxPump::new(&f.service.store)
        .poll(&f.session, scan)
        .unwrap()
}

#[test]
fn actual_command_outcomes_reach_supervisor_selector_and_normalized_wire_without_validation() {
    let mut cases = vec![];
    for (body, mode, expected, reason) in [
        (
            "exit 0",
            Mode::Exit,
            CheckCommandOutcome::ExitZero,
            SupervisorTriggerReason::CheckCommandExitZeroObserved,
        ),
        (
            "printf 'check failure'; exit 7",
            Mode::Exit,
            CheckCommandOutcome::ExitNonzero,
            SupervisorTriggerReason::CheckCommandFailedObserved,
        ),
        (
            "exec /bin/sleep 10",
            Mode::Stop,
            CheckCommandOutcome::Interrupted,
            SupervisorTriggerReason::CheckCommandInterruptedObserved,
        ),
        (
            "exit 0",
            Mode::TransportFailure,
            CheckCommandOutcome::Unknown,
            SupervisorTriggerReason::CheckCommandUnknownObserved,
        ),
    ] {
        let f = Fixture::new();
        let (request, record) = run(&f, body, mode, true);
        assert_eq!(record.request.checks.len(), 2);
        assert!(record.required_selection.is_some());
        assert_eq!(record.results.len(), 1);
        assert_eq!(record.results[0].outcome, expected);
        assert_eq!(
            record.lease.state,
            crate::execution::LeaseState::ReconciliationRequired
        );
        let mut scan = TeamInboxScan::default();
        let batch = pump(&f, &mut scan);
        assert_eq!(batch.check_discovery.scanned_keys, 1);
        assert_eq!(
            batch.check_discovery.disposition,
            Some(CheckInboxDisposition::Routed)
        );
        assert!(batch.check_discovery.completed_pass);
        let recipient = recipient(&f);
        let entries = check_entries(&f, &recipient);
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.update.author, InboxAuthor::Core);
        assert_eq!(entry.update.evidence_kind, crate::EvidenceKind::Observed);
        assert_eq!(entry.update.source.revision, 3); // original Observed, not Finished 4
        assert!(entry.update.title.contains("candidate unvalidated"));
        let d: serde_json::Value = serde_json::from_str(&entry.update.detail).unwrap();
        assert_eq!(d["requiredCheckCount"], 2);
        assert_eq!(
            d["result"],
            serde_json::to_value(&record.results[0]).unwrap()
        );
        assert_eq!(d["syntheticRuntime"], true);
        assert_eq!(d["executionAvailable"], false);
        let source = f
            .service
            .store
            .load_command_evidence(
                &entry.update.source.projection_key,
                &entry.update.source.command_id,
            )
            .unwrap()
            .unwrap();
        assert_eq!(source.events.len(), 2);
        assert_eq!(source.events[0].kind, "integrationCheckProgress");
        assert_eq!(source.events[1].kind, "integrationCheckReservation");
        assert_eq!(source.projection["phase"], "observed");
        for target in inbox(&f)
            .recipients(&f.session, team(&f))
            .unwrap()
            .recipients
        {
            if target.role == InboxRole::Worker {
                assert!(check_entries(&f, &target).is_empty());
            }
        }
        let preview = TeamContextPreviewService::new(&f.service.store)
            .preview(
                &f.session,
                &crate::team_context_preview::TeamContextPreviewRequest {
                    recipient: recipient.clone(),
                    expected_team_revision: PlanRegistry::new(&f.service.store)
                        .snapshot(team(&f))
                        .unwrap()
                        .unwrap()
                        .revision,
                    after: None,
                    limit: 16,
                    max_bytes: 32768,
                    excluded_event_ids: Default::default(),
                },
            )
            .unwrap();
        let provider: serde_json::Value =
            serde_json::from_str(&preview.package.provider_input).unwrap();
        let routed = provider["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["eventId"] == entry.update.source.event_id.to_string())
            .unwrap();
        let context_detail: serde_json::Value =
            serde_json::from_str(routed["detail"].as_str().unwrap()).unwrap();
        assert_eq!(context_detail["author"]["type"], "core");
        assert_eq!(context_detail["detailScope"], "integrationCheck");
        assert!(!preview.execution_available);
        let read = evidence_read(&f, entry);
        assert_eq!(read.detail_access, TeamEvidenceDetailAccess::Normalized);
        assert_eq!(read.entry.update, entry.update);
        assert!(!read.execution_available);
        let selection_request = SupervisorReviewSelectionRequest {
            selection: f.requests[0].selection.clone(),
            expected_team_revision: PlanRegistry::new(&f.service.store)
                .snapshot(team(&f))
                .unwrap()
                .unwrap()
                .revision,
            cursor: None,
            limit: 16,
        };
        let page = f
            .service
            .supervisor_review_selection(&f.session, &selection_request)
            .unwrap();
        let evidence = page
            .entries
            .iter()
            .flat_map(|t| &t.evidence)
            .filter(|e| e.source.event_kind == "integrationCheckProgress")
            .collect::<Vec<_>>();
        assert_eq!(evidence.len(), 1);
        assert_eq!(evidence[0].reason, reason);
        assert_eq!(evidence[0].source, entry.update.source);
        assert!(!page.execution_available);
        assert!(page.read_only);
        cases.push(serde_json::json!({"request":request,"record":record,"discovery":batch,
            "entry":entry,"evidenceRead":read,"preview":preview,"selectionRequest":selection_request,"page":page,"recipient":recipient}));
    }
    // Only actual successful service assertions may emit the requested artifact.
    if let Some(path) = std::env::var_os("CODESWITCH_CHECK_OBSERVATION_WIRE") {
        use std::io::Write;
        let wire = serde_json::json!({"provenance":"encrypted-original-check-journals-fixed-child-synthetic-runtime-no-native-qualification",
            "nativeQualification":false,"executionAvailable":false,"cases":cases});
        let raw = serde_json::to_vec_pretty(&wire).unwrap();
        assert!(raw.len() <= 512 * 1024);
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        out.write_all(&raw).unwrap();
        out.sync_all().unwrap();
    }
}

#[test]
fn pending_batch_is_revisited_and_idle_restart_has_no_duplicate_route_or_scan_write() {
    let f = Fixture::new();
    let candidate = input(&f);
    let c = command(&candidate);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    let mut scan = TeamInboxScan::default();
    let pending = pump(&f, &mut scan);
    assert_eq!(
        pending.check_discovery.disposition,
        Some(CheckInboxDisposition::PendingObservation)
    );
    assert!(check_entries(&f, &recipient(&f)).is_empty());
    let record = drive(&mut checks);
    assert_eq!(record.results[0].outcome, CheckCommandOutcome::ExitZero);
    let routed = pump(&f, &mut scan);
    assert_eq!(
        routed.check_discovery.pass,
        pending.check_discovery.pass + 1
    );
    assert_eq!(
        routed.check_discovery.disposition,
        Some(CheckInboxDisposition::Routed)
    );
    let recipient = recipient(&f);
    let entry = check_entries(&f, &recipient).remove(0);
    let queued = inbox(&f).context_queued(&recipient).unwrap();
    let progress = SupervisorTriggerService::new(&f.service.store)
        .progress(&recipient)
        .unwrap();
    let head = format!("team.inbox.route.v1.{}", entry.update.update_id);
    let saved = f.service.store.load_projection(&head).unwrap().unwrap();
    let mut restart = TeamInboxScan::default();
    let duplicate = pump(&f, &mut restart);
    assert_eq!(
        duplicate.check_discovery.disposition,
        Some(CheckInboxDisposition::AlreadyRouted)
    );
    assert_eq!(inbox(&f).context_queued(&recipient).unwrap(), queued);
    assert_eq!(
        SupervisorTriggerService::new(&f.service.store)
            .progress(&recipient)
            .unwrap(),
        progress
    );
    assert_eq!(
        f.service
            .store
            .load_projection(&head)
            .unwrap()
            .unwrap()
            .value,
        saved.value
    );
    assert_eq!(check_entries(&f, &recipient).len(), 1);
}

#[test]
fn exact_observed_source_survives_finished_head_and_new_core_without_owner_restore() {
    let f = Fixture::new();
    let (request, record) = run(&f, "exit 0", Mode::Exit, false);
    let original = crate::integration_checks::authenticated_observation(
        &f.service.store,
        request.command_id,
        0,
    )
    .unwrap()
    .unwrap();
    assert_eq!(original.record().phase, IntegrationCheckPhase::Observed);
    assert_eq!(original.record().revision, record.revision - 1);
    assert!(crate::integration_checks::authenticated_observation(
        &f.service.store,
        request.command_id,
        1
    )
    .is_err());
    let authority = ExecutionAuthority::new(&f.service.store);
    let old = authority.snapshot().unwrap();
    let restarted = authority
        .begin_core(&Uuid::new_v4().to_string(), old.revision)
        .unwrap();
    let after = crate::integration_checks::authenticated_observation(
        &f.service.store,
        request.command_id,
        0,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        serde_json::to_value(original.record()).unwrap(),
        serde_json::to_value(after.record()).unwrap()
    );
    assert_eq!(original.proof().events, after.proof().events);
    let receipt = f
        .service
        .integration_check_history(
            &restarted.session,
            f.requests[0].selection.expected_project_id,
            request.command_id,
        )
        .unwrap()
        .unwrap();
    assert!(receipt.history_only);
    assert!(!receipt.execution_available);
    let routed = TeamInboxService::new(&f.service.store)
        .reconcile_check(&restarted.session, request.command_id)
        .unwrap();
    assert_eq!(routed, CheckInboxDisposition::Routed);
}

#[test]
fn changed_supervisor_preserves_exact_historical_ack_but_blocks_new_old_plan_route() {
    for routed in [false, true] {
        let f = Fixture::new();
        let (request, _) = run(&f, "exit 7", Mode::Exit, false);
        let original_recipient = recipient(&f);
        let prior = if routed {
            assert_eq!(
                inbox(&f)
                    .reconcile_check(&f.session, request.command_id)
                    .unwrap(),
                CheckInboxDisposition::Routed
            );
            Some(check_entries(&f, &original_recipient).remove(0))
        } else {
            None
        };
        let plan = PlanRegistry::new(&f.service.store)
            .snapshot(team(&f))
            .unwrap()
            .unwrap();
        PlanRegistry::new(&f.service.store)
            .execute(
                &f.session,
                &crate::plans::PlanCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: plan.revision,
                    team_id: team(&f),
                    actor: crate::plans::PlanActor::User,
                    operation: crate::plans::PlanOperation::ReplaceSupervisor {
                        supervisor_id: Uuid::new_v4(),
                        provider: plan.supervisor_provider,
                    },
                },
            )
            .unwrap();
        let changed = PlanRegistry::new(&f.service.store)
            .snapshot(team(&f))
            .unwrap()
            .unwrap();
        assert_ne!(changed.supervisor_id, original_recipient.agent_id);
        assert!(changed.supervisor_generation > original_recipient.generation);
        let result = inbox(&f)
            .reconcile_check(&f.session, request.command_id)
            .unwrap();
        assert_eq!(
            result,
            if routed {
                CheckInboxDisposition::AlreadyRouted
            } else {
                CheckInboxDisposition::HistoricalPlan
            }
        );
        if let Some(entry) = prior {
            assert_eq!(
                inbox(&f)
                    .context_entry(&original_recipient, entry.sequence)
                    .unwrap(),
                entry
            );
        } else {
            assert!(check_entries(&f, &original_recipient).is_empty());
        }
    }
}

// Verify malformed-key refusal before injecting any raw legacy commands. A raw
// command after the authenticated receipt tail deliberately makes later public
// writes fail integrity validation before reaching the malformed-key predicate.
fn assert_malformed_locator_refused(f: &Fixture, suffix: &str) {
    let key = format!("{}{suffix}", team_inbox::checks::BATCH_PREFIX);
    let command_id = Uuid::new_v4().to_string();
    let value = serde_json::json!({"locatorOnly":true});
    assert!(matches!(
        f.service.store.commit(&key, 0, &command_id, &value, &[]),
        Err(codeswitch_storage::Error::InvalidInput)
    ));
    assert!(f.service.store.load_projection(&key).unwrap().is_none());
}

// Discovery-only historical corruption, confined to this disposable DB. The
// public-writer assertions above are run before the first original is damaged.
fn insert_malformed_legacy_locator(f: &Fixture, suffix: &str) {
    let key = format!("{}{suffix}", team_inbox::checks::BATCH_PREFIX);
    let command_id = Uuid::new_v4().to_string();
    let value = serde_json::json!({"locatorOnly":true});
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
    db.execute(
        "INSERT INTO projections(projection_key, revision, value_json) VALUES (?1, 1, ?2)",
        rusqlite::params![key, value.to_string()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO commands(command_id, projection_key, request_hash, result_json, projection_json, recorded_at) VALUES (?1, ?2, ?3, ?4, ?5, '2026-10-09T00:00:00Z')",
        rusqlite::params![
            command_id,
            key,
            "0".repeat(64),
            serde_json::to_string(&codeswitch_storage::CommitResult {
                revision: 1,
                first_sequence: None,
                last_sequence: None,
                duplicate: false,
            }).unwrap(),
            value.to_string()
        ],
    )
    .unwrap();
}

#[test]
fn one_slot_immutable_key_discovery_is_fair_and_defers_new_lower_keys_to_next_pass() {
    let f = Fixture::new();
    for suffix in ["b-invalid", "d-invalid", "a-invalid"] {
        assert_malformed_locator_refused(&f, suffix);
    }
    insert_malformed_legacy_locator(&f, "b-invalid");
    insert_malformed_legacy_locator(&f, "d-invalid");
    let mut scan = TeamInboxScan::default();
    let first = pump(&f, &mut scan);
    assert_eq!(first.check_discovery.scanned_keys, 1);
    assert!(first.check_discovery.has_more);
    assert_eq!(
        first.check_discovery.issue,
        Some(CheckDiscoveryIssue::InvalidBatchKey)
    );
    insert_malformed_legacy_locator(&f, "a-invalid");
    let second = pump(&f, &mut scan);
    assert_eq!(second.check_discovery.pass, first.check_discovery.pass);
    assert!(second.check_discovery.completed_pass);
    let next = pump(&f, &mut scan);
    assert_eq!(next.check_discovery.pass, first.check_discovery.pass + 1);
    assert!(next.check_discovery.has_more);
    let middle = pump(&f, &mut scan);
    assert!(middle.check_discovery.has_more);
    let end = pump(&f, &mut scan);
    assert!(end.check_discovery.completed_pass);
    for b in [first, second, next, middle, end] {
        assert_eq!(b.check_discovery.scanned_keys, 1);
        assert!(b.trigger_scans.len() <= 4);
    }
}

#[test]
fn replaced_check_head_is_visible_unavailable_and_does_not_starve_another_key() {
    let f = Fixture::new();
    let (request, _) = run(&f, "exit 0", Mode::Exit, false);
    let key = format!("{}{}", team_inbox::checks::BATCH_PREFIX, request.command_id);
    let old = f.service.store.load_projection(&key).unwrap().unwrap();
    f.service
        .store
        .commit(
            &key,
            old.revision,
            &Uuid::new_v4().to_string(),
            &serde_json::json!({"replaced":true}),
            &[],
        )
        .unwrap();
    assert!(crate::integration_checks::authenticated_observation(
        &f.service.store,
        request.command_id,
        0
    )
    .is_err());
    assert_malformed_locator_refused(&f, "z-invalid");
    insert_malformed_legacy_locator(&f, "z-invalid");
    let mut scan = TeamInboxScan::default();
    let failed = pump(&f, &mut scan);
    assert_eq!(
        failed.check_discovery.issue,
        Some(CheckDiscoveryIssue::ObservationUnavailable)
    );
    let next = pump(&f, &mut scan);
    assert_eq!(
        next.check_discovery.issue,
        Some(CheckDiscoveryIssue::InvalidBatchKey)
    );
    assert!(check_entries(&f, &recipient(&f)).is_empty());
    assert!(crate::integration_checks::authenticated_observation(
        &f.service.store,
        Uuid::new_v4(),
        0
    )
    .is_err());
}

#[test]
fn post_observation_catalog_revocation_does_not_rewrite_sampled_original_flags() {
    let f = Fixture::new();
    let (request, record) = run(&f, "exit 0", Mode::Exit, false);
    assert!(record.results[0].current_inputs);
    let pin = &request.checks[0];
    change(
        &f,
        ProjectCheckOperation::Disable {
            check_id: pin.check_id,
            definition_revision: pin.definition_revision,
            definition_hash: pin.definition_hash.clone(),
        },
    );
    let mut scan = TeamInboxScan::default();
    assert_eq!(
        pump(&f, &mut scan).check_discovery.disposition,
        Some(CheckInboxDisposition::Routed)
    );
    let entry = check_entries(&f, &recipient(&f)).remove(0);
    let detail: serde_json::Value = serde_json::from_str(&entry.update.detail).unwrap();
    assert_eq!(detail["result"]["currentInputs"], true);
    assert_eq!(detail["result"]["candidateValidated"], false);
    assert_eq!(
        serde_json::to_value(stored(&f, &request).results).unwrap(),
        serde_json::to_value(record.results).unwrap()
    );
}

#[test]
fn fabricated_core_summary_and_foreign_recipient_cannot_supply_check_authority() {
    let f = Fixture::new();
    let (request, _) = run(&f, "exit 7", Mode::Exit, false);
    inbox(&f)
        .reconcile_check(&f.session, request.command_id)
        .unwrap();
    let original = check_entries(&f, &recipient(&f)).remove(0);
    for kind in 0..4 {
        let mut changed = original.clone();
        match kind {
            0 => changed.update.author = InboxAuthor::User,
            1 => {
                let mut d: serde_json::Value =
                    serde_json::from_str(&changed.update.detail).unwrap();
                d["result"]["outcome"] = serde_json::json!("exitZero");
                changed.update.detail = d.to_string();
            }
            2 => changed.recipient.agent_id = Uuid::new_v4(),
            _ => changed.update.source.event_kind = "toolResult".into(),
        }
        assert!(team_inbox::checks::authenticated_outcome(&f.service.store, &changed).is_err());
    }
    assert_eq!(
        team_inbox::checks::authenticated_outcome(&f.service.store, &original).unwrap(),
        Some(CheckCommandOutcome::ExitNonzero)
    );
}

#[test]
fn route_before_commit_and_lost_ack_recover_one_original_position_after_reopen() {
    for boundary in ["before-route-commit", "after-route-commit"] {
        let f = Fixture::new();
        let (request, record) = run(&f, "exit 7", Mode::Exit, false);
        let key = format!("{}{}", team_inbox::checks::BATCH_PREFIX, request.command_id);
        let original = f
            .service
            .store
            .load_command_evidence(
                &key,
                &format!("integration-check:{}:003", request.command_id),
            )
            .unwrap()
            .unwrap();
        let attempted = team_inbox::checks::with_route_fault(boundary, || {
            inbox(&f).reconcile_check(&f.session, request.command_id)
        });
        if boundary == "before-route-commit" {
            assert!(attempted.is_err());
        } else {
            assert_eq!(attempted.unwrap(), CheckInboxDisposition::AlreadyRouted);
        }
        let reopened = Store::open(&f.database, &KEY).unwrap();
        let retry = TeamInboxService::new(&reopened)
            .reconcile_check(&f.session, request.command_id)
            .unwrap();
        assert_eq!(
            retry,
            if boundary == "before-route-commit" {
                CheckInboxDisposition::Routed
            } else {
                CheckInboxDisposition::AlreadyRouted
            }
        );
        let mut scan = TeamInboxScan::default();
        pump(&f, &mut scan);
        let recipient = recipient(&f);
        let entries = check_entries(&f, &recipient);
        assert_eq!(entries.len(), 1);
        let page = SupervisorTriggerService::new(&f.service.store)
            .list(&recipient, 0, 16)
            .unwrap();
        assert_eq!(
            page.entries
                .iter()
                .flat_map(|v| &v.trigger.evidence)
                .filter(|e| e.source.event_kind == "integrationCheckProgress")
                .count(),
            1
        );
        let after = f
            .service
            .store
            .load_command_evidence(
                &key,
                &format!("integration-check:{}:003", request.command_id),
            )
            .unwrap()
            .unwrap();
        assert_eq!(after.projection, original.projection);
        assert_eq!(after.events, original.events);
        assert_eq!(
            serde_json::to_value(stored(&f, &request).results).unwrap(),
            serde_json::to_value(record.results).unwrap()
        );
    }
}

#[test]
fn competing_encrypted_connections_keep_one_route_and_trigger_membership() {
    let f = Fixture::new();
    let (request, _) = run(&f, "exit 0", Mode::Exit, false);
    let stores = [
        Store::open(&f.database, &KEY).unwrap(),
        Store::open(&f.database, &KEY).unwrap(),
    ];
    let barrier = std::sync::Barrier::new(2);
    let dispositions = std::thread::scope(|scope| {
        let threads = stores
            .iter()
            .map(|store| {
                let barrier = &barrier;
                let session = f.session.clone();
                let batch = request.command_id;
                scope.spawn(move || {
                    barrier.wait();
                    TeamInboxService::new(store)
                        .reconcile_check(&session, batch)
                        .unwrap()
                })
            })
            .collect::<Vec<_>>();
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        dispositions
            .iter()
            .filter(|d| **d == CheckInboxDisposition::Routed)
            .count(),
        1
    );
    assert_eq!(
        dispositions
            .iter()
            .filter(|d| **d == CheckInboxDisposition::AlreadyRouted)
            .count(),
        1
    );
    let mut scan = TeamInboxScan::default();
    pump(&f, &mut scan);
    pump(&f, &mut scan);
    let recipient = recipient(&f);
    assert_eq!(check_entries(&f, &recipient).len(), 1);
    let page = SupervisorTriggerService::new(&f.service.store)
        .list(&recipient, 0, 16)
        .unwrap();
    assert_eq!(
        page.entries
            .iter()
            .flat_map(|v| &v.trigger.evidence)
            .filter(|e| e.source.event_kind == "integrationCheckProgress")
            .count(),
        1
    );
}
