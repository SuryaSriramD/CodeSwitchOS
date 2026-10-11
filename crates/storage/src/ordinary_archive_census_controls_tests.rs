use super::*;
use commit_engine::execution_receipts::census_range::{self, controls};
fn legacy(dir: &tempfile::TempDir, prefix: &str, count: usize) -> Store {
    let path = dir.path().join("legacy.db");
    let old = crate::commit_engine::legacy_fixture::LegacyFixture::new(&path, &KEY, 8);
    for i in 0..count {
        let id = format!("{prefix}-{i}");
        old.commit(&id, 0, &id, &json!({"held":id}), &[]);
    }
    drop(old.finish());
    Store::open(path, &KEY).unwrap()
}
fn private_rows(c: &Connection) -> Vec<(String, String)> {
    let mut statement=c.prepare("SELECT projection_key,command_id FROM commands WHERE command_id LIKE 'execution-continuity:baseline:v1:%' ORDER BY command_id LIMIT 100").unwrap();
    let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
}

#[test]
fn baseline_page_membership_is_anchored_without_upgrading_legacy_execution() {
    let dir = tempfile::tempdir().unwrap();
    let store = legacy(&dir, "legacy", 65);
    let c = store.lock().unwrap();
    let before = c.total_changes();
    let mut b = proof::Budget::new();
    let cut = census_range::capture(&c, &KEY, &mut |n| b.add(n)).unwrap();
    assert_eq!(
        serde_json::to_value(&cut).unwrap()["anchorKind"],
        "legacyUnproven"
    );
    let rows = private_rows(&c);
    assert_eq!(rows.len(), 3);
    for (primary, command) in &rows {
        let mut b = proof::Budget::new();
        assert!(matches!(
            controls::authenticate(&c, &KEY, &cut, primary, command, &mut |n| b.add(n)).unwrap(),
            controls::Control::BaselinePage
        ));
    }
    let mut b = proof::Budget::new();
    assert!(matches!(
        controls::authenticate(
            &c,
            &KEY,
            &cut,
            "execution.continuity.anchor.v1",
            "execution-continuity:anchor:v1",
            &mut |n| b.add(n)
        )
        .unwrap(),
        controls::Control::Anchor
    ));
    assert_eq!(c.total_changes(), before);
}
#[test]
fn missing_expected_baseline_child_refuses_even_when_no_physical_child_survives() {
    for remove_command in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = legacy(&dir, "legacy", 65);
        let cut = {
            let c = store.lock().unwrap();
            let mut b = proof::Budget::new();
            census_range::capture(&c, &KEY, &mut |n| b.add(n)).unwrap()
        };
        let damage = Connection::open(dir.path().join("legacy.db")).unwrap();
        damage
            .pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        damage.pragma_update(None, "foreign_keys", false).unwrap();
        let (primary,command):(String,String)=damage.query_row("SELECT projection_key,command_id FROM commands WHERE command_id LIKE 'execution-continuity:baseline:v1:%' AND json_extract(projection_json,'$.kind')='leaf' LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        if remove_command {
            assert_eq!(
                damage
                    .execute("DELETE FROM commands WHERE command_id=?1", [&command])
                    .unwrap(),
                1
            );
        } else {
            assert_eq!(
                damage
                    .execute(
                        "DELETE FROM projections WHERE projection_key=?1",
                        [&primary]
                    )
                    .unwrap(),
                1
            );
        }
        drop(damage);
        let c = store.lock().unwrap();
        let before = c.total_changes();
        let mut b = proof::Budget::new();
        assert!(controls::authenticate(
            &c,
            &KEY,
            &cut,
            "execution.continuity.anchor.v1",
            "execution-continuity:anchor:v1",
            &mut |n| b.add(n)
        )
        .is_err());
        assert_eq!(c.total_changes(), before);
    }
}
#[test]
fn valid_unrelated_baseline_page_cannot_enter_the_anchor_membership() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let destination = legacy(&a, "first", 2);
    let source = legacy(&b, "other", 2);
    let src = source.lock().unwrap();
    let (primary, command) = private_rows(&src).pop().unwrap();
    let p: (String, i64, String) = src
        .query_row(
            "SELECT projection_key,revision,value_json FROM projections WHERE projection_key=?1",
            [&primary],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let cmd:(String,String,String,String,String,String)=src.query_row("SELECT command_id,projection_key,request_hash,result_json,projection_json,recorded_at FROM commands WHERE command_id=?1",[&command],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).unwrap();
    let inv:(String,String,String,String)=src.query_row("SELECT command_id,base_request_hash,inventory_json,projection_bindings_json FROM data_inventory_commits WHERE command_id=?1",[&command],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    let records:Vec<(String,String,String,String,String)>=src.prepare("SELECT record_kind,record_id,origin_command_id,content_hash,ownership_json FROM data_inventory_records WHERE origin_command_id=?1").unwrap().query_map([&command],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    let dst = destination.lock().unwrap();
    dst.execute(
        "INSERT INTO projections(projection_key,revision,value_json)VALUES(?1,?2,?3)",
        params![p.0, p.1, p.2],
    )
    .unwrap();
    dst.execute("INSERT INTO commands(command_id,projection_key,request_hash,result_json,projection_json,recorded_at)VALUES(?1,?2,?3,?4,?5,?6)",params![cmd.0,cmd.1,cmd.2,cmd.3,cmd.4,cmd.5]).unwrap();
    dst.execute("INSERT INTO data_inventory_commits(command_id,base_request_hash,inventory_json,projection_bindings_json)VALUES(?1,?2,?3,?4)",params![inv.0,inv.1,inv.2,inv.3]).unwrap();
    for r in records {
        dst.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json)VALUES(?1,?2,?3,?4,?5)",params![r.0,r.1,r.2,r.3,r.4]).unwrap();
    }
    let mut budget = proof::Budget::new();
    let cut = census_range::capture(&dst, &KEY, &mut |n| budget.add(n)).unwrap();
    let before = dst.total_changes();
    let mut budget = proof::Budget::new();
    assert!(matches!(
        controls::authenticate(&dst, &KEY, &cut, &primary, &command, &mut |n| budget.add(n)),
        Err(Error::IntegrityFailed)
    ));
    assert_eq!(dst.total_changes(), before);
}
