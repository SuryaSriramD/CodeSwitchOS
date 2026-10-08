//! Bounded indexed receipt discovery. The returned ID is only a locator;
//! callers must authenticate its exact projection and immutable event receipt.
use super::*;
impl Store {
    pub fn latest_command_id(&self, key: &str) -> Result<Option<String>> {
        validate_id(key)?;
        let connection = self.lock()?;
        latest_command_id_in(&connection, key)
    }
}
pub(super) fn latest_command_id_in(connection: &Connection, key: &str) -> Result<Option<String>> {
    let mut statement=connection.prepare("SELECT command_id, CAST(json_extract(result_json, '$.revision') AS INTEGER) AS revision FROM commands INDEXED BY commands_projection_revision WHERE projection_key = ?1 ORDER BY CAST(json_extract(result_json, '$.revision') AS INTEGER) DESC LIMIT 2")?;
    let rows = statement
        .query_map([key], |row| {
            Ok((evidence_read_budget::text(row, 0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if rows.iter().any(|(_, r)| *r <= 0) || (rows.len() == 2 && rows[0].1 == rows[1].1) {
        return Err(Error::IntegrityFailed);
    }
    Ok(rows.into_iter().next().map(|(id, _)| id))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn existing_v1_store_migrates_index_and_preserves_exact_receipts_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        let key = [93; 32];
        {
            let c = open_keyed(&path, &key, false).unwrap();
            c.execute_batch(include_str!("schema.sql")).unwrap();
            c.pragma_update(None, "user_version", 1).unwrap();
        }
        let store = Store::open(&path, &key).unwrap();
        assert_eq!(store.latest_command_id("head").unwrap(), None);
        store
            .commit(
                "head",
                0,
                "z-first",
                &serde_json::json!({"first":true}),
                &[],
            )
            .unwrap();
        store
            .commit("other", 0, "irrelevant", &serde_json::json!({}), &[])
            .unwrap();
        store
            .commit(
                "head",
                1,
                "a-second",
                &serde_json::json!({"last":true}),
                &[],
            )
            .unwrap();
        assert_eq!(
            store.latest_command_id("head").unwrap().as_deref(),
            Some("a-second")
        );
        assert!(store
            .load_command_evidence("head", "z-first")
            .unwrap()
            .unwrap()
            .projection["first"]
            .as_bool()
            .unwrap());
        let plan=store.lock().unwrap().prepare("EXPLAIN QUERY PLAN SELECT command_id FROM commands INDEXED BY commands_projection_revision WHERE projection_key='head' ORDER BY CAST(json_extract(result_json, '$.revision') AS INTEGER) DESC LIMIT 2").unwrap().query_map([],|r|r.get::<_,String>(3)).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap();
        assert!(plan
            .iter()
            .any(|line| line.contains("commands_projection_revision")));
        assert!(!plan.iter().any(|line| line.contains("TEMP B-TREE")));
        drop(store);
        let reopened = Store::open(&path, &key).unwrap();
        assert_eq!(
            reopened.latest_command_id("head").unwrap().as_deref(),
            Some("a-second")
        );
        assert_eq!(
            reopened
                .lock()
                .unwrap()
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            SCHEMA_VERSION
        );
    }
    #[test]
    fn latest_query_rejects_tied_or_invalid_revisions_and_wrong_receipt_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("data.db"), &[94; 32]).unwrap();
        store
            .commit("head", 0, "one", &serde_json::json!({}), &[])
            .unwrap();
        assert!(store.load_command_evidence("other", "one").is_err());
        store.lock().unwrap().execute("INSERT INTO commands SELECT 'tied',projection_key,request_hash,result_json,projection_json,recorded_at FROM commands WHERE command_id='one'",[]).unwrap();
        assert!(matches!(
            store.latest_command_id("head"),
            Err(Error::IntegrityFailed)
        ));
        store
            .lock()
            .unwrap()
            .execute("DELETE FROM commands WHERE command_id='tied'", [])
            .unwrap();
        store.lock().unwrap().execute("UPDATE commands SET result_json=json_set(result_json,'$.revision',0) WHERE command_id='one'",[]).unwrap();
        assert!(matches!(
            store.latest_command_id("head"),
            Err(Error::IntegrityFailed)
        ));
        assert!(store.latest_command_id("").is_err());
    }
    #[test]
    fn restore_v1_encrypted_backup_migrates_only_destination_and_preserves_search_receipts() {
        let dir = tempfile::tempdir().unwrap();
        let key = [95; 32];
        let original = dir.path().join("original.db");
        let backup = dir.path().join("v1.backup");
        let target = dir.path().join("restored.db");
        let store = Store::open(&original, &key).unwrap();
        store
            .commit(
                "project-head",
                0,
                "old-command",
                &serde_json::json!({"source":"v1"}),
                &[NewEvent::new(
                    "project",
                    "history",
                    serde_json::json!({"text":"archived cobalt"}),
                )],
            )
            .unwrap();
        {
            let c = store.lock().unwrap();
            crate::request_claims::remove_dormant_schema_for_legacy_fixture(&c);
            c.execute_batch("DROP TABLE storage_format_versions; DROP TABLE data_inventory_references; DROP TABLE data_inventory_records; DROP TABLE data_inventory_commits; DROP INDEX commands_projection_revision; PRAGMA user_version=1;")
                .unwrap();
        }
        store.backup_to(&backup).unwrap();
        drop(store);
        let before = Sha256::digest(fs::read(&backup).unwrap());
        let restored = Store::restore_from(&backup, &target, &key).unwrap();
        assert_eq!(
            restored
                .lock()
                .unwrap()
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            SCHEMA_VERSION
        );
        assert_eq!(
            restored
                .latest_command_id("project-head")
                .unwrap()
                .as_deref(),
            Some("old-command")
        );
        assert_eq!(
            restored
                .load_command_evidence("project-head", "old-command")
                .unwrap()
                .unwrap()
                .projection,
            serde_json::json!({"source":"v1"})
        );
        assert_eq!(
            restored
                .search_kind("project", "history", "cobalt", 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(Sha256::digest(fs::read(&backup).unwrap()), before);
        let source = open_keyed(&backup, &key, true).unwrap();
        assert_eq!(
            source
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
    #[test]
    fn restore_rejects_newer_zero_and_invalid_layout_sources_without_creating_target() {
        let dir = tempfile::tempdir().unwrap();
        let key = [96; 32];
        for (index, version, broken) in [(0, 9, false), (1, 0, false), (2, 1, true)] {
            let path = dir.path().join(format!("source-{index}.db"));
            let target = dir.path().join(format!("target-{index}.db"));
            let store = Store::open(&path, &key).unwrap();
            {
                let c = store.lock().unwrap();
                if broken {
                    c.execute("DROP TABLE commands", []).unwrap();
                }
                c.pragma_update(None, "user_version", version).unwrap();
            }
            drop(store);
            let before = Sha256::digest(fs::read(&path).unwrap());
            assert!(Store::restore_from(&path, &target, &key).is_err());
            assert!(!target.exists());
            assert_eq!(Sha256::digest(fs::read(&path).unwrap()), before);
        }
    }
}
