//! Actual native Send integration in the one pending ledger. No archived IPC or
//! activation driver is enabled. The caller must own the genuine live profile;
//! saved rows, signed-in status and renderer UUIDs cannot enter this route.
use super::*;
use codeswitch_orchestrator::{
    admission::conversation::RetainedConversationProfile,
    ordinary_history::{OrdinaryStartupOutput, OrdinaryStartupProgress},
};
use codeswitch_providers::runner::CommandSpec;

impl PendingPublications {
    pub(in crate::direct_chat) fn retain_send_startup(
        &mut self,
        key: PendingKey,
        profile: RetainedConversationProfile,
        spec: CommandSpec,
        codex_home: PathBuf,
    ) -> Result<()> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|v| v.key() == key)
        else {
            return Err("Original Send custody is unavailable; no runtime was launched.".into());
        };
        let prepared = owner.prepare_startup(&self.backend, profile, spec, codex_home)?;
        let next = self
            .originals
            .retained_bytes
            .checked_add(prepared.retained_bytes())
            .filter(|v| *v <= MAX_BODY_BYTES)
            .ok_or(
                "Pending startup exceeds the original shared byte budget; no runtime was launched.",
            )?;
        owner.retain_startup(prepared)?;
        self.originals.retained_bytes = next;
        Ok(())
    }
    pub(in crate::direct_chat) fn retain_guarded_send_startup(
        &mut self,
        key: PendingKey,
        profile: RetainedConversationProfile,
        launch: codeswitch_orchestrator::admission::conversation::egress::NativeGuardedLaunch,
    ) -> Result<()> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|v| v.key() == key)
        else {
            return Err("Original Send custody is unavailable; no runtime was launched.".into());
        };
        let prepared = owner.prepare_guarded_startup(&self.backend, profile, launch)?;
        let next=self.originals.retained_bytes.checked_add(prepared.retained_bytes()).filter(|v|*v<=MAX_BODY_BYTES)
            .ok_or("Pending guarded startup exceeds the original shared byte budget; no runtime was launched.")?;
        owner.retain_startup(prepared)?;
        self.originals.retained_bytes = next;
        Ok(())
    }
    pub(in crate::direct_chat) fn send_profile_authorization(
        &self,
        key: PendingKey,
    ) -> Result<
        Option<
            codeswitch_orchestrator::admission::conversation::ConversationProfileAuthorizationView,
        >,
    > {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get(&key.scope())
            .filter(|v| v.key() == key)
        else {
            return Err("Original provider consent owner is unavailable.".into());
        };
        owner.profile_authorization(&self.backend)
    }
    pub(in crate::direct_chat) fn authorize_send_profile(
        &mut self,
        key: PendingKey,
        challenge: Uuid,
    ) -> Result<()> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|v| v.key() == key)
        else {
            return Err("Original provider consent owner is unavailable.".into());
        };
        owner.authorize_profile(&self.backend, challenge)
    }
    pub(in crate::direct_chat) fn advance_send_startup(
        &mut self,
        key: PendingKey,
    ) -> Result<OrdinaryStartupProgress> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|v| v.key() == key)
        else {
            return Err("Original Send is unavailable.".into());
        };
        owner.advance_startup(&self.backend)
    }
    pub(in crate::direct_chat) fn admit_send_startup(
        &mut self,
        key: PendingKey,
    ) -> Result<OrdinaryStartupProgress> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|v| v.key() == key)
        else {
            return Err("Original Send is unavailable.".into());
        };
        owner.admit_startup(&self.backend)
    }
    pub(in crate::direct_chat) fn write_send_startup(
        &mut self,
        key: PendingKey,
    ) -> Result<OrdinaryStartupProgress> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|v| v.key() == key)
        else {
            return Err("Original Send is unavailable.".into());
        };
        owner.write_startup(&self.backend)
    }
    // The already-issued negative control must be signalled before this worker
    // cleanup attempt; no runtime/startup mutex or positive access is consulted.
    pub(in crate::direct_chat) fn stop_send_startup(&mut self, key: PendingKey) -> Result<()> {
        // Negative cancellation must not depend on collection availability.
        self.activity.note_negative();
        self.send_owner(key)?.stop_startup()
    }
    pub(in crate::direct_chat) fn advance_send_output_evidence(
        &mut self,
        key: PendingKey,
    ) -> Result<codeswitch_orchestrator::ordinary_history::NativeOrdinaryOutputEvidenceProgress>
    {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|v| v.key() == key)
        else {
            return Err("Original Send is unavailable.".into());
        };
        owner.advance_output_evidence(&self.backend)
    }
    pub(in crate::direct_chat) fn publish_send_output_evidence(
        &mut self,
        key: PendingKey,
    ) -> Result<()> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|v| v.key() == key)
        else {
            return Err("Original Send is unavailable.".into());
        };
        owner.publish_output_evidence(&self.backend)
    }
    pub(in crate::direct_chat) fn capture_send_startup_output(
        &mut self,
        key: PendingKey,
    ) -> Result<Option<codeswitch_orchestrator::ordinary_history::NativeOrdinaryOutputBatch>> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|v| v.key() == key)
        else {
            return Err("Original Send is unavailable.".into());
        };
        owner.capture_startup_output(&self.backend)
    }
    pub(in crate::direct_chat) fn send_startup_output(
        &mut self,
        key: PendingKey,
    ) -> Result<OrdinaryStartupOutput> {
        self.activity.before_existing()?;
        let Some(Publication::Send(owner)) = self
            .originals
            .entries
            .get_mut(&key.scope())
            .filter(|v| v.key() == key)
        else {
            return Err("Original Send is unavailable.".into());
        };
        owner.startup_output(&self.backend)
    }
}
