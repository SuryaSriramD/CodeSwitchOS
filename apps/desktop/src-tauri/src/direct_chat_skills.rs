//! An explicit per-turn Skill is resolved from its original encrypted registry.
//! Selection does not enable scripts, MCP servers, or additional permissions.
use super::*;
use codeswitch_orchestrator::skills::{
    SkillProvider, SkillRole, SkillScope, SkillTarget, SkillVersionRef,
};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillDelivery {
    pub reference: SkillVersionRef,
    pub scope_command_id: Uuid,
    pub registry_revision: u64,
    pub dependency_versions: Vec<SkillVersionRef>,
    pub instruction_sha256: String,
    pub state: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListRequest {
    pub project_id: String,
    pub provider: ChatProvider,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub reference: SkillVersionRef,
    pub unavailable_reason: Option<String>,
}
fn provider(p: ChatProvider) -> SkillProvider {
    match p {
        ChatProvider::Codex => SkillProvider::Codex,
        ChatProvider::Claude => SkillProvider::Claude,
    }
}
impl ChatService {
    pub(super) fn conversation_skills(&self, request: ListRequest) -> Result<Vec<Choice>> {
        let (_, revision) = self.project(&request.project_id, true)?;
        let scope = SkillScope {
            expected_project_id: uuid(&request.project_id)?,
            expected_project_revision: revision,
        };
        let target = SkillTarget {
            provider: provider(request.provider),
            role: SkillRole::Conversation,
        };
        let mut after = 0;
        let mut registry_revision = None;
        let mut choices = vec![];
        loop {
            let page = self
                .backend
                .service
                .skills()
                .list(&self.backend.session, &scope, registry_revision, after, 16)
                .map_err(|e| e.to_string())?;
            registry_revision = Some(page.registry_revision);
            for item in page.items {
                if !page.approvals.iter().any(|a| {
                    a.target == target && a.reference == item.reference && a.desired_enabled
                }) {
                    continue;
                }
                let inspection = self
                    .backend
                    .service
                    .skills()
                    .inspect(&self.backend.session, &scope, &item.reference, &target)
                    .map_err(|e| e.to_string())?;
                let unsupported = inspection.blockers.iter().any(|b| {
                    !matches!(
                        b.as_str(),
                        "nativeMaterializationUnverified" | "nativeInvocationUnverified"
                    )
                });
                choices.push(Choice {
                    reference: item.reference,
                    unavailable_reason: unsupported
                        .then(|| "Requires runtime features beyond instruction delivery".into()),
                });
            }
            match page.next_after {Some(next) if next<=1024=>after=next,Some(_)=>return Err("The Skill catalogue exceeds this selector's limit. No partial selection is shown.".into()),None=>break}
        }
        Ok(choices)
    }
    pub(super) fn prepare_turn_skill(
        &self,
        conversation_id: &str,
        turn_id: &str,
        writer: &DirectChatWriter,
    ) -> Result<String> {
        self.require_legacy_source()?;
        let selected = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| "Conversation history is unavailable")?;
            let c = inner
                .journal
                .conversations
                .iter()
                .find(|c| c.id == conversation_id)
                .ok_or("Original conversation is unavailable")?;
            let turn = c
                .turns
                .iter()
                .find(|t| t.id == turn_id)
                .ok_or("Original turn is unavailable")?;
            turn.selected_skill.clone().map(|skill| (skill, c.provider))
        };
        let Some((reference, selected_provider)) = selected else {
            return Ok("No Skill is selected for this turn. Previously supplied Skill instructions are historical context.".into());
        };
        let prepared = self
            .backend
            .service
            .skills()
            .prepare_conversation_skill(
                &self.backend.session,
                writer,
                &reference,
                provider(selected_provider),
                &self.backend.blobs,
            )
            .map_err(|e| e.to_string())?;
        let receipt = SkillDelivery {
            reference: prepared.reference,
            scope_command_id: prepared.scope_command_id,
            registry_revision: prepared.registry_revision,
            dependency_versions: prepared.dependency_versions,
            instruction_sha256: prepared.instruction_sha256,
            state: "pending".into(),
        };
        self.update(conversation_id, turn_id, |t| {
            t.skill_delivery = Some(receipt)
        })?;
        Ok(format!("The developer explicitly selected the following approved Skill for this turn. Apply its instructions to the current request. This selection does not grant new tool permissions or authorize unrelated actions.\n<selected_skill>\n{}\n</selected_skill>",prepared.instruction_text))
    }
}
