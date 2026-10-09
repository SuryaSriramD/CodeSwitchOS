//! Actual IDE thread handles. A completed RPC thread can shed its stack after
//! join because every process/effect owner remains in the enclosing service.
//! Joining these threads is never descendant settlement or writer release.
use super::owner::Owner;
use super::*;
use std::{
    future::Future,
    pin::Pin,
    sync::Weak,
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};

const MAX_TASKS: usize = 40;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Start,
    Evidence,
    Stdout,
    Stderr,
    Cleanup,
    Call,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct View {
    pub serial: u64,
    pub kind: Kind,
    pub attached: bool,
    pub released: bool,
    pub returned: bool,
    pub joining: bool,
    pub joined: Option<bool>,
}
struct Task {
    view: View,
    handle: Option<JoinHandle<()>>,
}
#[derive(Default)]
struct State {
    serial: u64,
    tasks: BTreeMap<u64, Task>,
}
#[derive(Default)]
pub(super) struct Tasks(Mutex<State>);
struct Response<T> {
    value: Option<Result<T, String>>,
    waker: Option<Waker>,
}
pub(super) struct Reply<T>(Arc<Mutex<Response<T>>>);
impl<T> Future for Reply<T> {
    type Output = Result<T, String>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Ok(mut state) = self.0.lock() else {
            return Poll::Ready(Err("Original IDE task response is unavailable".into()));
        };
        if let Some(value) = state.value.take() {
            return Poll::Ready(value);
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}
impl<T> Drop for Reply<T> {
    fn drop(&mut self) {
        let waker = match self.0.lock() {
            Ok(mut value) => value.waker.take(),
            Err(value) => value.into_inner().waker.take(),
        };
        drop(waker);
    }
}
impl Tasks {
    pub(super) fn spawn<T: Send + 'static>(
        &self,
        owner: &Arc<Owner>,
        kind: Kind,
        positive: bool,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<Reply<T>, String> {
        self.spawn_with_handoff(owner, kind, positive, work, || {})
    }
    pub(super) fn spawn_with_handoff<T: Send + 'static>(
        &self,
        owner: &Arc<Owner>,
        kind: Kind,
        positive: bool,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
        before_release: impl FnOnce(),
    ) -> Result<Reply<T>, String> {
        self.join_finished(owner)?;
        owner.before_effect(positive)?;
        let serial = {
            let mut state = self.0.lock().map_err(err)?;
            if state.tasks.len() >= MAX_TASKS
                || (kind != Kind::Call && state.tasks.values().any(|t| t.view.kind == kind))
            {
                return Err("Original IDE tasks are still retained; inspect their outcome".into());
            }
            state.serial = state
                .serial
                .checked_add(1)
                .ok_or("IDE task counter exhausted")?;
            let serial = state.serial;
            state.tasks.insert(
                serial,
                Task {
                    view: View {
                        serial,
                        kind,
                        attached: false,
                        released: false,
                        returned: false,
                        joining: false,
                        joined: None,
                    },
                    handle: None,
                },
            );
            serial
        };
        let response = Arc::new(Mutex::new(Response {
            value: None,
            waker: None,
        }));
        let result = Arc::clone(&response);
        let original: Weak<Owner> = Arc::downgrade(owner);
        let (release, wait) = mpsc::sync_channel(1);
        let handle = std::thread::Builder::new()
            .name("codeswitch-ide-original".into())
            .spawn(move || {
                let value = match wait.recv() {
                    Ok(()) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                        .unwrap_or_else(|_| {
                            Err("Original IDE task panicked; recovery is required".into())
                        }),
                    Err(_) => Err("Original IDE task handoff was lost".into()),
                };
                if let Some(owner) = original.upgrade() {
                    let _ = owner.before_effect(false);
                    if let Ok(mut state) = owner.tasks.0.lock() {
                        if let Some(task) = state.tasks.get_mut(&serial) {
                            task.view.returned = true;
                        }
                    }
                }
                let wake = match result.lock() {
                    Ok(mut state) => {
                        state.value = Some(value);
                        state.waker.take()
                    }
                    Err(_) => None,
                };
                if let Some(wake) = wake {
                    wake.wake();
                }
            })
            .map_err(err)?;
        let mut state = match self.0.lock() {
            Ok(state) => state,
            Err(poisoned) => {
                if let Some(task) = poisoned.into_inner().tasks.get_mut(&serial) {
                    task.handle = Some(handle);
                    task.view.attached = true;
                }
                return Err("Original IDE task state is poisoned".into());
            }
        };
        // This exact slot was reserved before spawning. Even a refused start
        // retains the actual handle; dropping release wakes only an error path.
        let task = state
            .tasks
            .get_mut(&serial)
            .ok_or("Original IDE task slot was lost")?;
        task.handle = Some(handle);
        task.view.attached = true;
        before_release();
        owner.fence(positive, || {
            task.view.released = true;
            release.send(()).map_err(err)
        })?;
        Ok(Reply(response))
    }
    pub(super) fn join_finished(&self, owner: &Owner) -> Result<(), String> {
        loop {
            let next = {
                let mut state = self.0.try_lock().map_err(err)?;
                let Some(task) = state
                    .tasks
                    .values_mut()
                    .find(|t| t.handle.as_ref().is_some_and(JoinHandle::is_finished))
                else {
                    break;
                };
                owner.before_effect(false)?;
                task.view.joining = true;
                (
                    task.view.serial,
                    task.handle
                        .take()
                        .ok_or("Original IDE handle disappeared")?,
                )
            };
            // No task, service or activity mutex is held across actual join.
            let joined = next.1.join().is_ok();
            let mut state = self.0.lock().map_err(err)?;
            owner.before_effect(false)?;
            let task = state
                .tasks
                .get_mut(&next.0)
                .ok_or("Original IDE task disappeared")?;
            if !task.view.joining || task.handle.is_some() || task.view.joined.is_some() {
                return Err("Original IDE task join changed".into());
            }
            task.view.joining = false;
            task.view.joined = Some(joined);
            // Call stacks carry no child/writer capability after return. Their
            // response belongs to the original Reply; lost replies drop it.
            // Keep uncertain/missing handoffs and all four process worker slots.
            if task.view.kind == Kind::Call && task.view.returned && joined {
                state.tasks.remove(&next.0);
            }
        }
        Ok(())
    }
    pub(super) fn view(&self) -> Result<Vec<View>, String> {
        let state = self.0.try_lock().map_err(err)?;
        if state.tasks.values().any(|t| {
            t.view.joining || (t.view.attached && t.handle.is_none() && t.view.joined.is_none())
        }) {
            return Err("Original IDE thread ownership is unavailable".into());
        }
        Ok(state.tasks.values().map(|t| t.view.clone()).collect())
    }
}
