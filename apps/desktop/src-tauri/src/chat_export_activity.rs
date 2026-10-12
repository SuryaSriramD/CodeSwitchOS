//! Fixed actual export callbacks. This retains native work/output, never a
//! deserialized receipt or a fresh chooser reconstructed from historical state.
use super::*;
use crate::native_activity::{chat_export::Task, resources::Resources};
use serde::Serialize;
use std::sync::Weak;

#[derive(Clone, Serialize)]
#[serde(tag = "kind", content = "request")]
pub(crate) enum Request {
    Preview(ArchiveExportPreviewRequest),
    Checkpoints(ArchiveExportCheckpointRequest),
    Memory(ArchiveExportMemoryRequest),
    Save(ArchiveExportSaveRequest),
}
impl Request {
    pub(crate) fn id(&self) -> Uuid {
        match self {
            Self::Preview(r) => r.request_id,
            Self::Checkpoints(r) => r.request_id,
            Self::Memory(r) => r.request_id,
            Self::Save(r) => r.request_id,
        }
    }
    pub(crate) fn project(&self) -> Uuid {
        match self {
            Self::Preview(r) => r.project_id,
            Self::Checkpoints(r) => r.project_id,
            Self::Memory(r) => r.project_id,
            Self::Save(r) => r.project_id,
        }
    }
    pub(crate) fn saving(&self) -> bool {
        matches!(self, Self::Save(_))
    }
    fn prepare(&self, c: &Context) -> Result<ArchiveExportPrepared> {
        match self {
            Self::Preview(r) => c
                .service
                .prepare_chat_export_preview(&c.session, r)
                .map_err(failure),
            Self::Checkpoints(r) => checkpoints::prepare(c, r),
            Self::Memory(r) => c
                .service
                .prepare_memory_export_preview(&c.session, &c.blobs, r)
                .map_err(failure),
            Self::Save(r) => c
                .service
                .prepare_chat_export_save_with_blobs(&c.session, &c.blobs, r)
                .map_err(failure),
        }
    }
}
struct OriginalState {
    attempted: bool,
    work: Option<ArchiveExportWork>,
    owner: Option<ExportOwner>,
    #[cfg(unix)]
    output: writer::RetainedOutput,
}
/// No task, application or runtime backlink. A task and its actual callback
/// share this exact slot; mutex poison keeps work and partial FD retained.
pub(crate) struct Original {
    c: Context,
    broker: ChatExportBroker,
    request: Request,
    state: Mutex<OriginalState>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OriginalView {
    pub work_retained: bool,
    pub worker_reservation: bool,
    pub output_owner: bool,
    pub file_retained: bool,
    pub written_bytes: u64,
}
impl Original {
    pub(crate) fn new(
        resources: &Arc<Resources>,
        broker: ChatExportBroker,
        request: Request,
    ) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            c: Context {
                service: Arc::clone(resources.service()),
                session: Arc::clone(resources.session()),
                blobs: Arc::clone(resources.blobs()),
                _application_lock: Arc::new(
                    resources.application_lock().try_clone().map_err(failure)?,
                ),
            },
            broker,
            request,
            state: Mutex::new(OriginalState {
                attempted: false,
                work: None,
                owner: None,
                #[cfg(unix)]
                output: writer::RetainedOutput::default(),
            }),
        }))
    }
    pub(crate) fn view(&self) -> Result<OriginalView> {
        let s = self
            .state
            .try_lock()
            .map_err(|_| "The original export is still held or unavailable.")?;
        #[cfg(unix)]
        let (output_owner, file_retained, written_bytes) = s.output.observation();
        #[cfg(not(unix))]
        let (output_owner, file_retained, written_bytes) = (false, false, 0);
        Ok(OriginalView {
            work_retained: s.work.is_some(),
            worker_reservation: s.owner.is_some(),
            output_owner,
            file_retained,
            written_bytes,
        })
    }
    pub(crate) fn inspect(&self) -> Result<Option<ArchiveExportOperation>> {
        self.broker.inspect(|| {
            self.c
                .service
                .inspect_chat_export(
                    &self.c.session,
                    &ArchiveExportInspectRequest {
                        project_id: self.request.project(),
                        operation_id: self.request.id(),
                    },
                )
                .map_err(failure)
        })
    }
    pub(crate) fn cancel(
        &self,
        request: &ArchiveExportCancelRequest,
    ) -> Result<ArchiveExportOperation> {
        if request.project_id != self.request.project() || request.operation_id != self.request.id()
        {
            return Err("The original export control does not match.".into());
        }
        self.broker.cancel(|| {
            self.c
                .service
                .cancel_chat_export(&self.c.session, request)
                .map_err(failure)
        })
    }
    fn prepare_original(
        &self,
    ) -> Result<(
        std::sync::MutexGuard<'_, OriginalState>,
        ArchiveExportOperation,
    )> {
        // Acquire and spend the exact slot before any durable preparation.
        // Order is slot -> broker -> Store. Controls never acquire this slot;
        // census uses try_lock and never waits while retaining the ledger.
        let mut state = self
            .state
            .lock()
            .map_err(|_| "The original export owner is unavailable.")?;
        if state.attempted || state.work.is_some() || state.owner.is_some() {
            return Err("The original export cannot be prepared twice.".into());
        }
        state.attempted = true;
        let mut registry = self.broker.registry()?;
        let prepared = self.request.prepare(&self.c)?;
        state.work = prepared.work;
        let operation = if let Some(work) = state.work.as_ref() {
            match registry.reserve(work.operation_id()) {
                Ok(owner) => {
                    state.owner = Some(owner);
                    prepared.operation
                }
                Err(reason) => {
                    // Keep the actual Work even if failure bookkeeping loses
                    // its ACK. Without an active reservation it cannot run.
                    self.c
                        .service
                        .finish_chat_export_work(
                            &self.c.session,
                            work,
                            ArchiveExportEnd::Failed(reason),
                            false,
                            ArchiveExportWriteProgress::default(),
                        )
                        .map_err(failure)?
                }
            }
        } else {
            registry.observe(prepared.operation)
        };
        drop(registry);
        Ok((state, operation))
    }
    pub(crate) fn execute(&self, task: &Weak<Task>, app: Option<tauri::AppHandle>) -> Result<()> {
        before(task)?;
        // Cold metadata proof runs in this retained original before taking the
        // output slot or registry. Stop can interrupt between bounded pages.
        let mut inspection = match &self.request {
            Request::Memory(r) => self
                .c
                .service
                .prepare_memory_export_preview_inspection(&self.c.session, r)
                .map_err(failure)?,
            Request::Save(r) => self
                .c
                .service
                .prepare_memory_export_save_inspection(&self.c.session, r)
                .map_err(failure)?,
            _ => None,
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while let Some(owner) = inspection.as_mut().filter(|v| !v.complete()) {
            before(task)?;
            if std::time::Instant::now() >= deadline {
                return Err("Memory export source inspection exceeded its deadline.".into());
            }
            self.c
                .service
                .advance_memory_export_inspection(&self.c.session, owner)
                .map_err(failure)?;
        }
        before(task)?;
        let (mut state, operation) = self.prepare_original()?;
        // Native work and its original active reservation are retained before
        // the early IPC acknowledgment; no second unretained worker is spawned.
        task.upgrade()
            .ok_or("The original export task is unavailable.")?
            .publish(Ok(operation))?;
        let result = if state.owner.is_some() {
            let work = state
                .work
                .as_ref()
                .ok_or("The retained original export work is unavailable.")?;
            if self.request.saving() {
                #[cfg(unix)]
                {
                    let OriginalState { work, output, .. } = &mut *state;
                    let work = work
                        .as_ref()
                        .ok_or("The original export work is unavailable.")?;
                    run_save_retained(
                        app.ok_or("The original native chooser is unavailable.")?,
                        &self.c,
                        work,
                        output,
                        || before(task),
                    );
                    Ok(())
                }
                #[cfg(not(unix))]
                {
                    run_save(app.ok_or("Native export is unavailable.")?, &self.c, work);
                    Ok(())
                }
            } else {
                let result = run_preview_checked(&self.c, work, || before(task));
                if let Err(reason) = &result {
                    let _ = self.c.service.finish_chat_export_work(
                        &self.c.session,
                        work,
                        ArchiveExportEnd::Failed(reason.clone()),
                        false,
                        ArchiveExportWriteProgress::default(),
                    );
                }
                result
            }
        } else {
            Ok(())
        };
        // Removing the active registry flag is existing display behavior only.
        // Native Work/output/task custody remains in the ledger regardless.
        state.owner.take();
        result
    }
}
fn before(task: &Weak<Task>) -> Result<()> {
    task.upgrade()
        .ok_or("The original export task is unavailable.")?
        .before_effect()
}

#[cfg(test)]
#[path = "chat_export_activity_tests.rs"]
mod tests;
