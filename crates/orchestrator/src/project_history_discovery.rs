//! Provider captures enter through a trusted Rust value, never a serialized
//! renderer claim. Only screened projected text and inert provenance survive.
use super::*;
use codeswitch_providers::{history::CapturedProviderHistory, ProviderKind};
use std::path::PathBuf;

impl CoordinatorService {
    /// Return only the saved root of the current selected project. No source
    /// file, provider store or filesystem metadata is opened by this accessor.
    pub fn project_history_discovery_root(
        &self,
        session: &CoreSession,
        scope: &HistoryScope,
    ) -> Result<PathBuf> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        discovery_root(self, session, scope)
    }

    /// Consume an original bounded provider read. The resulting preview has
    /// the same explicit import/recovery semantics as a selected file preview;
    /// it supplies neither native resume nor automatically selected context.
    pub fn preview_discovered_project_history(
        &self,
        session: &CoreSession,
        scope: &HistoryScope,
        capture: CapturedProviderHistory,
    ) -> Result<PreparedHistoryPreview> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        let root = discovery_root(self, session, scope)?;
        if root.to_str() != Some(capture.cwd()) {
            return Err(invalid());
        }
        let source = capture.provenance();
        let provenance = HistoryDiscoveryProvenance {
            schema_version: source.schema_version,
            provider: source.provider,
            native_id: source.native_id.clone(),
            runtime_version: source.runtime_version.clone(),
            captured_response_digest: source.captured_response_digest.clone(),
            derived_text_hash: source.derived_text_hash.clone(),
            coverage: HistoryDiscoveryCoverage::TextProjection,
            omission_counts: HistoryDiscoveryOmissions {
                tool_items: source.omission_counts.tool_items,
                reasoning_items: source.omission_counts.reasoning_items,
                attachment_blocks: source.omission_counts.attachment_blocks,
                other_items: source.omission_counts.other_items,
            },
            non_atomic: source.non_atomic,
        };
        validate_provenance(&provenance)?;
        if provenance.derived_text_hash != sha(capture.projected_text().as_bytes()) {
            return Err(invalid());
        }
        let request = HistoryPreviewRequest {
            expected_project_id: scope.expected_project_id,
            expected_project_revision: scope.expected_project_revision,
            format: HistoryInputFormat::Text,
            file_name: capture.file_name().to_owned(),
            content: capture.projected_text().to_owned(),
        };
        let mut documents = decode(&request)?;
        let document = documents.first_mut().ok_or_else(invalid)?;
        document.origin.discovery = Some(provenance);
        origin(&document.origin)?;
        prepared_preview(session, &request, documents)
    }
}

fn discovery_root(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &HistoryScope,
) -> Result<PathBuf> {
    active_selected(
        service,
        session,
        scope.expected_project_id,
        scope.expected_project_revision,
    )?;
    let catalog = service.project_catalog(session)?;
    let project = catalog
        .projects
        .iter()
        .find(|p| p.id == scope.expected_project_id.to_string())
        .ok_or_else(invalid)?;
    Ok(PathBuf::from(&project.root_path))
}

pub(super) fn validate_provenance(p: &HistoryDiscoveryProvenance) -> Result<()> {
    let label = |s: &str, cap: usize| -> Result<()> {
        if s.is_empty() || s.len() > cap || s.chars().any(char::is_control) {
            return Err(invalid());
        }
        codeswitch_storage::screen_bytes(s.as_bytes()).map_err(|_| invalid())
    };
    label(&p.native_id, 256)?;
    label(&p.runtime_version, 128)?;
    let counts = [
        p.omission_counts.tool_items,
        p.omission_counts.reasoning_items,
        p.omission_counts.attachment_blocks,
        p.omission_counts.other_items,
    ];
    let total = counts
        .into_iter()
        .try_fold(0u32, |sum, n| sum.checked_add(n))
        .ok_or_else(invalid)?;
    if p.schema_version != 1
        || p.provider != ProviderKind::Codex
        || !p.non_atomic
        || !hash(&p.captured_response_digest)
        || !hash(&p.derived_text_hash)
        || total > 65_536
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn validate_text_binding(origin: &HistoryOrigin, raw_hash: &str) -> Result<()> {
    if origin.discovery.as_ref().is_some_and(|p| {
        p.derived_text_hash != origin.source_hash || p.derived_text_hash != raw_hash
    }) {
        return Err(invalid());
    }
    Ok(())
}
