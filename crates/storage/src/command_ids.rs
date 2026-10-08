//! A bounded receipt-ID inventory. IDs locate evidence; they grant no authority.
use super::*;

/// Discovery metadata only. Authenticate the located original command before use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandIdEntry {
    pub command_id: String,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandIdPage {
    pub entries: Vec<CommandIdEntry>,
    pub through_revision: Option<u64>,
    pub has_more: bool,
}

impl Store {
    /// Page immutable commands for one exact primary projection key in revision
    /// order. The first page captures a high revision in the same read snapshot;
    /// pass it unchanged with the last returned revision on subsequent pages.
    /// Later commits are excluded until a new scan. Companion-only revisions
    /// need not have a command, so gaps are valid. No receipt payload is read.
    /// This metadata grants neither execution authority nor evidence authenticity.
    pub fn command_ids_page(
        &self,
        key: &str,
        after_revision: Option<u64>,
        through_revision: Option<u64>,
        limit: usize,
    ) -> Result<CommandIdPage> {
        validate_id(key)?;
        if limit == 0
            || limit > 128
            || after_revision.is_some() && through_revision.is_none()
            || [after_revision, through_revision]
                .into_iter()
                .flatten()
                .any(|revision| revision == 0 || revision > i64::MAX as u64)
            || after_revision
                .zip(through_revision)
                .is_some_and(|(after, through)| after > through)
        {
            return Err(Error::InvalidInput);
        }
        let mut connection = self.lock()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let upper = match through_revision {
            Some(revision) => Some(revision),
            None => {
                let found: Option<(Option<i64>, Option<String>)> = transaction.query_row(
                    "SELECT CAST(json_extract(result_json, '$.revision') AS INTEGER), json_type(result_json, '$.revision') FROM commands INDEXED BY commands_projection_revision WHERE projection_key = ?1 ORDER BY CAST(json_extract(result_json, '$.revision') AS INTEGER) DESC LIMIT 1",
                    [key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                ).optional()?;
                match found {
                    None => None,
                    Some((Some(revision), Some(kind))) if revision > 0 && kind == "integer" => {
                        Some(revision as u64)
                    }
                    _ => return Err(Error::IntegrityFailed),
                }
            }
        };
        let Some(upper) = upper else {
            transaction.commit()?;
            return Ok(CommandIdPage {
                entries: vec![],
                through_revision: None,
                has_more: false,
            });
        };
        let entries = {
            // Separate statements preserve indexed keyset seeking. Including NULL
            // on the initial page makes malformed locator metadata fail closed.
            let sql = if after_revision.is_some() {
                "SELECT command_id, CAST(json_extract(result_json, '$.revision') AS INTEGER), json_type(result_json, '$.revision') FROM commands INDEXED BY commands_projection_revision WHERE projection_key = ?1 AND CAST(json_extract(result_json, '$.revision') AS INTEGER) > ?2 AND CAST(json_extract(result_json, '$.revision') AS INTEGER) <= ?3 ORDER BY CAST(json_extract(result_json, '$.revision') AS INTEGER) LIMIT ?4"
            } else {
                "SELECT command_id, CAST(json_extract(result_json, '$.revision') AS INTEGER), json_type(result_json, '$.revision') FROM commands INDEXED BY commands_projection_revision WHERE projection_key = ?1 AND (CAST(json_extract(result_json, '$.revision') AS INTEGER) <= ?3 OR CAST(json_extract(result_json, '$.revision') AS INTEGER) IS NULL) ORDER BY CAST(json_extract(result_json, '$.revision') AS INTEGER) LIMIT ?4"
            };
            let mut statement = transaction.prepare(sql)?;
            let rows =
                statement.query_map(params![key, after_revision, upper, limit + 1], |row| {
                    Ok((
                        evidence_read_budget::text(row, 0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })?;
            let mut entries = Vec::new();
            let mut previous = after_revision.unwrap_or(0);
            for row in rows {
                let (command_id, revision, kind) = row?;
                let Some(revision) = revision.filter(|value| *value > 0) else {
                    return Err(Error::IntegrityFailed);
                };
                let revision = revision as u64;
                if kind.as_deref() != Some("integer") || revision <= previous {
                    return Err(Error::IntegrityFailed);
                }
                previous = revision;
                entries.push(CommandIdEntry {
                    command_id,
                    revision,
                });
            }
            entries
        };
        transaction.commit()?;
        let has_more = entries.len() > limit;
        Ok(CommandIdPage {
            entries: entries.into_iter().take(limit).collect(),
            through_revision: Some(upper),
            has_more,
        })
    }

    /// Returns the first `limit` immutable command IDs in a literal printable
    /// ASCII prefix range. No receipt payloads are read. Callers that expect a
    /// fixed maximum should request one extra ID and fail closed on overflow.
    pub fn command_ids_with_prefix(&self, prefix: &str, limit: usize) -> Result<Vec<String>> {
        validate_id(prefix)?;
        if limit == 0 || limit > 128 || !prefix.bytes().all(|b| (33..=126).contains(&b)) {
            return Err(Error::InvalidInput);
        }
        let mut end = prefix.as_bytes().to_vec();
        *end.last_mut().expect("validated nonempty prefix") += 1;
        let end = String::from_utf8(end).map_err(|_| Error::InvalidInput)?;
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT command_id FROM commands WHERE command_id >= ?1 AND command_id < ?2 ORDER BY command_id LIMIT ?3",
        )?;
        let ids = statement
            .query_map(params![prefix, end, limit], |row| {
                evidence_read_budget::text(row, 0)
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(ids)
    }
}

#[cfg(test)]
#[path = "command_ids_tests.rs"]
mod tests;
