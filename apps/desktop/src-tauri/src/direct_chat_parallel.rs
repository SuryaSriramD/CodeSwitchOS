//! Provider-originated task proposals pass through the same native broker.
//! The exact tool-call receipt is encrypted before any child launch.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct ProposalReceipt {
    digest: String,
    phase: String,
    children: Vec<ChildReceipt>,
}
#[derive(Clone, Serialize, Deserialize)]
struct ChildReceipt {
    id: String,
    command_id: String,
    run_id: Uuid,
    task_id: Uuid,
    depends_on: Vec<Uuid>,
    conversation_id: Option<String>,
    error: Option<String>,
    accepted: bool,
}
#[derive(Clone)]
pub(super) struct PeerOrigin {
    pub project_id: Uuid,
    pub parent_run_id: Uuid,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub depends_on: Vec<Uuid>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Task {
    id: String,
    objective: String,
    #[serde(default)]
    provider: Option<ChatProvider>,
    #[serde(default)]
    depends_on: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    #[serde(rename = "_nativeRequestId")]
    native_request_id: String,
    tasks: Vec<Task>,
}

impl ChatService {
    pub(super) fn propose_parallel_tasks(
        self: &Arc<Self>,
        parent: &ProjectRunHandle,
        arguments: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        if let Some(receipt) = archive::existing(self, parent, arguments)? {
            return Ok(receipt);
        }
        self.require_legacy_source()?;
        let original = self
            .backend
            .service
            .inspect_project_run(&self.backend.session, parent)
            .map_err(|e| e.to_string())?;
        if original.phase != codeswitch_orchestrator::project_activity::RunPhase::Running
            || !original.parallel_enabled
        {
            return Err("This conversation has not enabled Parallel agents, or its original turn has ended.".into());
        }
        let inherited_settings = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| "Parent settings are unavailable")?;
            let turn = inner
                .journal
                .conversations
                .iter()
                .flat_map(|c| &c.turns)
                .find(|t| t.id == parent.run_id.to_string())
                .ok_or("The initiating turn is unavailable")?;
            ModelSettings {
                model: turn
                    .launch_settings
                    .model
                    .clone()
                    .or_else(|| turn.effective_model.clone()),
                effort: turn
                    .launch_settings
                    .effort
                    .clone()
                    .or_else(|| turn.effective_effort.clone()),
            }
        };
        let proposal: Proposal = serde_json::from_value(arguments.clone())
            .map_err(|_| "Invalid parallel task proposal")?;
        let order = validate(&proposal)?;
        let key = format!("{}:{}", parent.run_id, proposal.native_request_id);
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(arguments).map_err(|e| e.to_string())?)
        );
        let receipt = {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| "Parallel task receipts are unavailable")?;
            if let Some(old) = inner.journal.proposals.get(&key) {
                if old.digest != digest {
                    return Err(
                        "This provider tool request already proposed different tasks.".into(),
                    );
                }
                // A duplicate request inspects the original outcome. Never restart
                // a partially accepted batch, even after the callback was lost.
                return serde_json::to_value(old).map_err(|e| e.to_string());
            }
            if inner.journal.proposals.len() >= 1024 {
                return Err("Parallel task history is full. No new task was launched.".into());
            }
            let ids: BTreeMap<_, _> = proposal
                .tasks
                .iter()
                .map(|t| (t.id.clone(), Uuid::new_v4()))
                .collect();
            let children = order
                .iter()
                .map(|i| {
                    let t = &proposal.tasks[*i];
                    ChildReceipt {
                        id: t.id.clone(),
                        command_id: Uuid::new_v4().to_string(),
                        run_id: ids[&t.id],
                        task_id: Uuid::new_v4(),
                        depends_on: t.depends_on.iter().map(|d| ids[d]).collect(),
                        conversation_id: None,
                        error: None,
                        accepted: false,
                    }
                })
                .collect();
            let receipt = ProposalReceipt {
                digest,
                phase: "preparing".into(),
                children,
            };
            inner.journal.proposals.insert(key.clone(), receipt.clone());
            self.save(&mut inner)?;
            receipt
        };
        for (position, child) in receipt.children.iter().enumerate() {
            let parent_now = self
                .backend
                .service
                .inspect_project_run(&self.backend.session, parent)
                .map_err(|e| e.to_string())?;
            let canceled = self
                .lifecycle
                .runs
                .lock()
                .map_err(|_| "Process ownership is unavailable")?
                .get(&parent.run_id.to_string())
                .is_none_or(|stop| stop.load(Ordering::Acquire));
            let task = &proposal.tasks[order[position]];
            let provider = task.provider.unwrap_or(match original.provider {
                codeswitch_orchestrator::Provider::Codex => ChatProvider::Codex,
                codeswitch_orchestrator::Provider::Claude => ChatProvider::Claude,
            });
            let mut accepted = false;
            let result = if canceled
                || parent_now.phase != codeswitch_orchestrator::project_activity::RunPhase::Running
            {
                Err("Parent turn stopped before this task could be admitted.".to_string())
            } else {
                self.send_owned(
                    SendRequest {
                        settings: Some(inherited_settings.clone()),
                        project_id: original.project_id.to_string(),
                        conversation_id: None,
                        command_id: child.command_id.clone(),
                        prompt: task.objective.clone(),
                        provider,
                        parallel_enabled: false,
                        working_copy_id: None,
                        selected_skill: None,
                        recall: None,
                    },
                    &mut accepted,
                    Some(PeerOrigin {
                        project_id: original.project_id,
                        parent_run_id: parent.run_id,
                        task_id: child.task_id,
                        run_id: child.run_id,
                        depends_on: child.depends_on.clone(),
                    }),
                )
            };
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| "Parallel task receipts are unavailable")?;
            let saved = inner
                .journal
                .proposals
                .get_mut(&key)
                .ok_or("Parallel task receipt is missing")?;
            let target = &mut saved.children[position];
            target.accepted = accepted;
            match result {
                Ok(status) => {
                    target.conversation_id = status.conversation.map(|c| c.id);
                    target.error = status.error;
                    if target.conversation_id.is_none() && target.error.is_none() {
                        target.error = Some(
                            "The provider did not accept this task. Check its connection.".into(),
                        );
                    }
                }
                Err(error) => target.error = Some(safe(error.as_bytes(), 2000)),
            }
            self.save(&mut inner)?;
        }
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Parallel task receipts are unavailable")?;
        let saved = inner
            .journal
            .proposals
            .get_mut(&key)
            .ok_or("Parallel task receipt is missing")?;
        saved.phase = "recorded".into();
        let result = serde_json::to_value(saved).map_err(|e| e.to_string())?;
        self.save(&mut inner)?;
        Ok(result)
    }
}
fn validate(proposal: &Proposal) -> Result<Vec<usize>> {
    if proposal.native_request_id.is_empty()
        || proposal.native_request_id.len() > 256
        || proposal.tasks.is_empty()
        || proposal.tasks.len() > 3
    {
        return Err("Propose one to three tasks with a native request identity.".into());
    }
    let mut names = BTreeSet::new();
    for t in &proposal.tasks {
        if t.id.is_empty()
            || t.id.len() > 64
            || !t
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || !names.insert(t.id.clone())
            || t.objective.trim().is_empty()
            || t.objective.len() > 16000
            || t.depends_on.len() > 2
        {
            return Err("Task names, objectives or dependencies are invalid.".into());
        }
    }
    if proposal.tasks.iter().any(|t| {
        t.depends_on
            .iter()
            .any(|d| d == &t.id || !names.contains(d))
    }) {
        return Err("Dependencies must reference other tasks in this proposal.".into());
    }
    let mut selected = BTreeSet::new();
    let mut order = Vec::new();
    while order.len() < proposal.tasks.len() {
        let Some((i, t)) = proposal.tasks.iter().enumerate().find(|(_, t)| {
            !selected.contains(&t.id) && t.depends_on.iter().all(|d| selected.contains(d))
        }) else {
            return Err("Parallel task dependencies contain a cycle.".into());
        };
        selected.insert(t.id.clone());
        order.push(i);
    }
    Ok(order)
}
pub(super) fn parallel_child_run_ids(journal: &Journal, parent_run_id: &str) -> Vec<String> {
    let prefix = format!("{parent_run_id}:");
    journal
        .proposals
        .iter()
        .filter(|(key, _)| key.starts_with(&prefix))
        .flat_map(|(_, receipt)| {
            receipt
                .children
                .iter()
                .filter(|child| {
                    child.accepted
                        || journal
                            .conversations
                            .iter()
                            .any(|c| c.turns.iter().any(|t| t.id == child.run_id.to_string()))
                })
                .map(|child| child.run_id.to_string())
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dependency_order_does_not_follow_parentage() {
        let p:Proposal=serde_json::from_value(serde_json::json!({"_nativeRequestId":"tool1","tasks":[{"id":"test","objective":"test changes","dependsOn":["code"]},{"id":"code","objective":"make changes"}]})).unwrap();
        assert_eq!(validate(&p).unwrap(), vec![1, 0]);
    }
    #[test]
    fn cycles_and_foreign_dependencies_rejected_before_launch() {
        for deps in [serde_json::json!(["external"]), serde_json::json!(["a"])] {
            let p:Proposal=serde_json::from_value(serde_json::json!({"_nativeRequestId":"tool1","tasks":[{"id":"a","objective":"change","dependsOn":deps}]})).unwrap();
            assert!(validate(&p).is_err());
        }
    }
}

#[path = "direct_chat_archive_parallel.rs"]
pub(super) mod archive;
