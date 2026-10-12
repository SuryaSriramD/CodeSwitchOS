//! Restriction-only known-original context witness checks. Missing fixed
//! witnesses are not global UUID absence and never issue a dispatch/replay grant.
use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderContextKind {
    Learning,
    Recall,
}
impl Store {
    pub fn require_no_retained_provider_context_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        request: Uuid,
        kind: ProviderContextKind,
    ) -> Result<()> {
        self.validate_dispatch_guard(gate)?;
        if request.is_nil() {
            return Err(Error::InvalidInput);
        }
        let (key, command) = match kind {
            ProviderContextKind::Learning => (
                format!("provider-learning-context.v1.{request}"),
                format!("provider-learning-context:{request}"),
            ),
            ProviderContextKind::Recall => (
                format!("provider-recall-context.v1.{request}"),
                format!("provider-recall-context:{request}"),
            ),
        };
        let at = std::time::Instant::now();
        let mut bytes = 0usize;
        let mut charge = |next: usize| -> Result<()> {
            bytes = bytes.checked_add(next).ok_or(Error::InvalidInput)?;
            if bytes > 4096 || at.elapsed() > Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            evidence_read_budget::charge(next).map_err(Into::into)
        };
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        if fixed_original_evidence_present(&tx, &key, &command, &mut charge)? {
            return Err(Error::IntegrityFailed);
        }
        charge(0)?;
        tx.commit()?;
        Ok(())
    }
}
