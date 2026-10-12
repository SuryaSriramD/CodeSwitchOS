use super::*;
const KEY: [u8; 32] = [157; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    epoch: Uuid,
    record: ordinary_archive::ProtectedRequestRecord,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("positive-claim.db"), &KEY).unwrap();
        let epoch = Uuid::new_v4();
        super::super::tests::seed_empty_fixture(&store, epoch);
        let identity = ordinary_archive::RequestIdentity {
            request_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            descriptor_digest: "a".repeat(64),
        };
        let record = ordinary_archive::ProtectedRequestRecord {
            format: 1,
            identity,
            provenance: ordinary_archive::RequestProvenance::Live,
            publication_digest: None,
        };
        let id = &record.identity;
        let spec = RequestClaimSpec {
            epoch,
            expected_root_revision: 1,
            request_id: id.request_id,
            project_id: id.project_id,
            conversation_id: id.conversation_id,
            turn_id: id.turn_id,
            descriptor_digest: id.descriptor_digest.clone(),
            lifecycle_guard: ProjectionGuard {
                key: format!("project.lifecycle.v1.{}", id.project_id),
                expected_revision: 0,
            },
        };
        {
            let gate = store.dispatch_guard().unwrap();
            let attribution = record.attribution();
            store
                .commit_with_request_claim_with_dispatch(
                    &gate,
                    &spec,
                    &id.request_key(),
                    0,
                    &serde_json::to_value(&record).unwrap(),
                    &[],
                    &[],
                    &[],
                    &CommitInventory {
                        primary: attribution.clone(),
                        command: attribution,
                        companions: Default::default(),
                        events: vec![],
                    },
                )
                .unwrap();
        }
        Self {
            _dir: dir,
            store,
            epoch,
            record,
        }
    }
    fn check(
        &self,
        c: &Connection,
        record: &ordinary_archive::ProtectedRequestRecord,
        revision: u64,
        command: &str,
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<String> {
        authenticate_original(
            c,
            &KEY,
            RootBinding {
                epoch: self.epoch,
                revision,
                command,
            },
            record,
            &self.record.identity.request_id.to_string(),
            charge,
        )
    }
}
#[test]
fn positive_join_authenticates_exact_root_identity_and_original_without_authority() {
    let f = Fixture::new();
    let c = f.store.lock().unwrap();
    let command = f.record.identity.request_id.to_string();
    let before = c.total_changes();
    assert_eq!(
        f.check(&c, &f.record, 2, &command, &mut |_| Ok(()))
            .unwrap(),
        current_root(&c, &KEY).unwrap().unwrap().digest
    );
    assert!(f
        .check(&c, &f.record, 1, &command, &mut |_| Ok(()))
        .is_err());
    assert!(f
        .check(&c, &f.record, 2, &Uuid::new_v4().to_string(), &mut |_| Ok(
            ()
        ))
        .is_err());
    for field in 0..5 {
        let mut wrong = f.record.clone();
        match field {
            0 => wrong.identity.project_id = Uuid::new_v4(),
            1 => wrong.identity.conversation_id = Uuid::new_v4(),
            2 => wrong.identity.turn_id = Uuid::new_v4(),
            3 => wrong.identity.request_id = Uuid::new_v4(),
            _ => wrong.identity.descriptor_digest = "b".repeat(64),
        }
        assert!(f.check(&c, &wrong, 2, &command, &mut |_| Ok(())).is_err());
    }
    assert!(authenticate_original(
        &c,
        &[9; 32],
        RootBinding {
            epoch: f.epoch,
            revision: 2,
            command: &command
        },
        &f.record,
        &command,
        &mut |_| Ok(())
    )
    .is_err());
    assert!(authenticate_original(
        &c,
        &KEY,
        RootBinding {
            epoch: Uuid::new_v4(),
            revision: 2,
            command: &command
        },
        &f.record,
        &command,
        &mut |_| Ok(())
    )
    .is_err());
    assert_eq!(before, c.total_changes());
}
#[test]
fn missing_merkle_or_original_private_evidence_never_becomes_negative_membership() {
    for target in ["branch", "leaf", "original", "footprint"] {
        let f = Fixture::new();
        let c = f.store.lock().unwrap();
        let command = f.record.identity.request_id.to_string();
        if matches!(target, "branch" | "leaf") {
            c.execute("DELETE FROM request_claim_nodes WHERE hash=(SELECT hash FROM request_claim_nodes WHERE json_extract(node_json,'$.kind')=?1 LIMIT 1)",[target]).unwrap();
        } else if target == "original" {
            c.pragma_update(None, "foreign_keys", false).unwrap();
            c.execute("DELETE FROM commands WHERE command_id=?1", [&command])
                .unwrap();
        } else {
            // Deliberately corrupt the protected private original while leaving
            // its authenticated content witness behind; bypass fixture FKs only.
            c.pragma_update(None, "foreign_keys", false).unwrap();
            c.execute(
                "DELETE FROM commands WHERE command_id=?1",
                [format!(
                    "execution-continuity:footprint:v1:{}",
                    hex::encode(Sha256::digest(command.as_bytes()))
                )],
            )
            .unwrap();
        }
        assert!(
            f.check(&c, &f.record, 2, &command, &mut |_| Ok(()))
                .is_err(),
            "missing {target} was not refused"
        );
    }
}
#[test]
fn repeated_point_reads_charge_the_entire_bounded_path_each_time() {
    let f = Fixture::new();
    let c = f.store.lock().unwrap();
    let command = f.record.identity.request_id.to_string();
    let mut bytes = 0usize;
    f.check(&c, &f.record, 2, &command, &mut |n| {
        bytes += n;
        Ok(())
    })
    .unwrap();
    assert!(bytes >= 257 * 4096);
    let mut remaining = bytes;
    let mut charge = |n| {
        remaining = remaining.checked_sub(n).ok_or(Error::InvalidInput)?;
        Ok(())
    };
    f.check(&c, &f.record, 2, &command, &mut charge).unwrap();
    assert!(f.check(&c, &f.record, 2, &command, &mut charge).is_err());
    assert!(f
        .check(&c, &f.record, 2, &command, &mut |_| Err(
            Error::InvalidInput
        ))
        .is_err());
}
#[test]
fn malformed_head_digest_refuses_before_unbounded_root_decode() {
    let f = Fixture::new();
    let c = f.store.lock().unwrap();
    let command = f.record.identity.request_id.to_string();
    c.pragma_update(None, "ignore_check_constraints", true)
        .unwrap();
    c.execute(
        "UPDATE request_claim_head SET commit_digest=?1 WHERE singleton=1",
        ["a".repeat(4096)],
    )
    .unwrap();
    assert!(matches!(
        f.check(&c, &f.record, 2, &command, &mut |_| Ok(())),
        Err(Error::InvalidInput)
    ));
}
