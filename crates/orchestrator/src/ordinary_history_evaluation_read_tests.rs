use super::*;
use crate::ordinary_history::reads::tests::Fixture;

fn read_identity(f: &Fixture, request: Uuid) -> Result<ArchiveRecordRead<RequestIdentity>> {
    f.service
        .ordinary_history_evaluation_read(&f.session, &f.blobs, f.project, request, |source| {
            Ok(source.identity)
        })
}
fn body_path(f: &Fixture, identity: &RequestIdentity) -> std::path::PathBuf {
    let ExactRequestRead::Present { turn, .. } = f
        .service
        .ordinary_history_request(&f.session, &f.blobs, f.project, identity.request_id)
        .unwrap()
    else {
        panic!("fixture original missing")
    };
    f.dir
        .path()
        .join("blobs")
        .join(format!("{}.blob", turn.body.hash))
}
#[test]
fn exact_read_retains_request_identity_independently_of_body_and_discovery() {
    for missing_body in [false, true] {
        let f = Fixture::new();
        let (identity, _) = f.live_conversation();
        if missing_body {
            std::fs::remove_file(body_path(&f, &identity)).unwrap();
        }
        let result = f.service.ordinary_history_evaluation_read(&f.session, &f.blobs, f.project, identity.request_id, |source| {
            assert_eq!(source.identity, identity);
            assert!(matches!(source.view.active, ArchiveRecordRead::Present(active) if active.record.identity == Some(identity.clone())));
            assert_eq!(matches!(source.original, Ok(ArchiveRecordRead::Present(_))), !missing_body);
            Ok(source.identity)
        }).unwrap();
        assert!(matches!(result, ArchiveRecordRead::Present(current) if current == identity));
    }
}
#[test]
fn unknown_request_never_enters_projection_or_returns_unused_authority() {
    let f = Fixture::new();
    f.live_conversation();
    let value: ArchiveRecordRead<()> = f
        .service
        .ordinary_history_evaluation_read(&f.session, &f.blobs, f.project, Uuid::new_v4(), |_| {
            panic!("unknown request cannot project")
        })
        .unwrap();
    assert!(matches!(value, ArchiveRecordRead::RecoveryRequired { .. }));
}
#[test]
fn exact_source_loss_after_projection_discards_the_entire_result() {
    for body in [false, true] {
        let f = Fixture::new();
        let (identity, _) = f.live_conversation();
        let path = body_path(&f, &identity);
        let mut projected = false;
        let value = f
            .service
            .ordinary_history_evaluation_read(
                &f.session,
                &f.blobs,
                f.project,
                identity.request_id,
                |_| {
                    projected = true;
                    // Test-only violation of the pure callback contract.
                    if body {
                        std::fs::remove_file(&path).unwrap();
                    } else {
                        f.corrupt(&format!(
                            "DELETE FROM projections WHERE projection_key='{}'",
                            identity.turn_key()
                        ));
                    }
                    Ok("must not escape")
                },
            )
            .unwrap();
        assert!(projected);
        assert!(matches!(value, ArchiveRecordRead::RecoveryRequired { .. }));
    }
}
#[test]
fn exact_current_access_is_rechecked_after_native_projection() {
    let f = Fixture::new();
    let (identity, _) = f.live_conversation();
    let value = f.service.ordinary_history_evaluation_read(
        &f.session,
        &f.blobs,
        f.project,
        identity.request_id,
        |_| {
            // Test-only damage to the actual selected-project row. The old
            // literal 'project' selected no row and exercised no access drift.
            let c = rusqlite::Connection::open(f.dir.path().join("store.db")).unwrap();
            c.pragma_update(None, "key", format!("x'{}'", "8b".repeat(32)))
                .unwrap();
            assert_eq!(
                c.execute(
                    "UPDATE projections SET revision=revision+1 WHERE projection_key=?1",
                    [crate::service::PROJECTION_KEY],
                )
                .unwrap(),
                1
            );
            Ok("stale project scope")
        },
    );
    assert!(value.is_err());
}
#[test]
fn old_core_foreign_project_and_closed_lifecycle_refuse_before_projection() {
    for variant in 0..3 {
        let f = Fixture::new();
        let (identity, _) = f.live_conversation();
        let project = if variant == 0 {
            Uuid::new_v4()
        } else {
            f.project
        };
        if variant == 1 {
            let _new = f.service.begin_execution_lifecycle().unwrap();
        }
        if variant == 2 {
            f.service.store.commit_with_inventory(
                &crate::project_lifecycle::project_lifecycle_key(f.project), 0,
                &Uuid::new_v4().to_string(),
                &serde_json::json!({"schema_version":1,"project_id":f.project,"generation":1,"state":"deleting"}),
                &[], &[], &[], &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0),
            ).unwrap();
        }
        let value: Result<ArchiveRecordRead<()>> = f.service.ordinary_history_evaluation_read(
            &f.session,
            &f.blobs,
            project,
            identity.request_id,
            |_| panic!("revoked scope cannot project"),
        );
        assert!(value.is_err());
    }
}
#[test]
fn repeated_actual_metadata_reads_share_one_sticky_budget_with_original_bodies() {
    let f = Fixture::new();
    let (identity, _) = f.live_conversation();
    f.service
        .store
        .commit(
            "evaluation.read.budget",
            0,
            "evaluation.read.budget",
            &serde_json::json!({"body":"x".repeat(700_000)}),
            &[],
        )
        .unwrap();
    let mut projected = false;
    let value = f.service.ordinary_history_evaluation_read(
        &f.session,
        &f.blobs,
        f.project,
        identity.request_id,
        |_| {
            projected = true;
            // Actual Store copies spend the same budget; even a callback swallowing
            // the refusal cannot publish its partially produced result.
            let mut refused = false;
            for _ in 0..64 {
                if f.service
                    .store
                    .load_projection("evaluation.read.budget")
                    .is_err()
                {
                    refused = true;
                    break;
                }
            }
            assert!(refused);
            Ok("over budget result")
        },
    );
    assert!(projected);
    assert!(matches!(value, Err(Error::Persistence(_))));
}
#[test]
fn exact_original_status_remains_read_only_on_repeated_inspection() {
    let f = Fixture::new();
    let (identity, _) = f.live_conversation();
    for _ in 0..3 {
        assert!(
            matches!(read_identity(&f, identity.request_id).unwrap(), ArchiveRecordRead::Present(current) if current == identity)
        );
    }
    let guard = f.service.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.service
            .store
            .inspect_request_claim(f.project, identity.request_id)
            .unwrap(),
        codeswitch_storage::RequestClaimInspection::Occupied { .. }
    ));
    f.service.store.validate_dispatch_guard(&guard).unwrap();
}
#[test]
fn repeated_source_body_charge_precedes_missing_file_even_after_sql_reads() {
    use codeswitch_storage::ordinary_archive::ArchiveRecordChange;
    let f = Fixture::new();
    let (identity, _) = f.live_conversation();
    let gate = f.service.store.dispatch_guard().unwrap();
    let ArchiveRecordRead::Present(header) = f
        .service
        .store
        .read_archive_conversation(&gate, &f.blobs, f.project, identity.conversation_id)
        .unwrap()
    else {
        panic!("header missing")
    };
    let body = f.blobs.put(&vec![b'x'; 2 * 1024 * 1024]).unwrap();
    let body_path = f
        .dir
        .path()
        .join("blobs")
        .join(format!("{}.blob", body.hash));
    f.service
        .store
        .publish_archive_update(
            &gate,
            &f.blobs,
            Uuid::new_v4(),
            identity.request_id,
            f.project,
            &[ArchiveRecordChange::Conversation {
                expected_revision: header.revision,
                record: codeswitch_storage::ordinary_archive::IndexedConversationRecord {
                    body,
                    ..header.record
                },
            }],
            &[],
        )
        .unwrap();
    drop(gate);
    f.service
        .store
        .commit(
            "evaluation.body.budget",
            0,
            "evaluation.body.budget",
            &serde_json::json!({"body":"x".repeat(700_000)}),
            &[],
        )
        .unwrap();
    let mut projected = false;
    let mut sql_reads = 0usize;
    let started = std::time::Instant::now();
    let value = f.service.ordinary_history_evaluation_read(
        &f.session,
        &f.blobs,
        f.project,
        identity.request_id,
        |_| {
            projected = true;
            // Two actual 2 MiB header reads +39 actual 700 KB SQL values
            // leave less than the next 2 MiB ciphertext. This leaves more
            // room for the compound reader's charged metadata than the old
            // two 1 MiB +44-row premise, without changing either read limit.
            for _ in 0..39 {
                f.service
                    .store
                    .load_projection("evaluation.body.budget")
                    .unwrap_or_else(|error| {
                        panic!(
                            "SQL read {} refused: {error}; elapsed_ms={}",
                            sql_reads + 1,
                            started.elapsed().as_millis()
                        )
                    })
                    .unwrap();
                sql_reads += 1;
            }
            std::fs::remove_file(&body_path).unwrap();
            Ok("repeated bytes cannot bypass budget")
        },
    );
    assert!(projected);
    assert_eq!(sql_reads, 39);
    assert!(
        matches!(&value, Err(Error::Persistence(_))),
        "SQL reads={sql_reads}; elapsed_ms={}; result={value:?}",
        started.elapsed().as_millis()
    );
}
