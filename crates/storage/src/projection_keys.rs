//! Bounded metadata enumeration. Keys locate records; they do not grant authority.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionKeyPage {
    pub keys: Vec<String>,
    pub upper_bound: Option<String>,
    pub has_more: bool,
}

impl Store {
    /// Read an exact head revision without decoding its payload. Maintenance
    /// can bind erasure to this revision without rehydrating deleted content.
    pub fn projection_revision(&self, key: &str) -> Result<Option<u64>> {
        validate_id(key)?;
        let c = self.lock()?;
        let revision: Option<u64> = c
            .query_row(
                "SELECT revision FROM projections WHERE projection_key=?1",
                [key],
                |row| row.get(0),
            )
            .optional()?;
        if revision.is_some_and(|revision| revision == 0 || revision > i64::MAX as u64) {
            return Err(Error::IntegrityFailed);
        }
        Ok(revision)
    }

    /// Read at most 128 keys in an indexed, literal ASCII-prefix range. The first
    /// page captures a high key in the same read transaction; pass it unchanged
    /// on subsequent pages. Records inserted behind a cursor require a new scan.
    /// No projection payloads or caller-controlled SQL are read/executed here.
    pub fn projection_keys_page(
        &self,
        prefix: &str,
        after: Option<&str>,
        upper_bound: Option<&str>,
        limit: usize,
    ) -> Result<ProjectionKeyPage> {
        self.keys_page(prefix, after, upper_bound, limit, false)
    }

    /// Enumerate distinct immutable command projection keys, including keys
    /// whose live projection has been removed or replaced. A key is discovery
    /// metadata only; callers must authenticate the original command and head.
    /// Uses the same fixed-high-key pagination contract as projection_keys_page.
    pub fn command_projection_keys_page(
        &self,
        prefix: &str,
        after: Option<&str>,
        upper_bound: Option<&str>,
        limit: usize,
    ) -> Result<ProjectionKeyPage> {
        self.keys_page(prefix, after, upper_bound, limit, true)
    }

    fn keys_page(
        &self,
        prefix: &str,
        after: Option<&str>,
        upper_bound: Option<&str>,
        limit: usize,
        commands: bool,
    ) -> Result<ProjectionKeyPage> {
        validate_id(prefix)?;
        if limit == 0 || limit > 128 || !prefix.bytes().all(|b| (33..=126).contains(&b)) {
            return Err(Error::InvalidInput);
        }
        for key in [after, upper_bound].into_iter().flatten() {
            validate_id(key)?;
            if !key.starts_with(prefix) {
                return Err(Error::InvalidInput);
            }
        }
        if after.zip(upper_bound).is_some_and(|(a, b)| a > b) {
            return Err(Error::InvalidInput);
        }
        let mut end = prefix.as_bytes().to_vec();
        *end.last_mut().expect("validated nonempty prefix") += 1;
        let end = String::from_utf8(end).map_err(|_| Error::InvalidInput)?;
        let mut connection = self.lock()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let upper = match upper_bound {
            Some(value) => Some(value.to_owned()),
            None => transaction.query_row(
                if commands {
                    "SELECT MAX(projection_key) FROM commands INDEXED BY commands_projection_revision WHERE projection_key >= ?1 AND projection_key < ?2"
                } else {
                    "SELECT MAX(projection_key) FROM projections WHERE projection_key >= ?1 AND projection_key < ?2"
                },
                params![prefix, end],
                |row| row.get::<_, Option<String>>(0),
            )?,
        };
        let Some(upper) = upper else {
            transaction.commit()?;
            return Ok(ProjectionKeyPage {
                keys: vec![],
                upper_bound: None,
                has_more: false,
            });
        };
        let mut keys = {
            let mut statement = transaction.prepare(
                if commands {
                    "SELECT DISTINCT projection_key FROM commands INDEXED BY commands_projection_revision WHERE projection_key >= ?1 AND projection_key < ?2 AND projection_key > ?3 AND projection_key <= ?4 ORDER BY projection_key LIMIT ?5"
                } else {
                    "SELECT projection_key FROM projections WHERE projection_key >= ?1 AND projection_key < ?2 AND projection_key > ?3 AND projection_key <= ?4 ORDER BY projection_key LIMIT ?5"
                },
            )?;
            let rows = statement.query_map(
                params![prefix, end, after.unwrap_or(""), upper, limit + 1],
                |row| row.get(0),
            )?;
            rows.collect::<std::result::Result<Vec<String>, _>>()?
        };
        let has_more = keys.len() > limit;
        keys.truncate(limit);
        transaction.commit()?;
        Ok(ProjectionKeyPage {
            keys,
            upper_bound: Some(upper),
            has_more,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn commit_key(store: &Store, key: &str, revision: u64) {
        store
            .commit(
                key,
                revision,
                &Uuid::new_v4().to_string(),
                &serde_json::json!({}),
                &[],
            )
            .unwrap();
    }

    #[test]
    fn command_key_scan_is_distinct_literal_and_keeps_original_high_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("commands.db"), &[21; 32]).unwrap();
        for key in ["prefix_%.b", "prefix_%.d", "prefix_%.f", "prefixXX.b"] {
            commit_key(&store, key, 0);
        }
        commit_key(&store, "prefix_%.b", 1);
        commit_key(&store, "prefix_%.b", 2);
        let first = store
            .command_projection_keys_page("prefix_%.", None, None, 1)
            .unwrap();
        assert_eq!(first.keys, ["prefix_%.b"]);
        assert_eq!(first.upper_bound.as_deref(), Some("prefix_%.f"));
        assert!(first.has_more);
        for key in ["prefix_%.a", "prefix_%.c", "prefix_%.z"] {
            commit_key(&store, key, 0);
        }
        let next = store
            .command_projection_keys_page(
                "prefix_%.",
                Some(&first.keys[0]),
                first.upper_bound.as_deref(),
                128,
            )
            .unwrap();
        assert_eq!(next.keys, ["prefix_%.c", "prefix_%.d", "prefix_%.f"]);
        assert!(!next.has_more);
        let fresh = store
            .command_projection_keys_page("prefix_%.", None, None, 128)
            .unwrap();
        assert_eq!(
            fresh.keys,
            [
                "prefix_%.a",
                "prefix_%.b",
                "prefix_%.c",
                "prefix_%.d",
                "prefix_%.f",
                "prefix_%.z"
            ]
        );
    }

    #[test]
    fn command_key_scan_finds_missing_heads_without_reading_payloads() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("commands.db"), &[22; 32]).unwrap();
        for key in ["reviews.a", "reviews.b"] {
            commit_key(&store, key, 0);
        }
        // Explicit corruption fixture. Committed command keys survive removal
        // of their referenced head and remain discoverable for issue reporting.
        {
            let connection = store.lock().unwrap();
            connection.execute_batch("PRAGMA foreign_keys=OFF; DELETE FROM projections WHERE projection_key='reviews.a'; PRAGMA foreign_keys=ON;").unwrap();
            connection
                .execute(
                    "UPDATE commands SET projection_json='null' WHERE projection_key='reviews.b'",
                    [],
                )
                .unwrap();
        }
        assert_eq!(
            store
                .projection_keys_page("reviews.", None, None, 128)
                .unwrap()
                .keys,
            ["reviews.b"]
        );
        assert_eq!(
            store
                .command_projection_keys_page("reviews.", None, None, 128)
                .unwrap()
                .keys,
            ["reviews.a", "reviews.b"]
        );
        let connection = store.lock().unwrap();
        let plan = connection.prepare("EXPLAIN QUERY PLAN SELECT DISTINCT projection_key FROM commands INDEXED BY commands_projection_revision WHERE projection_key >= ?1 AND projection_key < ?2 AND projection_key > ?3 AND projection_key <= ?4 ORDER BY projection_key LIMIT ?5").unwrap().query_map(params!["reviews.", "reviews/", "", "reviews.b", 129], |r| r.get::<_, String>(3)).unwrap().collect::<std::result::Result<Vec<_>, _>>().unwrap();
        assert!(plan
            .iter()
            .any(|row| row.contains("commands_projection_revision") && row.contains("SEARCH")));
        assert!(!plan.iter().any(|row| row.contains("TEMP B-TREE")));
    }

    #[test]
    fn command_key_scan_rejects_foreign_ranges_and_unbounded_pages() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("commands.db"), &[23; 32]).unwrap();
        for (prefix, after, high, limit) in [
            ("", None, None, 1),
            ("非.", None, None, 1),
            ("reviews.", Some("foreign.a"), None, 1),
            ("reviews.", None, Some("foreign.z"), 1),
            ("reviews.", Some("reviews.z"), Some("reviews.a"), 1),
            ("reviews.", None, None, 0),
            ("reviews.", None, None, 129),
        ] {
            assert!(store
                .command_projection_keys_page(prefix, after, high, limit)
                .is_err());
        }
        let empty = store
            .command_projection_keys_page("reviews.", None, None, 16)
            .unwrap();
        assert!(empty.keys.is_empty());
        assert!(empty.upper_bound.is_none());
        assert!(!empty.has_more);
    }

    #[test]
    fn literal_prefix_paging_keeps_high_watermark_and_does_not_load_payloads() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("page.db"), &[18; 32]).unwrap();
        for key in ["prefix_%.a", "prefix_%.b", "prefix_%.c", "prefixXX.a"] {
            store
                .commit(
                    key,
                    0,
                    &Uuid::new_v4().to_string(),
                    &serde_json::json!({}),
                    &[],
                )
                .unwrap();
        }
        let first = store
            .projection_keys_page("prefix_%.", None, None, 1)
            .unwrap();
        assert_eq!(first.keys, ["prefix_%.a"]);
        assert!(first.has_more);
        store
            .commit(
                "prefix_%.z",
                0,
                &Uuid::new_v4().to_string(),
                &serde_json::json!({}),
                &[],
            )
            .unwrap();
        let next = store
            .projection_keys_page(
                "prefix_%.",
                Some(&first.keys[0]),
                first.upper_bound.as_deref(),
                2,
            )
            .unwrap();
        assert_eq!(next.keys, ["prefix_%.b", "prefix_%.c"]);
        assert!(!next.has_more);
        assert!(store
            .projection_keys_page("prefix_%.", Some("foreign"), None, 2)
            .is_err());
        assert!(store
            .projection_keys_page("prefix_%.", None, None, 129)
            .is_err());
        assert!(store
            .projection_keys_page("prefix_%.", None, None, 0)
            .is_err());
        assert!(store
            .projection_keys_page("absent.", None, None, 1)
            .unwrap()
            .keys
            .is_empty());
    }
}
