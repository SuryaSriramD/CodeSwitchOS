//! Test-only pre-v9 receipts. Never downgrade a current authenticated Store to
//! impersonate old history: create the old schema and use the unchanged legacy
//! commit encoding without manufacturing a continuity anchor or Q.
use super::*;

pub(crate) struct LegacyFixture {
    store: Store,
    version: i64,
}
impl LegacyFixture {
    pub(crate) fn new(path: &Path, key: &[u8; 32], version: i64) -> Self {
        assert!((1..=8).contains(&version));
        assert!(!path.exists());
        ensure_parent(path).unwrap();
        let gate = dispatch_gate::DispatchGate::open(path).unwrap();
        let c = open_keyed(path, key, false).unwrap();
        c.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (number, sql) in [
            (1, include_str!("schema.sql")),
            (2, include_str!("schema_v2.sql")),
            (3, include_str!("schema_v3.sql")),
            (4, include_str!("schema_v4.sql")),
            (5, include_str!("schema_v5.sql")),
            (6, include_str!("schema_v6.sql")),
            (7, include_str!("schema_v7.sql")),
            (8, include_str!("schema_v8.sql")),
        ] {
            // The shared legacy writer invalidates the v3 inventory mapping;
            // v1/v2 fixtures remove that empty scaffolding before publication.
            if number <= version.max(3) {
                c.execute_batch(sql).unwrap();
            }
        }
        c.pragma_update(None, "user_version", version.max(3))
            .unwrap();
        Self {
            store: Store {
                connection: Mutex::new(c),
                key: Zeroizing::new(*key),
                dispatch_gate: gate,
                archive_instance: Uuid::new_v4(),
                creation: Mutex::new(None),
                namespace_current: Default::default(),
            },
            version,
        }
    }
    pub(crate) fn commit(
        &self,
        name: &str,
        revision: u64,
        command: &str,
        value: &Value,
        events: &[NewEvent],
    ) -> CommitResult {
        let mut c = self.store.lock().unwrap();
        let tx = c.transaction().unwrap();
        let prepared = PreparedCommit::new_internal(
            name,
            revision,
            command,
            value,
            events,
            &[],
            &[],
            None,
            0,
            false,
        )
        .unwrap();
        let result = prepared
            .apply(&tx, &self.store.key, &mut |_| Ok(()))
            .unwrap();
        tx.commit().unwrap();
        result
    }
    pub(crate) fn finish(self) -> Store {
        {
            let c = self.store.lock().unwrap();
            if self.version < 3 {
                c.execute_batch("DROP TABLE data_inventory_references; DROP TABLE data_inventory_records; DROP TABLE data_inventory_commits;").unwrap();
            }
            if self.version < 2 {
                c.execute("DROP INDEX commands_projection_revision", [])
                    .unwrap();
            }
            c.pragma_update(None, "user_version", self.version).unwrap();
            assert_eq!(c.query_row("SELECT COUNT(*) FROM commands WHERE projection_key LIKE 'execution.continuity.%'", [], |r| r.get::<_, u64>(0)).unwrap(), 0);
            verify_schema(&c, &self.store.key).unwrap();
        }
        self.store
    }
}
