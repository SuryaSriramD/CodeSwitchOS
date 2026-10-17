//! A synchronous native evidence-read scope. This bounds database work and
//! materialized SQL text; it is not execution, settlement, or snapshot authority.
//! The original dispatch guard must outlive this scope. Store owns its only
//! production progress handler; no other module may replace it while installed.
use super::*;
use rusqlite::limits::Limit;
use std::{
    cell::RefCell,
    marker::PhantomData,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::Instant,
};

const ROW_BYTES: usize = 1024 * 1024;
const READ_BYTES: usize = 32 * 1024 * 1024;
const READ_TIME: Duration = Duration::from_secs(5);
const PROGRESS_OPS: i32 = 1000;

struct Budget {
    deadline: Instant,
    bytes: AtomicUsize,
    interrupted: AtomicBool,
}
impl Budget {
    fn expired(&self) -> bool {
        let expired = self.interrupted.load(Ordering::Relaxed) || Instant::now() >= self.deadline;
        if expired {
            self.interrupted.store(true, Ordering::Relaxed);
        }
        expired
    }
    fn charge(&self, bytes: usize) -> bool {
        if self.expired() || bytes > ROW_BYTES {
            self.interrupted.store(true, Ordering::Relaxed);
            return false;
        }
        self.charge_total(bytes)
    }
    fn charge_total(&self, bytes: usize) -> bool {
        if self.expired() {
            return false;
        }
        if self
            .bytes
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |prior| {
                prior.checked_add(bytes).filter(|n| *n <= READ_BYTES)
            })
            .is_err()
        {
            self.interrupted.store(true, Ordering::Relaxed);
            return false;
        }
        true
    }
}
struct ThreadScope {
    store: usize,
    budget: Arc<Budget>,
}
thread_local! {
    static ACTIVE: RefCell<Option<ThreadScope>> = const { RefCell::new(None) };
}

/// Fixed native read limits, tied to the exact Store and original dispatch
/// guard. No Clone/Serde/Send/Sync or configurable limits. Independent reads on
/// this connection can fail conservatively while its temporary limits apply.
/// This owner itself performs no persisted write and grants no new authority.
pub struct EvidenceReadBudget<'store, 'guard> {
    store: &'store Store,
    dispatch: &'guard DispatchGuard<'store>,
    budget: Arc<Budget>,
    source_stamp: (u64, u64),
    prior_length: i32,
    prior_busy_timeout: Duration,
    _thread: PhantomData<Rc<()>>,
}
impl Store {
    pub fn evidence_read_budget<'store, 'guard>(
        &'store self,
        dispatch: &'guard DispatchGuard<'store>,
    ) -> Result<EvidenceReadBudget<'store, 'guard>> {
        self.dispatch_gate.validate(dispatch)?;
        if ACTIVE.with(|active| active.borrow().is_some()) {
            return Err(Error::InvalidInput);
        }
        let budget = Arc::new(Budget {
            deadline: Instant::now() + READ_TIME,
            bytes: AtomicUsize::new(0),
            interrupted: AtomicBool::new(false),
        });
        let connection = lock_with_budget(self, &budget)?;
        let source_stamp = crate::namespace_initialization::stamp(&connection)?;
        let prior_length = connection.limit(Limit::SQLITE_LIMIT_LENGTH)?;
        let prior_busy_ms: u64 =
            connection.pragma_query_value(None, "busy_timeout", |row| row.get(0))?;
        let prior_busy_timeout = Duration::from_millis(prior_busy_ms);
        connection.set_limit(
            Limit::SQLITE_LIMIT_LENGTH,
            prior_length.min(ROW_BYTES as i32),
        )?;
        // SQLite's progress callback does not run while its busy handler is
        // sleeping. Refuse contention promptly instead of starting a second
        // five-second wait near the evidence deadline.
        if let Err(error) = connection.busy_timeout(Duration::from_millis(1)) {
            let _ = connection.set_limit(Limit::SQLITE_LIMIT_LENGTH, prior_length);
            return Err(error.into());
        }
        let callback = Arc::clone(&budget);
        connection.progress_handler(PROGRESS_OPS, Some(move || callback.expired()));
        let result = EvidenceReadBudget {
            store: self,
            dispatch,
            budget: Arc::clone(&budget),
            source_stamp,
            prior_length,
            prior_busy_timeout,
            _thread: PhantomData,
        };
        ACTIVE.with(|active| {
            *active.borrow_mut() = Some(ThreadScope {
                store: self as *const Store as usize,
                budget,
            });
        });
        drop(connection);
        result.check()?;
        Ok(result)
    }
}
impl EvidenceReadBudget<'_, '_> {
    /// Call immediately before returning any result; an interrupted or expired
    /// read must never be reported as a successful partial result.
    pub fn check(&self) -> Result<()> {
        self.store.dispatch_gate.validate(self.dispatch)?;
        check_store(self.store)
    }
    /// Negative consistency check for local reuse during this read scope.
    /// This does not authenticate records, establish a snapshot or grant an
    /// effect. Each source still needs its normal protected/current read.
    pub fn check_unchanged(&self) -> Result<()> {
        let result = (|| {
            self.check()?;
            let connection = self.store.lock()?;
            if crate::namespace_initialization::stamp(&connection)? != self.source_stamp {
                return Err(Error::IntegrityFailed);
            }
            self.check()
        })();
        if result.is_err() {
            self.budget.interrupted.store(true, Ordering::Relaxed);
        }
        result
    }
}
impl Drop for EvidenceReadBudget<'_, '_> {
    fn drop(&mut self) {
        // Bypass Store::lock's active budget: expiry/poison must not prevent
        // restoration. No SQL is issued. Recover only this mutex's connection;
        // a poisoned Store remains poisoned for subsequent ordinary callers.
        let connection = self
            .store
            .connection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection.progress_handler(0, None::<fn() -> bool>);
        let _ = connection.set_limit(Limit::SQLITE_LIMIT_LENGTH, self.prior_length);
        let _ = connection.busy_timeout(self.prior_busy_timeout);
        ACTIVE.with(|active| {
            let mut active = active.borrow_mut();
            if active
                .as_ref()
                .is_some_and(|scope| Arc::ptr_eq(&scope.budget, &self.budget))
            {
                *active = None;
            }
        });
    }
}

/// Store::lock checks both before and after waiting. A scope cannot silently
/// charge a different Store on the same thread or perform reads after expiry.
pub(super) fn check_store(store: &Store) -> Result<()> {
    ACTIVE.with(|active| match active.borrow().as_ref() {
        Some(scope) if scope.store != store as *const Store as usize || scope.budget.expired() => {
            Err(Error::InvalidInput)
        }
        _ => Ok(()),
    })
}
fn lock_with_budget<'store>(
    store: &'store Store,
    budget: &Budget,
) -> Result<MutexGuard<'store, Connection>> {
    loop {
        if budget.expired() {
            return Err(Error::InvalidInput);
        }
        match store.connection.try_lock() {
            Ok(connection) => {
                if budget.expired() {
                    return Err(Error::InvalidInput);
                }
                return Ok(connection);
            }
            Err(std::sync::TryLockError::Poisoned(_)) => return Err(Error::LockPoisoned),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}
pub(super) fn lock(store: &Store) -> Result<MutexGuard<'_, Connection>> {
    check_store(store)?;
    let budget = ACTIVE.with(|active| active.borrow().as_ref().map(|v| Arc::clone(&v.budget)));
    match budget {
        Some(budget) => lock_with_budget(store, &budget),
        None => store.connection.lock().map_err(|_| Error::LockPoisoned),
    }
}
pub(super) fn charge(bytes: usize) -> rusqlite::Result<()> {
    if ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .is_none_or(|scope| scope.budget.charge(bytes))
    }) {
        Ok(())
    } else {
        Err(rusqlite::Error::InvalidQuery)
    }
}
/// Archive body reads share the exact SQL scope's aggregate counter. Charge
/// the authenticated reference's full ciphertext length before opening or
/// allocating. BlobStore itself verifies that exact length before its read.
/// Unlike one SQL row, an archive body can exceed 1 MiB; the 32 MiB aggregate
/// and deadline still apply. Outside a native scope this is a no-op.
pub(super) fn archive_body(reference: &BlobRef) -> Result<()> {
    ACTIVE.with(|active| {
        let active = active.borrow();
        let Some(scope) = active.as_ref() else {
            return Ok(());
        };
        let size = usize::try_from(reference.size)
            .ok()
            .and_then(|n| n.checked_add(36))
            .ok_or(Error::InvalidInput)?;
        if scope.budget.charge_total(size) {
            Ok(())
        } else {
            Err(Error::InvalidInput)
        }
    })
}

/// Borrow, check, then allocate. Outside an exact scope preserve the previous
/// rusqlite conversion behavior without installing limits or charging reads.
pub(super) fn text(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<String> {
    if !ACTIVE.with(|active| active.borrow().is_some()) {
        return row.get(column);
    }
    let value = row
        .get_ref(column)?
        .as_str()
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    charge(value.len())?;
    Ok(value.to_owned())
}

#[cfg(test)]
#[path = "evidence_read_budget_tests.rs"]
mod tests;
