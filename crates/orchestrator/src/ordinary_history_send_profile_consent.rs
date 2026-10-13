//! Exact prelaunch consent retained by the original Send. No renderer profile,
//! saved receipt or approval UUID can construct a live runtime qualification.
use super::*;

impl CoordinatorService {
    fn validate_startup_consent_owner(
        &self,
        gate: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
    ) -> Result<()> {
        self.validate_send_owner(gate, session, owner)?;
        self.authenticate_send_journal(gate, owner)?;
        owner.control.require_not_cancelled()?;
        let startup = owner
            .startup
            .as_ref()
            .ok_or_else(|| invalid("Original startup custody is unavailable."))?;
        ensure(
            owner.journal_revision == 4
                && owner.startup_binding.is_none()
                && startup.process.is_none()
                && startup.initial_frame.is_none()
                && startup.transmission.is_none()
                && startup.usage.is_none()
                && !startup.usage_prepared
                && startup.prepared.request.acknowledgment_id.is_none()
                && startup.prepared.original == *owner.identity()
                && startup.prepared.core == owner.append.core
                && matches!(
                    startup.progress,
                    OrdinaryStartupProgress::ProfileAuthorizationRequired
                        | OrdinaryStartupProgress::Prepared
                ),
        )?;
        self.validate_retained_conversation_qualification(
            gate,
            session,
            &original_owners(owner)?,
            &startup.prepared.request,
            &startup.prepared.profile,
            &startup.prepared.spec,
            startup
                .prepared
                .guarded
                .as_deref()
                .map(NativeGuardedLaunch::factory),
        )
    }
    pub(super) fn validate_startup_consent(
        &self,
        gate: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
    ) -> Result<()> {
        self.validate_startup_consent_owner(gate, session, owner)?;
        let consent = owner
            .startup
            .as_ref()
            .and_then(|s| s.prepared.profile_consent.as_ref())
            .ok_or_else(|| invalid("Original provider consent is unavailable."))?;
        ensure(!consent.applied)?;
        self.validate_pending_conversation_consent(
            session,
            &original_owners(owner)?,
            &consent.original_request,
            &consent.challenge,
        )
    }
    /// Native preview only. The challenge remains private to this exact Send;
    /// revealing its ID cannot qualify or launch a process.
    pub fn ordinary_history_startup_profile_authorization(
        &self,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
    ) -> Result<Option<ConversationProfileAuthorizationView>> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.validate_send_owner(&gate, session, owner)?;
        self.authenticate_send_journal(&gate, owner)?;
        let Some(startup) = owner.startup.as_ref() else {
            return Ok(None);
        };
        if owner.control.requested()
            || startup.progress != OrdinaryStartupProgress::ProfileAuthorizationRequired
        {
            return Ok(None);
        }
        self.validate_startup_consent(&gate, session, owner)?;
        Ok(startup
            .prepared
            .profile_consent
            .as_ref()
            .map(|c| c.challenge.view().clone()))
    }
    /// Only the explicit answer to the retained original challenge reaches this
    /// call. Lost replies repeat the same command and then independently verify
    /// the current exact replacement. Unknown-charge approval remains separate.
    pub fn authorize_ordinary_history_startup_profile(
        &self,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
        original_challenge: Uuid,
    ) -> Result<()> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.validate_startup_consent_owner(&gate, session, owner)?;
        let startup = owner.startup.as_mut().expect("validated original");
        let consent = startup
            .prepared
            .profile_consent
            .as_mut()
            .filter(|c| c.challenge.view().id == original_challenge)
            .ok_or_else(|| invalid("Original provider authorization challenge is unavailable."))?;
        let owners = ConversationOwners {
            writer: owner
                .writer
                .as_ref()
                .ok_or_else(|| invalid("Original writer was lost."))?,
            run: owner
                .run
                .as_ref()
                .ok_or_else(|| invalid("Original run was lost."))?,
        };
        owner.control.require_not_cancelled()?;
        let replacement = match self.authorize_conversation_profile_with_dispatch(
            &gate,
            session,
            &owners,
            &consent.original_request,
            &consent.challenge,
        ) {
            Ok(id) => id,
            Err(original_error) => self
                .observe_conversation_profile_authorization_with_dispatch(
                    &gate,
                    session,
                    &consent.original_request,
                    &consent.challenge,
                )?
                .ok_or(original_error)?,
        };
        self.rebind_retained_conversation_consent(
            session,
            &owners,
            &consent.original_request,
            &consent.challenge,
            &mut startup.prepared.profile,
        )?;
        ensure(startup.prepared.profile.profile_id() == replacement)?;
        startup.prepared.request.profile_id = replacement;
        consent.applied = true;
        startup.progress = OrdinaryStartupProgress::Prepared;
        // No startup permit, process, spending acknowledgment or input is
        // produced. Subsequent advance performs full current admission again.
        owner.control.require_not_cancelled()?;
        self.validate_startup(&gate, session, owner)?;
        Ok(())
    }
}
