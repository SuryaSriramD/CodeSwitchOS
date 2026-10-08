//! Native decision construction for the Store-owned atomic resolution callback.
//! This module never accepts a serialized phase or caller-supplied settled flag.
use super::*;
use codeswitch_storage::ordinary_archive::{
    ArchiveOwnershipDecision, ArchiveOwnershipResolutionIntent, ArchiveOwnershipResolutionReceipt,
};

/// Original native in-memory resolution attempt. Neither an intent UUID nor a
/// saved outcome can reconstruct this retained guard and captured evidence.
/// This bookkeeping operation confers no live writer or inference authority.
pub struct HistoricalOwnershipResolution<'a> {
    audit: HistoricalOwnershipAudit<'a>,
    intent: ArchiveOwnershipResolutionIntent,
}
impl<'a> HistoricalOwnershipAudit<'a> {
    /// Consume the complete audit into one native-generated publication intent.
    /// Preparation has no write effect. Keep the returned owner through an
    /// uncertain reply so retry can request its exact immutable receipt.
    pub fn prepare_resolution(
        self,
        session: &CoreSession,
    ) -> Result<HistoricalOwnershipResolution<'a>> {
        self.same_core(session)?;
        let intent = self
            .store
            .prepare_archive_ownership_resolution(
                &self.gate,
                &self.source.coverage,
                &self.writers,
                self.activity.as_ref().map(CurrentRunAssociations::anchor),
            )
            .map_err(persistence)?;
        Ok(HistoricalOwnershipResolution {
            audit: self,
            intent,
        })
    }
}
impl HistoricalOwnershipResolution<'_> {
    /// Exact historical status identity only, never a reconstructible intent.
    pub fn publication_id(&self) -> Uuid {
        self.intent.publication_id()
    }

    /// Storage rechecks all original captures and lifecycle/accounting heads in
    /// one Immediate transaction before rerunning the pure native join. After
    /// a committed/lost reply, retry returns that original historical receipt
    /// and does not reapply an old active pointer or rerun this callback.
    pub fn resolve(&mut self, session: &CoreSession) -> Result<ArchiveOwnershipResolutionReceipt> {
        self.audit.same_core(session)?;
        let audit = &self.audit;
        let mut native_error = None;
        let result = audit.store.resolve_archive_owner_quarantine(
            &audit.gate,
            &self.intent,
            &audit.source.coverage,
            &audit.writers,
            audit.activity.as_ref().map(CurrentRunAssociations::anchor),
            |coverage, writers, activity| {
                if coverage.coverage_digest() != audit.source.coverage.coverage_digest() {
                    return Err(codeswitch_storage::Error::IntegrityFailed);
                }
                match classification::classify(&audit.source, writers, activity, session) {
                    Ok(report) => Ok(decision(&report)),
                    Err(error) => {
                        native_error = Some(error);
                        Err(codeswitch_storage::Error::IntegrityFailed)
                    }
                }
            },
        );
        if let Some(error) = native_error {
            return Err(error);
        }
        result.map_err(persistence)
    }
}

fn decision(report: &Classification) -> ArchiveOwnershipDecision {
    if !report.global_unknown.is_empty()
        || !report.unknown_native.is_empty()
        || !report.unclassified_keys.is_empty()
    {
        return ArchiveOwnershipDecision::Unknown;
    }
    let mut unresolved = report
        .requests
        .iter()
        .filter(|request| matches!(request.state, HistoricalOwnerState::Unresolved(_)));
    let Some(first) = unresolved.next() else {
        return ArchiveOwnershipDecision::Settled;
    };
    let scoped = |request: &HistoricalRequestOwner| {
        request.active_identity_proven
            && matches!(&request.state, HistoricalOwnerState::Unresolved(reasons)
                if reasons.len() == 1 && reasons.contains(&OwnershipUnknownReason::WriterUnresolved))
    };
    if !scoped(first) {
        return ArchiveOwnershipDecision::Unknown;
    }
    let mut multiple = false;
    for request in unresolved {
        if !scoped(request) {
            return ArchiveOwnershipDecision::Unknown;
        }
        multiple = true;
    }
    if multiple {
        ArchiveOwnershipDecision::BlockedInConversation
    } else {
        ArchiveOwnershipDecision::OneOriginalOwner(first.identity.request_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(settled: bool) -> HistoricalRequestOwner {
        let (history, _, _) = super::super::super::tests::fixture();
        HistoricalRequestOwner {
            identity: history.identity,
            state: if settled {
                HistoricalOwnerState::Settled
            } else {
                HistoricalOwnerState::Unresolved(BTreeSet::from([
                    OwnershipUnknownReason::WriterUnresolved,
                ]))
            },
            active_identity_proven: true,
        }
    }
    fn report(requests: Vec<HistoricalRequestOwner>) -> Classification {
        Classification {
            requests,
            native: vec![],
            unknown_native: BTreeSet::new(),
            global_unknown: BTreeSet::new(),
            unclassified_keys: vec![],
            // A cached display observation is deliberately not decision input.
            active: HistoricalActiveObservation::Settled,
        }
    }
    #[test]
    fn only_the_single_proven_held_original_can_supply_its_request_identity() {
        let request = request(false);
        let id = request.identity.request_id;
        assert!(
            matches!(decision(&report(vec![request])), ArchiveOwnershipDecision::OneOriginalOwner(found) if found == id)
        );
    }
    #[test]
    fn multiple_exact_held_owners_narrow_scope_without_publishing_an_active_pointer() {
        assert!(matches!(
            decision(&report(vec![request(false), request(false)])),
            ArchiveOwnershipDecision::BlockedInConversation
        ));
    }
    #[test]
    fn completed_native_facts_can_settle_without_using_the_display_observation() {
        let mut value = report(vec![request(true)]);
        value.active = HistoricalActiveObservation::ReconciliationRequired;
        assert!(matches!(
            decision(&value),
            ArchiveOwnershipDecision::Settled
        ));
    }
    #[test]
    fn missing_original_identity_or_conflicting_evidence_never_narrows_application_scope() {
        let mut missing = request(false);
        missing.active_identity_proven = false;
        assert!(matches!(
            decision(&report(vec![missing])),
            ArchiveOwnershipDecision::Unknown
        ));
        let mut conflicting = request(false);
        if let HistoricalOwnerState::Unresolved(reasons) = &mut conflicting.state {
            reasons.insert(OwnershipUnknownReason::ConflictingHistoricalBinding);
        }
        assert!(matches!(
            decision(&report(vec![request(false), conflicting])),
            ArchiveOwnershipDecision::Unknown
        ));
    }
    #[test]
    fn orphan_native_and_global_unknowns_override_even_all_settled_requests() {
        let mut value = report(vec![request(true)]);
        value.unknown_native.insert(Uuid::new_v4());
        assert!(matches!(
            decision(&value),
            ArchiveOwnershipDecision::Unknown
        ));
        value.unknown_native.clear();
        value
            .global_unknown
            .insert(GlobalOwnershipUnknown::ActivityRegistryUnavailable);
        assert!(matches!(
            decision(&value),
            ArchiveOwnershipDecision::Unknown
        ));
        value.global_unknown.clear();
        value
            .unclassified_keys
            .push("retained malformed original".into());
        assert!(matches!(
            decision(&value),
            ArchiveOwnershipDecision::Unknown
        ));
    }
}

#[cfg(test)]
#[path = "direct_chat_history_resolution_tests.rs"]
mod integration_tests;
