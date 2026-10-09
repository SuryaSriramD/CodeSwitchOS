//! Process-local negative controls retained by actual evaluation producers.
//! No historical grant, displayed receipt, or renderer selector reconstructs a
//! signal. Entries are bounded, never evicted/replaced, and cannot clear Stop.
use super::*;
use codeswitch_orchestrator::learning_evaluation::{
    EvaluationArm, EvaluationRunGrant, LearningEvaluationView,
};

const MAX_ORIGINAL_EVALUATIONS: usize = 64;
type Key = (Uuid, Uuid, String);
#[derive(Default)]
pub(super) struct EvaluationControls {
    originals: Mutex<BTreeMap<Key, Original>>,
    closing: AtomicBool,
}
#[derive(Default)]
struct Original {
    cancelled: bool,
    arms: BTreeMap<u8, Arm>,
    checks: Option<Arc<AtomicBool>>,
}
struct Arm {
    conversation: Uuid,
    turn: Uuid,
    request: Uuid,
    stop: Arc<AtomicBool>,
}
fn key(project: Uuid, evaluation: Uuid, digest: &str) -> Result<Key> {
    if project.is_nil()
        || evaluation.is_nil()
        || digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("The original evaluation Stop selector is invalid.".into());
    }
    Ok((project, evaluation, digest.to_owned()))
}
fn slot(originals: &mut BTreeMap<Key, Original>, key: Key) -> Result<&mut Original> {
    if !originals.contains_key(&key) && originals.len() >= MAX_ORIGINAL_EVALUATIONS {
        return Err(
            "Original evaluation controls are full. Retained runs require recovery.".into(),
        );
    }
    Ok(originals.entry(key).or_default())
}
impl EvaluationControls {
    /// Called only by send_admitted after actual native grant validation and
    /// before its original claim/reservation. This retains its exact live flag.
    pub(super) fn retain_arm(
        &self,
        grant: &EvaluationRunGrant,
        conversation: Uuid,
        stop: &Arc<AtomicBool>,
    ) -> Result<()> {
        if conversation.is_nil() || grant.run_id().is_nil() || grant.command_id().is_nil() {
            return Err("The original evaluation run identity is invalid.".into());
        }
        let key = key(
            grant.project_id(),
            grant.evaluation_id(),
            grant.review_digest(),
        )?;
        let arm = match grant.arm() {
            EvaluationArm::Baseline => 0,
            EvaluationArm::Candidate => 1,
        };
        let mut originals = self
            .originals
            .lock()
            .map_err(|_| "Original evaluation controls are unavailable")?;
        let original = slot(&mut originals, key)?;
        if original.cancelled || self.closing.load(Ordering::Acquire) {
            stop.store(true, Ordering::Release);
            return Err("The original evaluation has been stopped.".into());
        }
        if let Some(prior) = original.arms.get(&arm) {
            if prior.conversation == conversation
                && prior.turn == grant.run_id()
                && prior.request == grant.command_id()
                && Arc::ptr_eq(&prior.stop, stop)
            {
                return Ok(());
            }
            return Err(
                "The original evaluation control cannot be replaced or reconstructed.".into(),
            );
        }
        if original
            .arms
            .values()
            .any(|prior| prior.turn == grant.run_id() || prior.request == grant.command_id())
        {
            return Err("The two evaluation arms cannot share an original run or request.".into());
        }
        original.arms.insert(
            arm,
            Arm {
                conversation,
                turn: grant.run_id(),
                request: grant.command_id(),
                stop: Arc::clone(stop),
            },
        );
        Ok(())
    }
    /// The caller is the actual reviewed-check producer, before any check owner
    /// or process is created. A saved view alone is never a cancellation signal.
    fn retain_checks(&self, view: &LearningEvaluationView, stop: &Arc<AtomicBool>) -> Result<()> {
        let key = key(view.project_id, view.id, &view.review_digest)?;
        let mut originals = self
            .originals
            .lock()
            .map_err(|_| "Original evaluation controls are unavailable")?;
        let original = slot(&mut originals, key)?;
        if original.cancelled || self.closing.load(Ordering::Acquire) {
            stop.store(true, Ordering::Release);
            return Err("The original evaluation has been stopped.".into());
        }
        if let Some(prior) = &original.checks {
            if Arc::ptr_eq(prior, stop) {
                return Ok(());
            }
            return Err("The original evaluation check control cannot be replaced.".into());
        }
        original.checks = Some(Arc::clone(stop));
        Ok(())
    }
    fn request(&self, project: Uuid, evaluation: Uuid, digest: &str) -> Result<bool> {
        let key = key(project, evaluation, digest)?;
        let signals = {
            let mut originals = self
                .originals
                .lock()
                .map_err(|_| "Original evaluation controls are unavailable")?;
            let Some(original) = originals.get_mut(&key) else {
                return Ok(false);
            };
            // Record the negative decision while locked: registration of the
            // other arm/checks can never race past an acknowledged original Stop.
            original.cancelled = true;
            original
                .arms
                .values()
                .map(|v| Arc::clone(&v.stop))
                .chain(original.checks.iter().cloned())
                .collect::<Vec<_>>()
        };
        for stop in signals {
            stop.store(true, Ordering::Release);
        }
        Ok(true)
    }
    pub(super) fn shutdown(&self) {
        self.closing.store(true, Ordering::Release);
        if let Ok(mut originals) = self.originals.lock() {
            for original in originals.values_mut() {
                original.cancelled = true;
                for arm in original.arms.values() {
                    arm.stop.store(true, Ordering::Release);
                }
                if let Some(stop) = &original.checks {
                    stop.store(true, Ordering::Release);
                }
            }
        }
    }
}
impl DirectChatBroker {
    /// Used at the outer IPC boundary before invoking its startup closure. The
    /// response acknowledges only a requested signal, never completion/release.
    pub(crate) fn evaluation_stop_before_startup<T>(
        &self,
        project: Uuid,
        evaluation: Uuid,
        digest: &str,
        startup: impl FnOnce() -> Result<T>,
    ) -> Result<Option<T>> {
        if self
            .lifecycle
            .evaluation_controls
            .request(project, evaluation, digest)?
        {
            return Ok(None);
        }
        startup().map(Some)
    }
    pub(crate) fn retain_evaluation_check_control(
        &self,
        view: &LearningEvaluationView,
        stop: &Arc<AtomicBool>,
    ) -> Result<()> {
        self.lifecycle.evaluation_controls.retain_checks(view, stop)
    }
}
#[cfg(test)]
#[path = "direct_chat_evaluation_controls_tests.rs"]
mod tests;
