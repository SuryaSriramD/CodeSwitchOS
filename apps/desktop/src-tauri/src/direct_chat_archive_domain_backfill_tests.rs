use super::*;
use codeswitch_storage::ordinary_archive::{legacy_proposal_domain_id, INDEXED_RECORD_FORMAT};
use serde_json::json;

struct Fixture {
    identity: RequestIdentity,
    native: DomainOriginNativeRun,
}
impl Fixture {
    fn new() -> Self {
        let identity = RequestIdentity {
            project_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            request_id: Uuid::new_v4(),
            descriptor_digest: "a".repeat(64),
        };
        let native = DomainOriginNativeRun {
            project_id: identity.project_id,
            conversation_id: identity.conversation_id,
            run_id: identity.turn_id,
            provider: codeswitch_orchestrator::Provider::Codex,
            working_copy: codeswitch_orchestrator::working_copy::WorkingCopyBinding {
                project_id: identity.project_id,
                working_copy_id: "original".into(),
                root_generation: "original-generation".into(),
            },
        };
        Self { identity, native }
    }
    fn settlement(&self) -> Value {
        json!({"scope":"processGroupOnly","launched":true,"submitted":true,"failureClass":null,"settled":true,"runId":self.identity.turn_id,"workingCopy":self.native.working_copy})
    }
    fn check(&self, target: &ArchiveRequestDomain, values: &[Value]) -> Result<()> {
        let (kind, id) = match target {
            ArchiveRequestDomain::SourceSettlement => {
                (ArchiveDomainKind::SourceSettlement, self.identity.turn_id)
            }
            ArchiveRequestDomain::ParallelProposal { native_request_id } => (
                ArchiveDomainKind::ParallelProposal,
                legacy_proposal_domain_id(
                    self.identity.project_id,
                    &format!("{}:{native_request_id}", self.identity.turn_id),
                )
                .unwrap(),
            ),
        };
        let versions = values
            .iter()
            .map(|value| {
                let body = bytes(value).unwrap();
                (
                    ArchiveDomainRecord {
                        format: INDEXED_RECORD_FORMAT,
                        project_id: self.identity.project_id,
                        kind,
                        id,
                        body: codeswitch_storage::BlobRef {
                            hash: format!("{:x}", Sha256::digest(&body)),
                            size: body.len() as u64,
                        },
                        legacy_source: None,
                    },
                    body,
                )
            })
            .collect::<Vec<_>>();
        validate_versions(
            &self.identity,
            target,
            &self.native,
            versions.iter().map(|(r, b)| (r, b.as_slice())),
        )
    }
}
fn proposal() -> Value {
    let first_run = Uuid::new_v4();
    json!({"digest":"b".repeat(64),"phase":"preparing","children":[
        {"id":"one","command_id":Uuid::new_v4(),"run_id":first_run,"task_id":Uuid::new_v4(),"depends_on":[],"conversation_id":null,"error":null,"accepted":false},
        {"id":"two","command_id":Uuid::new_v4(),"run_id":Uuid::new_v4(),"task_id":Uuid::new_v4(),"depends_on":[first_run],"conversation_id":null,"error":null,"accepted":false}
    ]})
}
fn target() -> ArchiveRequestDomain {
    ArchiveRequestDomain::ParallelProposal {
        native_request_id: "opaque:part/Case Unchanged".into(),
    }
}
#[test]
fn actual_settlement_dto_flags_remain_history_with_exact_original_copy() {
    let f = Fixture::new();
    let settled = f.settlement();
    let mut unresolved = settled.clone();
    unresolved["settled"] = json!(false);
    unresolved["scope"] = json!("unknown");
    assert!(f
        .check(
            &ArchiveRequestDomain::SourceSettlement,
            &[unresolved, settled]
        )
        .is_ok());
}
#[test]
fn settlement_run_project_and_copy_cannot_be_reassigned_by_saved_settled_flag() {
    let f = Fixture::new();
    for path in ["runId", "projectId", "workingCopyId", "rootGeneration"] {
        let mut body = f.settlement();
        if path == "runId" {
            body[path] = json!(Uuid::new_v4());
        } else {
            body["workingCopy"][path] = json!(Uuid::new_v4());
        }
        assert!(
            f.check(&ArchiveRequestDomain::SourceSettlement, &[body])
                .is_err(),
            "{path}"
        );
    }
}
#[test]
fn native_association_scope_is_required_even_for_well_formed_saved_body() {
    for field in [0, 1, 2] {
        let mut f = Fixture::new();
        let body = f.settlement();
        match field {
            0 => f.native.run_id = Uuid::new_v4(),
            1 => f.native.project_id = Uuid::new_v4(),
            _ => f.native.conversation_id = Uuid::new_v4(),
        }
        assert!(f
            .check(&ArchiveRequestDomain::SourceSettlement, &[body])
            .is_err());
    }
}
#[test]
fn proposal_preserves_full_opaque_suffix_and_original_bytes() {
    let f = Fixture::new();
    let original = proposal();
    let body = bytes(&original).unwrap();
    let kind = ArchiveDomainKind::ParallelProposal;
    let key = format!("{}:opaque:part/Case Unchanged", f.identity.turn_id);
    let record = ArchiveDomainRecord {
        format: INDEXED_RECORD_FORMAT,
        project_id: f.identity.project_id,
        kind,
        id: legacy_proposal_domain_id(f.identity.project_id, &key).unwrap(),
        body: codeswitch_storage::BlobRef {
            hash: format!("{:x}", Sha256::digest(&body)),
            size: body.len() as u64,
        },
        legacy_source: None,
    };
    assert!(validate_versions(
        &f.identity,
        &target(),
        &f.native,
        std::iter::once((&record, body.as_slice()))
    )
    .is_ok());
    let altered = ArchiveRequestDomain::ParallelProposal {
        native_request_id: "opaque:part/Case unchanged".into(),
    };
    assert!(validate_versions(
        &f.identity,
        &altered,
        &f.native,
        std::iter::once((&record, body.as_slice()))
    )
    .is_err());
    assert_eq!(body, bytes(&original).unwrap());
}
#[test]
fn proposal_child_identity_order_dependency_and_digest_are_frozen() {
    let f = Fixture::new();
    let original = proposal();
    for field in [
        "digest",
        "id",
        "command_id",
        "run_id",
        "task_id",
        "depends_on",
        "order",
    ] {
        let mut changed = original.clone();
        match field {
            "digest" => changed[field] = json!("c".repeat(64)),
            "id" => changed["children"][0][field] = json!("renamed"),
            "depends_on" => changed["children"][1][field] = json!([]),
            "order" => changed["children"].as_array_mut().unwrap().reverse(),
            _ => changed["children"][0][field] = json!(Uuid::new_v4()),
        }
        assert!(
            f.check(&target(), &[original.clone(), changed]).is_err(),
            "{field}"
        );
    }
}
#[test]
fn accepted_and_child_conversation_cannot_revert_or_switch() {
    let f = Fixture::new();
    let mut original = proposal();
    original["children"][0]["accepted"] = json!(true);
    original["children"][0]["conversation_id"] = json!(Uuid::new_v4());
    for (field, value) in [
        ("accepted", json!(false)),
        ("conversation_id", json!(Uuid::new_v4())),
    ] {
        let mut changed = original.clone();
        changed["children"][0][field] = value;
        assert!(f.check(&target(), &[original.clone(), changed]).is_err());
    }
}
#[test]
fn recorded_proposal_is_terminal_and_valid_transition_retains_exact_body() {
    let f = Fixture::new();
    let first = proposal();
    let mut last = first.clone();
    last["phase"] = json!("recorded");
    last["children"][0]["accepted"] = json!(true);
    assert!(f
        .check(&target(), &[first, last.clone(), last.clone()])
        .is_ok());
    let mut changed = last.clone();
    changed["children"][0]["error"] = json!("changed after terminal receipt");
    assert!(f.check(&target(), &[last, changed]).is_err());
}
#[test]
fn every_intermediate_version_is_validated() {
    let f = Fixture::new();
    let first = proposal();
    let mut bad = first.clone();
    bad["children"][0]["unexpectedGrant"] = json!(true);
    assert!(f.check(&target(), &[first.clone(), bad, first]).is_err());
}
#[test]
fn empty_missing_noncanonical_or_wrong_kind_sources_never_supply_backfill() {
    let f = Fixture::new();
    assert!(f.check(&target(), &[]).is_err());
    assert!(f
        .check(&ArchiveRequestDomain::SourceSettlement, &[proposal()])
        .is_err());
    assert!(f.check(&target(), &[f.settlement()]).is_err());
    let mut body = bytes(&proposal()).unwrap();
    body.push(b' ');
    assert!(source_value(&body).is_err());
}
