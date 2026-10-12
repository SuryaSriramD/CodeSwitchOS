//! Inclusive UTC recording dates for bounded historical search, never authority.
use crate::{Error, Result};
use chrono::{DateTime, Datelike, NaiveDate};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvidenceSearchDates {
    pub from: Option<String>,
    pub through: Option<String>,
}
impl EvidenceSearchDates {
    pub fn validate(&self) -> Result<()> {
        for date in [&self.from, &self.through].into_iter().flatten() {
            let parsed =
                NaiveDate::parse_from_str(date, "%Y-%m-%d").map_err(|_| Error::InvalidInput)?;
            if date.len() != 10
                || !(1..=9999).contains(&parsed.year())
                || parsed.to_string() != *date
            {
                return Err(Error::InvalidInput);
            }
        }
        if matches!((&self.from, &self.through), (Some(a), Some(b)) if a > b) {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
    pub fn contains(&self, recorded_at: &str) -> Result<bool> {
        self.validate()?;
        if self.from.is_none() && self.through.is_none() {
            return Ok(true);
        }
        let day = DateTime::parse_from_rfc3339(recorded_at)
            .map_err(|_| Error::IntegrityFailed)?
            .naive_utc()
            .date()
            .to_string();
        Ok(self.from.as_ref().is_none_or(|from| day >= *from)
            && self.through.as_ref().is_none_or(|through| day <= *through))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_dates_are_inclusive_in_utc_and_reject_invalid_ranges() {
        let selected = EvidenceSearchDates {
            from: Some("2026-10-12".into()),
            through: Some("2026-10-12".into()),
        };
        assert!(selected.contains("2026-10-13T01:00:00+02:00").unwrap());
        assert!(selected.contains("2026-10-12T23:59:59.999999999Z").unwrap());
        assert!(!selected.contains("2026-10-12T01:00:00+02:00").unwrap());
        assert!(selected.contains("unavailable").is_err());
        for value in [
            "2026-02-29",
            "2026-2-01",
            "0000-01-01",
            "2026-10-12Z",
            "2026-10-12 OR 1=1",
        ] {
            assert!(EvidenceSearchDates {
                from: Some(value.into()),
                through: None
            }
            .validate()
            .is_err());
        }
        assert!(EvidenceSearchDates {
            from: Some("2026-10-13".into()),
            through: Some("2026-10-12".into())
        }
        .validate()
        .is_err());
        assert!(EvidenceSearchDates {
            from: Some("2024-02-29".into()),
            through: None
        }
        .validate()
        .is_ok());
    }
}
