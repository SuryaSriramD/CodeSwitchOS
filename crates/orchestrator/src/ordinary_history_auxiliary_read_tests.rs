use super::*;
use crate::ordinary_history::reads::tests::Fixture;
use codeswitch_storage::ordinary_archive::{
    ArchiveDomainRecord, ArchiveRecordChange, MAX_BODY_BYTES,
};

fn read(f: &Fixture, id: Uuid) -> Result<ArchiveRecordRead<Vec<u8>>> {
    f.service.ordinary_history_auxiliary_read(
        &f.session,
        &f.blobs,
        f.project,
        ArchiveDomainKind::Handoff,
        id,
        |source| Ok(source.body.clone()),
    )
}
fn source(f: &Fixture, id: Uuid) -> ArchiveDomainView {
    match f
        .service
        .ordinary_history_domain(
            &f.session,
            &f.blobs,
            f.project,
            ArchiveDomainKind::Handoff,
            id,
        )
        .unwrap()
    {
        ArchiveRecordRead::Present(value) => value,
        _ => panic!("expected original domain"),
    }
}
#[test]
fn exact_domain_projection_is_independent_of_original_turn_and_discovery() {
    let f = Fixture::new();
    let (original, id) = f.live_conversation();
    f.corrupt(&format!(
        "DELETE FROM projections WHERE projection_key='{}'; DELETE FROM ordinary_archive_turns",
        original.turn_key()
    ));
    assert!(
        matches!(read(&f,id).unwrap(), ArchiveRecordRead::Present(body) if body == br#"{"source":"exact domain"}"#)
    );
}
#[test]
fn missing_original_body_never_enters_projection() {
    let f = Fixture::new();
    let (_, id) = f.live_conversation();
    let reference = source(&f, id).record.body;
    std::fs::remove_file(
        f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", reference.hash)),
    )
    .unwrap();
    let result: ArchiveRecordRead<()> = f
        .service
        .ordinary_history_auxiliary_read(
            &f.session,
            &f.blobs,
            f.project,
            ArchiveDomainKind::Handoff,
            id,
            |_| panic!("missing body cannot project"),
        )
        .unwrap();
    assert!(matches!(result, ArchiveRecordRead::RecoveryRequired { .. }));
}
#[test]
fn source_lost_during_pure_projection_discards_its_result() {
    for lose_body in [true, false] {
        let f = Fixture::new();
        let (_, id) = f.live_conversation();
        let mut projected = false;
        let result = f
            .service
            .ordinary_history_auxiliary_read(
                &f.session,
                &f.blobs,
                f.project,
                ArchiveDomainKind::Handoff,
                id,
                |original| {
                    projected = true;
                    // Explicit test-only violation of the pure projection contract.
                    if lose_body {
                        std::fs::remove_file(
                            f.dir
                                .path()
                                .join("blobs")
                                .join(format!("{}.blob", original.record.body.hash)),
                        )
                        .unwrap();
                    } else {
                        f.corrupt(&format!(
                            "DELETE FROM projections WHERE projection_key='{}'",
                            original.record.key()
                        ));
                    }
                    Ok("must not escape")
                },
            )
            .unwrap();
        assert!(projected);
        assert!(matches!(result, ArchiveRecordRead::RecoveryRequired { .. }));
    }
}
#[test]
fn foreign_selection_deletion_and_old_core_refuse_before_projection() {
    for change in ["project", "id", "kind", "deleting", "deleted", "core"] {
        let f = Fixture::new();
        let (_, id) = f.live_conversation();
        let project = if change == "project" {
            Uuid::new_v4()
        } else {
            f.project
        };
        let selected = if change == "id" { Uuid::new_v4() } else { id };
        let kind = if change == "kind" {
            ArchiveDomainKind::SourceSettlement
        } else {
            ArchiveDomainKind::Handoff
        };
        if change == "core" {
            f.service.begin_execution_lifecycle().unwrap();
        }
        if matches!(change, "deleting" | "deleted") {
            f.service.store.commit_with_inventory(&crate::project_lifecycle::project_lifecycle_key(f.project),0,&Uuid::new_v4().to_string(),
                &serde_json::json!({"schema_version":1,"project_id":f.project,"generation":1,"state":change}), &[],&[],&[],
                &codeswitch_storage::CommitInventory::project(&f.project.to_string(),0)).unwrap();
        }
        let result: Result<ArchiveRecordRead<()>> = f.service.ordinary_history_auxiliary_read(
            &f.session,
            &f.blobs,
            project,
            kind,
            selected,
            |_| panic!("wrong source: {change}"),
        );
        assert!(
            !matches!(result, Ok(ArchiveRecordRead::Present(_))),
            "{change}"
        );
    }
}
#[test]
fn access_loss_during_projection_discards_result_without_writes() {
    let f = Fixture::new();
    let (_, id) = f.live_conversation();
    let mut projected = false;
    let result = f.service.ordinary_history_auxiliary_read(
        &f.session,
        &f.blobs,
        f.project,
        ArchiveDomainKind::Handoff,
        id,
        |_| {
            projected = true;
            // The authenticated catalogue cannot silently become an empty scope.
            f.corrupt("DELETE FROM projections WHERE projection_key='desktop.active-project.v1'");
            Ok(())
        },
    );
    assert!(projected);
    assert!(!matches!(result, Ok(ArchiveRecordRead::Present(_))));
}
#[test]
fn shared_sql_and_repeated_body_budget_refuses_before_last_file_open() {
    let f = Fixture::new();
    let (request, id) = f.live_conversation();
    let original = source(&f, id);
    let mut bytes = vec![b'a'; MAX_BODY_BYTES as usize];
    bytes[0] = b'"';
    *bytes.last_mut().unwrap() = b'"';
    let body = f.blobs.put(&bytes).unwrap();
    drop(bytes);
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        f.service
            .store
            .publish_archive_update(
                &gate,
                &f.blobs,
                Uuid::new_v4(),
                request.request_id,
                f.project,
                &[ArchiveRecordChange::Domain {
                    expected_revision: original.revision,
                    record: ArchiveDomainRecord {
                        body: body.clone(),
                        ..original.record
                    },
                }],
                &[],
            )
            .unwrap();
    }
    f.service
        .store
        .commit(
            "auxiliary.read.budget",
            0,
            "auxiliary.read.budget",
            &serde_json::json!({"value":"x".repeat(700_000)}),
            &[],
        )
        .unwrap();
    let mut projected = false;
    let result = f.service.ordinary_history_auxiliary_read(
        &f.session,
        &f.blobs,
        f.project,
        ArchiveDomainKind::Handoff,
        id,
        |_| {
            projected = true;
            // Spend the same budget on real SQL text; none of these reads opens a
            // second gate. Production projectors do not access Store themselves.
            for _ in 0..24 {
                f.service
                    .store
                    .load_projection("auxiliary.read.budget")
                    .unwrap()
                    .unwrap();
            }
            std::fs::remove_file(
                f.dir
                    .path()
                    .join("blobs")
                    .join(format!("{}.blob", body.hash)),
            )
            .unwrap();
            Ok(())
        },
    );
    assert!(projected);
    // Opening before charging would yield ContentUnavailable instead.
    assert!(
        matches!(result,Err(Error::Persistence(message)) if message==codeswitch_storage::Error::InvalidInput.to_string())
    );
}
