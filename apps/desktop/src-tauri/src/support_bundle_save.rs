//! One fixed native support save, retained independently of the IPC reply.
use super::{Result, SaveWork, UNAVAILABLE};
use crate::native_export_save;
#[cfg(unix)]
use crate::native_export_save::RetainedExportFile;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};
type Outcome = Result<Option<String>>;
struct OriginalJoin {
    handle: Mutex<Option<JoinHandle<Outcome>>>,
    native_joined: AtomicBool,
    outcome: Mutex<Option<Outcome>>,
}
impl OriginalJoin {
    fn join(&self) {
        let original = match self.handle.lock() {
            Ok(mut held) => held.take(),
            Err(_) => return,
        };
        let Some(original) = original else {
            return;
        };
        let joined = original.join();
        self.native_joined.store(true, Ordering::Release);
        let (outcome, panic) = match joined {
            Ok(value) => (value, None),
            Err(payload) => (Err(UNAVAILABLE.into()), Some(payload)),
        };
        if let Ok(mut held) = self.outcome.lock() {
            *held = Some(outcome);
        }
        drop(panic);
    }
}
#[derive(Default)]
struct Slot {
    attempted: bool,
    original: Option<Arc<OriginalJoin>>,
    observer: Option<tauri::async_runtime::JoinHandle<()>>,
    observer_complete: bool,
    observer_failed: bool,
    outcome: Option<Outcome>,
}
/// The broker installs this exact allocation before spawn or chooser dispatch.
/// Neither status nor the renderer can supply a destination or replacement bytes.
pub(super) struct SaveTask {
    pub(super) work: SaveWork,
    slot: Mutex<Slot>,
    #[cfg(unix)]
    output: Mutex<Option<RetainedExportFile>>,
    #[cfg(all(test, unix))]
    cleanup: Mutex<Option<tests::Cleanup>>,
}
enum Choice {
    Native(tauri::AppHandle),
    #[cfg(all(test, unix))]
    Local(Option<std::path::PathBuf>),
}
impl SaveTask {
    pub(super) fn new(work: SaveWork) -> Arc<Self> {
        Arc::new(Self {
            work,
            slot: Mutex::new(Slot::default()),
            #[cfg(unix)]
            output: Mutex::new(None),
            #[cfg(all(test, unix))]
            cleanup: Mutex::new(None),
        })
    }
    pub(super) fn start(self: &Arc<Self>, app: tauri::AppHandle) -> Result<()> {
        self.spawn(Choice::Native(app))
    }
    fn spawn(self: &Arc<Self>, choice: Choice) -> Result<()> {
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if slot.attempted {
            return Err(UNAVAILABLE.into());
        }
        slot.attempted = true;
        let (release, wait) = mpsc::sync_channel(1);
        let task = Arc::clone(self);
        let worker = std::thread::Builder::new()
            .name(format!("support-save-{}", self.work.report_id))
            .spawn(move || {
                wait.recv().map_err(|_| UNAVAILABLE)?;
                #[cfg(all(test, unix))]
                if let Some(cleanup) = task.cleanup.lock().map_err(|_| UNAVAILABLE)?.take() {
                    tests::install(cleanup);
                }
                task.perform(choice)
            })
            .map_err(|_| UNAVAILABLE)?;
        let original = Arc::new(OriginalJoin {
            handle: Mutex::new(Some(worker)),
            native_joined: AtomicBool::new(false),
            outcome: Mutex::new(None),
        });
        slot.original = Some(Arc::clone(&original));
        slot.observer = Some(tauri::async_runtime::spawn_blocking(move || {
            original.join()
        }));
        // Failure drops this original latch. It cannot authorize another worker.
        release.try_send(()).map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    fn perform(&self, choice: Choice) -> Outcome {
        let destination = match choice {
            Choice::Native(app) => {
                native_export_save::choose_support_destination(app, self.work.report_id)?
            }
            #[cfg(all(test, unix))]
            Choice::Local(path) => path,
        };
        let Some(path) = destination else {
            return Ok(None);
        };
        #[cfg(unix)]
        {
            let file = RetainedExportFile::prepare(&path)?;
            let mut output = self.output.lock().map_err(|_| UNAVAILABLE)?;
            if output.is_some() {
                return Err(UNAVAILABLE.into());
            }
            *output = Some(file);
            let file = output.as_mut().ok_or(UNAVAILABLE)?;
            file.write(&self.work.content, &self.work.hash)?;
            Ok(Some(file.file_name().to_owned()))
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            Err("Native support saving is unavailable.".into())
        }
    }
    /// Pending or joined original outcome only. Never performs a blocking join.
    pub(super) fn inspect(&self) -> Result<Option<Outcome>> {
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        if let Some(observer) = slot.observer.as_mut() {
            if let Poll::Ready(result) =
                Pin::new(observer).poll(&mut Context::from_waker(Waker::noop()))
            {
                slot.observer = None;
                slot.observer_complete = true;
                slot.observer_failed = result.is_err();
            }
        }
        if slot.outcome.is_some() {
            return Ok(slot.outcome.clone());
        }
        if !slot.observer_complete {
            return Ok(None);
        }
        let original = Arc::clone(slot.original.as_ref().ok_or(UNAVAILABLE)?);
        if !original.native_joined.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        let outcome = original
            .outcome
            .try_lock()
            .map_err(|_| UNAVAILABLE)?
            .take()
            .ok_or(UNAVAILABLE)?;
        slot.outcome = Some(if slot.observer_failed {
            Err(UNAVAILABLE.into())
        } else {
            outcome
        });
        Ok(slot.outcome.clone())
    }
    #[cfg(all(test, unix))]
    pub(super) fn start_local(
        self: &Arc<Self>,
        destination: Option<std::path::PathBuf>,
    ) -> Result<()> {
        self.spawn(Choice::Local(destination))
    }
}
#[cfg(all(test, unix))]
#[path = "support_bundle_save_tests.rs"]
mod tests;
