use super::*;
const KEY: [u8; 32] = [188; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    epoch: Uuid,
    records: Vec<ordinary_archive::ProtectedRequestRecord>,
}
impl Fixture {
    fn new(count: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("reverse-claims.db"), &KEY).unwrap();
        let epoch = Uuid::new_v4();
        super::super::tests::seed_empty_fixture(&store, epoch);
        let mut fixture = Self {
            _dir: dir,
            store,
            epoch,
            records: vec![],
        };
        for _ in 0..count {
            fixture.add();
        }
        fixture
    }
    fn add(&mut self) {
        let revision = current_root(&self.store.lock().unwrap(), &KEY)
            .unwrap()
            .unwrap()
            .commit
            .body
            .revision;
        let record = ordinary_archive::ProtectedRequestRecord {
            format: 1,
            identity: ordinary_archive::RequestIdentity {
                request_id: Uuid::new_v4(),
                project_id: Uuid::new_v4(),
                conversation_id: Uuid::new_v4(),
                turn_id: Uuid::new_v4(),
                descriptor_digest: "a".repeat(64),
            },
            provenance: ordinary_archive::RequestProvenance::Live,
            publication_digest: None,
        };
        let id = &record.identity;
        let spec = RequestClaimSpec {
            epoch: self.epoch,
            expected_root_revision: revision,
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
        let owner = record.attribution();
        let gate = self.store.dispatch_guard().unwrap();
        self.store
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
                    primary: owner.clone(),
                    command: owner,
                    events: vec![],
                    companions: Default::default(),
                },
            )
            .unwrap();
        drop(gate);
        self.records.push(record);
    }
    fn cut(&self, c: &Connection) -> Cut {
        let root = current_root(c, &KEY).unwrap().unwrap();
        capture(
            c,
            &KEY,
            census_point::RootBinding {
                epoch: self.epoch,
                revision: root.commit.body.revision,
                command: &root.commit.body.command_id,
            },
            &mut |_| Ok(()),
        )
        .unwrap()
    }
}
fn collect(c: &Connection, cut: &Cut) -> Result<(Cursor, Vec<Fact>, usize)> {
    let mut cursor = cut.initial()?;
    let mut facts = vec![];
    let mut pages = 0;
    while !cursor.complete() {
        assert!(pages < 100, "small tree must finish bounded pages");
        let (next, page) = read_page(c, &KEY, cut, &cursor, &mut |_| Ok(()))?;
        assert!(!page.is_empty() && page.len() <= 64);
        cut.validate_transition(&cursor, &next, &page)?;
        cursor = next;
        facts.extend(page);
        pages += 1;
    }
    Ok((cursor, facts, pages))
}
#[test]
fn empty_and_occupied_roots_have_exact_reverse_leaf_coverage_without_writes() {
    for count in [0, 3] {
        let f = Fixture::new(count);
        let c = f.store.lock().unwrap();
        let cut = f.cut(&c);
        let before = c.total_changes();
        let (cursor, facts, pages) = collect(&c, &cut).unwrap();
        assert_eq!(cursor.leaves(), count as u64);
        assert_eq!(cursor.blockers(), 0);
        assert_eq!(cursor.count(), facts.len() as u64);
        if count == 0 {
            assert_eq!(pages, 1);
            assert!(matches!(facts[0].value, FactValue::EmptyRoot));
        } else {
            assert!(pages >= 4);
            assert!(pages < facts.len());
            let mut actual: Vec<_> = facts
                .iter()
                .filter_map(|fact| match &fact.value {
                    FactValue::Leaf {
                        value,
                        relation,
                        record_digest,
                    } => {
                        assert_eq!(*relation, Relation::NativeRequest);
                        assert!(record_digest.as_ref().is_some_and(|v| valid_hash(v)));
                        Some(value.request_id.clone())
                    }
                    _ => None,
                })
                .collect();
            let mut expected: Vec<_> = f
                .records
                .iter()
                .map(|r| r.identity.request_id.to_string())
                .collect();
            actual.sort();
            expected.sort();
            assert_eq!(actual, expected);
        }
        assert_eq!(before, c.total_changes());
    }
}
#[test]
fn missing_tree_nodes_refuse_and_nonroot_missing_original_is_an_occupied_blocker() {
    for damage in ["branch", "leaf", "original", "footprint"] {
        let f = Fixture::new(2);
        let c = f.store.lock().unwrap();
        let cut = f.cut(&c);
        let original = f.records[0].identity.request_id.to_string();
        match damage {
            "branch" | "leaf" => {
                // Pick a node reachable from the captured root, not a leftover
                // content-addressed branch of an earlier root version.
                let (_, facts, _) = collect(&c, &cut).unwrap();
                let selected = facts
                    .iter()
                    .find(|fact| match &fact.value {
                        FactValue::Branch { .. } => damage == "branch",
                        FactValue::Leaf { .. } => damage == "leaf",
                        _ => false,
                    })
                    .unwrap();
                c.execute(
                    "DELETE FROM request_claim_nodes WHERE hash=?1",
                    [&selected.position.hash],
                )
                .unwrap();
            }
            "original" => {
                c.pragma_update(None, "foreign_keys", false).unwrap();
                c.execute("DELETE FROM commands WHERE command_id=?1", [&original])
                    .unwrap();
            }
            _ => {
                // Keep dependent content evidence while intentionally removing
                // the private original. This is fixture corruption, not cleanup.
                c.pragma_update(None, "foreign_keys", false).unwrap();
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [format!(
                        "execution-continuity:footprint:v1:{}",
                        hex::encode(Sha256::digest(original.as_bytes()))
                    )],
                )
                .unwrap();
            }
        }
        let before = c.total_changes();
        if damage == "original" {
            let (cursor, facts, _) = collect(&c, &cut).unwrap();
            assert_eq!(cursor.leaves(), 2);
            assert_eq!(cursor.blockers(), 1);
            assert!(facts.iter().any(|f| matches!(&f.value,FactValue::Leaf{value,relation:Relation::MissingOriginal,..} if value.request_id == original)));
        } else {
            assert!(
                collect(&c, &cut).is_err(),
                "missing {damage} was not refused"
            );
        }
        assert_eq!(before, c.total_changes());
    }
}
#[test]
fn reverse_pages_reject_omitted_frontiers_changed_facts_and_repeated_budget_exhaustion() {
    let f = Fixture::new(1);
    let c = f.store.lock().unwrap();
    let cut = f.cut(&c);
    let initial = cut.initial().unwrap();
    let mut bytes = 0;
    let (after, facts) = read_page(&c, &KEY, &cut, &initial, &mut |n| {
        bytes += n;
        Ok(())
    })
    .unwrap();
    assert_eq!(facts.len(), 64);
    assert!(bytes >= 64 * NODE_BYTES);
    let mut truncated = after.clone();
    truncated.pending.clear();
    assert!(cut
        .validate_transition(&initial, &truncated, &facts)
        .is_err());
    assert!(cut
        .validate_transition(&initial, &after, &facts[..63])
        .is_err());
    let mut changed = facts.clone();
    changed[0].position.hash = "f".repeat(64);
    assert!(cut.validate_transition(&initial, &after, &changed).is_err());
    let mut remaining = bytes;
    let mut charge = |n| {
        remaining = remaining.checked_sub(n).ok_or(Error::InvalidInput)?;
        Ok(())
    };
    assert_eq!(
        read_page(&c, &KEY, &cut, &initial, &mut charge).unwrap(),
        (after, facts)
    );
    assert!(read_page(&c, &KEY, &cut, &initial, &mut charge).is_err());
    assert!(read_page(&c, &[19; 32], &cut, &initial, &mut |_| Ok(())).is_err());
    assert!(read_page(&c, &KEY, &cut, &initial, &mut |_| Err(Error::InvalidInput)).is_err());
}
#[test]
fn a_new_valid_request_root_cannot_be_adopted_by_an_existing_reverse_cursor() {
    let mut f = Fixture::new(1);
    let (cut, cursor) = {
        let c = f.store.lock().unwrap();
        let cut = f.cut(&c);
        let (cursor, _) =
            read_page(&c, &KEY, &cut, &cut.initial().unwrap(), &mut |_| Ok(())).unwrap();
        (cut, cursor)
    };
    f.add();
    let c = f.store.lock().unwrap();
    let before = c.total_changes();
    assert!(read_page(&c, &KEY, &cut, &cursor, &mut |_| Ok(())).is_err());
    assert_eq!(before, c.total_changes());
}
