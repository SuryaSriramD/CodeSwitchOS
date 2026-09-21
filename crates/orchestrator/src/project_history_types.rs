use serde::{Deserialize, Serialize};
use uuid::Uuid;

macro_rules! dto {
    ($name:ident { $($field:ident : $ty:ty),* $(,)? }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all="camelCase", deny_unknown_fields)]
        pub struct $name { $(pub $field: $ty),* }
    };
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryInputFormat {
    Text,
    CodeswitchosHistoryV1,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryOperation {
    Import,
    SelectContext,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryImportLabel {
    ImportedReadOnly,
}

dto!(HistoryScope {
    expected_project_id: Uuid,
    expected_project_revision: u64
});
dto!(HistoryPreviewRequest {
    expected_project_id: Uuid,
    expected_project_revision: u64,
    format: HistoryInputFormat,
    file_name: String,
    content: String
});
dto!(HistoryLimits {
    source_bytes: usize,
    input_bytes: usize,
    documents: usize,
    sections_per_read: usize,
    section_bytes: usize,
    context_sections: usize,
    context_bytes: usize,
    page: usize
});
dto!(HistoryContainer {
    source_format: HistoryInputFormat,
    file_name: String,
    source_hash: String
});
/// Inert source metadata. Portable copies are historical claims, never a native
/// capture token, authenticated speaker identity or resume capability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryOrigin {
    pub source_format: HistoryInputFormat,
    pub file_name: String,
    pub source_hash: String,
    pub provider: Option<String>,
    pub runtime_version: Option<String>,
    pub native_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "discovery_if_present"
    )]
    pub discovery: Option<HistoryDiscoveryProvenance>,
}
fn discovery_if_present<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<HistoryDiscoveryProvenance>, D::Error> {
    HistoryDiscoveryProvenance::deserialize(deserializer).map(Some)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryDiscoveryCoverage {
    TextProjection,
}
dto!(HistoryDiscoveryOmissions {
    tool_items: u32,
    reasoning_items: u32,
    attachment_blocks: u32,
    other_items: u32
});
dto!(HistoryDiscoveryProvenance {
    schema_version: u32,
    provider: codeswitch_providers::ProviderKind,
    native_id: String,
    runtime_version: String,
    captured_response_digest: String,
    derived_text_hash: String,
    coverage: HistoryDiscoveryCoverage,
    omission_counts: HistoryDiscoveryOmissions,
    non_atomic: bool
});
dto!(HistoryPreviewDocument { document_id: Uuid, file_name: String, raw_hash: String, raw_bytes: usize, section_count: usize, excerpt: String, origin: HistoryOrigin, prior_container: Option<HistoryContainer> });
dto!(HistoryPreview { project_id: Uuid, project_revision: u64, preview_id: Uuid, preview_digest: String, container: HistoryContainer, documents: Vec<HistoryPreviewDocument>, total_bytes: usize, limits: HistoryLimits, import_label: HistoryImportLabel, persistence_available: bool, execution_available: bool });
dto!(HistoryImportRequest { command_id: Uuid, expected_project_id: Uuid, expected_project_revision: u64, expected_history_revision: u64, preview_id: Uuid, preview_digest: String, document_ids: Vec<Uuid> });
dto!(HistoryPin {
    conversation_id: Uuid,
    raw_hash: String,
    section_index: usize,
    section_hash: String
});
dto!(HistorySelectionRequest { command_id: Uuid, expected_project_id: Uuid, expected_project_revision: u64, expected_history_revision: u64, expected_selection_revision: u64, pins: Vec<HistoryPin> });
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "request",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum HistoryMutationRequest {
    Import(HistoryImportRequest),
    SelectContext(HistorySelectionRequest),
}
dto!(HistoryReceiptRequest {
    project_id: Uuid,
    mutation: HistoryMutationRequest
});
dto!(HistorySource {
    command_id: String,
    event_id: String,
    event_sequence: u64,
    revision: u64
});
dto!(HistoryReceipt { project_id: Uuid, command_id: Uuid, request_digest: String, history_revision: u64, selection_revision: u64, operation: HistoryOperation, conversation_ids: Vec<Uuid>, source: HistorySource, container: Option<HistoryContainer>, duplicate: bool, execution_available: bool });
dto!(HistoryConversation { conversation_id: Uuid, file_name: String, raw_hash: String, raw_bytes: usize, section_count: usize, origin: HistoryOrigin, container: HistoryContainer, prior_container: Option<HistoryContainer>, imported_at: String, source: HistorySource, import_label: HistoryImportLabel });
dto!(HistoryListRequest { expected_project_id: Uuid, expected_project_revision: u64, expected_history_revision: Option<u64>, after: usize, limit: usize });
dto!(HistoryPage { project_id: Uuid, project_revision: u64, history_revision: u64, selection_revision: u64, items: Vec<HistoryConversation>, selection: Vec<HistoryPin>, total: usize, next_after: Option<usize>, limits: HistoryLimits, execution_available: bool });
dto!(HistoryReadRequest {
    expected_project_id: Uuid,
    expected_project_revision: u64,
    conversation_id: Uuid,
    raw_hash: String,
    after: usize,
    limit: usize
});
dto!(HistorySection {
    pin: HistoryPin,
    event_id: String,
    byte_start: usize,
    byte_end: usize,
    text: String
});
dto!(HistoryReadView { project_id: Uuid, project_revision: u64, history_revision: u64, conversation: HistoryConversation, sections: Vec<HistorySection>, next_after: Option<usize>, execution_available: bool });
dto!(HistorySearchRequest {
    expected_project_id: Uuid,
    expected_project_revision: u64,
    query: String,
    limit: usize
});
dto!(HistorySearchHit {
    conversation: HistoryConversation,
    pin: HistoryPin,
    excerpt: String
});
dto!(HistorySearchView { project_id: Uuid, project_revision: u64, history_revision: u64, hits: Vec<HistorySearchHit>, has_more: bool, execution_available: bool });
dto!(HistoryContextRequest { expected_project_id: Uuid, expected_project_revision: u64, expected_selection_revision: u64, max_bytes: usize, excluded_pins: Vec<HistoryPin> });
dto!(HistoryContextPlan {
    team_id: Uuid,
    conversation_id: Uuid,
    team_revision: u64,
    supervisor_id: Uuid,
    supervisor_generation: u64,
    approved_plan_revision: u64
});
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryContextView {
    pub project_id: Uuid,
    pub project_revision: u64,
    pub history_revision: u64,
    pub selection_revision: u64,
    pub sections: Vec<HistorySection>,
    pub text: String,
    pub content_hash: String,
    pub package: Option<crate::context::ContextPackage>,
    pub plan: Option<HistoryContextPlan>,
    pub unavailable_reason: Option<String>,
    pub preview_only: bool,
    pub execution_available: bool,
}
dto!(HistoryExportPin {
    conversation_id: Uuid,
    raw_hash: String
});
dto!(HistoryExportRequest { expected_project_id: Uuid, expected_project_revision: u64, records: Vec<HistoryExportPin> });
dto!(HistoryExportView {
    project_id: Uuid,
    project_revision: u64,
    history_revision: u64,
    file_name: String,
    format: String,
    content: String,
    content_hash: String,
    document_count: usize,
    raw_bytes: usize,
    execution_available: bool
});
