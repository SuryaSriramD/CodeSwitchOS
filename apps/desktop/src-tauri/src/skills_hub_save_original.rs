//! Process-local custody for actual Skills Save originals. No restart adoption.
use super::super::{core, Held, Permit, FAILED};
use codeswitch_orchestrator::skills::{
    OriginalSkillSave, SkillSaveFileResult, SkillSavePreparation, SkillSaveRequest, SkillSaveStage,
    SkillSaveStatus,
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use uuid::Uuid;
const LIVE: usize = 8;
const BYTES: usize = 64 * 1024 * 1024;
const RESERVATION: usize = 28 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Activity {
    Preparing,
    Chooser,
    Writing,
    RecoveryRequired,
    None,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub request: SkillSaveRequest,
    pub receipt: Option<SkillSaveStatus>,
    pub activity: Activity,
}
struct Entry {
    held: Held,
    request: SkillSaveRequest,
    original: Option<Box<OriginalSkillSave>>,
    target: Option<crate::native_export_save::RetainedExportFile>,
    activity: Activity,
}
struct Reserved {
    entry: Arc<Mutex<Entry>>,
    bytes: usize,
}
#[derive(Default)]
pub(crate) struct Registry {
    entries: Mutex<BTreeMap<(Uuid, Uuid), Reserved>>,
}
pub(crate) enum Begin {
    Observe(Box<View>),
    Original(RunningOriginal),
}
pub(crate) struct RunningOriginal {
    entry: Arc<Mutex<Entry>>,
    registry: Arc<Registry>,
    request: SkillSaveRequest,
    permit: Option<Permit>,
}
impl Drop for RunningOriginal {
    fn drop(&mut self) {
        // A dropped chooser/future or unwind preserves actual resources in the
        // registry. Never turn a lost callback into a new original.
        if let Ok(mut entry) = self.entry.lock() {
            if entry.activity != Activity::None {
                entry.activity = Activity::RecoveryRequired;
            }
        }
    }
}
fn identity(request: &SkillSaveRequest) -> (Uuid, Uuid) {
    (request.scope.expected_project_id, request.save_request_id)
}
fn terminal(receipt: &Option<SkillSaveStatus>) -> bool {
    receipt
        .as_ref()
        .is_some_and(|r| matches!(r.stage, SkillSaveStage::Saved | SkillSaveStage::Cancelled))
}
impl Registry {
    fn find(&self, request: &SkillSaveRequest) -> Result<Option<Arc<Mutex<Entry>>>, String> {
        let entries = self.entries.lock().map_err(|_| FAILED)?;
        Ok(entries
            .get(&identity(request))
            .map(|r| Arc::clone(&r.entry)))
    }
    /// Exact read only, including an occupied live slot whose first intent ACK
    /// is unknown. No absent result is permission to repeat chooser or create.
    pub(crate) fn inspect(&self, held: &Held, request: &SkillSaveRequest) -> Result<View, String> {
        let entry = self.find(request)?;
        if let Some(slot) = &entry {
            match slot.try_lock() {
                Ok(original) => {
                    if original.request != *request
                        || !Arc::ptr_eq(&original.held.service, &held.service)
                        || !Arc::ptr_eq(&original.held.blobs, &held.blobs)
                    {
                        return Err(FAILED.into());
                    }
                }
                Err(_) => {
                    return Ok(View {
                        request: request.clone(),
                        receipt: None,
                        activity: Activity::RecoveryRequired,
                    })
                }
            }
        }
        let receipt = core(held.service.skill_save_status(&held.session, request))?;
        let mut activity = Activity::None;
        if let Some(entry) = &entry {
            match entry.try_lock() {
                Ok(mut entry) => {
                    if entry.request != *request {
                        return Err(FAILED.into());
                    }
                    activity = entry.activity;
                    if terminal(&receipt) {
                        entry.activity = Activity::None;
                        activity = Activity::None;
                    }
                }
                // Contention/poison is an original retained obligation, never
                // an empty live set or an invitation to retry a file effect.
                Err(_) => activity = Activity::RecoveryRequired,
            }
        }
        if activity == Activity::None && entry.is_some() && terminal(&receipt) {
            self.entries
                .lock()
                .map_err(|_| FAILED)?
                .remove(&identity(request));
        }
        if !terminal(&receipt) && activity == Activity::None && receipt.is_some() {
            activity = Activity::RecoveryRequired;
        }
        Ok(View {
            request: request.clone(),
            receipt,
            activity,
        })
    }
    pub(crate) fn begin(
        self: &Arc<Self>,
        held: &Held,
        request: &SkillSaveRequest,
        busy: &Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Begin, String> {
        // Receipt/slot recovery precedes source capture, chooser admission and
        // even the single-dialog busy permit.
        let view = self.inspect(held, request)?;
        if view.receipt.is_some() || self.find(request)?.is_some() {
            return Ok(Begin::Observe(Box::new(view)));
        }
        let permit = Permit::acquire(busy)?;
        let retained = Held {
            service: Arc::clone(&held.service),
            session: Arc::clone(&held.session),
            blobs: Arc::clone(&held.blobs),
            _app_lock: held._app_lock.try_clone().map_err(|_| FAILED)?,
        };
        let entry = Arc::new(Mutex::new(Entry {
            held: retained,
            request: request.clone(),
            original: None,
            target: None,
            activity: Activity::Preparing,
        }));
        {
            let mut entries = self.entries.lock().map_err(|_| FAILED)?;
            if entries.contains_key(&identity(request)) {
                drop(entries);
                return Ok(Begin::Observe(Box::new(self.inspect(held, request)?)));
            }
            let bytes = entries
                .values()
                .try_fold(0usize, |n, r| n.checked_add(r.bytes))
                .ok_or(FAILED)?;
            if entries.len() >= LIVE || bytes.checked_add(RESERVATION).is_none_or(|n| n > BYTES) {
                return Err("Original Skills saves are still unresolved. Check those outcomes before starting another save.".into());
            }
            entries.insert(
                identity(request),
                Reserved {
                    entry: Arc::clone(&entry),
                    bytes: RESERVATION,
                },
            );
        }
        let running = RunningOriginal {
            entry: Arc::clone(&entry),
            registry: Arc::clone(self),
            request: request.clone(),
            permit: Some(permit),
        };
        {
            let mut entry = entry.lock().map_err(|_| FAILED)?;
            match core(entry.held.service.prepare_skill_save(
                &entry.held.session,
                request,
                &entry.held.blobs,
            )) {
                Ok(SkillSavePreparation::Historical(_)) => {
                    // No original was created by this invocation. Keep only
                    // historical metadata, never a reconstructed live slot.
                    entry.activity = Activity::None;
                    self.entries
                        .lock()
                        .map_err(|_| FAILED)?
                        .remove(&identity(request));
                    drop(entry);
                    drop(running);
                    return Ok(Begin::Observe(Box::new(self.inspect(held, request)?)));
                }
                Ok(SkillSavePreparation::Original(original)) => entry.original = Some(original),
                Err(error) => {
                    // prepare_skill_save is read-only. A returned error before
                    // installing an original proves no intent or chooser ran.
                    // Panic/unwind is deliberately not handled by this branch.
                    entry.activity = Activity::None;
                    self.entries
                        .lock()
                        .map_err(|_| FAILED)?
                        .remove(&identity(request));
                    return Err(error);
                }
            }
            let bytes = entry.original.as_ref().ok_or(FAILED)?.retained_bytes();
            // The conservative reservation was installed before source capture.
            if bytes > RESERVATION {
                return Err(FAILED.into());
            }
            self.entries
                .lock()
                .map_err(|_| FAILED)?
                .get_mut(&identity(request))
                .ok_or(FAILED)?
                .bytes = bytes;
            // Original actual resources are already in the retained entry. A
            // panic or lost intent ACK below cannot lose or remint the owner.
            core(entry.original.as_mut().ok_or(FAILED)?.retain_intent())?;
            entry.activity = Activity::Chooser;
        }
        // Keep the permit in the actual running callback as well as the native
        // registry's resource custody. It is not a history-derived capability.
        running.permit.as_ref().ok_or(FAILED)?;
        Ok(Begin::Original(running))
    }
}
impl RunningOriginal {
    fn finish(
        &mut self,
        destination: Result<Option<std::path::PathBuf>, String>,
    ) -> Result<View, String> {
        let mut entry = self.entry.lock().map_err(|_| FAILED)?;
        if entry.request != self.request || entry.activity != Activity::Chooser {
            return Err(FAILED.into());
        }
        let receipt = match destination {
            Ok(None) => core(
                entry
                    .original
                    .as_mut()
                    .ok_or(FAILED)?
                    .cancel_before_create(),
            )?,
            Err(_) => {
                entry.activity = Activity::RecoveryRequired;
                return Err(FAILED.into());
            }
            Ok(Some(path)) => {
                // This captures directory custody only; no output is created
                // until the native WriteClaimed commit is known successful.
                entry.target = Some(crate::native_export_save::RetainedExportFile::prepare(
                    &path,
                )?);
                entry.activity = Activity::Writing;
                let Entry {
                    original, target, ..
                } = &mut *entry;
                let target = target.as_mut().ok_or(FAILED)?;
                let name = target.file_name().to_string();
                core(
                    original
                        .as_mut()
                        .ok_or(FAILED)?
                        .write_once(&name, |export| {
                            let verified =
                                target.write(&export.content, &export.content_hash).is_ok();
                            SkillSaveFileResult {
                                verified,
                                written_bytes: target.written_bytes() as u64,
                            }
                        }),
                )?
            }
        };
        entry.activity = if matches!(
            receipt.stage,
            SkillSaveStage::Saved | SkillSaveStage::Cancelled
        ) {
            Activity::None
        } else {
            Activity::RecoveryRequired
        };
        let activity = entry.activity;
        let bytes = entry.original.as_ref().map_or(0, |o| o.retained_bytes());
        drop(entry);
        if let Some(reserved) = self
            .registry
            .entries
            .lock()
            .map_err(|_| FAILED)?
            .get_mut(&identity(&self.request))
        {
            reserved.bytes = bytes;
        }
        if activity == Activity::None {
            self.registry
                .entries
                .lock()
                .map_err(|_| FAILED)?
                .remove(&identity(&self.request));
        }
        Ok(View {
            request: self.request.clone(),
            receipt: Some(receipt),
            activity,
        })
    }
    pub(crate) async fn choose(mut self, app: tauri::AppHandle) -> Result<View, String> {
        let permit = self.permit.take().ok_or(FAILED)?;
        crate::native_export_save::save_with_original(
            app,
            "Save complete skill bundle",
            "skill.codeswitchos.json".into(),
            permit,
            move |destination| self.finish(destination),
        )
        .await
    }
}

#[cfg(test)]
#[path = "skills_hub_save_original_tests.rs"]
mod tests;
