use super::*;
use serde_json::json;
const KEY: [u8; 32] = [174; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    leaf: ReviewerLeaf,
    value: Value,
}
impl Fixture {
    fn new(domain: ReviewerRequestDomain) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("reviewer.db"), &KEY).unwrap();
        let job = Uuid::new_v4();
        let project = Uuid::new_v4();
        let mut value = json!({
            "format":1,"original":job,"project":project,"revision":1,
            "sequence":0,"lifecycleGeneration":0,"settingsRevision":2,"queuedAtMs":1,
            "evidenceDigest":"a".repeat(64),"evidence":{"retained":"test source"},
            "phase":"queued","attempts":0,"deadlineSeconds":120,"executionAvailable":false
        });
        let name = format!("learning.review.job.v1.{job}");
        store
            .commit_with_inventory(
                &name,
                0,
                &job.to_string(),
                &value,
                &[],
                &[],
                &[],
                &CommitInventory::project(&project.to_string(), 0),
            )
            .unwrap();
        let mut identity = ReviewerRequestIdentity {
            domain,
            request_id: job,
            project_id: project,
            job_id: job,
            manifest_digest: "a".repeat(64),
            settings_revision: 2,
            lifecycle_generation: 0,
            policy_digest: None,
        };
        let revision = if domain == ReviewerRequestDomain::ReviewAttempt {
            identity.request_id = Uuid::new_v4();
            identity.policy_digest = Some("b".repeat(64));
            value["revision"] = json!(2);
            value["phase"] = json!("attemptReserved");
            value["attempts"] = json!(1);
            value["attempt"] = json!({"original":identity.request_id,"manifestDigest":identity.manifest_digest,"settingsRevision":2,"lifecycleGeneration":0,"policyDigest":identity.policy_digest,"reservedAtMs":2});
            store
                .commit_with_inventory(
                    &name,
                    1,
                    &identity.request_id.to_string(),
                    &value,
                    &[],
                    &[],
                    &[],
                    &CommitInventory::project(&project.to_string(), 0),
                )
                .unwrap();
            2
        } else {
            1
        };
        let leaf = ReviewerLeaf {
            identity,
            projection_revision: revision,
            projection_digest: projection_digest(&name, revision, &value).unwrap(),
        };
        Self {
            _dir: dir,
            store,
            leaf,
            value,
        }
    }
    fn authenticate(&self, c: &Connection) -> Result<(CommitResult, String)> {
        authenticate_original(c, &KEY, &self.leaf, &mut |_| Ok(()))
    }
}
#[test]
fn ordinary_leaf_json_and_hash_remain_exactly_version_one() {
    let value = json!({"kind":"leaf","value":{"requestId":"11111111-1111-4111-8111-111111111111","projectId":"22222222-2222-4222-8222-222222222222","conversationId":"33333333-3333-4333-8333-333333333333","turnId":"44444444-4444-4444-8444-444444444444","descriptorDigest":"a".repeat(64),"projectionKey":"turn.original","projectionDigest":"b".repeat(64)}});
    let original: Node = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&original).unwrap(), value);
    let mut hash = Sha256::new();
    hash.update(b"codeswitch.request-claim.node.v1\0");
    hash.update(serde_json::to_vec(&canonical_value(&value)).unwrap());
    assert_eq!(node_hash(&original).unwrap(), hex::encode(hash.finalize()));
    assert!(value["value"].get("receiptCommandId").is_none());
}
#[test]
fn typed_original_join_binds_queue_and_distinct_attempt_without_mutation() {
    for domain in [
        ReviewerRequestDomain::ReviewQueue,
        ReviewerRequestDomain::ReviewAttempt,
    ] {
        let f = Fixture::new(domain);
        let c = f.store.lock().unwrap();
        let before = c.total_changes();
        let (receipt, digest) = f.authenticate(&c).unwrap();
        assert!(receipt.duplicate);
        assert_eq!(receipt.revision, f.leaf.projection_revision);
        assert_eq!(digest, super::super::digest(&f.value).unwrap());
        assert_eq!(c.total_changes(), before);
        assert!(matches!(
            ClaimLeaf::Reviewer(f.leaf.clone()).ordinary(),
            Err(Error::IdempotencyConflict)
        ));
    }
}
#[test]
fn identity_substitution_unknown_fields_and_queue_attempt_aliases_refuse() {
    let f = Fixture::new(ReviewerRequestDomain::ReviewAttempt);
    let c = f.store.lock().unwrap();
    for field in 0..8 {
        let mut leaf = f.leaf.clone();
        match field {
            0 => leaf.identity.project_id = Uuid::new_v4(),
            1 => leaf.identity.job_id = Uuid::new_v4(),
            2 => leaf.identity.request_id = leaf.identity.job_id,
            3 => leaf.identity.manifest_digest = "c".repeat(64),
            4 => leaf.identity.settings_revision += 1,
            5 => leaf.identity.lifecycle_generation += 1,
            6 => leaf.identity.policy_digest = Some("c".repeat(64)),
            _ => leaf.projection_revision += 1,
        }
        assert!(
            authenticate_original(&c, &KEY, &leaf, &mut |_| Ok(())).is_err(),
            "field {field}"
        );
    }
    let mut encoded = serde_json::to_value(Node::ReviewerLeaf {
        value: f.leaf.clone(),
    })
    .unwrap();
    encoded["value"]["syntheticConversation"] = json!(Uuid::new_v4());
    assert!(serde_json::from_value::<Node>(encoded).is_err());
    let mut queue = f.leaf.clone();
    queue.identity.domain = ReviewerRequestDomain::ReviewQueue;
    assert!(queue.validate().is_err());
}
#[test]
fn missing_original_q_or_private_footprint_cannot_be_omitted_or_reclassified_unused() {
    for damage in 0..4 {
        let f = Fixture::new(ReviewerRequestDomain::ReviewQueue);
        let c = f.store.lock().unwrap();
        let original = f.leaf.identity.request_id.to_string();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        let hash = hex::encode(Sha256::digest(original.as_bytes()));
        match damage {
            0 => {
                c.execute("DELETE FROM commands WHERE command_id=?1", [&original])
                    .unwrap();
            }
            1 => {
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [format!("execution-continuity:receipt:v1:{hash}")],
                )
                .unwrap();
            }
            2 => {
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [format!("execution-continuity:footprint:v1:{hash}")],
                )
                .unwrap();
            }
            _ => {
                c.execute("UPDATE commands SET projection_json=json_set(projection_json,'$.settingsRevision',9) WHERE command_id=?1",[&original]).unwrap();
            }
        }
        let before = c.total_changes();
        assert!(f.authenticate(&c).is_err(), "damage {damage}");
        assert_eq!(c.total_changes(), before);
    }
}
#[test]
fn bounded_authentication_charges_before_read_and_has_no_partial_result() {
    let f = Fixture::new(ReviewerRequestDomain::ReviewQueue);
    let c = f.store.lock().unwrap();
    let before = c.total_changes();
    let mut reads = 0;
    assert!(authenticate_original(&c, &KEY, &f.leaf, &mut |_| {
        reads += 1;
        Err(Error::InvalidInput)
    })
    .is_err());
    assert_eq!(reads, 1);
    assert_eq!(c.total_changes(), before);
}
#[test]
fn dormant_read_is_unavailable_and_format_two_is_not_accepted_before_cutover() {
    let f = Fixture::new(ReviewerRequestDomain::ReviewQueue);
    let gate = f.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.store
            .inspect_reviewer_request_with_dispatch(
                &gate,
                f.leaf.identity.project_id,
                f.leaf.identity.request_id
            )
            .unwrap(),
        ReviewerRequestInspection::Unavailable
    ));
    let c = f.store.lock().unwrap();
    c.execute(
        "UPDATE storage_format_versions SET version=2 WHERE format='request_claim_archive'",
        [],
    )
    .unwrap();
    assert!(super::super::verify_schema(&c, &KEY).is_err());
    assert!(crate::verify_schema(&c, &KEY).is_err());
}
