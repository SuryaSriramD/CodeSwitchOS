//! Native-only evaluation admission. Renderer send requests cannot mint a grant.
use super::*;
use codeswitch_orchestrator::learning_evaluation::EvaluationRunGrant;
use codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode;
use serde_json::{json, Value};

/// Archived observations cannot enter the legacy capture/reconciliation branch.
/// A cloned historical grant is a selector, not an admission or capture owner.
pub(crate) enum EvaluationInspection {
    Legacy(Box<Status>),
    Archived(Box<archive_codec::evaluation::ArchivedEvaluationObservation>),
}
impl EvaluationInspection {
    pub(crate) fn conversation_id(&self) -> Option<&str> {
        match self {
            Self::Legacy(status) => status.conversation.as_ref().map(|c| c.id.as_str()),
            Self::Archived(observed) => observed.conversation_id(),
        }
    }
    pub(crate) fn recovery_reason(&self) -> Option<&str> {
        match self {
            Self::Legacy(_) => None,
            Self::Archived(observed) => Some(observed.recovery_reason()),
        }
    }
    pub(crate) fn into_legacy_status(self) -> Option<Status> {
        match self {
            Self::Legacy(status) => Some(*status),
            Self::Archived(_) => None,
        }
    }
}

fn request(grant: &EvaluationRunGrant) -> SendRequest {
    SendRequest {
        settings: None,
        project_id: grant.project_id().to_string(),
        conversation_id: None,
        command_id: grant.command_id().to_string(),
        prompt: grant.objective().to_owned(),
        provider: match grant.provider() {
            codeswitch_orchestrator::Provider::Codex => ChatProvider::Codex,
            codeswitch_orchestrator::Provider::Claude => ChatProvider::Claude,
        },
        parallel_enabled: false,
        working_copy_id: Some(grant.working_copy().working_copy_id.clone()),
        selected_skill: None,
        recall: None,
    }
}

pub(super) fn validate_request(grant: &EvaluationRunGrant, incoming: &SendRequest) -> Result<()> {
    let expected = request(grant);
    if incoming.settings.clone().unwrap_or_default() != ModelSettings::default()
        || incoming.project_id != expected.project_id
        || incoming.command_id != expected.command_id
        || incoming.provider != expected.provider
        || incoming.prompt != expected.prompt
        || incoming.working_copy_id != expected.working_copy_id
        || incoming.conversation_id.is_some()
        || incoming.parallel_enabled
        || incoming.selected_skill.is_some()
        || incoming.recall.is_some()
    {
        return Err("Evaluation admission does not match its native grant.".into());
    }
    Ok(())
}

impl ChatService {
    fn evaluation_status(&self, grant: &EvaluationRunGrant) -> Result<Status> {
        let request = request(grant);
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Evaluation receipts are unavailable")?;
        let prior = prior(&inner.journal, &request)?;
        if let Some(conversation) = prior {
            if conversation.working_copy.as_ref() != Some(grant.working_copy())
                || conversation.turns.len() != 1
                || conversation.turns[0].id != grant.run_id().to_string()
            {
                return Err("Evaluation receipt belongs to another execution.".into());
            }
        }
        snapshot(
            &inner,
            &StatusRequest {
                project_id: request.project_id,
                conversation_id: prior.map(|conversation| conversation.id.clone()),
                command_id: Some(request.command_id),
                provider: request.provider,
            },
        )
    }

    pub(super) fn start_evaluation(self: &Arc<Self>, grant: EvaluationRunGrant) -> Result<Status> {
        let status = self.evaluation_status(&grant)?;
        if status.conversation.is_some() {
            return Ok(status);
        }
        let request = request(&grant);
        let mut accepted = false;
        self.send_admitted(request, &mut accepted, None, Some(grant), None)
    }
}

impl DirectChatBroker {
    pub(crate) fn start_evaluation(
        &self,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        grant: EvaluationRunGrant,
    ) -> Result<Status> {
        self.open(runtime)?.start_evaluation(grant)
    }
    pub(crate) fn inspect_evaluation(
        &self,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        grant: &EvaluationRunGrant,
    ) -> Result<EvaluationInspection> {
        let backend = Backend::from_runtime(runtime)?;
        let mode = backend
            .service
            .ordinary_history_mode(&backend.session)
            .map_err(|e| e.to_string())?;
        let observed = match &mode {
            OrdinaryHistoryMode::Legacy => EvaluationInspection::Legacy(Box::new(
                self.open(runtime)?.evaluation_status(grant)?,
            )),
            OrdinaryHistoryMode::Frozen { .. } => return Err(
                "Evaluation history requires upgrade recovery; the original run remains retained."
                    .into(),
            ),
            OrdinaryHistoryMode::Activated { .. } => EvaluationInspection::Archived(Box::new(
                archive_codec::evaluation::read(&backend, grant)?,
            )),
        };
        if backend
            .service
            .ordinary_history_mode(&backend.session)
            .map_err(|e| e.to_string())?
            != mode
        {
            return Err(
                "Evaluation history changed during inspection. Refresh the original run.".into(),
            );
        }
        Ok(observed)
    }
    pub(crate) fn stop_evaluation(
        &self,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        grant: &EvaluationRunGrant,
    ) -> Result<Status> {
        archive_codec::controls::evaluation_stop::before_history(
            &self.lifecycle.archive_controls,
            grant.project_id(),
            grant.run_id(),
            grant.command_id(),
            || {
                // No Store/Core/startup/body read precedes a retained negative hit.
                archive_codec::controls::require_legacy_stop(&Backend::from_runtime(runtime)?)?;
                let service = self.open(runtime)?;
                let status = service.evaluation_status(grant)?;
                let Some(conversation) = status.conversation else {
                    return Ok(status);
                };
                service.stop(StopRequest {
                    project_id: grant.project_id().to_string(),
                    conversation_id: conversation.id,
                    turn_id: grant.run_id().to_string(),
                })
            },
        )
    }
}

pub(super) fn frozen_tool(name: &str, args: &Value, context: &str) -> Result<Value> {
    let object = args
        .as_object()
        .ok_or("Project tool arguments must be an object")?;
    match name {
        "read_project_activity" if object.is_empty() => {}
        "read_context"
            if object.len() == 2
                && args["afterStorageSequence"].as_u64().is_some()
                && args["limit"]
                    .as_u64()
                    .is_some_and(|value| (1..=10).contains(&value)) => {}
        "propose_parallel_tasks" => return Err("Evaluation runs cannot delegate work.".into()),
        _ => return Err("This evaluation exposes only its frozen reference context.".into()),
    }
    Ok(
        json!({"scope":"evaluationSnapshot","text":context,"liveProjectContextIncluded":false,"hasMore":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn evaluation_tools_expose_only_frozen_context_and_never_delegate() {
        for (name, args) in [
            ("read_project_activity", json!({})),
            ("read_context", json!({"afterStorageSequence":42,"limit":2})),
        ] {
            assert_eq!(
                frozen_tool(name, &args, "exact frozen evidence").unwrap(),
                json!({"scope":"evaluationSnapshot","text":"exact frozen evidence","liveProjectContextIncluded":false,"hasMore":false})
            );
        }
        for (name, args) in [
            ("propose_parallel_tasks", json!({"tasks":[]})),
            ("read_project_activity", json!({"projectId":"foreign"})),
            ("read_context", json!({"afterStorageSequence":0,"limit":11})),
        ] {
            assert!(frozen_tool(name, &args, "evidence").is_err());
        }
    }
}
