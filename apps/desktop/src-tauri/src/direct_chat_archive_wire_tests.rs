use super::*;
use serde_json::json;

fn fixture() -> (Status, NativeArchiveProjection, RequestIdentity) {
    let identity = RequestIdentity {
        project_id: Uuid::new_v4(),
        conversation_id: Uuid::new_v4(),
        request_id: Uuid::new_v4(),
        turn_id: Uuid::new_v4(),
        descriptor_digest: "a".repeat(64),
    };
    let turn: Turn = serde_json::from_value(
        json!({"id":identity.turn_id,"commandId":identity.request_id,
        "prompt":"Original request", "phase":"completed", "events":[], "usage":null,"error":null}),
    )
    .unwrap();
    let header: Conversation = serde_json::from_value(
        json!({"id":identity.conversation_id,"projectId":identity.project_id,
        "title":"One history page", "provider":"codex", "updatedAt":1,"turns":[]}),
    )
    .unwrap();
    let epoch = Uuid::new_v4();
    let projection = NativeArchiveProjection {
        project_id: identity.project_id,
        conversation_id: identity.conversation_id,
        active: Observation::Available(ActiveObservation {
            identity: Some(identity.clone()),
            request: Some(RequestObservation {
                request_id: identity.request_id,
                identity: Some(identity.clone()),
                provenance: None,
                content: Observation::Available(RequestContent::Turn(Box::new(turn.clone()))),
            }),
            epoch,
            lifecycle_revision: 0,
            revision: 1,
        }),
        requested: None,
        history: Observation::Available(HistoryWindow {
            header,
            latest_turn: Some(turn),
            closed_turns: vec![],
            through_ordinal: 9,
            next_cursor: Some("native-page-cursor".into()),
            epoch,
            lifecycle_revision: 0,
            conversation_revision: 1,
            redaction_generation: 1,
            page_size: 32,
        }),
    };
    (
        Status {
            provider: ChatProvider::Codex,
            runtime_available: true,
            signed_in: true,
            ..Status::default()
        },
        projection,
        identity,
    )
}

#[test]
fn held_owner_keeps_terminal_protocol_phase_outside_history_page() {
    let (status, projection, identity) = fixture();
    let wire = serde_json::to_value(into_status(status, projection).unwrap()).unwrap();
    assert_eq!(wire["conversation"]["turns"], json!([]));
    assert_eq!(wire["viewState"]["version"], 2);
    assert_eq!(wire["viewState"]["active"]["state"], "held");
    assert_eq!(
        wire["viewState"]["active"]["request"]["turnId"],
        identity.turn_id.to_string()
    );
    assert_eq!(
        wire["viewState"]["active"]["request"]["turn"]["phase"],
        "completed"
    );
    assert_eq!(wire["viewState"]["history"]["throughOrdinal"], 9);
    assert_eq!(
        wire["viewState"]["history"]["nextCursor"],
        "native-page-cursor"
    );
    assert_eq!(
        wire["viewState"]["latest"]["turn"]["commandId"],
        identity.request_id.to_string()
    );
}

#[test]
fn unavailable_history_preserves_exact_stop_target_and_does_not_claim_connection_readiness() {
    let (status, mut projection, identity) = fixture();
    projection.history = Observation::RecoveryRequired(ProjectionRecovery::InvalidContent);
    let Observation::Available(active) = &mut projection.active else {
        panic!("fixture owner")
    };
    active.request.as_mut().unwrap().content =
        Observation::RecoveryRequired(ProjectionRecovery::ReadUnavailable);
    let wire = serde_json::to_value(into_status(status, projection).unwrap()).unwrap();
    assert!(wire["conversation"].is_null());
    assert_eq!(wire["runtimeAvailable"], false);
    assert_eq!(wire["signedIn"], false);
    assert!(wire["viewState"]["provider"].is_null());
    assert_eq!(wire["viewState"]["active"]["state"], "held");
    assert_eq!(
        wire["viewState"]["active"]["request"]["turnId"],
        identity.turn_id.to_string()
    );
    assert_eq!(
        wire["viewState"]["active"]["request"]["commandId"],
        identity.request_id.to_string()
    );
    assert_eq!(
        wire["viewState"]["active"]["request"]["state"],
        "recoveryRequired"
    );
}

#[test]
fn absent_ownership_proof_is_recovery_while_explicit_empty_remains_empty() {
    let (status, mut projection, _) = fixture();
    projection.active = Observation::RecoveryRequired(ProjectionRecovery::InconsistentObservation);
    let wire = serde_json::to_value(into_status(status, projection).unwrap()).unwrap();
    assert_eq!(wire["viewState"]["active"]["state"], "recoveryRequired");
    let (status, mut projection, _) = fixture();
    let Observation::Available(active) = &mut projection.active else {
        panic!("fixture owner")
    };
    active.identity = None;
    active.request = None;
    let wire = serde_json::to_value(into_status(status, projection).unwrap()).unwrap();
    assert_eq!(wire["viewState"]["active"], json!({"state":"empty"}));
}

#[test]
fn exact_redacted_receipt_retains_identity_without_reconstructing_content() {
    let (status, mut projection, identity) = fixture();
    projection.requested = Some(RequestObservation {
        request_id: identity.request_id,
        identity: Some(identity.clone()),
        provenance: None,
        content: Observation::Available(RequestContent::Redacted),
    });
    let wire = serde_json::to_value(into_status(status, projection).unwrap()).unwrap();
    assert_eq!(
        wire["viewState"]["requested"],
        json!({"commandId":identity.request_id,"turnId":identity.turn_id,"state":"redacted"})
    );
}

#[test]
fn foreign_history_or_runtime_inspection_is_rejected() {
    let (mut status, projection, _) = fixture();
    status.provider = ChatProvider::Claude;
    assert!(into_status(status, projection).is_err());
    let (status, mut projection, _) = fixture();
    projection.project_id = Uuid::new_v4();
    assert!(into_status(status, projection).is_err());
}
