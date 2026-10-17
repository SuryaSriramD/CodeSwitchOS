//! Algorithm comparisons use the unchanged compiler, never new execution proof.
//! Real-reader tests below retain encrypted originals and their full witnesses.
use super::*;
use crate::commit_engine::execution_receipts::experiment::configuration_recipe;

struct Case {
    experiment: Uuid,
    projection: Projection,
    original: OriginalRow,
    receipt: Receipt,
    owned: bool,
}
impl Case {
    fn new(f: &Fixture, owned: bool) -> Self {
        let c = f.store.lock().unwrap();
        let original = original(&c, &f.command(1)).unwrap().unwrap();
        let receipt = original_receipt(&c, &KEY, &receipt_command(&f.command(1)))
            .unwrap()
            .unwrap();
        Self {
            experiment: f.experiment,
            projection: Projection {
                revision: 1,
                value: serde_json::from_str(&original.projection_json).unwrap(),
            },
            original,
            receipt,
            owned,
        }
    }
    fn sync(&mut self) {
        let revision = self.projection.revision;
        self.projection.value["revision"] = json!(revision);
        let source = self.projection.value["preparationSource"]["revision"]
            .as_u64()
            .unwrap();
        self.projection.value["preparationSource"]["commandId"] =
            json!(format!("experiment-workspace:{}:{source}", self.experiment));
        self.original.command = format!("experiment-configuration:{}:{revision}", self.experiment);
        self.original.projection_json = serde_json::to_string(&self.projection.value).unwrap();
    }
    fn fingerprint(
        &self,
        workspace_revision: u64,
        alter: impl FnOnce(&mut Vec<ProjectionGuard>, &mut Vec<NewEvent>, &mut CommitInventory),
    ) -> Result<String> {
        self.compiled(workspace_revision, alter).map(|v| v.0)
    }
    fn compiled(
        &self,
        workspace_revision: u64,
        alter: impl FnOnce(&mut Vec<ProjectionGuard>, &mut Vec<NewEvent>, &mut CommitInventory),
    ) -> Result<(String, usize, usize)> {
        let value = &self.projection.value;
        let name = format!(
            "qualification.experiment.configuration.v1.{}",
            self.experiment
        );
        let command = format!(
            "experiment-configuration:{}:{}",
            self.experiment, self.projection.revision
        );
        let mut events = vec![NewEvent::new(
            format!(
                "application:qualification-experiment-configuration:{}",
                self.experiment
            ),
            "experimentConfigurationObserved",
            value.clone(),
        )];
        let mut guards = vec![
            ProjectionGuard {
                key: EXECUTION.into(),
                expected_revision: self.receipt.before.revision,
            },
            ProjectionGuard {
                key: format!("qualification.experiment.workspace.v1.{}", self.experiment),
                expected_revision: workspace_revision,
            },
        ];
        let mut inventory = configuration_inventory(
            self.experiment,
            exact_uuid(value.pointer("/identity/workspaceId"))?,
            exact_uuid(value.pointer("/identity/volumeId"))?,
        );
        alter(&mut guards, &mut events, &mut inventory);
        let prepared = PreparedCommit::new(
            &name,
            self.projection.revision - 1,
            &command,
            value,
            &events,
            &[],
            &guards,
            self.owned.then_some(&inventory),
            0,
        )?;
        let base = serde_json::to_vec(&canonical_value(&serde_json::to_value((
            "guardedCommitV1",
            &name,
            self.projection.revision - 1,
            value,
            &events,
            &guards,
        ))?))?;
        let raw_bytes = if self.owned {
            base.len()
                + serde_json::to_vec(&canonical_value(&serde_json::to_value((
                    "inventoriedCommitV1",
                    &prepared.base_request_hash,
                    &inventory,
                    prepared.projection_bindings.as_ref().unwrap(),
                ))?))?
                .len()
        } else {
            base.len()
        };
        Ok((
            prepared.namespace_fingerprint().into(),
            prepared.commit_bytes,
            raw_bytes,
        ))
    }
    fn target(&mut self, workspace_revision: u64) {
        self.sync();
        self.original.fingerprint = self.fingerprint(workspace_revision, |_, _, _| {}).unwrap();
    }
    fn run(
        &self,
        tx: &rusqlite::Transaction<'_>,
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<()> {
        configuration_recipe::matches_original(
            tx,
            self.experiment,
            &self.projection,
            &self.original,
            &self.receipt,
            self.owned,
            charge,
        )
    }
}

#[test]
fn every_legal_configuration_guard_matches_unchanged_compiler_with_one_constant_preparation() {
    let f = Fixture::new(8);
    f.write(1, true, 5, 8);
    let mut case = Case::new(&f, true);
    // Escapes, Unicode, nested unsorted source text and number kinds exercise
    // complete JSON components; none can be mistaken for the guard suffix.
    case.projection.value["extra"] = serde_json::from_str(
        r#"{"z":"],{\"expected_revision\":8}\\\n雪","a":[null,true,1.25,{"y":2,"x":1}]}"#,
    )
    .unwrap();
    let before = f.count();
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    for owned in [false, true] {
        case.owned = owned;
        for revision in 1..=4 {
            case.projection.revision = revision;
            for source in 1..=8 {
                case.projection.value["preparationSource"]["revision"] = json!(source);
                for candidate in source..=8 {
                    case.target(candidate);
                    let (result, counts) =
                        configuration_recipe::counts::capture(|| case.run(&tx, &mut |_| Ok(())));
                    result.unwrap();
                    assert_eq!(counts, [1, (9 - source) as u32]);
                }
            }
        }
    }
    tx.commit().unwrap();
    drop(c);
    assert_eq!(f.count(), before);
}

#[test]
fn coherent_wrong_guards_events_inventory_and_payload_never_match() {
    let f = Fixture::new(8);
    f.write(1, true, 5, 8);
    let mut case = Case::new(&f, true);
    case.target(6);
    let before = f.count();
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    for which in 0..6 {
        case.original.fingerprint = case
            .fingerprint(6, |guards, events, inventory| match which {
                0 => {
                    guards.pop();
                }
                1 => guards.push(ProjectionGuard {
                    key: "unexpected.guard".into(),
                    expected_revision: 0,
                }),
                2 => guards[1].expected_revision = 4,
                3 => guards[1].expected_revision = 9,
                4 => events[0].payload["extra"] = json!("altered original event"),
                _ => inventory.command.resources.clear(),
            })
            .unwrap();
        assert!(
            matches!(case.run(&tx, &mut |_| Ok(())), Err(Error::IntegrityFailed)),
            "case {which}"
        );
    }
    case.target(6);
    case.projection.value["extra"] = json!("changed after original fingerprint");
    case.sync();
    assert!(matches!(
        case.run(&tx, &mut |_| Ok(())),
        Err(Error::IntegrityFailed)
    ));
    tx.commit().unwrap();
    drop(c);
    assert_eq!(f.count(), before);
}

#[test]
fn original_sensitive_and_byte_bounds_remain_compiler_equivalent() {
    let f = Fixture::new(8);
    f.write(1, true, 5, 8);
    let mut case = Case::new(&f, true);
    let before = f.count();
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    for secret in [
        json!({"plain":"Bearer abcdefghijklmnopqrstuvwxyz"}),
        json!({"password":"arbitrary innocent-looking value"}),
        json!({"plain":"sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890"}),
    ] {
        case.projection.value["extra"] = secret;
        case.sync();
        assert!(matches!(
            case.fingerprint(5, |_, _, _| {}),
            Err(Error::SensitiveData)
        ));
        assert!(matches!(
            case.run(&tx, &mut |_| Ok(())),
            Err(Error::SensitiveData)
        ));
    }
    // Historical configuration's stricter192KiB input bound is exercised in
    // the real reader separately. This pure matcher must also preserve the
    // unchanged compiler's8MiB request bound, including base+owned wrapper.
    for owned in [false, true] {
        case.owned = owned;
        case.projection.value["extra"] = json!("x".repeat(MAX_COMMIT_BYTES / 2));
        case.sync();
        assert!(matches!(
            case.fingerprint(5, |_, _, _| {}),
            Err(Error::InvalidInput)
        ));
        assert!(matches!(
            case.run(&tx, &mut |_| Ok(())),
            Err(Error::InvalidInput)
        ));
    }
    tx.commit().unwrap();
    drop(c);
    assert_eq!(f.count(), before);
}

#[test]
fn first_later_and_final_charges_refuse_and_keep_aggregate_accounting() {
    let f = Fixture::new(8);
    f.write(1, true, 5, 8);
    let mut case = Case::new(&f, true);
    case.target(8);
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut charges = vec![];
    case.run(&tx, &mut |n| {
        charges.push(n);
        Ok(())
    })
    .unwrap();
    assert_eq!(charges.last(), Some(&0));
    for rejected in [0, 1, 4, charges.len() - 1] {
        let mut visited = 0usize;
        let result = case.run(&tx, &mut |n| {
            assert_eq!(n, charges[visited]);
            let fail = visited == rejected;
            visited += 1;
            if fail {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        });
        assert!(matches!(result, Err(Error::InvalidInput)));
        assert_eq!(visited, rejected + 1);
    }
    let limit = *charges.iter().max().unwrap();
    assert!(charges.iter().sum::<usize>() > limit);
    let mut total = 0usize;
    assert!(case
        .run(&tx, &mut |n| {
            assert!(n <= limit);
            total += n;
            if total > limit {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        })
        .is_err());
    // One legal candidate still has its terminal check, without a later loop.
    case.projection.value["preparationSource"]["revision"] = json!(8);
    case.target(8);
    let (result, counts) = configuration_recipe::counts::capture(|| {
        case.run(&tx, &mut |n| {
            if n == 0 {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        })
    });
    assert!(matches!(result, Err(Error::InvalidInput)));
    assert_eq!(counts, [1, 1]);
}

#[test]
fn actual_scope_interruption_between_candidates_stays_sticky() {
    let f = Fixture::new(8);
    f.write(1, true, 5, 8);
    let mut case = Case::new(&f, true);
    case.target(8);
    let gate = f.store.dispatch_guard().unwrap();
    let scope = f.store.evidence_read_budget(&gate).unwrap();
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut visited = 0usize;
    let rejected = case.run(&tx, &mut |n| {
        visited += 1;
        if visited == 5 {
            // Genuine negative read-budget interruption, not a forged proof.
            evidence_read_budget::charge(usize::MAX)?;
        }
        evidence_read_budget::charge(n).map_err(Into::into)
    });
    assert!(rejected.is_err());
    assert!(scope.check().is_err());
    assert!(case
        .run(&tx, &mut |n| evidence_read_budget::charge(n)
            .map_err(Into::into))
        .is_err());
    drop(tx);
    drop(c);
    drop(scope);
}

#[test]
fn real_original_reads_reprepare_and_respect_configuration_byte_preflight() {
    let f = Fixture::new(6);
    let expected = f.write(1, true, 5, 6);
    let before = f.count();
    for _ in 0..2 {
        let (result, counts) = configuration_recipe::counts::capture(|| f.read(1));
        assert_eq!(result.unwrap(), Some(expected.clone()));
        assert_eq!(counts, [1, 4]);
    }
    // A later corruption must fail the next full read before any recipe can
    // supply evidence. Keep SQLite's JSON constraint valid while exceeding the
    // production byte preflight by exactly one byte; these bytes are not decoded.
    let oversized = serde_json::to_string(&" ".repeat(CONFIGURATION_BYTES - 1)).unwrap();
    assert_eq!(oversized.len(), CONFIGURATION_BYTES + 1);
    f.corrupt(|c| {
        assert_eq!(
            c.execute(
                "UPDATE commands SET projection_json=?1 WHERE command_id=?2",
                params![oversized, f.command(1)]
            )
            .unwrap(),
            1
        );
    });
    let (result, counts) = configuration_recipe::counts::capture(|| f.read(1));
    assert!(matches!(result, Err(Error::InvalidInput)));
    assert_eq!(counts, [0, 0]);
    assert_eq!(f.count(), before);
}

#[test]
fn prospective_continuity_reserve_does_not_add_a_read_time_commit_cap() {
    let f = Fixture::new(8);
    f.write(1, true, 5, 8);
    let mut case = Case::new(&f, true);
    // This compiler-level comparison intentionally exceeds the public
    // configuration body cap: it isolates new_internal's overflow-only quote
    // semantics without pretending the large value is readable history.
    case.projection.value["preparationSource"]["revision"] = json!(8);
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    for owned in [false, true] {
        case.owned = owned;
        case.projection.value["extra"] = json!("");
        case.sync();
        let empty = case.compiled(8, |_, _, _| {}).unwrap();
        // ASCII payload occurs exactly twice (projection + single event).
        // All digest fields retain64 bytes, so this computes the exact edge.
        let padding = (MAX_COMMIT_BYTES - empty.2) / 2;
        case.projection.value["extra"] = json!("x".repeat(padding));
        case.sync();
        let (fingerprint, reserve, raw_bytes) = case.compiled(8, |_, _, _| {}).unwrap();
        assert!(raw_bytes <= MAX_COMMIT_BYTES);
        assert!(MAX_COMMIT_BYTES - raw_bytes <= 1);
        assert!(reserve > MAX_COMMIT_BYTES);
        case.original.fingerprint = fingerprint;
        case.run(&tx, &mut |_| Ok(())).unwrap();
    }
}

#[test]
fn maximum_configuration_body_keeps_existing_real_scope_and_row_limits() {
    let f = Fixture::new(8);
    f.write(1, true, 5, 8);
    let mut case = Case::new(&f, true);
    case.projection.revision = 2;
    case.projection.value["extra"] = json!("");
    case.sync();
    let padding = CONFIGURATION_BYTES - case.original.projection_json.len();
    case.projection.value["extra"] = json!("x".repeat(padding));
    case.sync();
    assert_eq!(case.original.projection_json.len(), CONFIGURATION_BYTES);
    f.store
        .commit_with_inventory(
            &f.key(),
            1,
            &f.command(2),
            &case.projection.value,
            &[NewEvent::new(
                format!(
                    "application:qualification-experiment-configuration:{}",
                    f.experiment
                ),
                "experimentConfigurationObserved",
                case.projection.value.clone(),
            )],
            &[],
            &[
                ProjectionGuard {
                    key: EXECUTION.into(),
                    expected_revision: 1,
                },
                ProjectionGuard {
                    key: format!("qualification.experiment.workspace.v1.{}", f.experiment),
                    expected_revision: 8,
                },
            ],
            &configuration_inventory(f.experiment, f.workspace, f.volume),
        )
        .unwrap();
    let before = f.count();
    let gate = f.store.dispatch_guard().unwrap();
    let scope = f.store.evidence_read_budget(&gate).unwrap();
    let (result, counts) = configuration_recipe::counts::capture(|| f.read(2));
    assert_eq!(result.unwrap().unwrap().projection, case.projection.value);
    assert_eq!(counts, [1, 4]);
    scope.check_unchanged().unwrap();
    drop(scope);
    assert_eq!(f.count(), before);
}
