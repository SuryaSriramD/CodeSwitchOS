//! Explicit provider-history reads. Opaque handles retain the original query,
//! core and selected project; no source path or arbitrary RPC crosses IPC.
use super::{project_history::HistoryBroker, DesktopState};
use codeswitch_orchestrator::{
    execution::CoreSession,
    project_history::{HistoryPreview, HistoryScope},
    service::CoordinatorService,
};
use codeswitch_providers::history::{self, DiscoveredHistoryPage, DiscoveredHistorySource};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::State;
use uuid::Uuid;

const FAILED: &str =
    "The history source is unavailable or belongs to an older selection. Find sources again.";
const BUSY: &str = "A provider history read is still finishing. Wait before starting another read.";
const PAGE_LIMIT: usize = 4;
const CURSOR_LIMIT: usize = 64;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiscoverRequest {
    expected_project_id: Uuid,
    expected_project_revision: u64,
    archived: bool,
    cursor: Option<Uuid>,
}
impl DiscoverRequest {
    fn scope(&self) -> HistoryScope {
        HistoryScope {
            expected_project_id: self.expected_project_id,
            expected_project_revision: self.expected_project_revision,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewRequest {
    expected_project_id: Uuid,
    expected_project_revision: u64,
    discovery_id: Uuid,
    source_id: Uuid,
}
impl PreviewRequest {
    fn scope(&self) -> HistoryScope {
        HistoryScope {
            expected_project_id: self.expected_project_id,
            expected_project_revision: self.expected_project_revision,
        }
    }
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceView {
    source_id: Uuid,
    native_id: String,
    title: Option<String>,
    preview: String,
    cwd: String,
    created_at: i64,
    updated_at: i64,
    runtime_version: String,
    history_mode: history::HistoryMode,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryView {
    project_id: Uuid,
    project_revision: u64,
    discovery_id: Uuid,
    archived: bool,
    items: Vec<SourceView>,
    next_cursor: Option<Uuid>,
    coverage: &'static str,
    execution_available: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewView {
    discovery_id: Uuid,
    source_id: Uuid,
    preview: HistoryPreview,
}

#[derive(Clone, PartialEq, Eq)]
struct Owner {
    core_instance: Uuid,
    core_generation: u64,
    scope: HistoryScope,
    root: PathBuf,
    archived: bool,
}
impl Owner {
    fn new(session: &CoreSession, scope: HistoryScope, root: PathBuf, archived: bool) -> Self {
        Self {
            core_instance: session.instance(),
            core_generation: session.generation(),
            scope,
            root,
            archived,
        }
    }
    fn matches(&self, session: &CoreSession, scope: &HistoryScope, root: &PathBuf) -> bool {
        self.core_instance == session.instance()
            && self.core_generation == session.generation()
            && &self.scope == scope
            && &self.root == root
    }
}
struct Page {
    owner: Owner,
    view: DiscoveryView,
    sources: Vec<(Uuid, DiscoveredHistorySource)>,
    binding: String,
    provider_cursor: Option<String>,
    visited_cursors: Vec<String>,
}
#[derive(Clone)]
struct Continuation {
    binding: String,
    provider_cursor: String,
    visited_cursors: Vec<String>,
}
#[derive(Default)]
struct Cache {
    pages: VecDeque<Page>,
}
impl Cache {
    fn continuation(&self, owner: &Owner, cursor: Uuid) -> Result<Continuation, String> {
        let page = self
            .pages
            .iter()
            .find(|page| page.owner == *owner && page.view.next_cursor == Some(cursor))
            .ok_or(FAILED)?;
        let provider_cursor = page.provider_cursor.clone().ok_or(FAILED)?;
        if page.visited_cursors.len() >= CURSOR_LIMIT {
            return Err("This discovery reached its page limit. Start a new search.".into());
        }
        Ok(Continuation {
            binding: page.binding.clone(),
            provider_cursor,
            visited_cursors: page.visited_cursors.clone(),
        })
    }
    fn source(
        &self,
        session: &CoreSession,
        scope: &HistoryScope,
        root: &PathBuf,
        request: &PreviewRequest,
    ) -> Result<DiscoveredHistorySource, String> {
        let page = self
            .pages
            .iter()
            .find(|page| {
                page.view.discovery_id == request.discovery_id
                    && page.owner.matches(session, scope, root)
            })
            .ok_or(FAILED)?;
        page.sources
            .iter()
            .find(|(id, _)| *id == request.source_id)
            .map(|(_, source)| source.clone())
            .ok_or_else(|| FAILED.into())
    }
    fn insert(
        &mut self,
        owner: Owner,
        page: DiscoveredHistoryPage,
        continuation: Option<Continuation>,
    ) -> Result<DiscoveryView, String> {
        if page.query().cwd != owner.root.to_str().ok_or(FAILED)?
            || page.query().archived != owner.archived
            || page.sources().len() > 16
        {
            return Err(FAILED.into());
        }
        let mut visited = Vec::new();
        if let Some(previous) = continuation {
            if previous.binding != page.binding_digest() {
                return Err("The provider runtime changed. Find sources again.".into());
            }
            visited = previous.visited_cursors;
            visited.push(previous.provider_cursor);
        }
        let provider_cursor = page.next_cursor().map(str::to_owned);
        if provider_cursor
            .as_ref()
            .is_some_and(|cursor| visited.contains(cursor))
        {
            return Err(FAILED.into());
        }
        let mut items = Vec::new();
        let mut sources = Vec::new();
        for source in page.sources() {
            let summary = source.summary();
            for value in [
                &summary.native_id,
                &summary.preview,
                &summary.cwd,
                &summary.source_runtime_version,
            ]
            .into_iter()
            .chain(summary.title.iter())
            {
                codeswitch_storage::screen_bytes(value.as_bytes()).map_err(|_| {
                    "The source metadata contains unsupported or sensitive content.".to_string()
                })?;
            }
            if summary.cwd != page.query().cwd || source.binding_digest() != page.binding_digest() {
                return Err(FAILED.into());
            }
            let source_id = Uuid::new_v4();
            items.push(SourceView {
                source_id,
                native_id: summary.native_id.clone(),
                title: summary.title.clone(),
                preview: summary.preview.clone(),
                cwd: summary.cwd.clone(),
                created_at: summary.created_at,
                updated_at: summary.updated_at,
                runtime_version: summary.source_runtime_version.clone(),
                history_mode: summary.history_mode,
            });
            sources.push((source_id, source.clone()));
        }
        let view = DiscoveryView {
            project_id: owner.scope.expected_project_id,
            project_revision: owner.scope.expected_project_revision,
            discovery_id: Uuid::new_v4(),
            archived: owner.archived,
            items,
            next_cursor: provider_cursor.as_ref().map(|_| Uuid::new_v4()),
            coverage: "stateDatabaseOnly",
            execution_available: false,
        };
        while self.pages.len() >= PAGE_LIMIT {
            self.pages.pop_front();
        }
        self.pages.push_back(Page {
            owner,
            view: view.clone(),
            sources,
            binding: page.binding_digest().into(),
            provider_cursor,
            visited_cursors: visited,
        });
        Ok(view)
    }
}

#[derive(Default)]
pub(crate) struct ProviderHistoryBroker {
    busy: Arc<AtomicBool>,
    cache: Mutex<Cache>,
}
struct Permit(Arc<AtomicBool>);
impl Permit {
    fn acquire(busy: &Arc<AtomicBool>) -> Result<Self, String> {
        busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| BUSY.to_string())?;
        Ok(Self(Arc::clone(busy)))
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
struct Held {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    _app_lock: crate::application_lock::ApplicationLockLease,
}
async fn run<T: Send + 'static>(
    state: State<'_, DesktopState>,
    operation: impl FnOnce(&Held, &ProviderHistoryBroker, &HistoryBroker) -> Result<T, String>
        + Send
        + 'static,
) -> Result<T, String> {
    let broker = Arc::clone(&state.provider_history);
    let history = Arc::clone(&state.history);
    let permit = Permit::acquire(&broker.busy)?;
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let held = {
            let runtime = runtime.lock().map_err(|_| FAILED)?;
            Held {
                service: Arc::clone(&runtime.service),
                session: Arc::clone(&runtime.execution_session),
                _app_lock: runtime._application_lock.try_clone().map_err(|_| FAILED)?,
            }
        };
        operation(&held, &broker, &history)
    })
    .await
    .map_err(|_| "The provider history read was interrupted. Find sources again.".to_string())?
}
fn root(held: &Held, scope: &HistoryScope) -> Result<PathBuf, String> {
    held.service
        .project_history_discovery_root(&held.session, scope)
        .map_err(|_| FAILED.into())
}

#[tauri::command]
pub async fn discover_provider_history(
    state: State<'_, DesktopState>,
    request: DiscoverRequest,
) -> Result<DiscoveryView, String> {
    run(state, move |held, broker, _| {
        let scope = request.scope();
        let path = root(held, &scope)?;
        let owner = Owner::new(&held.session, scope.clone(), path.clone(), request.archived);
        let continuation = request
            .cursor
            .map(|cursor| {
                broker
                    .cache
                    .lock()
                    .map_err(|_| FAILED)?
                    .continuation(&owner, cursor)
            })
            .transpose()?;
        let page = history::discover_codex_history(
            &path,
            continuation.as_ref().map(|c| c.provider_cursor.as_str()),
            request.archived,
        )
        .map_err(|error| error.to_string())?;
        if root(held, &scope)? != path {
            return Err(FAILED.into());
        }
        broker
            .cache
            .lock()
            .map_err(|_| FAILED)?
            .insert(owner, page, continuation)
    })
    .await
}

#[tauri::command]
pub async fn preview_provider_history(
    state: State<'_, DesktopState>,
    request: PreviewRequest,
) -> Result<PreviewView, String> {
    run(state, move |held, broker, history| {
        let scope = request.scope();
        let path = root(held, &scope)?;
        let source = broker.cache.lock().map_err(|_| FAILED)?.source(
            &held.session,
            &scope,
            &path,
            &request,
        )?;
        let capture = history::capture_codex_history(&source).map_err(|error| error.to_string())?;
        let prepared = held
            .service
            .preview_discovered_project_history(&held.session, &scope, capture)
            .map_err(|_| FAILED)?;
        let preview = history.retain_discovered_preview(prepared)?;
        Ok(PreviewView {
            discovery_id: request.discovery_id,
            source_id: request.source_id,
            preview,
        })
    })
    .await
}

#[cfg(test)]
#[path = "provider_history_tests.rs"]
mod tests;
