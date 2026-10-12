//! Original native custody for the bounded reviewer namespace producer. Its
//! progress is display-only; only this retained owner can finish the scan.
use super::*;
use crate::commit_engine::execution_receipts::census_range::review_namespace;
use std::time::Instant;
#[path = "request_claim_reviewer_import.rs"]
pub(super) mod import;
pub use import::ReviewerBackfillProgress;

pub struct ReviewerNamespaceCensus {
    instance: Uuid,
    stamp: (u64, u64),
    scan: review_namespace::Scan,
    failed: bool,
    import: Option<import::Import>,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReviewerNamespaceProgress {
    pub original_records: u64,
    pub physical_rows: u64,
    pub namespace_writes: u64,
    pub complete: bool,
    pub interrupted: bool,
    pub coverage_digest: String,
}
impl ReviewerNamespaceCensus {
    pub fn progress(&self) -> Result<ReviewerNamespaceProgress> {
        Ok(ReviewerNamespaceProgress {
            original_records: self.scan.originals(),
            physical_rows: self.scan.rows(),
            namespace_writes: self.scan.namespace_writes(),
            complete: !self.failed && self.scan.complete()?,
            interrupted: self.failed,
            coverage_digest: self.scan.digest().into(),
        })
    }
}
fn stamp(c: &Connection) -> Result<(u64, u64)> {
    Ok((
        c.query_row("PRAGMA data_version", [], |r| r.get(0))?,
        c.total_changes(),
    ))
}
pub(super) struct Budget {
    at: Instant,
    bytes: usize,
}
impl Budget {
    pub(super) fn new() -> Self {
        Self {
            at: Instant::now(),
            bytes: 0,
        }
    }
    pub(super) fn charge(&mut self, next: usize) -> Result<()> {
        self.bytes = self.bytes.checked_add(next).ok_or(Error::InvalidInput)?;
        if self.bytes > 32 * 1024 * 1024 || self.at.elapsed() > Duration::from_secs(5) {
            return Err(Error::InvalidInput);
        }
        evidence_read_budget::charge(next).map_err(Into::into)
    }
}
impl Store {
    /// Start exact whole-namespace coverage. No SQL records, version bits,
    /// quota or provider state change. A legacy-unproven baseline is explicit
    /// unavailable until its original routing-membership adapter exists.
    pub fn begin_reviewer_namespace_census_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
    ) -> Result<ReviewerNamespaceCensus> {
        self.validate_dispatch_guard(gate)?;
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let scan = review_namespace::Scan::capture(&tx, &self.key, &mut |n| budget.charge(n))?;
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        Ok(ReviewerNamespaceCensus {
            instance: self.archive_instance,
            stamp: before,
            scan,
            failed: false,
            import: None,
        })
    }
    /// Authenticate one protected original or one physical survivor. Store
    /// replacement refuses access to this owner. Any intervening writer or
    /// failed read on its original Store interrupts it permanently. Saved
    /// progress cannot restart it as complete.
    pub fn advance_reviewer_namespace_census_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        run: &mut ReviewerNamespaceCensus,
    ) -> Result<ReviewerNamespaceProgress> {
        self.validate_dispatch_guard(gate)?;
        if run.failed || run.instance != self.archive_instance || run.scan.complete()? {
            return Err(Error::InvalidInput);
        }
        run.failed = true;
        let mut c = self.lock()?;
        if stamp(&c)? != run.stamp {
            return Err(Error::IntegrityFailed);
        }
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        run.scan
            .advance(&tx, &self.key, &mut |n| budget.charge(n))?;
        budget.charge(0)?;
        tx.commit()?;
        if stamp(&c)? != run.stamp {
            return Err(Error::IntegrityFailed);
        }
        run.failed = false;
        run.progress()
    }
}

#[cfg(test)]
#[path = "request_claim_reviewer_namespace_tests.rs"]
mod tests;
