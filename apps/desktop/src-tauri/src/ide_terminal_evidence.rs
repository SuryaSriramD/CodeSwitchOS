//! Bounded native-only process metadata delivery. Pending observations retry with
//! their exact identity when a subsequent native observation arrives, never by
//! re-running the process. The final pending state stays explicit in the view.
use super::*;
use codeswitch_orchestrator::native_process_evidence::{
    AppendNativeProcessObservation, NativeProcessData, NativeProcessReceipt, PrepareNativeProcess,
    MAX_OBSERVATIONS,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalEvidenceView {
    pub request_id: Uuid,
    pub process_run_id: Uuid,
    pub receipt: NativeProcessReceipt,
    pub persistence: &'static str,
    pub pending_observations: usize,
    pub detail: Option<String>,
    pub execution_available: bool,
}
pub(super) struct TerminalEvidence {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    request_id: Uuid,
    receipt: NativeProcessReceipt,
    pending: VecDeque<AppendNativeProcessObservation>,
    detail: Option<String>,
}
impl TerminalEvidence {
    pub(super) fn prepare(backend: &Backend, input: &PrepareNativeProcess) -> Result<Self, String> {
        let batch = backend
            .service
            .prepare_native_process(&backend.session, input)
            .map_err(err)?;
        if batch.receipt.duplicate {
            return Err(format!("Terminal request was already retained as process {}. Inspect its history; this request will not launch again.",batch.receipt.process_run_id));
        }
        Ok(Self {
            service: Arc::clone(&backend.service),
            session: Arc::clone(&backend.session),
            request_id: input.request_id,
            receipt: batch.receipt,
            pending: VecDeque::new(),
            detail: None,
        })
    }
    pub(super) fn run_id(&self) -> Uuid {
        self.receipt.process_run_id
    }
    pub(super) fn record(&mut self, data: NativeProcessData) -> Result<(), String> {
        if self.pending.len() + self.receipt.revision as usize > MAX_OBSERVATIONS {
            let detail =
                "Process metadata bound reached; inspect retained evidence without replay."
                    .to_string();
            self.detail = Some(detail.clone());
            return Err(detail);
        }
        let observed_at_ms = match terminal_timestamp_ms() {
            Ok(value) => value,
            Err(error) => {
                let detail = format!("Process observation time is unavailable: {error}");
                self.detail = Some(detail.clone());
                return Err(detail);
            }
        };
        self.pending.push_back(AppendNativeProcessObservation {
            event_id: Uuid::new_v4(),
            project_id: self.receipt.project_id,
            process_run_id: self.receipt.process_run_id,
            expected_revision: self.receipt.revision + self.pending.len() as u64,
            observed_at_ms,
            data,
        });
        while let Some(input) = self.pending.front() {
            let result = if matches!(input.data, NativeProcessData::LeaderExited { .. }) {
                self.service
                    .append_native_waitid_observation(&self.session, input)
            } else {
                self.service
                    .append_native_launcher_observation(&self.session, input)
            };
            match result {
                Ok(receipt) => {
                    self.receipt = receipt;
                    self.pending.pop_front();
                }
                Err(error) => {
                    let detail = format!(
                        "Process observation persistence is pending: {}",
                        codeswitch_storage::redact_text(&error.to_string())
                    );
                    self.detail = Some(detail.clone());
                    return Err(detail);
                }
            }
        }
        self.detail = None;
        Ok(())
    }
    pub(super) fn view(&self) -> TerminalEvidenceView {
        TerminalEvidenceView {
            request_id: self.request_id,
            process_run_id: self.receipt.process_run_id,
            receipt: self.receipt.clone(),
            persistence: if self.pending.is_empty() && self.detail.is_none() {
                "retained"
            } else {
                "pending"
            },
            pending_observations: self.pending.len(),
            detail: self.detail.clone(),
            execution_available: false,
        }
    }
    pub(super) fn pending(&self) -> bool {
        !self.pending.is_empty() || self.detail.is_some()
    }
}
