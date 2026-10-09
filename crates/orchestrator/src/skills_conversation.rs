//! Explicit per-turn instruction invocation. No inherited team authority or
//! permission to run scripts, tools, or MCP servers is created by a package.
use super::*;
use crate::execution::direct_chat::DirectChatWriter;
use base64::{engine::general_purpose::STANDARD, Engine};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationSkill {
    pub project_id: Uuid,
    pub reference: SkillVersionRef,
    pub provider: SkillProvider,
    pub scope_command_id: Uuid,
    pub registry_revision: u64,
    pub dependency_versions: Vec<SkillVersionRef>,
    pub instruction_text: String,
    pub instruction_sha256: String,
}

impl SkillRegistry<'_> {
    /// Resolve an exact, approved instruction bundle for an already admitted
    /// conversation writer. The original project is retained across navigation.
    pub fn prepare_conversation_skill(
        &self,
        session: &CoreSession,
        writer: &DirectChatWriter,
        reference: &SkillVersionRef,
        provider: SkillProvider,
        blobs: &BlobStore,
    ) -> Result<ConversationSkill> {
        let store = &self.service.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        let project = self.service.project_activity_writer(session, writer)?;
        registered(self.service, session, project)?;
        // Content delivery is a fresh read. The original admitted writer is not
        // permission to read after project deletion begins.
        crate::project_lifecycle::active_project_fence(store, project)?;
        let saved = read_head(store, project)?.ok_or_else(invalid)?;
        let target = SkillTarget {
            provider,
            role: SkillRole::Conversation,
        };
        let report = inspection::inspect(store, &saved.head, reference, &target)?;
        // Static inspection reports materialization/invocation as unverified.
        // This boundary implements instruction delivery only; all other
        // unresolved prerequisites must still prevent invocation.
        if report.blockers.iter().any(|b| {
            !matches!(
                b.as_str(),
                "nativeMaterializationUnverified" | "nativeInvocationUnverified"
            )
        }) {
            return Err(Error::InvalidState("This Skill has unsupported or unresolved dependencies. Conversation Skills currently support approved instruction and text reference bundles only.".into()));
        }
        let mut refs = report.resolved_dependencies.clone();
        refs.push(reference.clone());
        let mut text = String::new();
        let mut root_approval = None;
        for item in &refs {
            let record = exact(&saved.head, item)?;
            let approval = saved.head.approvals.get(&approval_key(item, &target)?).ok_or_else(|| Error::InvalidState("Approve this exact Skill version for Conversations and this provider in Skills Hub first.".into()))?;
            approval_receipt(store, &saved.head, approval)?;
            let current_report = inspection::inspect(store, &saved.head, item, &target)?;
            if !approval.desired_enabled
                || approval.reference != *item
                || approval.inspection_digest != current_report.inspection_digest
            {
                return Err(Error::InvalidState("The Skill approval is disabled or no longer matches its exact dependency set. Review it in Skills Hub.".into()));
            }
            if item == reference {
                root_approval = Some(approval.command_id);
            }
            if record.sidecar.overlay_base.is_some()
                || !record.sidecar.declared_permissions.is_empty()
                || record
                    .sidecar
                    .dependencies
                    .iter()
                    .any(|d| !matches!(d, SkillDependency::Skill { .. }))
                || record
                    .classes
                    .iter()
                    .any(|c| !matches!(c, SkillFileClass::Instruction | SkillFileClass::Reference))
            {
                return Err(Error::InvalidState(
                    "This Skill requires runtime features beyond instruction delivery.".into(),
                ));
            }
            let bytes = blobs.get(&record.blob).map_err(persist)?;
            let decoded = bundle::decode(&bytes)?;
            if decoded.reference != *item
                || decoded.canonical != bytes
                || decoded.bundle.sidecar != record.sidecar
            {
                return Err(invalid());
            }
            text.push_str(&format!(
                "\nApproved Skill {}/{}@{} (bundle {})\n",
                item.namespace, item.name, item.version, item.bundle_hash
            ));
            for file in &decoded.bundle.files {
                let raw = STANDARD.decode(&file.data_base64).map_err(|_| invalid())?;
                let content = std::str::from_utf8(&raw).map_err(|_| {
                    Error::InvalidState(
                        "Conversation Skill references must contain UTF-8 text.".into(),
                    )
                })?;
                if content.contains('\0') {
                    return Err(invalid());
                }
                if text
                    .len()
                    .saturating_add(content.len())
                    .saturating_add(file.path.len())
                    .saturating_add(16)
                    > 96 * 1024
                {
                    return Err(limit());
                }
                text.push_str(&format!("\n--- {} ---\n{}\n", file.path, content));
            }
        }
        Ok(ConversationSkill {
            project_id: project,
            reference: reference.clone(),
            provider,
            scope_command_id: root_approval.ok_or_else(invalid)?,
            registry_revision: saved.head.revision,
            dependency_versions: report.resolved_dependencies,
            instruction_sha256: sha(text.as_bytes()),
            instruction_text: text,
        })
    }
}
