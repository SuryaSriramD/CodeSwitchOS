use super::*;
use codeswitch_storage::ordinary_archive::{
    ActiveTurnRecord, ArchiveBodyView, ArchiveTurnPage, CatalogMetadata, IndexedConversationRecord,
    IndexedTurnRecord, RedactionReason, RedactionTombstone, TurnRecord, INDEXED_RECORD_FORMAT,
};
use serde_json::json;

struct Fixture {
    query: OrdinaryHistoryRequest,
    identity: RequestIdentity,
    epoch: Uuid,
    body: Vec<u8>,
}
impl Fixture {
    fn new() -> Self {
        let identity = RequestIdentity {
            project_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            request_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            descriptor_digest: "a".repeat(64),
        };
        let query = OrdinaryHistoryRequest {
            project_id: identity.project_id,
            conversation_id: identity.conversation_id,
            original_request_id: Some(identity.request_id),
            limit: 10,
            cursor: None,
        };
        let body = bytes(&json!({"id":identity.turn_id,"commandId":identity.request_id,"prompt":"exact original","phase":"completed","events":[],"usage":null,"error":null})).unwrap();
        Self {
            query,
            identity,
            epoch: Uuid::new_v4(),
            body,
        }
    }
    fn metadata(&self) -> ProtectedRequestRecord {
        ProtectedRequestRecord {
            format: 1,
            identity: self.identity.clone(),
            provenance: RequestProvenance::FrozenJournal {
                manifest_digest: "b".repeat(64),
                source_revision: 1,
                source_digest: "c".repeat(64),
            },
            publication_digest: None,
        }
    }
    fn exact(&self) -> ExactRequestRead {
        ExactRequestRead::Present {
            request: self.metadata(),
            turn: TurnRecord {
                format: 1,
                identity: self.identity.clone(),
                body: blob(&self.body),
            },
            body: self.body.clone(),
        }
    }
    fn turn(&self) -> ArchiveTurnView {
        ArchiveTurnView {
            record: IndexedTurnRecord {
                format: INDEXED_RECORD_FORMAT,
                identity: self.identity.clone(),
                body: blob(&self.body),
                ordinal: 1,
                closed: true,
            },
            body: self.body.clone(),
            revision: 3,
        }
    }
    fn active(&self, held: bool) -> ArchiveRecordRead<ArchiveActiveTurnView> {
        ArchiveRecordRead::Present(ArchiveActiveTurnView {
            record: ActiveTurnRecord {
                format: INDEXED_RECORD_FORMAT,
                project_id: self.identity.project_id,
                conversation_id: self.identity.conversation_id,
                identity: held.then(|| self.identity.clone()),
            },
            epoch: self.epoch,
            lifecycle_revision: 0,
            revision: 2,
        })
    }
    fn content(&self) -> OrdinaryHistoryContent {
        let body = bytes(&json!({"id":self.identity.conversation_id,"projectId":self.identity.project_id,"title":"History","updatedAt":9})).unwrap();
        OrdinaryHistoryContent {
            conversation: ArchiveBodyView {
                record: IndexedConversationRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: self.identity.project_id,
                    conversation_id: self.identity.conversation_id,
                    body: blob(&body),
                    catalog: CatalogMetadata {
                        title: "History".into(),
                        provider: ArchiveProvider::Codex,
                        updated_at: 9,
                        phase: Some(ArchivePhase::Completed),
                        needs_attention: false,
                    },
                    first_turn: Some(self.identity.clone()),
                    last_turn_ordinal: 1,
                    closed_through_ordinal: 1,
                    redaction_generation: 1,
                },
                body,
                revision: 4,
                epoch: self.epoch,
                lifecycle_revision: 0,
            },
            latest: ArchiveLatestTurnView {
                turn: Some(self.turn()),
                epoch: self.epoch,
                lifecycle_revision: 0,
                conversation_revision: 4,
            },
            history: ArchiveTurnPage {
                turns: vec![self.turn()],
                through_ordinal: 1,
                next_cursor: None,
            },
        }
    }
    fn view(&self) -> OrdinaryHistoryView {
        OrdinaryHistoryView {
            project_id: self.query.project_id,
            conversation_id: self.query.conversation_id,
            active: self.active(true),
            active_request: Some(Ok(self.exact())),
            requested: Some(Ok(self.exact())),
            content: Ok(ArchiveRecordRead::Present(self.content())),
        }
    }
}
fn blob(body: &[u8]) -> codeswitch_storage::BlobRef {
    codeswitch_storage::BlobRef {
        hash: format!("{:x}", Sha256::digest(body)),
        size: body.len() as u64,
    }
}
fn unavailable() -> codeswitch_orchestrator::Error {
    codeswitch_orchestrator::Error::Persistence("private diagnostic not a renderer message".into())
}
fn available<T>(observation: Observation<T>) -> T {
    match observation {
        Observation::Available(value) => value,
        _ => panic!("available observation"),
    }
}
fn request_turn(observation: RequestObservation) -> Turn {
    match available(observation.content) {
        RequestContent::Turn(turn) => *turn,
        RequestContent::Redacted => panic!("turn body"),
    }
}
#[test]
fn operation_identities_and_exact_bodies_survive_page_read_failure() {
    let fixture = Fixture::new();
    let mut view = fixture.view();
    view.content = Err(unavailable());
    let projected = project(&fixture.query, view).unwrap();
    let active = available(projected.active);
    assert_eq!(active.identity, Some(fixture.identity.clone()));
    assert_eq!(
        request_turn(active.request.unwrap()).command_id,
        fixture.identity.request_id.to_string()
    );
    assert_eq!(
        request_turn(projected.requested.unwrap()).command_id,
        fixture.identity.request_id.to_string()
    );
    assert!(matches!(
        projected.history,
        Observation::RecoveryRequired(ProjectionRecovery::ReadUnavailable)
    ));
}
#[test]
fn terminal_phase_never_erases_an_independently_held_active_identity() {
    let fixture = Fixture::new();
    let projected = project(&fixture.query, fixture.view()).unwrap();
    let active = available(projected.active);
    assert!(active.identity.is_some());
    assert_eq!(
        request_turn(active.request.unwrap()).phase,
        Phase::Completed
    );
    let window = available(projected.history);
    assert!(window.header.turns.is_empty());
    assert_eq!(window.closed_turns.len(), 1);
    assert!(window.latest_turn.is_some());
}
#[test]
fn bad_active_body_preserves_authenticated_active_and_request_identity() {
    let fixture = Fixture::new();
    let mut view = fixture.view();
    let ExactRequestRead::Present {
        request,
        turn,
        mut body,
    } = fixture.exact()
    else {
        unreachable!()
    };
    body.push(b' ');
    view.active_request = Some(Ok(ExactRequestRead::Present {
        request,
        turn,
        body,
    }));
    let projected = project(&fixture.query, view).unwrap();
    let active = available(projected.active);
    assert_eq!(active.identity, Some(fixture.identity.clone()));
    let request = active.request.unwrap();
    assert_eq!(request.identity, Some(fixture.identity));
    assert!(matches!(
        request.content,
        Observation::RecoveryRequired(ProjectionRecovery::InvalidContent)
    ));
    assert!(matches!(
        projected.requested.unwrap().content,
        Observation::Available(RequestContent::Turn(_))
    ));
}
#[test]
fn visible_page_never_repairs_a_failed_exact_request_dto() {
    let fixture = Fixture::new();
    let mut view = fixture.view();
    let ExactRequestRead::Present {
        request,
        mut turn,
        body,
    } = fixture.exact()
    else {
        unreachable!()
    };
    let mut value: Value = serde_json::from_slice(&body).unwrap();
    value["commandId"] = json!(Uuid::new_v4());
    let body = bytes(&value).unwrap();
    turn.body = blob(&body);
    view.requested = Some(Ok(ExactRequestRead::Present {
        request,
        turn,
        body,
    }));
    let projected = project(&fixture.query, view).unwrap();
    assert_eq!(available(projected.history).closed_turns.len(), 1);
    let requested = projected.requested.unwrap();
    assert_eq!(requested.identity, Some(fixture.identity));
    assert!(matches!(
        requested.content,
        Observation::RecoveryRequired(ProjectionRecovery::InvalidContent)
    ));
}
#[test]
fn exact_nonoccupancy_and_retained_input_stay_recovery_only() {
    let fixture = Fixture::new();
    let mut view = fixture.view();
    view.requested = Some(Ok(ExactRequestRead::RecoveryRequired {
        reason: RecoveryReason::RequestNotOccupied,
    }));
    let request = project(&fixture.query, view).unwrap().requested.unwrap();
    assert_eq!(request.request_id, fixture.identity.request_id);
    assert!(request.identity.is_none());
    assert!(matches!(
        request.content,
        Observation::RecoveryRequired(ProjectionRecovery::Archive(
            RecoveryReason::RequestNotOccupied
        ))
    ));
    let mut view = fixture.view();
    let ExactRequestRead::Present {
        mut request,
        turn,
        body,
    } = fixture.exact()
    else {
        unreachable!()
    };
    request.provenance = RequestProvenance::RetainedInput {
        manifest_digest: "b".repeat(64),
        stage_revision: 1,
        source_digest: "c".repeat(64),
    };
    view.requested = Some(Ok(ExactRequestRead::Present {
        request,
        turn,
        body,
    }));
    let request = project(&fixture.query, view).unwrap().requested.unwrap();
    assert_eq!(request.identity, Some(fixture.identity));
    assert!(matches!(
        request.content,
        Observation::RecoveryRequired(ProjectionRecovery::Archive(
            RecoveryReason::RetainedInputNotAccepted
        ))
    ));
}
#[test]
fn redaction_keeps_original_identity_without_reconstructing_a_turn() {
    let fixture = Fixture::new();
    let mut view = fixture.view();
    view.requested = Some(Ok(ExactRequestRead::Redacted {
        request: fixture.metadata(),
        tombstone: RedactionTombstone {
            format: 1,
            identity: fixture.identity.clone(),
            lifecycle_generation: 1,
            lifecycle_revision: 1,
            lifecycle_command_id: Uuid::new_v4().to_string(),
            reason: RedactionReason::ProjectDeletion,
        },
    }));
    let request = project(&fixture.query, view).unwrap().requested.unwrap();
    assert_eq!(request.identity, Some(fixture.identity));
    assert!(matches!(
        request.content,
        Observation::Available(RequestContent::Redacted)
    ));
}
#[test]
fn foreign_exact_identity_is_not_adopted_as_the_original_active_owner() {
    let fixture = Fixture::new();
    let mut view = fixture.view();
    let ExactRequestRead::Present {
        mut request,
        turn,
        body,
    } = fixture.exact()
    else {
        unreachable!()
    };
    request.identity.project_id = Uuid::new_v4();
    view.active_request = Some(Ok(ExactRequestRead::Present {
        request,
        turn,
        body,
    }));
    let active = available(project(&fixture.query, view).unwrap().active);
    assert_eq!(active.identity, Some(fixture.identity.clone()));
    let request = active.request.unwrap();
    assert_eq!(request.identity, Some(fixture.identity));
    assert!(matches!(
        request.content,
        Observation::RecoveryRequired(ProjectionRecovery::InconsistentObservation)
    ));
}
#[test]
fn unavailable_active_observation_is_distinct_from_authenticated_empty_pointer() {
    let fixture = Fixture::new();
    let mut view = fixture.view();
    view.active = ArchiveRecordRead::RecoveryRequired {
        reason: RecoveryReason::AuthenticationUnavailable,
    };
    view.active_request = None;
    let projected = project(&fixture.query, view).unwrap();
    assert!(matches!(
        projected.active,
        Observation::RecoveryRequired(ProjectionRecovery::Archive(
            RecoveryReason::AuthenticationUnavailable
        ))
    ));
    assert!(matches!(projected.history, Observation::Available(_)));
    let mut view = fixture.view();
    view.active = fixture.active(false);
    view.active_request = None;
    let active = available(project(&fixture.query, view).unwrap().active);
    assert!(active.identity.is_none() && active.request.is_none());
    let mut view = fixture.view();
    view.active = fixture.active(false);
    assert!(matches!(
        project(&fixture.query, view).unwrap().active,
        Observation::RecoveryRequired(ProjectionRecovery::InconsistentObservation)
    ));
}
#[test]
fn content_snapshot_mismatch_does_not_discard_independent_active_observation() {
    let fixture = Fixture::new();
    let mut view = fixture.view();
    let mut content = fixture.content();
    content.conversation.epoch = Uuid::new_v4();
    view.content = Ok(ArchiveRecordRead::Present(content));
    let projected = project(&fixture.query, view).unwrap();
    assert_eq!(available(projected.active).identity, Some(fixture.identity));
    assert!(matches!(
        projected.history,
        Observation::RecoveryRequired(ProjectionRecovery::InconsistentObservation)
    ));
}
#[test]
fn closed_page_rejects_duplicates_active_rows_and_out_of_bound_counts() {
    let fixture = Fixture::new();
    for change in 0..3 {
        let mut view = fixture.view();
        let mut content = fixture.content();
        match change {
            0 => content.history.turns.push(fixture.turn()),
            1 => content.history.turns[0].record.closed = false,
            _ => content.history.turns = vec![fixture.turn(); fixture.query.limit + 1],
        }
        view.content = Ok(ArchiveRecordRead::Present(content));
        let projected = project(&fixture.query, view).unwrap();
        assert!(matches!(
            projected.history,
            Observation::RecoveryRequired(_)
        ));
        assert!(available(projected.active).identity.is_some());
    }
}
#[test]
fn exact_and_page_budget_failures_retain_original_operation_identity() {
    let fixture = Fixture::new();
    let request = exact(
        &fixture.query,
        fixture.identity.request_id,
        Some(&fixture.identity),
        Some(Ok(fixture.exact())),
        &mut Budget(1),
    );
    assert_eq!(request.identity, Some(fixture.identity.clone()));
    assert!(matches!(
        request.content,
        Observation::RecoveryRequired(ProjectionRecovery::ResponseBudgetExceeded)
    ));
    let active = active(
        &fixture.query,
        fixture.active(true),
        Some(Ok(fixture.exact())),
        &mut Budget(MAX_BODY_BYTES),
    );
    let history = history(
        &fixture.query,
        Ok(ArchiveRecordRead::Present(fixture.content())),
        &active,
        &mut Budget(1),
    );
    assert!(matches!(
        history,
        Observation::RecoveryRequired(ProjectionRecovery::ResponseBudgetExceeded)
    ));
    assert_eq!(available(active).identity, Some(fixture.identity));
}
#[test]
fn scope_and_exact_query_shape_must_match_before_projection() {
    let fixture = Fixture::new();
    let mut view = fixture.view();
    view.project_id = Uuid::new_v4();
    assert!(project(&fixture.query, view).is_err());
    let mut view = fixture.view();
    view.requested = None;
    assert!(project(&fixture.query, view).is_err());
    let mut query = fixture.query.clone();
    query.original_request_id = None;
    assert!(project(&query, fixture.view()).is_err());
    let mut view = fixture.view();
    view.requested = None;
    assert!(project(&query, view).unwrap().requested.is_none());
}
