//! Exact proposal and evidence reads for fresh, explicitly selected context.
//! Caller holds the Store dispatch gate and its bounded evidence-read budget.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningContextEvidenceSource {
    pub request: LearningEvidenceRequest,
    pub blob: Option<BlobRef>,
    pub evidence_digest: String,
    /// Exact authenticated catalogue command/revision, where the source has one.
    pub catalogue: Option<serde_json::Value>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningContextCandidateSource {
    pub candidate: LearningCandidateRef,
    pub source: LearningSource,
    pub metadata: BlobRef,
    pub proposed_bundle: Option<BlobRef>,
    pub evidence: Vec<LearningContextEvidenceSource>,
    pub instruction_digest: String,
}

#[derive(Default)]
pub(crate) struct ContextReadLimits {
    bytes: u64,
    sources: usize,
}
impl ContextReadLimits {
    fn blob(&mut self, blob: &BlobRef) -> Result<()> {
        self.bytes = self.bytes.checked_add(blob.size).ok_or_else(invalid)?;
        if self.bytes > 16 * 1024 * 1024 {
            return Err(Error::InvalidState("Selected learning sources exceed the 16 MiB authentication budget. No source was omitted.".into()));
        }
        Ok(())
    }
    fn source(&mut self) -> Result<()> {
        self.sources += 1;
        if self.sources > 64 {
            return Err(Error::InvalidState("Selected learning exceeds the 64-source authentication budget. No source was omitted.".into()));
        }
        Ok(())
    }
}
fn sha(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
pub(crate) fn candidate(
    service: &CoordinatorService,
    gate: &codeswitch_storage::DispatchGuard<'_>,
    session: &CoreSession,
    reference: &LearningCandidateRef,
    blobs: &BlobStore,
    limits: &mut ContextReadLimits,
) -> Result<(String, String, LearningContextCandidateSource)> {
    validate_reference(reference)?;
    let head = ledger::read_head(&service.store, reference.project_id, reference.proposal_id)?
        .ok_or_else(invalid)?;
    if head.head.request.reference != *reference {
        return Err(Error::InvalidState("Selected learning was superseded. Review and explicitly promote its current version before reuse.".into()));
    }
    let exact = ledger::read_version(
        &service.store,
        reference.project_id,
        reference.proposal_id,
        reference.version,
    )?;
    if exact.head != head.head || exact.source != head.source {
        return Err(invalid());
    }
    limits.blob(&head.head.metadata)?;
    let candidate = load_candidate(&head.head, blobs)?;
    let mut evidence_sources = Vec::new();
    for evidence in candidate.evidence.iter().chain(candidate.baseline.iter()) {
        limits.source()?;
        for blob in evidence::source_resources(evidence)? {
            limits.blob(&blob)?;
        }
        let retained = evidence::resolve(
            service,
            gate,
            session,
            blobs,
            reference.project_id,
            &evidence::request(evidence),
        )?;
        if retained.view() != *evidence {
            return Err(invalid());
        }
        retained.authenticate_bytes(blobs)?;
        let catalogue = match &retained {
            evidence::Retained::History(s) => {
                Some(serde_json::to_value(&s.head_source).map_err(persist)?)
            }
            evidence::Retained::Skill(s) => {
                Some(serde_json::to_value(&s.head_source).map_err(persist)?)
            }
            evidence::Retained::Native(_) => None,
        };
        evidence_sources.push(LearningContextEvidenceSource {
            request: evidence::request(evidence),
            blob: evidence::blob(evidence).cloned(),
            evidence_digest: sha(evidence)?,
            catalogue,
        });
    }
    let mut context = match &candidate.content {
        LearningContent::MemoryAdd { text } => text.clone(),
        _ => serde_json::to_string_pretty(&candidate.content).map_err(persist)?,
    };
    if let Some(reference) = &candidate.proposed_bundle {
        use base64::Engine;
        limits.blob(reference)?;
        let bytes = blobs.get(reference).map_err(persist)?;
        let skill = match &candidate.content {
            LearningContent::SkillCreate { reference, .. }
            | LearningContent::SkillPatch { reference, .. } => reference,
            _ => return Err(invalid()),
        };
        crate::skills::learning::candidate_bytes(&bytes, skill)?;
        let bundle: serde_json::Value = serde_json::from_slice(&bytes).map_err(persist)?;
        for file in bundle["files"].as_array().ok_or_else(invalid)? {
            if file["class"].as_str() != Some("instruction") {
                continue;
            }
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(file["dataBase64"].as_str().ok_or_else(invalid)?)
                .map_err(persist)?;
            context.push_str(&format!(
                "\n\n{}\n{}",
                file["path"].as_str().ok_or_else(invalid)?,
                std::str::from_utf8(&bytes).map_err(persist)?
            ));
        }
    }
    if context.len() > 24 * 1024 {
        return Err(Error::InvalidState(
            "Selected learning exceeds the 24 KiB instruction limit. No instructions were omitted."
                .into(),
        ));
    }
    codeswitch_storage::screen_bytes(context.as_bytes()).map_err(persist)?;
    let source = LearningContextCandidateSource {
        candidate: reference.clone(),
        source: head.source,
        metadata: head.head.metadata,
        proposed_bundle: candidate.proposed_bundle,
        evidence: evidence_sources,
        instruction_digest: format!("{:x}", Sha256::digest(context.as_bytes())),
    };
    Ok((candidate.title, context, source))
}

/// Immutable evaluated-candidate resources, authenticated through the original
/// staged-version companion. This is retention attribution, not current use.
pub(crate) fn retained_resources(
    service: &CoordinatorService,
    gate: &codeswitch_storage::DispatchGuard<'_>,
    reference: &LearningCandidateRef,
) -> Result<Vec<BlobRef>> {
    validate_reference(reference)?;
    let saved = ledger::read_version(
        &service.store,
        reference.project_id,
        reference.proposal_id,
        reference.version,
    )?;
    if saved.head.request.reference != *reference {
        return Err(invalid());
    }
    let proof = service
        .store
        .authenticated_projection_from_original_primary(
            gate,
            &ledger::key(reference.project_id, reference.proposal_id),
            &saved.source.command_id,
            &format!(
                "learning-version:{}:{}:{}",
                reference.project_id, reference.proposal_id, reference.version
            ),
        )
        .map_err(persist)?;
    if proof.projection().revision != 1
        || proof.projection().value != serde_json::to_value(&saved.head).map_err(persist)?
        || proof.original().projection != proof.projection().value
        || proof.ownership()
            != &codeswitch_storage::InventoryOwnership::project(reference.project_id.to_string())
    {
        return Err(invalid());
    }
    Ok(saved.head.resources)
}
