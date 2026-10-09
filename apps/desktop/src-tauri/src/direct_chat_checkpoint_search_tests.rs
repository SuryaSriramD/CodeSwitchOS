use super::super::search::{self, Reference};
use super::*;

#[test]
fn searched_exact_dto_has_original_source_reference_without_body_or_authority() {
    let c = Case::new();
    assert_eq!(
        search::selection(&c.header).unwrap(),
        codeswitch_orchestrator::ordinary_history::OrdinaryCheckpointSelection::Handoff(
            c.domain.record.id
        )
    );
    let value = serde_json::to_value(search::hit(&c.header, Some(&c.domain)).unwrap()).unwrap();
    assert_eq!(value["title"], "Checkpoint fixture");
    assert_eq!(value["provider"], "claude");
    assert!(value.get("content").is_none());
    assert!(value.get("eventId").is_none());
    assert!(value.get("executionAvailable").is_none());
    let reference: Reference = serde_json::from_value(value["reference"].clone()).unwrap();
    let Observation::Available { evidence } = c.preview().unwrap() else {
        panic!()
    };
    assert!(reference.matches(&evidence));
}
#[test]
fn search_reference_cannot_select_changed_original_header_handoff_or_lifecycle() {
    for changed in [
        "projectId",
        "conversationId",
        "checkpointCommandId",
        "expectedDigest",
        "headerRevision",
        "handoffRevision",
        "headerHash",
        "lifecycle",
    ] {
        let c = Case::new();
        let mut value = serde_json::to_value(search::hit(&c.header, Some(&c.domain)).unwrap())
            .unwrap()["reference"]
            .clone();
        match changed {
            "expectedDigest" => value[changed] = json!("f".repeat(64)),
            "headerRevision" => value["headerSource"]["revision"] = json!("4"),
            "handoffRevision" => value["handoffSource"]["revision"] = json!("6"),
            "headerHash" => value["headerSource"]["canonicalBodySha256"] = json!("d".repeat(64)),
            "lifecycle" => value["headerSource"]["lifecycleRevision"] = json!("2"),
            _ => value[changed] = json!(Uuid::new_v4()),
        }
        let reference: Reference = serde_json::from_value(value).unwrap();
        let Observation::Available { evidence } = c.preview().unwrap() else {
            panic!()
        };
        assert!(!reference.matches(&evidence), "{changed}");
    }
}
#[test]
fn invalid_checkpoint_never_becomes_search_hit_or_legacy_substitute() {
    let mut c = Case::new();
    c.change_header(|v| v["checkpoint"]["digest"] = json!("a".repeat(64)));
    assert!(search::selection(&c.header).is_err());
    let c = Case::new();
    assert!(search::hit(&c.header, None).is_err());
    let mut c = Case::new();
    c.change_domain(|v| v["activatedConversation"] = json!(Uuid::new_v4()));
    assert!(search::hit(&c.header, Some(&c.domain)).is_err());
}
#[test]
fn no_checkpoint_is_only_an_authenticated_header_interpretation() {
    let mut c = Case::new();
    c.change_header(|v| {
        v.as_object_mut().unwrap().remove("checkpoint");
    });
    assert_eq!(
        search::selection(&c.header).unwrap(),
        codeswitch_orchestrator::ordinary_history::OrdinaryCheckpointSelection::NotPresent
    );
    assert!(search::hit(&c.header, Some(&c.domain)).is_err());
}
