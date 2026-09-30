//! Cold database/blob maintenance. No normal core, provider or restored runtime
//! is created here. Original workers survive abandoned IPC replies.
#[path = "offline_backup_fs.rs"]
mod fs;
use crate::{
    startup::{Startup, StartupStatus},
    DesktopState,
};
use codeswitch_storage::{
    BackupError, BackupOptions, BackupStop, BackupSummary, InspectedBackup, OfflineBackupAccess,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::State;
use uuid::Uuid;
use zeroize::Zeroizing;

const UNAVAILABLE:&str="Offline backup state is unavailable. Reopen the app and inspect the original attempt before repeating a write.";
const MAX_REQUESTS: usize = 256;
const MAX_SELECTIONS: usize = 16;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SelectionKind {
    Package,
    Destination,
    Attempt,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SelectionView {
    session_id: Uuid,
    selection_id: Uuid,
    kind: SelectionKind,
    display_name: String,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InspectionView {
    session_id: Uuid,
    inspection_id: Uuid,
    package_id: Uuid,
    summary: BackupSummary,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Operation {
    ChoosePackage {},
    ChooseDestination {},
    ChooseAttempt {},
    Backup {
        destination_id: Uuid,
    },
    Inspect {
        package_id: Uuid,
    },
    Restore {
        inspection_id: Uuid,
        destination_id: Uuid,
    },
    InspectAttempt {
        attempt_id: Uuid,
    },
    LookupAttempt {
        original_request_id: Uuid,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    session_id: Uuid,
    request_id: Uuid,
    operation: Operation,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum ResultView {
    Selection {
        selection: SelectionView,
    },
    Cancelled,
    Backup {
        summary: BackupSummary,
        destination_name: String,
    },
    Inspection {
        inspection: InspectionView,
    },
    Restored {
        request_id: Uuid,
        backup: BackupSummary,
        destination_name: String,
    },
    Attempt {
        request_id: Uuid,
        destination_name: String,
        restoration: bool,
        published: bool,
        backup: Option<BackupSummary>,
    },
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum OperationState {
    Running,
    Succeeded,
    Failed,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OperationStatus {
    request: Request,
    state: OperationState,
    stop_requested: bool,
    result: Option<ResultView>,
    error: Option<String>,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    session_id: Uuid,
    revision: u64,
    in_flight: bool,
    operation: Option<OperationStatus>,
    selections: Vec<SelectionView>,
    inspections: Vec<InspectionView>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SessionRequest {
    session_id: Uuid,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StatusRequest {
    session_id: Uuid,
    request_id: Option<Uuid>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StopRequest {
    session_id: Uuid,
    request_id: Uuid,
}

#[derive(Clone)]
enum Selected {
    Path(PathBuf),
    Destination(Arc<Mutex<fs::NewDestination>>),
}
struct Selection {
    view: SelectionView,
    value: Selected,
}
struct Inspection {
    view: InspectionView,
    pin: Arc<InspectedBackup>,
    path: PathBuf,
}
#[derive(Clone)]
struct OriginalWrite {
    destination: Arc<Mutex<fs::NewDestination>>,
    restoration: bool,
}
struct Record {
    view: OperationStatus,
    stop: BackupStop,
    original: Option<OriginalWrite>,
}
struct Session {
    id: Uuid,
    revision: u64,
    active: Option<Uuid>,
    latest: Option<Uuid>,
    records: BTreeMap<Uuid, Record>,
    selections: BTreeMap<Uuid, Selection>,
    inspections: BTreeMap<Uuid, Inspection>,
}
#[derive(Default)]
pub(crate) struct OfflineBackupBroker {
    mode: Mutex<()>,
    inner: Mutex<Option<Session>>,
}
impl Session {
    fn new(id: Uuid) -> Self {
        Self {
            id,
            revision: 0,
            active: None,
            latest: None,
            records: BTreeMap::new(),
            selections: BTreeMap::new(),
            inspections: BTreeMap::new(),
        }
    }
    fn view(&self, request: Option<Uuid>) -> Result<Status, String> {
        let operation = request
            .or(self.active)
            .or(self.latest)
            .map(|id| {
                self.records
                    .get(&id)
                    .map(|v| v.view.clone())
                    .ok_or("The original maintenance request is not retained in this session.")
            })
            .transpose()?;
        let view = Status {
            session_id: self.id,
            revision: self.revision,
            in_flight: self.active.is_some(),
            operation,
            selections: self.selections.values().map(|v| v.view.clone()).collect(),
            inspections: self.inspections.values().map(|v| v.view.clone()).collect(),
        };
        if serde_json::to_vec(&view).map_err(|_| UNAVAILABLE)?.len() > 256 * 1024 {
            return Err(UNAVAILABLE.into());
        }
        Ok(view)
    }
    fn selection(&self, id: Uuid, kind: SelectionKind) -> Result<&Selection, String> {
        self.selections
            .get(&id)
            .filter(|s| s.view.kind == kind)
            .ok_or_else(|| "Choose the required directory in this maintenance session.".into())
    }
    fn path(&self, id: Uuid, kind: SelectionKind) -> Result<PathBuf, String> {
        match &self.selection(id, kind)?.value {
            Selected::Path(p) => Ok(p.clone()),
            _ => Err(UNAVAILABLE.into()),
        }
    }
    fn destination(&self, id: Uuid) -> Result<Arc<Mutex<fs::NewDestination>>, String> {
        match &self.selection(id, SelectionKind::Destination)?.value {
            Selected::Destination(v) => Ok(Arc::clone(v)),
            _ => Err(UNAVAILABLE.into()),
        }
    }
    fn work(&self, request: &Request) -> Result<(Work, Option<OriginalWrite>), String> {
        let (work, original) = match request.operation {
            Operation::ChoosePackage {}
            | Operation::ChooseDestination {}
            | Operation::ChooseAttempt {} => {
                if self.selections.len() >= MAX_SELECTIONS {
                    return Err("This session has reached its selection limit. Finish current work and leave maintenance before starting a fresh session.".into());
                }
                let kind = match request.operation {
                    Operation::ChoosePackage {} => SelectionKind::Package,
                    Operation::ChooseDestination {} => SelectionKind::Destination,
                    _ => SelectionKind::Attempt,
                };
                (Work::Choose(kind), None)
            }
            Operation::Backup { destination_id } => {
                let destination = self.destination(destination_id)?;
                (
                    Work::Backup(Arc::clone(&destination)),
                    Some(OriginalWrite {
                        destination,
                        restoration: false,
                    }),
                )
            }
            Operation::Inspect { package_id } => {
                if self.inspections.len() >= MAX_SELECTIONS {
                    return Err("This session has reached its inspection limit. Finish current work and leave maintenance before starting a fresh session.".into());
                }
                (
                    Work::Inspect {
                        path: self.path(package_id, SelectionKind::Package)?,
                        package_id,
                    },
                    None,
                )
            }
            Operation::Restore {
                inspection_id,
                destination_id,
            } => {
                let inspection = self
                    .inspections
                    .get(&inspection_id)
                    .ok_or("Inspect the selected package before restoring it.")?;
                let destination = self.destination(destination_id)?;
                (
                    Work::Restore {
                        pin: Arc::clone(&inspection.pin),
                        path: inspection.path.clone(),
                        destination: Arc::clone(&destination),
                    },
                    Some(OriginalWrite {
                        destination,
                        restoration: true,
                    }),
                )
            }
            Operation::InspectAttempt { attempt_id } => (
                Work::InspectAttempt(self.path(attempt_id, SelectionKind::Attempt)?),
                None,
            ),
            Operation::LookupAttempt {
                original_request_id,
            } => {
                let original=self.records.get(&original_request_id).and_then(|r|r.original.clone()).ok_or("Only an original retained backup or restore request can be inspected here. After restart, choose its original attempt folder.")?;
                (
                    Work::LookupAttempt {
                        request_id: original_request_id,
                        original,
                    },
                    None,
                )
            }
        };
        Ok((work, original))
    }
}

enum Work {
    Choose(SelectionKind),
    Backup(Arc<Mutex<fs::NewDestination>>),
    Inspect {
        path: PathBuf,
        package_id: Uuid,
    },
    Restore {
        pin: Arc<InspectedBackup>,
        path: PathBuf,
        destination: Arc<Mutex<fs::NewDestination>>,
    },
    InspectAttempt(PathBuf),
    LookupAttempt {
        request_id: Uuid,
        original: OriginalWrite,
    },
}
struct Outcome {
    result: ResultView,
    selection: Option<Selection>,
    inspection: Option<Inspection>,
}
impl Outcome {
    fn result(result: ResultView) -> Self {
        Self {
            result,
            selection: None,
            inspection: None,
        }
    }
}
impl OfflineBackupBroker {
    pub(crate) fn enter_maintenance<T: Send + 'static>(
        &self,
        startup: &Arc<Startup<T>>,
    ) -> Result<StartupStatus, String> {
        let _mode = self.mode.lock().map_err(|_| UNAVAILABLE)?;
        let status = startup.enter_maintenance()?;
        self.enter(status.maintenance_id.ok_or(UNAVAILABLE)?)?;
        Ok(status)
    }

    fn enter(&self, id: Uuid) -> Result<(), String> {
        let mut held = self.inner.lock().map_err(|_| UNAVAILABLE)?;
        if held.as_ref().is_some_and(|s| s.id == id) {
            return Ok(());
        }
        if held.as_ref().is_some_and(|s| s.active.is_some()) {
            return Err(UNAVAILABLE.into());
        }
        *held = Some(Session::new(id));
        Ok(())
    }
    fn leave(&self, id: Uuid) -> Result<(), String> {
        let mut held = self.inner.lock().map_err(|_| UNAVAILABLE)?;
        if held.as_ref().is_some_and(|s| s.id == id) {
            *held = None;
        }
        Ok(())
    }
    fn status(&self, id: Uuid, request: Option<Uuid>) -> Result<Status, String> {
        self.inner
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .as_ref()
            .filter(|s| s.id == id)
            .ok_or(UNAVAILABLE)?
            .view(request)
    }
    fn stop(&self, request: StopRequest) -> Result<Status, String> {
        let mut held = self.inner.lock().map_err(|_| UNAVAILABLE)?;
        let s = held
            .as_mut()
            .filter(|s| s.id == request.session_id)
            .ok_or(UNAVAILABLE)?;
        let record = s
            .records
            .get_mut(&request.request_id)
            .ok_or("The original request is not retained.")?;
        if record.view.state == OperationState::Running && !record.view.stop_requested {
            record.stop.cancel();
            record.view.stop_requested = true;
            s.revision += 1;
        }
        s.view(Some(request.request_id))
    }
    fn start<T: Send + 'static>(
        self: &Arc<Self>,
        startup: &Arc<Startup<T>>,
        request: Request,
        execute: impl FnOnce(Work, BackupStop) -> Result<Outcome, String> + Send + 'static,
    ) -> Result<Status, String> {
        let _mode = self.mode.lock().map_err(|_| UNAVAILABLE)?;
        let valid_operation_ids = match request.operation {
            Operation::ChoosePackage {}
            | Operation::ChooseDestination {}
            | Operation::ChooseAttempt {} => true,
            Operation::Backup { destination_id } => !destination_id.is_nil(),
            Operation::Inspect { package_id } => !package_id.is_nil(),
            Operation::Restore {
                inspection_id,
                destination_id,
            } => !inspection_id.is_nil() && !destination_id.is_nil(),
            Operation::InspectAttempt { attempt_id } => !attempt_id.is_nil(),
            Operation::LookupAttempt {
                original_request_id,
            } => !original_request_id.is_nil(),
        };
        if request.session_id.is_nil() || request.request_id.is_nil() || !valid_operation_ids {
            return Err("The maintenance request identity is invalid.".into());
        }
        let (work, stop, guard) = {
            let mut held = self.inner.lock().map_err(|_| UNAVAILABLE)?;
            let s = held
                .as_mut()
                .filter(|s| s.id == request.session_id)
                .ok_or(UNAVAILABLE)?;
            if let Some(original) = s.records.get(&request.request_id) {
                if original.view.request != request {
                    return Err("The original request cannot be changed or reused.".into());
                }
                return s.view(Some(request.request_id));
            }
            if s.records.len() >= MAX_REQUESTS {
                return Err("This maintenance session has reached its request limit. Refresh startup status and leave maintenance after current work ends.".into());
            }
            let admission = if s.active.is_some() {
                Err("An original maintenance worker is still running. This new request was not dispatched.".into())
            } else {
                s.work(&request).and_then(|(work, original)| {
                    startup
                        .acquire_maintenance_operation(request.session_id)
                        .map(|guard| (work, original, guard))
                })
            };
            let (work, original, guard) = match admission {
                Ok(value) => value,
                Err(error) => {
                    // Explicit rejection is retained under the same request ID.
                    // A lost reply can recover it without inferring absence from
                    // a transport error or repeating the proposed operation.
                    s.records.insert(
                        request.request_id,
                        Record {
                            view: OperationStatus {
                                request: request.clone(),
                                state: OperationState::Failed,
                                stop_requested: false,
                                result: None,
                                error: Some(safe_error(&error)),
                            },
                            stop: BackupStop::default(),
                            original: None,
                        },
                    );
                    s.latest = Some(request.request_id);
                    s.revision += 1;
                    return s.view(Some(request.request_id));
                }
            };
            let stop = BackupStop::default();
            s.records.insert(
                request.request_id,
                Record {
                    view: OperationStatus {
                        request: request.clone(),
                        state: OperationState::Running,
                        stop_requested: false,
                        result: None,
                        error: None,
                    },
                    stop: stop.clone(),
                    original,
                },
            );
            s.active = Some(request.request_id);
            s.latest = Some(request.request_id);
            s.revision += 1;
            (work, stop, guard)
        };
        let broker = Arc::clone(self);
        let session_id = request.session_id;
        let request_id = request.request_id;
        let launched=std::thread::Builder::new().name("codeswitch-offline-backup".into()).spawn(move||{
            let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||execute(work,stop))).unwrap_or_else(|_|Err("The maintenance worker was interrupted. Inspect the original attempt before new work.".into()));
            // execute has returned or unwound, so its key, SQLite and IO owners
            // have dropped. The actual startup guard is released only now.
            let _mode=broker.mode.lock();
            drop(guard);
            broker.complete(session_id,request_id,result);
        });
        if launched.is_err() {
            self.complete(
                session_id,
                request_id,
                Err("The maintenance worker could not start. No operation was dispatched.".into()),
            );
        }
        self.status(session_id, Some(request_id))
    }
    fn complete(&self, session_id: Uuid, request_id: Uuid, result: Result<Outcome, String>) {
        let Ok(mut held) = self.inner.lock() else {
            return;
        };
        let Some(s) = held
            .as_mut()
            .filter(|s| s.id == session_id && s.active == Some(request_id))
        else {
            return;
        };
        let Some(record) = s.records.get_mut(&request_id) else {
            return;
        };
        match result {
            Ok(outcome) => {
                if let Some(selection) = outcome.selection {
                    s.selections.insert(selection.view.selection_id, selection);
                }
                if let Some(inspection) = outcome.inspection {
                    s.inspections
                        .insert(inspection.view.inspection_id, inspection);
                }
                record.view.result = Some(outcome.result);
                record.view.state = OperationState::Succeeded;
            }
            Err(error) => {
                record.view.error = Some(safe_error(&error));
                record.view.state = OperationState::Failed;
            }
        }
        s.active = None;
        s.revision += 1;
    }
}
fn safe_error(error: &str) -> String {
    let screened = codeswitch_storage::redact_value(&serde_json::Value::String(error.into()));
    let mut out = String::new();
    for c in screened
        .as_str()
        .unwrap_or(UNAVAILABLE)
        .chars()
        .filter(|c| !c.is_control())
    {
        if out.len() + c.len_utf8() > 1024 {
            break;
        }
        out.push(c);
    }
    if out.trim().is_empty() {
        UNAVAILABLE.into()
    } else {
        out
    }
}
fn storage_error(error: BackupError) -> String {
    match error{
        BackupError::Busy=>"Another application owner holds the data lock. Close the other instance before a new explicit operation.",
        BackupError::Interrupted=>"The operation stopped or its time limit expired. Inspect the original attempt before new work.",
        BackupError::Drift=>"The source or destination changed. Inspect the original attempt before new work.",
        BackupError::DestinationExists=>"The destination already exists. Inspect the original attempt; existing data was preserved.",
        BackupError::IncompleteAttempt{..}=>"An original attempt is incomplete. Inspect it; it was retained and was not repeated.",
        BackupError::UncoveredManagedData=>"Legacy managed copies exist outside workspaces (peer-integrations or learning-evaluations). Reconcile those copies before backing up; an incomplete managed-copy backup was not published.",
        BackupError::LimitExceeded=>"The data exceeds the supported backup limits.",
        _=>"The encrypted data or existing application key could not be verified. Inspect the original attempt; no replacement key was created.",
    }.into()
}
fn execute_work(
    request: &Request,
    work: Work,
    stop: BackupStop,
    root: &std::path::Path,
    choose: impl FnOnce(SelectionKind) -> Result<Option<PathBuf>, String>,
    existing_key: impl FnOnce() -> Result<Zeroizing<[u8; 32]>, BackupError>,
) -> Result<Outcome, String> {
    if stop.is_cancelled() {
        return Err(storage_error(BackupError::Interrupted));
    }
    if let Work::Choose(kind) = work {
        let selected = choose(kind)?;
        if stop.is_cancelled() {
            return Err(storage_error(BackupError::Interrupted));
        }
        let Some(path) = selected else {
            return Ok(Outcome::result(ResultView::Cancelled));
        };
        let display_name = fs::display_name(&path);
        let value = if kind == SelectionKind::Destination {
            Selected::Destination(Arc::new(Mutex::new(fs::NewDestination::select(path)?)))
        } else {
            if !path.is_absolute() || path.as_os_str().len() > 4096 {
                return Err("The selected directory is invalid.".into());
            }
            Selected::Path(path)
        };
        let view = SelectionView {
            session_id: request.session_id,
            selection_id: Uuid::new_v4(),
            kind,
            display_name,
        };
        return Ok(Outcome {
            result: ResultView::Selection {
                selection: view.clone(),
            },
            selection: Some(Selection { view, value }),
            inspection: None,
        });
    }
    let canonical_root = root.canonicalize().map_err(|_| "The existing application data directory is unavailable. Maintenance does not create a replacement store or key.")?;
    let deadline = Instant::now() + Duration::from_secs(300);
    let options = BackupOptions {
        stop: stop.clone(),
        timeout: deadline.saturating_duration_since(Instant::now()),
        ..Default::default()
    };
    let mut access = OfflineBackupAccess::open_existing_key(root, options, existing_key)
        .and_then(OfflineBackupAccess::select_active_store)
        .map_err(storage_error)?;
    let root = canonical_root.as_path();
    let check = || {
        if stop.is_cancelled() || Instant::now() >= deadline {
            Err(storage_error(BackupError::Interrupted))
        } else {
            Ok(())
        }
    };
    match work {
        Work::Backup(destination) => {
            check()?;
            let (target, name) = {
                let mut selected = destination.lock().map_err(|_| UNAVAILABLE)?;
                (
                    selected.prepare("backup", &[root])?,
                    selected.display_name(),
                )
            };
            let summary = access
                .write_package_to(request.request_id, &target)
                .map_err(storage_error)?;
            Ok(Outcome::result(ResultView::Backup {
                summary,
                destination_name: name,
            }))
        }
        Work::Inspect { path, package_id } => {
            let pin = Arc::new(access.inspect(&path).map_err(storage_error)?);
            let path = path.canonicalize().map_err(|_| {
                "The inspected package location changed. Inspect it again before restoring."
            })?;
            access.verify_inspected(&pin).map_err(storage_error)?;
            let view = InspectionView {
                session_id: request.session_id,
                inspection_id: Uuid::new_v4(),
                package_id,
                summary: pin.summary().clone(),
            };
            Ok(Outcome {
                result: ResultView::Inspection {
                    inspection: view.clone(),
                },
                selection: None,
                inspection: Some(Inspection { view, pin, path }),
            })
        }
        Work::Restore {
            pin,
            path,
            destination,
        } => {
            check()?;
            // Reauthenticate the sealed original before the new container is
            // created. The checked restore repeats this before its attempt.
            access.verify_inspected(&pin).map_err(storage_error)?;
            check()?;
            let (target, name) = {
                let mut selected = destination.lock().map_err(|_| UNAVAILABLE)?;
                (
                    selected.prepare("restored-data", &[root, &path])?,
                    selected.display_name(),
                )
            };
            let result = access
                .restore_to_destination(&pin, &target, request.request_id)
                .map_err(storage_error)?;
            Ok(Outcome::result(ResultView::Restored {
                request_id: result.request_id,
                backup: result.backup,
                destination_name: name,
            }))
        }
        Work::InspectAttempt(path) => {
            let result = access.inspect_attempt(path).map_err(storage_error)?;
            Ok(Outcome::result(ResultView::Attempt {
                request_id: result.request_id,
                destination_name: fs::display_name(&result.destination),
                restoration: result.restoration,
                published: result.published,
                backup: result.backup,
            }))
        }
        Work::LookupAttempt {
            request_id,
            original,
        } => {
            let (destination, name) = {
                let selected = original.destination.lock().map_err(|_| UNAVAILABLE)?;
                (selected.original()?, selected.display_name())
            };
            let result = access
                .inspect_destination_attempt(request_id, &destination, original.restoration)
                .map_err(storage_error)?;
            Ok(Outcome::result(ResultView::Attempt {
                request_id: result.request_id,
                destination_name: name,
                restoration: result.restoration,
                published: result.published,
                backup: result.backup,
            }))
        }
        Work::Choose(_) => unreachable!(),
    }
}
fn require_session(state: &DesktopState, id: Uuid) -> Result<(), String> {
    if state.startup.status()?.maintenance_id == Some(id) {
        Ok(())
    } else {
        Err("This maintenance session is no longer current.".into())
    }
}
#[tauri::command]
pub(crate) async fn enter_offline_backup(
    state: State<'_, DesktopState>,
) -> Result<StartupStatus, String> {
    state.offline_backup.enter_maintenance(&state.startup)
}
#[tauri::command]
pub(crate) async fn leave_offline_backup(
    state: State<'_, DesktopState>,
    request: SessionRequest,
) -> Result<StartupStatus, String> {
    let _mode = state.offline_backup.mode.lock().map_err(|_| UNAVAILABLE)?;
    let status = state.startup.leave_maintenance(request.session_id)?;
    state.offline_backup.leave(request.session_id)?;
    Ok(status)
}
#[tauri::command]
pub(crate) async fn get_offline_backup_status(
    state: State<'_, DesktopState>,
    request: StatusRequest,
) -> Result<Status, String> {
    require_session(&state, request.session_id)?;
    state
        .offline_backup
        .status(request.session_id, request.request_id)
}
#[tauri::command]
pub(crate) async fn stop_offline_backup_operation(
    state: State<'_, DesktopState>,
    request: StopRequest,
) -> Result<Status, String> {
    require_session(&state, request.session_id)?;
    state.offline_backup.stop(request)
}
#[tauri::command]
pub(crate) async fn start_offline_backup_operation(
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    request: Request,
) -> Result<Status, String> {
    require_session(&state, request.session_id)?;
    let root = super::application_profile::ownership_directory(&app)?;
    if super::application_profile::name()?.is_some() {
        return Err("Use the normal application for backup and restore. Verification profiles are isolated.".into());
    }
    let original = request.clone();
    state
        .offline_backup
        .start(&state.startup, request, move |work, stop| {
            execute_work(
                &original,
                work,
                stop,
                &root,
                move |kind| {
                    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
                    app.run_on_main_thread(move || {
                        let _ = sender.send(fs::choose(kind));
                    })
                    .map_err(|_| "The native chooser could not open.")?;
                    receiver
                        .recv()
                        .map_err(|_| "The native chooser was interrupted.")?
                },
                || {
                    codeswitch_storage::app_key("dev.codeswitchos.desktop", "database-v1", false)
                        .map(Zeroizing::new)
                        .map_err(BackupError::from)
                },
            )
        })
}
#[cfg(test)]
#[path = "offline_backup_tests.rs"]
mod tests;
