//! Explicit Codex history reads. These are provider-reported, non-atomic data,
//! never account, resume, execution or qualification authority. No provider path
//! is opened. Callers screen exported strings before display or persistence.
use crate::ProviderKind;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::Path;
use thiserror::Error;

#[path = "history_protocol.rs"]
mod protocol;
#[cfg(unix)]
#[path = "history_transport.rs"]
mod transport;

pub const HISTORY_SCHEMA_VERSION: u32 = 1;
pub const HISTORY_PAGE_LIMIT: usize = 16;
pub const HISTORY_TEXT_LIMIT: usize = 1024 * 1024;
pub const HISTORY_STREAM_LIMIT: usize = 4 * 1024 * 1024;
pub const HISTORY_MESSAGE_LIMIT: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryMode {
    Legacy,
    Paginated,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRuntimeIdentity {
    pub version: String,
    /// Observed path/stat/version digest, NOT an executable content measurement.
    pub identity_digest: String,
    pub synthetic: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryQuery {
    pub cwd: String,
    pub archived: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredHistorySummary {
    pub native_id: String,
    pub title: Option<String>,
    pub preview: String,
    pub cwd: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub source_runtime_version: String,
    pub history_mode: HistoryMode,
    /// Original explicit list filter, not separately authenticated membership.
    pub archived: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryOmissionCounts {
    pub tool_items: u32,
    pub reasoning_items: u32,
    pub attachment_blocks: u32,
    pub other_items: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHistoryProvenance {
    pub provider: ProviderKind,
    pub native_id: String,
    pub runtime_version: String,
    pub schema_version: u32,
    pub captured_response_digest: String,
    pub derived_text_hash: String,
    pub omission_counts: HistoryOmissionCounts,
    pub non_atomic: bool,
}
/// A retained source descriptor only. It cannot resume or authorize a turn.
#[derive(Clone)]
pub struct DiscoveredHistorySource {
    summary: DiscoveredHistorySummary,
    query: HistoryQuery,
    runtime: HistoryRuntimeIdentity,
    binding_digest: String,
    source_digest: String,
    #[cfg(unix)]
    launch: transport::Launch,
}
impl DiscoveredHistorySource {
    pub fn summary(&self) -> &DiscoveredHistorySummary {
        &self.summary
    }
    pub fn binding_digest(&self) -> &str {
        &self.binding_digest
    }
    pub fn source_digest(&self) -> &str {
        &self.source_digest
    }
}
pub struct DiscoveredHistoryPage {
    sources: Vec<DiscoveredHistorySource>,
    next_cursor: Option<String>,
    query: HistoryQuery,
    runtime: HistoryRuntimeIdentity,
    binding_digest: String,
}
impl DiscoveredHistoryPage {
    pub fn sources(&self) -> &[DiscoveredHistorySource] {
        &self.sources
    }
    pub fn next_cursor(&self) -> Option<&str> {
        self.next_cursor.as_deref()
    }
    pub fn query(&self) -> &HistoryQuery {
        &self.query
    }
    pub fn runtime(&self) -> &HistoryRuntimeIdentity {
        &self.runtime
    }
    pub fn binding_digest(&self) -> &str {
        &self.binding_digest
    }
}
/// Constructed only by a completed bounded provider-read transport. Data only.
pub struct CapturedProviderHistory {
    text: String,
    file_name: String,
    cwd: String,
    provenance: ProviderHistoryProvenance,
}
impl CapturedProviderHistory {
    pub fn projected_text(&self) -> &str {
        &self.text
    }
    pub fn file_name(&self) -> &str {
        &self.file_name
    }
    pub fn cwd(&self) -> &str {
        &self.cwd
    }
    pub fn provenance(&self) -> &ProviderHistoryProvenance {
        &self.provenance
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum HistoryReadError {
    #[error("The history request is invalid.")]
    InvalidInput,
    #[error("The supported Codex runtime is unavailable.")]
    RuntimeUnavailable,
    #[error("The original Codex runtime changed.")]
    RuntimeChanged,
    #[error("The history reader could not start.")]
    StartFailed,
    #[error("The history read reached its deadline.")]
    TimedOut,
    #[error("The history source exceeds the supported bounds.")]
    OutputLimit,
    #[error("The history response is malformed or unsupported.")]
    InvalidResponse,
    #[error("The history response identity did not match.")]
    ResponseMismatch,
    #[error("The provider refused a history read or requested an unsupported action.")]
    RequestRejected,
    #[error("The selected history source changed. Discover it again.")]
    SourceChanged,
    #[error("The selected source contains no supported text.")]
    EmptyProjection,
    #[error("The history reader did not close cleanly.")]
    CleanupFailed,
    #[error("History discovery is unavailable on this platform.")]
    UnsupportedPlatform,
}
type Result<T> = std::result::Result<T, HistoryReadError>;

pub fn discover_codex_history(
    cwd: &Path,
    cursor: Option<&str>,
    archived: bool,
) -> Result<DiscoveredHistoryPage> {
    let query = query(cwd, archived)?;
    protocol::validate_cursor(cursor)?;
    #[cfg(unix)]
    {
        transport::discover(query, cursor, None)
    }
    #[cfg(not(unix))]
    {
        let _ = query;
        Err(HistoryReadError::UnsupportedPlatform)
    }
}
pub fn capture_codex_history(source: &DiscoveredHistorySource) -> Result<CapturedProviderHistory> {
    #[cfg(unix)]
    {
        transport::capture(source)
    }
    #[cfg(not(unix))]
    {
        let _ = source;
        Err(HistoryReadError::UnsupportedPlatform)
    }
}
/// Opt-in test route through the actual bounded parser and child process. It
/// does not mint captures or qualify its synthetic runtime for anything.
#[cfg(all(unix, feature = "fixture-history"))]
pub fn discover_codex_history_fixture(
    spec: &crate::runner::CommandSpec,
    cwd: &Path,
    cursor: Option<&str>,
    archived: bool,
) -> Result<DiscoveredHistoryPage> {
    let query = query(cwd, archived)?;
    protocol::validate_cursor(cursor)?;
    transport::discover(query, cursor, Some(spec))
}
fn query(cwd: &Path, archived: bool) -> Result<HistoryQuery> {
    use std::path::Component;
    let text = cwd.to_str().ok_or(HistoryReadError::InvalidInput)?;
    if !cwd.is_absolute()
        || !bounded(text, 4096, false, false)
        || cwd
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        || (text != "/"
            && (text.ends_with('/')
                || text.contains("//")
                || text.contains("/./")
                || text.ends_with("/.")))
    {
        return Err(HistoryReadError::InvalidInput);
    }
    Ok(HistoryQuery {
        cwd: text.into(),
        archived,
    })
}
fn bounded(value: &str, cap: usize, empty: bool, multiline: bool) -> bool {
    (empty || !value.is_empty())
        && value.len() <= cap
        && !value
            .chars()
            .any(|c| c.is_control() && !(multiline && matches!(c, '\r' | '\n' | '\t')))
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(hash(
        &serde_json::to_vec(value).map_err(|_| HistoryReadError::InvalidResponse)?,
    ))
}
#[cfg(all(test, unix))]
#[path = "history_tests.rs"]
mod tests;
