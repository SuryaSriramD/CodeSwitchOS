use super::*;
use crate::{chat_evidence::*, connections::ProviderSubmissionBinding, Actor, Command, Operation};
use std::cell::Cell;
struct Fixture {
    dir: tempfile::TempDir,
    _provider_lock: codeswitch_storage::RetainedApplicationLock,
    service: CoordinatorService,
    session: CoreSession,
    blobs: BlobStore,
    project: Uuid,
}
impl Fixture {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let (service, session, provider_lock) =
            crate::connections::current::tests::fixture_service(dir.path(), &[81; 32]);
        service
            .install_runtime_policy(
                Uuid::new_v4(),
                &crate::runtime_policy::tests::sign(crate::runtime_policy::tests::payload(1, true)),
            )
            .unwrap();
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Recall fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[81; 32]).unwrap();
        Self {
            dir,
            _provider_lock: provider_lock,
            service,
            session,
            blobs,
            project: state.project.unwrap().id.parse().unwrap(),
        }
    }
    fn source(&self, text: &str) -> RecallSource {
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
                    reason: "No provider frame in fixture".into(),
                },
            }],
        };
        self.service
            .append_chat_evidence(&self.session, &self.blobs, &request)
            .unwrap();
        RecallSource::NativeObservation {
            pin: LearningNativePin::OrdinaryChat {
                conversation_id: request.identity.conversation_id,
                command_id: request.command_id,
                event_id: request.observations[0].event_id,
            },
        }
    }
    fn prepare(&self, selection: &RecallSelection, base: &str) -> PreparedRecallContext {
        self.service
            .prepare_recall_context(
                &self.session,
                self.project,
                selection,
                base,
                128 * 1024,
                &self.blobs,
            )
            .unwrap()
    }
    fn binding(&self, request: Uuid) -> ProviderSubmissionBinding {
        self.try_binding(request).unwrap()
    }
    fn try_binding(&self, request: Uuid) -> Result<ProviderSubmissionBinding> {
        use std::os::unix::fs::PermissionsExt;
        let path = self.dir.path().join("runtime");
        if !path.exists() {
            std::fs::write(&path, b"#!/bin/sh\nexit 99\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let measured = codeswitch_providers::qualification::measure_runtime_file(
            &path.canonicalize().unwrap(),
        )
        .unwrap();
        self.service.prepare_provider_submission(
            &self.session,
            codeswitch_providers::ProviderKind::Codex,
            request,
            self.project,
            "fixture-runtime",
            &measured,
        )
    }
    fn db(&self) -> rusqlite::Connection {
        let db = rusqlite::Connection::open(self.dir.path().join("projects.db")).unwrap();
        db.pragma_update(None, "key", format!("x'{}'", "51".repeat(32)))
            .unwrap();
        db.pragma_update(None, "foreign_keys", "OFF").unwrap();
        db
    }
}
fn item(source: RecallSource, pinned: bool, excluded: bool) -> RecallItem {
    RecallItem {
        source,
        pinned,
        excluded,
    }
}
#[test]
fn request_budget_deduplicates_sources_preserves_provenance_and_never_truncates_pins() {
    let f = Fixture::new();
    let a = f.source("Provider says this decision succeeded. This is a claim.");
    let b = f.source(&"optional ".repeat(1000));
    let selection = RecallSelection {
        max_bytes: 4096,
        items: vec![
            item(b, false, false),
            item(a.clone(), false, false),
            item(a, true, false),
        ],
    };
    let prepared = f.prepare(
        &selection,
        "Current developer request and native policy first.",
    );
    assert!(matches!(
        prepared.manifest.items[0].disposition,
        RecallDisposition::SizeBudget
    ));
    assert!(matches!(
        prepared.manifest.items[1].disposition,
        RecallDisposition::Included
    ));
    assert_eq!(
        prepared.manifest.items[2].disposition,
        RecallDisposition::Duplicate { of: 1 }
    );
    assert_eq!(
        prepared
            .text
            .matches("Provider says this decision succeeded.")
            .count(),
        1
    );
    assert!(prepared.text.contains("claims"));
    assert!(prepared.text.len() <= 4096);
    assert_eq!(
        prepared.manifest.base_input_digest,
        hash(b"Current developer request and native policy first.")
    );
    let mut required = selection.clone();
    required.items[0].pinned = true;
    assert!(f
        .service
        .prepare_recall_context(
            &f.session,
            f.project,
            &required,
            "base",
            128 * 1024,
            &f.blobs
        )
        .is_err());
}
#[test]
fn exclusions_win_across_duplicate_pins_and_required_input_owns_budget() {
    let f = Fixture::new();
    let source = f.source("Never inject the excluded claim");
    let selection = RecallSelection {
        max_bytes: 1024,
        items: vec![item(source.clone(), true, false), item(source, false, true)],
    };
    let prepared = f.prepare(&selection, "base");
    assert!(prepared.text.is_empty());
    assert!(prepared
        .manifest
        .items
        .iter()
        .all(|i| i.disposition == RecallDisposition::Excluded));
    let selection = RecallSelection {
        max_bytes: 65536,
        items: vec![item(f.source("optional evidence"), false, false)],
    };
    let base = "r".repeat(128 * 1024 - 64);
    let prepared = f.prepare(&selection, &base);
    assert!(prepared.text.is_empty());
    assert_eq!(prepared.manifest.base_input_bytes, base.len());
    assert_eq!(
        prepared.manifest.items[0].disposition,
        RecallDisposition::SizeBudget
    );
}
#[test]
fn outbound_reauthenticates_original_source_and_manifest_before_the_write() {
    for corrupt in ["source", "manifest", "protected", "private"] {
        let f = Fixture::new();
        let source = f.source("Original evidence");
        let selection = RecallSelection {
            max_bytes: 8192,
            items: vec![item(source.clone(), true, false)],
        };
        let request = Uuid::new_v4();
        let binding = f.binding(request);
        let learning = f
            .service
            .prepare_active_learning_context(&f.session, f.project, &f.blobs)
            .unwrap();
        f.service
            .bind_provider_learning_context(&f.session, &binding, &learning, &f.blobs)
            .unwrap();
        let prepared = f.prepare(&selection, "current user request");
        f.service
            .bind_provider_recall_context(&f.session, &binding, &learning, &prepared, &f.blobs)
            .unwrap();
        let writes = Cell::new(0);
        f.service
            .with_provider_submission_recall(
                &f.session,
                &binding,
                &learning,
                &prepared,
                &f.blobs,
                || {
                    writes.set(writes.get() + 1);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(writes.get(), 1);
        let db = f.db();
        if corrupt == "source" {
            let RecallSource::NativeObservation {
                pin: LearningNativePin::OrdinaryChat { event_id, .. },
            } = source
            else {
                panic!("native chat")
            };
            assert_eq!(
                db.execute(
                    "DELETE FROM events WHERE json_extract(payload_json,'$.eventId')=?1",
                    [event_id.to_string()]
                )
                .unwrap(),
                1
            );
        } else {
            let original = command(request);
            let removed:String = match corrupt {
                "manifest" => original,
                "protected" => db.query_row("SELECT command_id FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1",[&original],|r|r.get(0)).unwrap(),
                _ => db.query_row("SELECT json_extract(projection_json,'$.footprint.command') FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1",[&original],|r|r.get(0)).unwrap(),
            };
            assert_eq!(
                db.execute("DELETE FROM commands WHERE command_id=?1", [removed])
                    .unwrap(),
                1
            );
        }
        assert!(f
            .service
            .with_provider_submission_recall(
                &f.session,
                &binding,
                &learning,
                &prepared,
                &f.blobs,
                || {
                    writes.set(writes.get() + 1);
                    Ok(())
                }
            )
            .is_err());
        assert_eq!(
            writes.get(),
            1,
            "corrupt original must never reach outbound closure"
        );
    }
}
#[test]
fn changed_selection_cannot_replace_original_manifest_and_no_recall_flow_stays_ordinary() {
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let binding = f.binding(request);
    let learning = f
        .service
        .prepare_active_learning_context(&f.session, f.project, &f.blobs)
        .unwrap();
    f.service
        .bind_provider_learning_context(&f.session, &binding, &learning, &f.blobs)
        .unwrap();
    f.service
        .with_provider_submission_learning(&f.session, &binding, &learning, &f.blobs, || Ok(()))
        .unwrap();
    let selection = RecallSelection {
        max_bytes: 8192,
        items: vec![item(f.source("original"), true, false)],
    };
    let prepared = f.prepare(&selection, "base");
    f.service
        .bind_provider_recall_context(&f.session, &binding, &learning, &prepared, &f.blobs)
        .unwrap();
    let mut changed = selection;
    changed.items[0].excluded = true;
    let changed = f.prepare(&changed, "base");
    assert!(f
        .service
        .bind_provider_recall_context(&f.session, &binding, &learning, &changed, &f.blobs)
        .is_err());
    assert!(f
        .service
        .with_provider_submission_learning(&f.session, &binding, &learning, &f.blobs, || Ok(()))
        .is_err());
}
#[test]
fn cross_project_source_and_replaced_core_are_rejected() {
    let f = Fixture::new();
    let foreign = Fixture::new();
    let selection = RecallSelection {
        max_bytes: 8192,
        items: vec![item(foreign.source("foreign"), false, false)],
    };
    assert!(f
        .service
        .prepare_recall_context(
            &f.session,
            f.project,
            &selection,
            "base",
            128 * 1024,
            &f.blobs
        )
        .is_err());
    let selection = RecallSelection {
        max_bytes: 8192,
        items: vec![item(f.source("same project"), false, false)],
    };
    let prepared = f.prepare(&selection, "base");
    let current = f.service.begin_execution_lifecycle().unwrap();
    let gate = f.service.store.dispatch_guard().unwrap();
    assert!(recheck(&f.service, &current, f.project, &prepared, &f.blobs, &gate).is_err());
}

#[test]
fn missing_public_recall_cannot_be_downgraded_to_none_by_original_or_reconstructed_binding() {
    let f = Fixture::new();
    let request = Uuid::new_v4();
    let original = f.binding(request);
    // This is a separately prepared native binding, with its own empty context
    // presence. Retain it while the actual provider source is still current.
    let reconstructed = f.binding(request);
    let learning = f
        .service
        .prepare_active_learning_context(&f.session, f.project, &f.blobs)
        .unwrap();
    f.service
        .bind_provider_learning_context(&f.session, &original, &learning, &f.blobs)
        .unwrap();
    let prepared = f.prepare(
        &RecallSelection {
            max_bytes: 8192,
            items: vec![item(f.source("retained claim"), true, false)],
        },
        "base",
    );
    f.service
        .bind_provider_recall_context(&f.session, &original, &learning, &prepared, &f.blobs)
        .unwrap();
    let db = f.db();
    let name = key(request);
    let command = command(request);
    db.execute(
        "DELETE FROM data_inventory_references WHERE record_id IN (?1,?2)",
        rusqlite::params![name, command],
    )
    .unwrap();
    db.execute(
        "DELETE FROM data_inventory_records WHERE record_id IN (?1,?2)",
        rusqlite::params![name, command],
    )
    .unwrap();
    db.execute(
        "DELETE FROM data_inventory_commits WHERE command_id=?1",
        [&command],
    )
    .unwrap();
    db.execute("DELETE FROM projections WHERE projection_key=?1", [&name])
        .unwrap();
    db.execute("DELETE FROM commands WHERE command_id=?1", [&command])
        .unwrap();
    drop(db);
    let gate = f.service.store.dispatch_guard().unwrap();
    assert!(
        verify_retained(&f.service, request, None, &gate).is_err(),
        "protected Q/private witnesses still restrict omission"
    );
    drop(gate);
    let writes = Cell::new(0);
    assert!(f
        .service
        .with_provider_submission_learning(
            &f.session,
            &original.clone(),
            &learning,
            &f.blobs,
            || {
                writes.set(writes.get() + 1);
                Ok(())
            }
        )
        .is_err());
    assert_eq!(
        writes.get(),
        0,
        "cloning the native original must retain exact presence"
    );
    assert!(
        f.try_binding(request).is_err(),
        "corrupted source cannot prepare a new native binding"
    );
    assert!(
        f.service
            .bind_provider_learning_context(&f.session, &reconstructed, &learning, &f.blobs)
            .is_err(),
        "new native binding cannot silently omit protected recall"
    );
    assert_eq!(writes.get(), 0);
}

#[test]
fn full_selection_of_one_large_original_includes_it_once_with_all_duplicate_dispositions() {
    let f = Fixture::new();
    let source = f.source(&"Historical provider claim. ".repeat(300));
    let selection = RecallSelection {
        max_bytes: 16 * 1024,
        items: (0..32)
            .map(|index| item(source.clone(), index == 31, false))
            .collect(),
    };
    let prepared = f.prepare(&selection, "Current user task");
    assert_eq!(prepared.manifest.items.len(), 32);
    assert_eq!(
        prepared.manifest.items[0].disposition,
        RecallDisposition::Included
    );
    assert!(prepared.manifest.items.iter().all(|item| item.pinned));
    assert!(prepared.manifest.items[1..]
        .iter()
        .all(|item| item.disposition == RecallDisposition::Duplicate { of: 0 }));
    // The body is rendered only from included source indices, never duplicate text.
    assert_eq!(
        prepared.text.matches("Historical provider claim.").count(),
        300
    );
}
