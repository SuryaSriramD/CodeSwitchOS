//! Actual migration/accounting originals; pure native owner classification is
//! stubbed only by the existing activation fixture. No production activation.
use super::*;
use std::collections::BTreeSet;
const PAGE_PREFIX: &str = "ordinary.archive.v1.blocker-page.";
fn observe(f: &Fixture) -> Result<(BTreeSet<String>, String)> {
    let _dispatch = f.store.dispatch_guard()?;
    let c = f.store.lock()?;
    let freeze = source_owner::metadata_freeze(&c, &APP_KEY)?;
    let mut bytes = 0usize;
    let started = std::time::Instant::now();
    capture_blocker_controls(&c, &APP_KEY, &freeze, &mut |n| {
        bytes = bytes.checked_add(n).ok_or(Error::InvalidInput)?;
        if bytes > 32 * 1024 * 1024 || started.elapsed() > std::time::Duration::from_secs(5) {
            return Err(Error::InvalidInput);
        }
        Ok(())
    })
}
fn first_page(f: &Fixture) -> (String, String) {
    f.store.lock().unwrap().query_row(
        "SELECT projection_key,command_id FROM commands WHERE projection_key>=?1 AND projection_key<?2 ORDER BY projection_key LIMIT 1",
        params![PAGE_PREFIX,"ordinary.archive.v1.blocker-page/"], |r| Ok((r.get(0)?,r.get(1)?)),
    ).unwrap()
}
fn corrupt(f: &Fixture, action: impl FnOnce(&Connection)) {
    // Deliberate disposable damage, never relaxing the production connection.
    let c = Connection::open(f.dir.path().join("blockers.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", hex::encode(APP_KEY)))
        .unwrap();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    action(&c);
    drop(c);
    assert!(f
        .store
        .lock()
        .unwrap()
        .query_row("PRAGMA foreign_keys", [], |r| r.get::<_, bool>(0))
        .unwrap());
}
fn continuity(f: &Fixture, command: &str) -> (String, String) {
    f.store.lock().unwrap().query_row(
        "SELECT command_id,json_extract(projection_json,'$.footprint.key') FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1",
        [command], |r| Ok((r.get(0)?,r.get(1)?)),
    ).unwrap()
}
#[test]
fn empty_source_controls_have_exact_empty_page_set_without_writes() {
    let f = Fixture::new(0, false);
    f.finish();
    let before = f.store.lock().unwrap().total_changes();
    assert!(observe(&f).unwrap().0.is_empty());
    assert_eq!(f.store.lock().unwrap().total_changes(), before);
}
#[test]
fn exact_replay_includes_historical_and_intermediate_pages_and_reopens() {
    let mut f = Fixture::new(2, false);
    f.finish();
    let before = f.store.lock().unwrap().total_changes();
    let captured = observe(&f).unwrap();
    let (roots, retained): (BTreeSet<String>, usize) = {
        let c = f.store.lock().unwrap();
        let roots = c
            .prepare("SELECT projection_json FROM commands WHERE projection_key=?1")
            .unwrap()
            .query_map([KEY], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|v| {
                let value: Value = serde_json::from_str(&v.unwrap()).unwrap();
                value
            })
            .collect::<Vec<_>>()
            .iter()
            .flat_map(|v| {
                [
                    v.pointer("/accounting/scopes/digest"),
                    v.pointer("/accounting/ledger/digest"),
                ]
            })
            .flatten()
            .filter_map(Value::as_str)
            .map(|v| format!("{PAGE_PREFIX}{v}"))
            .collect();
        let count = c
            .query_row(
                "SELECT COUNT(*) FROM commands WHERE projection_key>=?1 AND projection_key<?2",
                params![PAGE_PREFIX, "ordinary.archive.v1.blocker-page/"],
                |r| r.get(0),
            )
            .unwrap();
        (roots, count)
    };
    assert_eq!(captured.0.len(), retained);
    assert!(
        captured.0.difference(&roots).next().is_some(),
        "actual staged intermediates must also be accounted"
    );
    assert_eq!(f.store.lock().unwrap().total_changes(), before);
    assert!(f.query(f.projects[0]).unwrap().is_blocked());
    f.store = Store::open(f.dir.path().join("blockers.db"), &APP_KEY).unwrap();
    assert_eq!(observe(&f).unwrap(), captured);
}
#[test]
fn resolved_owner_retains_prior_pages_and_does_not_create_native_authority() {
    let f = Fixture::new(0, true);
    f.finish();
    let before = observe(&f).unwrap();
    activity(&f);
    {
        let gate = f.store.dispatch_guard().unwrap();
        let (writers, activity) = capture(&f, &gate);
        resolve_owner(&f, &gate, &writers, &activity);
    }
    let after = observe(&f).unwrap();
    assert!(before.0.is_subset(&after.0));
    assert!(after.0.len() > before.0.len());
    assert_ne!(before.1, after.1);
    assert!(publication::activation(&f.store.lock().unwrap()).is_err());
}
#[test]
fn page_head_original_q_or_private_footprint_loss_never_becomes_known_control() {
    for damaged in ["head", "original", "q", "footprint", "inventory_only"] {
        let f = Fixture::new(1, false);
        f.finish();
        observe(&f).unwrap();
        let (page, command) = first_page(&f);
        let (q, footprint) = continuity(&f, &command);
        corrupt(&f, |c| match damaged {
            "head" => assert_eq!(
                c.execute("DELETE FROM projections WHERE projection_key=?1", [&page])
                    .unwrap(),
                1
            ),
            "original" => assert_eq!(
                c.execute("DELETE FROM commands WHERE command_id=?1", [&command])
                    .unwrap(),
                1
            ),
            "q" => assert_eq!(
                c.execute("DELETE FROM commands WHERE command_id=?1", [&q])
                    .unwrap(),
                1
            ),
            "footprint" => assert_eq!(
                c.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [&footprint]
                )
                .unwrap(),
                1
            ),
            "inventory_only" => {
                assert_eq!(
                    c.execute("DELETE FROM commands WHERE command_id=?1", [&command])
                        .unwrap(),
                    1
                );
                assert_eq!(
                    c.execute("DELETE FROM projections WHERE projection_key=?1", [&page])
                        .unwrap(),
                    1
                );
            }
            _ => unreachable!(),
        });
        assert!(observe(&f).is_err(), "damage {damaged}");
    }
}
#[test]
fn changed_or_swapped_page_bytes_refuse_even_when_all_keys_remain() {
    for swapped in [false, true] {
        let f = Fixture::new(2, false);
        f.finish();
        observe(&f).unwrap();
        let (page, _) = first_page(&f);
        corrupt(&f, |c| {
            let replacement = if swapped {
                c.query_row("SELECT value_json FROM projections WHERE projection_key>=?1 AND projection_key<?2 AND projection_key<>?3 LIMIT 1",params![PAGE_PREFIX,"ordinary.archive.v1.blocker-page/",page],|r|r.get::<_,String>(0)).unwrap()
            } else {
                "{}".into()
            };
            assert_eq!(
                c.execute(
                    "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
                    params![replacement, page]
                )
                .unwrap(),
                1
            );
        });
        assert!(observe(&f).is_err());
    }
}
#[test]
fn authenticated_orphan_page_is_not_excluded_by_its_namespace_or_valid_shape() {
    let f = Fixture::new(1, false);
    f.finish();
    observe(&f).unwrap();
    let page = {
        let c = f.store.lock().unwrap();
        let freeze = source_owner::metadata_freeze(&c, &APP_KEY).unwrap();
        let mut pages = Pages::new(
            &c,
            freeze.manifest.epoch,
            &freeze.manifest.digest().unwrap(),
        );
        pages
            .set(&None, TreeKind::Scopes, "a".into(), EntryValue::Count(99))
            .unwrap();
        pages.records().unwrap().pop().unwrap()
    };
    f.store
        .commit_with_inventory(
            &page.key,
            0,
            &page.command,
            &page.value,
            &[],
            &[],
            &[],
            &page.inventory,
        )
        .unwrap();
    assert!(f
        .store
        .authenticated_command_projection(&page.key, &page.command)
        .unwrap()
        .is_some());
    assert!(observe(&f).is_err());
}
#[test]
fn missing_interior_parent_and_source_step_continuity_remain_refused() {
    for remove_q in [false, true] {
        let f = Fixture::new(1, false);
        f.finish();
        observe(&f).unwrap();
        let command = {
            let c = f.store.lock().unwrap();
            original_at(&c, &APP_KEY, 1)
                .unwrap()
                .1
                .publication_id
                .to_string()
        };
        let target = if remove_q {
            continuity(&f, &command).0
        } else {
            command
        };
        corrupt(&f, |c| {
            assert_eq!(
                c.execute("DELETE FROM commands WHERE command_id=?1", [target])
                    .unwrap(),
                1
            )
        });
        assert!(observe(&f).is_err());
    }
}
#[test]
fn accounting_parent_schema_only_corruption_refuses_without_payload_change() {
    let f = Fixture::new(1, false);
    f.finish();
    observe(&f).unwrap();
    let sequence = {
        let c = f.store.lock().unwrap();
        c.query_row("SELECT CAST(json_extract(result_json,'$.first_sequence') AS INTEGER) FROM commands WHERE projection_key=?1 AND json_extract(projection_json,'$.accounting') IS NOT NULL ORDER BY CAST(json_extract(result_json,'$.revision') AS INTEGER) LIMIT 1",[KEY],|r|r.get::<_,u64>(0)).unwrap()
    };
    corrupt(&f, |c| {
        c.pragma_update(None, "ignore_check_constraints", true)
            .unwrap();
        assert_eq!(
            c.execute(
                "UPDATE events SET schema_version=2 WHERE sequence=?1",
                [sequence]
            )
            .unwrap(),
            1
        );
    });
    assert!(observe(&f).is_err());
}
#[test]
fn caller_budget_exhaustion_refuses_instead_of_returning_partial_page_membership() {
    let f = Fixture::new(1, false);
    f.finish();
    let _dispatch = f.store.dispatch_guard().unwrap();
    let c = f.store.lock().unwrap();
    let freeze = source_owner::metadata_freeze(&c, &APP_KEY).unwrap();
    let before = c.total_changes();
    let mut charged = 0;
    let result = capture_blocker_controls(&c, &APP_KEY, &freeze, &mut |n| {
        charged += n;
        if charged > 1 {
            Err(Error::InvalidInput)
        } else {
            Ok(())
        }
    });
    assert!(matches!(result, Err(Error::InvalidInput)));
    assert_eq!(c.total_changes(), before);
}

#[test]
fn additional_command_alias_cannot_hide_behind_an_already_known_page_key() {
    let f = Fixture::new(1, false);
    f.finish();
    observe(&f).unwrap();
    let (_, command) = first_page(&f);
    corrupt(&f, |c| {
        assert_eq!(c.execute("INSERT INTO commands(command_id,projection_key,request_hash,result_json,projection_json,recorded_at) SELECT 'foreign-page-original',projection_key,request_hash,json_set(result_json,'$.revision',0),projection_json,recorded_at FROM commands WHERE command_id=?1",[command]).unwrap(),1);
    });
    assert!(observe(&f).is_err());
}
#[test]
fn missing_frozen_source_original_cannot_be_replaced_by_control_page_contents() {
    let f = Fixture::new(1, false);
    f.finish();
    observe(&f).unwrap();
    corrupt(&f, |c| {
        assert_eq!(
            c.execute("DELETE FROM commands WHERE command_id='blocker-source'", [])
                .unwrap(),
            1
        )
    });
    assert!(observe(&f).is_err());
}

#[test]
fn orphan_q_or_private_source_survivor_refuses_after_all_page_surfaces_are_removed() {
    for only_footprint in [false, true] {
        let f = Fixture::new(1, false);
        f.finish();
        observe(&f).unwrap();
        let orphan = {
            let c = f.store.lock().unwrap();
            let freeze = source_owner::metadata_freeze(&c, &APP_KEY).unwrap();
            let mut pages = Pages::new(
                &c,
                freeze.manifest.epoch,
                &freeze.manifest.digest().unwrap(),
            );
            pages
                .set(&None, TreeKind::Scopes, "a".into(), EntryValue::Count(93))
                .unwrap();
            pages.records().unwrap().pop().unwrap()
        };
        f.store
            .commit_with_inventory(
                &orphan.key,
                0,
                &orphan.command,
                &orphan.value,
                &[],
                &[],
                &[],
                &orphan.inventory,
            )
            .unwrap();
        let (q, footprint) = continuity(&f, &orphan.command);
        // A later original keeps shared Q HEAD independent of this orphan.
        f.store
            .commit(
                "fixture.after-orphan",
                0,
                "after-orphan",
                &json!({"done":true}),
                &[],
            )
            .unwrap();
        corrupt(&f, |c| {
            assert_eq!(
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [&orphan.command]
                )
                .unwrap(),
                1
            );
            assert_eq!(
                c.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [&orphan.key]
                )
                .unwrap(),
                1
            );
            assert_eq!(c.execute("DELETE FROM data_inventory_records WHERE (record_kind='command' AND record_id=?1) OR (record_kind='projection' AND record_id=?2)",params![orphan.command,orphan.key]).unwrap(),2);
            assert_eq!(
                c.execute(
                    "DELETE FROM data_inventory_commits WHERE command_id=?1",
                    [&orphan.command]
                )
                .unwrap(),
                1
            );
            if only_footprint {
                assert_eq!(
                    c.execute("DELETE FROM commands WHERE command_id=?1", [&q])
                        .unwrap(),
                    1
                );
                assert_eq!(c.execute("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id=?1",[&q]).unwrap(),1);
                assert_eq!(
                    c.execute(
                        "DELETE FROM data_inventory_commits WHERE command_id=?1",
                        [&q]
                    )
                    .unwrap(),
                    1
                );
                // Keep only the actual raw footprint head, no routing inventory
                // or footprint command may supply a page-family discovery row.
                let source_command:String=c.query_row("SELECT origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[&footprint],|r|r.get(0)).unwrap();
                assert_eq!(
                    c.execute(
                        "DELETE FROM commands WHERE command_id=?1",
                        [&source_command]
                    )
                    .unwrap(),
                    1
                );
                assert_eq!(c.execute("DELETE FROM data_inventory_records WHERE (record_kind='command' AND record_id=?1) OR (record_kind='projection' AND record_id=?2)",params![source_command,footprint]).unwrap(),2);
                assert_eq!(
                    c.execute(
                        "DELETE FROM data_inventory_commits WHERE command_id=?1",
                        [&source_command]
                    )
                    .unwrap(),
                    1
                );
            }
        });
        assert!(observe(&f).is_err(), "only_footprint={only_footprint}");
    }
}
