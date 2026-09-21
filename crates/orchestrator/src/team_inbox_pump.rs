//! Bounded background evidence ingestion. Discovery is fair in memory; each
//! team's authenticated ingestion checkpoint remains durable across restart.
//! This service never dispatches a provider, instruction, tool or writer.
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    plans::{self, PlanRegistry, TeamPlanStatus},
    service::CoordinatorService,
    supervisor_triggers::{
        CoalesceSupervisorTriggers, SupervisorTriggerScanProgress, SupervisorTriggerService,
    },
    team_inbox::{
        CheckInboxDisposition, InboxRecipient, InboxRole, ReconcileTeamInboxRequest,
        TeamInboxIngestionView, TeamInboxService,
    },
};
use codeswitch_storage::Store;
use serde::Serialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const PLAN_PREFIX: &str = "plans.team.v1.";
pub const MAX_TEAMS_PER_POLL: usize = 4;
pub const MAX_EVENTS_PER_TEAM: usize = 16;
pub const MAX_TRIGGER_ENTRIES_PER_TEAM: u64 = 16;

/// Local discovery position only. It is not IPC data or a restored capability.
/// Restart begins another key scan, while existing per-team source cursors resume.
#[derive(Debug, Clone)]
pub struct TeamInboxScan {
    binding: Option<(Uuid, u64)>,
    after: Option<String>,
    upper: Option<String>,
    pass: u64,
    checks: CheckScan,
}
impl Default for TeamInboxScan {
    fn default() -> Self {
        Self {
            binding: None,
            after: None,
            upper: None,
            pass: 1,
            checks: CheckScan::default(),
        }
    }
}
/// Independent original-core discovery. One immutable batch key per poll;
/// completing a pass is not a statement that unfinished checks became current.
#[derive(Debug, Clone)]
struct CheckScan {
    after: Option<String>,
    upper: Option<String>,
    pass: u64,
}
impl Default for CheckScan {
    fn default() -> Self {
        Self {
            after: None,
            upper: None,
            pass: 1,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckDiscoveryIssue {
    DiscoveryUnavailable,
    InvalidBatchKey,
    ObservationUnavailable,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckInboxDiscovery {
    pub pass: u64,
    pub scanned_keys: usize,
    pub completed_pass: bool,
    pub has_more: bool,
    pub disposition: Option<CheckInboxDisposition>,
    pub issue: Option<CheckDiscoveryIssue>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TeamInboxPumpIssueCode {
    InvalidTeamKey,
    TeamUnavailable,
    IngestionUnavailable,
    TriggerScanUnavailable,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamInboxPumpIssue {
    pub team_id: Option<Uuid>,
    pub code: TeamInboxPumpIssueCode,
}
/// Exact observed classification progress; trigger_count is historical, not unresolved
/// work or delivery. No provider body, model acceptance or execution capability.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamSupervisorTriggerScan {
    pub team_id: Uuid,
    pub team_revision: u64,
    pub recipient: InboxRecipient,
    pub progress: SupervisorTriggerScanProgress,
    pub created_trigger_id: Option<String>,
    pub execution_available: bool,
}
/// This describes one bounded page, never a claim that every team is current.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamInboxPoll {
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub pass: u64,
    pub scanned_keys: usize,
    pub eligible_teams: usize,
    pub checkpoints: Vec<TeamInboxIngestionView>,
    pub trigger_scans: Vec<TeamSupervisorTriggerScan>,
    pub issues: Vec<TeamInboxPumpIssue>,
    pub discovery_has_more: bool,
    pub completed_pass: bool,
    pub check_discovery: CheckInboxDiscovery,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TeamInboxPumpError {
    #[error("Shared evidence owner belongs to a fenced core")]
    Fenced,
    #[error("Shared evidence discovery is temporarily unavailable")]
    Unavailable,
}

impl CoordinatorService {
    pub fn poll_team_inboxes(
        &self,
        session: &CoreSession,
        scan: &mut TeamInboxScan,
    ) -> Result<TeamInboxPoll, TeamInboxPumpError> {
        TeamInboxPump::new(&self.store).poll(session, scan)
    }
}
pub struct TeamInboxPump<'a> {
    store: &'a Store,
}
impl<'a> TeamInboxPump<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }

    pub fn poll(
        &self,
        session: &CoreSession,
        scan: &mut TeamInboxScan,
    ) -> Result<TeamInboxPoll, TeamInboxPumpError> {
        self.current_core(session)?;
        let binding = (session.instance(), session.generation());
        if scan.binding.is_some_and(|old| old != binding) {
            return Err(TeamInboxPumpError::Fenced);
        }
        let page = self
            .store
            .projection_keys_page(
                PLAN_PREFIX,
                scan.after.as_deref(),
                scan.upper.as_deref(),
                MAX_TEAMS_PER_POLL,
            )
            .map_err(|_| TeamInboxPumpError::Unavailable)?;
        let mut view = TeamInboxPoll {
            core_instance: binding.0,
            core_generation: binding.1,
            pass: scan.pass,
            scanned_keys: page.keys.len(),
            eligible_teams: 0,
            checkpoints: Vec::new(),
            trigger_scans: Vec::new(),
            issues: Vec::new(),
            discovery_has_more: page.has_more,
            completed_pass: !page.has_more,
            // Route before this poll's ordinary team pass. Coalescing remains
            // bounded by that pass, with no duplicate team scan or extra quota.
            check_discovery: self.discover_check(session, &mut scan.checks)?,
            execution_available: false,
        };
        for key in &page.keys {
            self.current_core(session)?;
            let team_id = key
                .strip_prefix(PLAN_PREFIX)
                .and_then(|id| id.parse::<Uuid>().ok());
            let Some(team_id) =
                team_id.filter(|id| !id.is_nil() && plans::projection_key(*id) == *key)
            else {
                view.issues.push(TeamInboxPumpIssue {
                    team_id: None,
                    code: TeamInboxPumpIssueCode::InvalidTeamKey,
                });
                continue;
            };
            let team = match PlanRegistry::new(self.store).snapshot(team_id) {
                Ok(Some(team)) if team.team_id == team_id => team,
                _ => {
                    view.issues.push(TeamInboxPumpIssue {
                        team_id: Some(team_id),
                        code: TeamInboxPumpIssueCode::TeamUnavailable,
                    });
                    continue;
                }
            };
            if team.status != TeamPlanStatus::Approved || team.approved.is_none() {
                continue;
            }
            view.eligible_teams += 1;
            match TeamInboxService::new(self.store).reconcile(
                session,
                &ReconcileTeamInboxRequest {
                    team_id,
                    max_events: MAX_EVENTS_PER_TEAM,
                },
            ) {
                Ok(checkpoint) => {
                    view.checkpoints.push(checkpoint);
                    match self.coalesce_supervisor(session, team_id, team.revision) {
                        Ok(progress) => view.trigger_scans.push(progress),
                        Err(_) => view.issues.push(TeamInboxPumpIssue {
                            team_id: Some(team_id),
                            code: TeamInboxPumpIssueCode::TriggerScanUnavailable,
                        }),
                    }
                }
                Err(_) => view.issues.push(TeamInboxPumpIssue {
                    team_id: Some(team_id),
                    code: TeamInboxPumpIssueCode::IngestionUnavailable,
                }),
            }
            // A per-team error is not permission to keep using an old core.
            self.current_core(session)?;
        }
        self.current_core(session)?;
        scan.binding = Some(binding);
        if page.has_more {
            scan.after = page.keys.last().cloned();
            scan.upper = page.upper_bound;
        } else {
            scan.after = None;
            scan.upper = None;
            scan.pass = scan.pass.saturating_add(1);
        }
        // Failed stages are retried on the next fair pass. Successful ingestion
        // remains committed even when the subsequent trigger scan fails.
        // Trigger records are evidence only; no inference is scheduled.
        Ok(view)
    }
    fn discover_check(
        &self,
        session: &CoreSession,
        scan: &mut CheckScan,
    ) -> Result<CheckInboxDiscovery, TeamInboxPumpError> {
        self.current_core(session)?;
        let prefix = crate::team_inbox::checks::BATCH_PREFIX;
        let page = match self.store.command_projection_keys_page(
            prefix,
            scan.after.as_deref(),
            scan.upper.as_deref(),
            1,
        ) {
            Ok(page) => page,
            Err(_) => {
                self.current_core(session)?;
                // Enumeration uncertainty never consumes the original position.
                return Ok(CheckInboxDiscovery {
                    pass: scan.pass,
                    scanned_keys: 0,
                    completed_pass: false,
                    has_more: true,
                    disposition: None,
                    issue: Some(CheckDiscoveryIssue::DiscoveryUnavailable),
                });
            }
        };
        let mut view = CheckInboxDiscovery {
            pass: scan.pass,
            scanned_keys: page.keys.len(),
            completed_pass: !page.has_more,
            has_more: page.has_more,
            disposition: None,
            issue: None,
        };
        if let Some(key) = page.keys.first() {
            let id = key
                .strip_prefix(prefix)
                .and_then(|s| s.parse::<Uuid>().ok())
                .filter(|id| !id.is_nil() && format!("{prefix}{id}") == *key);
            match id {
                None => view.issue = Some(CheckDiscoveryIssue::InvalidBatchKey),
                Some(id) => match TeamInboxService::new(self.store).reconcile_check(session, id) {
                    Ok(disposition) => view.disposition = Some(disposition),
                    Err(_) => view.issue = Some(CheckDiscoveryIssue::ObservationUnavailable),
                },
            }
        }
        self.current_core(session)?;
        if page.has_more {
            scan.after = page.keys.last().cloned();
            scan.upper = page.upper_bound;
        } else {
            scan.after = None;
            scan.upper = None;
            scan.pass = scan.pass.saturating_add(1);
        }
        // A malformed or temporarily unavailable batch does not starve others.
        // Pending results and failures are revisited on the next fixed-high pass.
        Ok(view)
    }
    fn coalesce_supervisor(
        &self,
        session: &CoreSession,
        team_id: Uuid,
        expected_team_revision: u64,
    ) -> crate::Result<TeamSupervisorTriggerScan> {
        #[cfg(test)]
        fixture_checkpoint("after-ingestion", self.store)?;
        let inbox = TeamInboxService::new(self.store);
        let current = inbox.recipients(session, team_id)?;
        if current.team_revision != expected_team_revision {
            return Err(crate::Error::Permission(
                "Supervisor trigger team changed".into(),
            ));
        }
        let recipient = current
            .recipients
            .into_iter()
            .find(|recipient| recipient.role == InboxRole::Supervisor)
            .ok_or_else(|| {
                crate::Error::Permission("Supervisor recipient is unavailable".into())
            })?;
        let triggers = SupervisorTriggerService::new(self.store);
        let progress = triggers.progress(&recipient)?;
        // Identical bounded selections get the same command even with competing
        // pollers or a lost reply. Restart derives the authentic durable cursor;
        // an already committed old page is never classified again.
        let identity = serde_json::to_vec(&(
            "codeswitch.supervisor-trigger-pump.v1",
            session.instance(),
            session.generation(),
            &recipient,
            current.team_revision,
            progress.revision,
            MAX_TRIGGER_ENTRIES_PER_TEAM,
        ))
        .map_err(|e| crate::Error::Persistence(e.to_string()))?;
        let request = CoalesceSupervisorTriggers {
            command_id: format!("trigger-pump-{:x}", Sha256::digest(identity)),
            expected_revision: progress.revision,
            expected_team_revision: current.team_revision,
            recipient: recipient.clone(),
            max_scan: MAX_TRIGGER_ENTRIES_PER_TEAM,
        };
        #[cfg(test)]
        fixture_checkpoint("before-trigger", self.store)?;
        // The existing service rechecks the current recipient and commits with
        // exact team/core/decision guards; no cached authority crosses this call.
        let receipt = triggers.coalesce(session, &request)?;
        #[cfg(test)]
        fixture_checkpoint("after-trigger", self.store)?;
        let after = inbox.recipients(session, team_id)?;
        if after.team_revision != current.team_revision || !after.recipients.contains(&recipient) {
            return Err(crate::Error::Permission(
                "Supervisor trigger team changed".into(),
            ));
        }
        Ok(TeamSupervisorTriggerScan {
            team_id,
            team_revision: current.team_revision,
            recipient,
            progress: receipt.progress,
            created_trigger_id: receipt.created.map(|record| record.trigger_id),
            execution_available: false,
        })
    }
    fn current_core(&self, session: &CoreSession) -> Result<(), TeamInboxPumpError> {
        let state = ExecutionAuthority::new(self.store)
            .snapshot()
            .map_err(|_| TeamInboxPumpError::Unavailable)?;
        if state.core_instance != Some(session.instance())
            || state.core_generation != session.generation()
        {
            return Err(TeamInboxPumpError::Fenced);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "team_inbox_pump_tests.rs"]
mod tests;

#[cfg(test)]
type FixtureHook = Box<dyn FnMut(&str, &Store) -> crate::Result<()>>;
#[cfg(test)]
thread_local! { static FIXTURE_HOOK: std::cell::RefCell<Option<FixtureHook>> = const { std::cell::RefCell::new(None) }; }
#[cfg(test)]
fn fixture_checkpoint(phase: &str, store: &Store) -> crate::Result<()> {
    FIXTURE_HOOK.with(|hook| match hook.borrow_mut().as_mut() {
        Some(hook) => hook(phase, store),
        None => Ok(()),
    })
}
