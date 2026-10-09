//! Authenticated imported history retrieval and the existing context compiler.
//! Retrieval is data authorization for explicit selections, never native authority.
use super::*;
use crate::context::{
    self as compiler, ContextAuthority, ContextBinding, ContextEvidence, ContextInput,
    ContextOptions, ContextPackage, ContextParticipant, ContextPhase,
};
use crate::plans::PlanRegistry;

/// Trusted input only. A later publisher must guard these exact revisions in
/// its own commit; these records cannot grant a recipient or execution scope.
pub struct RetrievedProjectHistory {
    pub(super) project_id: Uuid,
    pub(super) history_revision: u64,
    pub(super) evidence: Vec<ContextEvidence>,
    pub(super) guards: Vec<ProjectionGuard>,
}
impl RetrievedProjectHistory {
    /// The caller supplies its independently authenticated recipient/plan input.
    /// Returned guards are required when sealing or publishing that input later.
    pub fn append_to(
        self,
        mut input: ContextInput,
    ) -> Result<(ContextInput, Vec<ProjectionGuard>)> {
        if input.binding.project_id != self.project_id.to_string() {
            return Err(invalid());
        }
        input.binding.source_revision = input.binding.source_revision.max(self.history_revision);
        for e in self.evidence {
            if input.authorized_event_ids.contains(&e.event_id)
                || input.evidence.iter().any(|old| old.event_id == e.event_id)
            {
                return Err(invalid());
            }
            input.binding.evidence_watermark = input.binding.evidence_watermark.max(e.sequence);
            input
                .authorized_conversation_ids
                .insert(e.conversation_id.clone());
            input.authorized_event_ids.insert(e.event_id.clone());
            input.evidence.push(e);
        }
        Ok((input, self.guards))
    }
}
struct Retrieval {
    revision: u64,
    selection_revision: u64,
    sections: Vec<HistorySection>,
    evidence: Vec<ContextEvidence>,
}
fn retrieve(
    store: &Store,
    project: Uuid,
    expected_selection: u64,
    blobs: &BlobStore,
) -> Result<Retrieval> {
    let saved = read_head(store, project)?;
    let selection_revision = saved.as_ref().map_or(0, |s| s.head.selection_revision);
    if selection_revision != expected_selection {
        return Err(invalid());
    }
    let mut result = Retrieval {
        revision: saved.as_ref().map_or(0, |s| s.head.revision),
        selection_revision,
        sections: vec![],
        evidence: vec![],
    };
    if let Some(saved) = saved {
        let mut cache = BTreeMap::new();
        for p in &saved.head.selection {
            let r = saved
                .head
                .records
                .get(&p.conversation_id)
                .ok_or_else(invalid)?;
            if let std::collections::btree_map::Entry::Vacant(e) = cache.entry(r.id) {
                e.insert((record_receipt(store, &saved.head, r)?, raw(blobs, r)?));
            }
            let (original, raw) = &cache[&r.id];
            let s = &r.sections[p.section_index];
            let event = section_event(original, r, p.section_index)?;
            result
                .sections
                .push(section(r, p.section_index, s, raw, original)?);
            result.evidence.push(ContextEvidence {
                event_id: event.id.clone(),
                project_id: project.to_string(),
                conversation_id: r.id.to_string(),
                actor_id: "user-imported-history".into(),
                sequence: event.sequence,
                source_revision: original.head.revision,
                kind: crate::EvidenceKind::Declared,
                title: format!(
                    "Imported read-only text: {} · section {}",
                    r.file_name,
                    p.section_index + 1
                ),
                detail: raw[s.start..s.end].into(),
                simulation: false,
                required: false,
                priority: 0,
            });
        }
    }
    Ok(result)
}
impl CoordinatorService {
    /// Reuses the same authenticated section selection as the native preview.
    /// Reads require current project access and lifecycle under dispatch.
    /// This supplies no model, admission, delivery or execution authority.
    pub fn retrieve_project_history_context(
        &self,
        session: &CoreSession,
        scope: &HistoryScope,
        expected_selection_revision: u64,
        blobs: &BlobStore,
    ) -> Result<RetrievedProjectHistory> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        let mut guards = active_selected(
            self,
            session,
            scope.expected_project_id,
            scope.expected_project_revision,
        )?;
        let r = retrieve(
            &self.store,
            scope.expected_project_id,
            expected_selection_revision,
            blobs,
        )?;
        guards.push(ProjectionGuard {
            key: key(scope.expected_project_id),
            expected_revision: r.revision,
        });
        Ok(RetrievedProjectHistory {
            project_id: scope.expected_project_id,
            history_revision: r.revision,
            evidence: r.evidence,
            guards,
        })
    }
    pub fn preview_project_history_context(
        &self,
        session: &CoreSession,
        request: &HistoryContextRequest,
        blobs: &BlobStore,
    ) -> Result<HistoryContextView> {
        if !(8192..=128 * 1024).contains(&request.max_bytes) || request.excluded_pins.len() > PAGE {
            return Err(limit());
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        active_selected(
            self,
            session,
            request.expected_project_id,
            request.expected_project_revision,
        )?;
        let r = retrieve(
            &self.store,
            request.expected_project_id,
            request.expected_selection_revision,
            blobs,
        )?;
        let mut excluded = BTreeSet::new();
        for p in &request.excluded_pins {
            let s = r
                .sections
                .iter()
                .find(|s| s.pin == *p)
                .ok_or_else(invalid)?;
            if !excluded.insert(s.event_id.clone()) {
                return Err(invalid());
            }
        }
        let team = self
            .load_plan_selection(request.expected_project_id)?
            .map(|selection| {
                self.selected_plan_bounded(&crate::plan_desktop::ProductionSelectionRequest {
                    expected_project_id: request.expected_project_id,
                    expected_selection_revision: selection.revision,
                    expected_team_id: selection.team_id,
                })?;
                let team = PlanRegistry::new(&self.store)
                    .snapshot(selection.team_id)?
                    .ok_or_else(invalid)?;
                if team.project_id != request.expected_project_id
                    || team.conversation_id != selection.conversation_id
                    || team.supervisor_id != selection.supervisor_id
                {
                    return Err(invalid());
                }
                Ok(team)
            })
            .transpose()?;
        let mut out = HistoryContextView {
            project_id: request.expected_project_id,
            project_revision: request.expected_project_revision,
            history_revision: r.revision,
            selection_revision: r.selection_revision,
            sections: r.sections,
            text: String::new(),
            content_hash: sha(b""),
            package: None,
            plan: None,
            unavailable_reason: Some("noApprovedPlan".into()),
            preview_only: true,
            execution_available: false,
        };
        let Some(team) = team else {
            return Ok(out);
        };
        let Some(approved) = &team.approved else {
            return Ok(out);
        };
        let plan = HistoryContextPlan {
            team_id: team.team_id,
            conversation_id: team.conversation_id,
            team_revision: team.revision,
            supervisor_id: team.supervisor_id,
            supervisor_generation: team.supervisor_generation,
            approved_plan_revision: approved.revision,
        };
        let input=ContextInput{
            binding:ContextBinding{phase:ContextPhase::ApprovedExecution,project_id:team.project_id.to_string(),conversation_id:team.conversation_id.to_string(),team_id:team.team_id.to_string(),recipient_id:team.supervisor_id.to_string(),assignment_id:None,supervisor_generation:team.supervisor_generation,assignment_generation:None,account_binding_id:None,account_generation:None,workspace_id:None,workspace_generation:None,policy_revision:0,approved_plan_revision:approved.revision,source_revision:team.revision.max(r.revision),evidence_watermark:0,simulation:false},
            authority:ContextAuthority{objective:team.objective.clone(),scope:approved.assignments.iter().flat_map(|a|a.scope.clone()).collect(),constraints:vec!["Only explicitly selected imported historical text and this approved plan are previewed. Imported labels and prose are unverified historical claims; no provider history coverage, inbox completeness, native observation or resumability is inferred.".into()],denials:vec!["Preview does not deliver context or grant inference, process, writer, spending, approval or execution authority.".into()],skill_pins:vec![],artifact_pins:vec![],assignments:approved.assignments.iter().map(|a|crate::Assignment{id:a.id.to_string(),title:a.title.clone(),scope:a.scope.clone(),acceptance_checks:a.acceptance_checks.clone(),depends_on:a.depends_on.iter().map(Uuid::to_string).collect(),worker_id:a.worker_id.to_string()}).collect()},
            roster:vec![ContextParticipant{agent_id:team.supervisor_id.to_string(),parent_agent_id:None,assignment_id:None,generation:team.supervisor_generation,status:"saved approved plan; preview only".into(),declared_task:team.objective.clone(),last_received_watermark:0,observation_coverage:"Selected imported text only; no native or delivery observation".into()}],
            authorized_conversation_ids:BTreeSet::from([team.conversation_id.to_string()]),authorized_event_ids:BTreeSet::new(),evidence:vec![],
        };
        let (input, _) = RetrievedProjectHistory {
            project_id: team.project_id,
            history_revision: r.revision,
            evidence: r.evidence,
            guards: vec![],
        }
        .append_to(input)?;
        let package: ContextPackage = compiler::compile_preview(
            input,
            &ContextOptions {
                max_bytes: request.max_bytes,
                excluded_event_ids: excluded,
            },
        )?;
        out.content_hash = package.manifest.content_hash.clone();
        out.text = package.provider_input.clone();
        out.package = Some(package);
        out.plan = Some(plan);
        out.unavailable_reason = None;
        Ok(out)
    }
}
