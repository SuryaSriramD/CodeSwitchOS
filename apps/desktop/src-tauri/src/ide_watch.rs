//! Bounded kernel file notifications; overflow always requests a rescan.
use super::*;
use codeswitch_orchestrator::working_copy::WorkingCopyBinding;
use notify::{EventKind, RecursiveMode, Watcher};
use std::sync::OnceLock;
const MAX_EVENTS: usize = 512;
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    sequence: u64,
    path: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchView {
    pub watch_id: Uuid,
    pub binding: WorkingCopyBinding,
    pub sequence: u64,
    pub changes: Vec<FileChange>,
    pub rescan: bool,
    pub error: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WatchRead {
    watch_id: Uuid,
    #[serde(default)]
    after_sequence: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WatchStop {
    watch_id: Uuid,
}
#[derive(Default)]
struct Changes {
    sequence: u64,
    changes: VecDeque<FileChange>,
    error: Option<String>,
    rescan_sequence: u64,
}
impl Changes {
    fn append(&mut self, path: String) {
        self.sequence = self.sequence.saturating_add(1);
        self.changes.push_back(FileChange {
            sequence: self.sequence,
            path,
        });
        if self.changes.len() > MAX_EVENTS {
            self.changes.pop_front();
            self.rescan_sequence = self.sequence;
        }
    }
    fn rescan(&mut self, error: Option<String>) {
        self.sequence = self.sequence.saturating_add(1);
        self.rescan_sequence = self.sequence;
        self.error = error;
    }
}
struct ProjectWatch {
    binding: WorkingCopyBinding,
    changes: Arc<Mutex<Changes>>,
    _watcher: notify::RecommendedWatcher,
}
static WATCHES: OnceLock<Mutex<BTreeMap<Uuid, ProjectWatch>>> = OnceLock::new();
fn watches() -> &'static Mutex<BTreeMap<Uuid, ProjectWatch>> {
    WATCHES.get_or_init(Default::default)
}
fn start(root: PathBuf, binding: WorkingCopyBinding) -> Result<(Uuid, ProjectWatch), String> {
    let changes = Arc::new(Mutex::new(Changes::default()));
    let events = Arc::clone(&changes);
    let base = root.clone();
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        let Ok(mut changes) = events.lock() else {
            return;
        };
        match result {
            Ok(event) => {
                if matches!(event.kind, EventKind::Access(_)) {
                    return;
                }
                if event.need_rescan() {
                    changes.rescan(None);
                }
                for path in event.paths {
                    let Ok(path) = path.strip_prefix(&base) else {
                        continue;
                    };
                    let Some(path) = path.to_str() else {
                        changes.rescan(Some("Some filenames cannot be displayed as UTF-8.".into()));
                        continue;
                    };
                    if path.split('/').any(|part| {
                        [".git", "node_modules", "target", "dist", "build", ".next"].contains(&part)
                    }) {
                        continue;
                    }
                    changes.append(path.to_owned());
                }
            }
            Err(error) => changes.rescan(Some(format!("File watching needs a refresh: {error}"))),
        }
    })
    .map_err(err)?;
    watcher
        .watch(&root, RecursiveMode::Recursive)
        .map_err(err)?;
    Ok((
        Uuid::new_v4(),
        ProjectWatch {
            binding,
            changes,
            _watcher: watcher,
        },
    ))
}
fn view(id: Uuid, watch: &ProjectWatch, after: u64) -> Result<WatchView, String> {
    let changes = watch
        .changes
        .lock()
        .map_err(|_| "File notifications are unavailable")?;
    Ok(WatchView {
        watch_id: id,
        binding: watch.binding.clone(),
        sequence: changes.sequence,
        changes: changes
            .changes
            .iter()
            .filter(|event| event.sequence > after)
            .cloned()
            .collect(),
        rescan: after < changes.rescan_sequence,
        error: changes.error.clone(),
    })
}
#[tauri::command]
pub async fn ide_watch_start(
    state: State<'_, DesktopState>,
    request: Scope,
) -> Result<WatchView, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let backend = Backend::open(&runtime)?;
        let resolved = backend.resolve(&request)?;
        let mut all = watches()
            .lock()
            .map_err(|_| "File watching is unavailable")?;
        if all.len() >= 16 {
            return Err("Close another file-watching session before opening more.".into());
        }
        let (id, watch) = start(resolved.root, resolved.binding)?;
        let result = view(id, &watch, 0)?;
        all.insert(id, watch);
        Ok(result)
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub async fn ide_watch_read(
    state: State<'_, DesktopState>,
    request: WatchRead,
) -> Result<WatchView, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let backend = Backend::open(&runtime)?;
        let all = watches()
            .lock()
            .map_err(|_| "File watching is unavailable")?;
        let watch = all
            .get(&request.watch_id)
            .ok_or("File watcher has stopped")?;
        backend
            .service
            .verify_working_copy(&backend.session, &watch.binding)
            .map_err(err)?;
        view(request.watch_id, watch, request.after_sequence)
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub fn ide_watch_stop(request: WatchStop) -> Result<(), String> {
    watches()
        .lock()
        .map_err(|_| "File watching is unavailable")?
        .remove(&request.watch_id);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overflow_and_error_require_rescan_and_retain_bounded_events() {
        let mut changes = Changes::default();
        for n in 0..MAX_EVENTS + 5 {
            changes.append(format!("{n}.ts"));
        }
        assert_eq!(changes.changes.len(), MAX_EVENTS);
        assert!(changes.rescan_sequence > 0);
        let latest = changes.sequence;
        changes.rescan(Some("lost events".into()));
        assert!(changes.rescan_sequence > latest);
    }
    #[test]
    fn native_watcher_observes_real_external_file_edits() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        let binding = WorkingCopyBinding {
            project_id: Uuid::new_v4(),
            working_copy_id: "original".into(),
            root_generation: "fixture".into(),
        };
        let (id, watch) = start(root.clone(), binding).unwrap();
        std::fs::write(root.join("external.ts"), "changed").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if view(id, &watch, 0)
                .unwrap()
                .changes
                .iter()
                .any(|event| event.path == "external.ts")
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Kernel watcher did not report the edit"
            );
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}
