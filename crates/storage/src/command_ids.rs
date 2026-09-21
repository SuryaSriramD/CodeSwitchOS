//! A bounded receipt-ID inventory. IDs locate evidence; they grant no authority.
use super::*;

impl Store {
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
            .query_map(params![prefix, end, limit], |row| row.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(ids)
    }
}

#[cfg(test)]
#[path = "command_ids_tests.rs"]
mod tests;
