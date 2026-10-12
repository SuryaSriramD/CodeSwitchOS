//! Complete occupied identity traversal for the bounded format4 census. No
//! negative request result or Fresh capability is exposed by this helper.
use super::*;
#[derive(Debug, Serialize)]
pub(crate) struct OccupiedDomains {
    pub(crate) ordinary: Vec<ordinary_archive::RequestIdentity>,
    pub(crate) reviewer: Vec<ReviewerRequestIdentity>,
}
pub(crate) fn occupied_domain_identities(
    c: &Connection,
    key: &[u8; 32],
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(String, OccupiedDomains)> {
    let root = current_root(c, key)?.ok_or(Error::RequestClaimArchiveUnavailable)?;
    if root.commit.body.version == 2 {
        reviewer_namespace::import::require_ready(c, key)?;
    }
    let empty = empty_hashes();
    let mut pending = vec![(root.commit.body.root_hash.clone(), 0usize, [0u8; 32])];
    let mut identities = std::collections::BTreeMap::new();
    let mut reviewers = std::collections::BTreeMap::new();
    while let Some((hash, depth, path)) = pending.pop() {
        charge(hash.len())?;
        if depth > DEPTH {
            return Err(Error::IntegrityFailed);
        }
        if hash == empty[depth] {
            continue;
        }
        let bytes: usize = c
            .query_row(
                "SELECT length(CAST(node_json AS BLOB)) FROM request_claim_nodes WHERE hash=?1",
                [&hash],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::IntegrityFailed)?;
        charge(bytes)?;
        match node(c, &hash)? {
            Node::Branch {
                depth: actual,
                left,
                right,
            } if actual == depth && depth < DEPTH => {
                let mut right_path = path;
                right_path[depth / 8] |= 0x80 >> (depth % 8);
                pending.push((right, depth + 1, right_path));
                pending.push((left, depth + 1, path));
            }
            Node::Leaf { value } if depth == DEPTH => {
                let request = uuid(&value.request_id)?;
                if request_path(request) != path {
                    return Err(Error::IntegrityFailed);
                }
                original_receipt(c, &value)?;
                let identity = ordinary_archive::RequestIdentity {
                    request_id: request,
                    project_id: uuid(&value.project_id)?,
                    conversation_id: uuid(&value.conversation_id)?,
                    turn_id: uuid(&value.turn_id)?,
                    descriptor_digest: value.descriptor_digest,
                };
                identity.validate()?;
                if identities.insert(request, identity).is_some()
                    || identities.len() + reviewers.len() > 4096
                {
                    return Err(Error::InvalidInput);
                }
            }
            Node::ReviewerLeaf { value } if depth == DEPTH => {
                value.validate()?;
                if request_path(value.identity.request_id) != path {
                    return Err(Error::IntegrityFailed);
                }
                reviewer::authenticate_original(c, key, &value, charge)?;
                if reviewers
                    .insert(value.identity.request_id, value.identity)
                    .is_some()
                    || reviewers.len() + identities.len() > 4096
                {
                    return Err(Error::InvalidInput);
                }
            }
            _ => return Err(Error::IntegrityFailed),
        }
    }
    Ok((
        root.digest,
        OccupiedDomains {
            ordinary: identities.into_values().collect(),
            reviewer: reviewers.into_values().collect(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const KEY: [u8; 32] = [116; 32];
    fn fixture() -> (tempfile::TempDir, Store, RequestClaimSpec) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("occupied.db"), &KEY).unwrap();
        let epoch = Uuid::new_v4();
        super::super::tests::seed_empty_fixture(&store, epoch);
        let project = Uuid::new_v4();
        let spec = RequestClaimSpec {
            epoch,
            expected_root_revision: 1,
            request_id: Uuid::new_v4(),
            project_id: project,
            conversation_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            descriptor_digest: "a".repeat(64),
            lifecycle_guard: ProjectionGuard {
                key: format!("project.lifecycle.v1.{project}"),
                expected_revision: 0,
            },
        };
        let gate = store.dispatch_guard().unwrap();
        let inventory = CommitInventory::project(&project.to_string(), 0);
        store
            .commit_with_request_claim_with_dispatch(
                &gate,
                &spec,
                &format!("turn.{}", spec.turn_id),
                0,
                &json!({"original":"private"}),
                &[],
                &[],
                &[],
                &inventory,
            )
            .unwrap();
        drop(gate);
        (dir, store, spec)
    }
    #[test]
    fn complete_tree_returns_exact_occupied_identity_only() {
        let (_dir, store, spec) = fixture();
        let c = store.lock().unwrap();
        let (_, values) = occupied_domain_identities(&c, &KEY, &mut |_| Ok(())).unwrap();
        assert_eq!(values.ordinary.len(), 1);
        assert!(values.reviewer.is_empty());
        assert_eq!(values.ordinary[0].request_id, spec.request_id);
        assert_eq!(values.ordinary[0].project_id, spec.project_id);
        assert_eq!(values.ordinary[0].turn_id, spec.turn_id);
    }
    #[test]
    fn missing_branch_or_leaf_refuses_instead_of_skipping_subtree() {
        for kind in ["branch", "leaf"] {
            let (_dir, store, _spec) = fixture();
            let c = store.lock().unwrap();
            c.execute("DELETE FROM request_claim_nodes WHERE hash=(SELECT hash FROM request_claim_nodes WHERE json_extract(node_json,'$.kind')=?1 LIMIT 1)",[kind]).unwrap();
            assert!(occupied_domain_identities(&c, &KEY, &mut |_| Ok(())).is_err());
        }
    }
    #[test]
    fn substituted_leaf_bytes_never_reinterpret_occupied_identity() {
        let (_dir, store, _spec) = fixture();
        let c = store.lock().unwrap();
        c.execute("UPDATE request_claim_nodes SET node_json=json_set(node_json,'$.value.requestId',?1) WHERE json_extract(node_json,'$.kind')='leaf'",[Uuid::new_v4().to_string()]).unwrap();
        assert!(occupied_domain_identities(&c, &KEY, &mut |_| Ok(())).is_err());
    }
    #[test]
    fn retained_claim_without_original_command_cannot_prove_empty() {
        let (_dir, store, spec) = fixture();
        let c = store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute(
            "DELETE FROM commands WHERE command_id=?1",
            [spec.request_id.to_string()],
        )
        .unwrap();
        c.execute(
            "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
            [spec.request_id.to_string()],
        )
        .unwrap();
        c.execute(
            "DELETE FROM data_inventory_commits WHERE command_id=?1",
            [spec.request_id.to_string()],
        )
        .unwrap();
        assert!(occupied_domain_identities(&c, &KEY, &mut |_| Ok(())).is_err());
    }
    #[test]
    fn traversal_budget_refusal_has_no_partial_identity_result() {
        let (_dir, store, _spec) = fixture();
        let c = store.lock().unwrap();
        let mut total = 0usize;
        assert!(matches!(
            occupied_domain_identities(&c, &KEY, &mut |n| {
                total += n;
                if total > 1024 {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            }),
            Err(Error::InvalidInput)
        ));
    }
}
