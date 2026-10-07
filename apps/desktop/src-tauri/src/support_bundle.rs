//! Explicit local operational support export. Only typed, allowlisted facts
//! enter the payload; logs, errors, paths, account data and content never do.
use crate::{native_export_save, DesktopState};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::State;
use uuid::Uuid;

const MAX_REPORT_BYTES: usize = 32 * 1024;
const MAX_REPORTS: usize = 16;
const PREVIEW_LIFETIME: Duration = Duration::from_secs(10 * 60);
const UNAVAILABLE: &str = "This support preview is unavailable. If a save was interrupted, inspect its chosen destination before creating another preview.";
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SavePhase {
    Preview,
    ChoosingDestination,
    Saved,
    Cancelled,
    Uncertain,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SupportPreview {
    pub report_id: Uuid,
    pub sha256: String,
    pub byte_length: usize,
    pub content: String,
    pub phase: SavePhase,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveStatus {
    pub report_id: Uuid,
    pub phase: SavePhase,
    pub file_name: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SaveRequest {
    pub report_id: Uuid,
    pub sha256: String,
}

struct Report {
    preview: SupportPreview,
    created: Instant,
    status: SaveStatus,
}
#[derive(Default)]
pub(crate) struct SupportBroker {
    reports: Mutex<VecDeque<Report>>,
}

// A renderer can select an existing preview, but cannot construct save bytes.
struct SaveWork {
    report_id: Uuid,
    content: String,
    hash: String,
}
impl SupportBroker {
    fn preview(&self, facts: OperationalFacts) -> Result<SupportPreview> {
        let report_id = Uuid::new_v4();
        let content = render(report_id, facts)?;
        let preview = SupportPreview {
            report_id,
            sha256: format!("{:x}", Sha256::digest(content.as_bytes())),
            byte_length: content.len(),
            content,
            phase: SavePhase::Preview,
        };
        let mut reports = self.reports.lock().map_err(|_| UNAVAILABLE)?;
        if reports.len() == MAX_REPORTS {
            // Never forget an in-flight chooser/write. Forgotten handles fail
            // closed and cannot recreate a chooser, including after restart.
            let index = reports
                .iter()
                .position(|r| r.status.phase != SavePhase::ChoosingDestination)
                .ok_or("Support export is busy. Inspect the current save before trying again.")?;
            reports.remove(index);
        }
        reports.push_back(Report {
            preview: preview.clone(),
            created: Instant::now(),
            status: SaveStatus {
                report_id,
                phase: SavePhase::Preview,
                file_name: None,
                detail: None,
            },
        });
        Ok(preview)
    }
    fn claim(&self, request: &SaveRequest) -> Result<SaveWork> {
        let mut reports = self.reports.lock().map_err(|_| UNAVAILABLE)?;
        if reports
            .iter()
            .any(|r| r.status.phase == SavePhase::ChoosingDestination)
        {
            return Err(
                "A support save is already in progress. Inspect that original report.".into(),
            );
        }
        let report = reports
            .iter_mut()
            .find(|r| r.preview.report_id == request.report_id)
            .ok_or(UNAVAILABLE)?;
        if report.status.phase != SavePhase::Preview
            || report.created.elapsed() > PREVIEW_LIFETIME
            || request.sha256 != report.preview.sha256
        {
            return Err("This preview cannot start a save. Inspect its original status or create and review a new preview.".into());
        }
        report.status.phase = SavePhase::ChoosingDestination;
        Ok(SaveWork {
            report_id: request.report_id,
            content: report.preview.content.clone(),
            hash: report.preview.sha256.clone(),
        })
    }
    fn finish(&self, report_id: Uuid, outcome: Result<Option<String>>) -> Result<SaveStatus> {
        let mut reports = self.reports.lock().map_err(|_| UNAVAILABLE)?;
        let report = reports
            .iter_mut()
            .find(|r| r.preview.report_id == report_id)
            .ok_or(UNAVAILABLE)?;
        if report.status.phase != SavePhase::ChoosingDestination {
            return Err(UNAVAILABLE.into());
        }
        match outcome {
            Ok(Some(name)) => {
                report.status.phase = SavePhase::Saved;
                report.status.file_name = Some(name);
            }
            Ok(None) => {
                report.status.phase = SavePhase::Cancelled;
            }
            Err(_) => {
                report.status.phase = SavePhase::Uncertain;
                // Native errors can contain user-chosen file names. Never put
                // their free text in the support report or operational record.
                report.status.detail = Some("The save could not be confirmed. Inspect the chosen destination for a complete or partial file. This request will not save again.".into());
            }
        }
        Ok(report.status.clone())
    }
    fn inspect(&self, report_id: Uuid) -> Result<SaveStatus> {
        self.reports
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .iter()
            .find(|r| r.preview.report_id == report_id)
            .map(|r| r.status.clone())
            .ok_or_else(|| UNAVAILABLE.into())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OperationalFacts {
    app_version: &'static str,
    operating_system: &'static str,
    architecture: &'static str,
    kernel_release: Option<String>,
    binary_supported_schema: i64,
    adapter_expected_versions: AdapterPins,
    startup_phase: Option<crate::startup::StartupPhase>,
    startup_attempt: Option<u64>,
    startup_attempt_id: Option<Uuid>,
    startup_stage: Option<crate::startup::StartupStage>,
    startup_error_present: Option<bool>,
    maintenance_busy: Option<bool>,
    recovery_phase: Option<crate::recovery::RecoveryJobPhase>,
    recovery_error_present: Option<bool>,
    recovery_counters: Option<RecoveryCounters>,
}
#[derive(Serialize)]
struct AdapterPins {
    codex: &'static str,
    claude: &'static str,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecoveryCounters {
    phase: codeswitch_orchestrator::startup_recovery::RecoveryPhase,
    inspected_records: u64,
    interrupted_approvals: u64,
    reconciled_deliveries: u64,
    reconciled_worker_histories: u64,
    unresolved_records: u64,
    issue_codes: Vec<codeswitch_orchestrator::startup_recovery::RecoveryIssueCode>,
    issue_codes_truncated: bool,
}
impl RecoveryCounters {
    fn from_view(view: &codeswitch_orchestrator::startup_recovery::StartupRecoveryView) -> Self {
        Self {
            phase: view.phase,
            inspected_records: view.inspected_records,
            interrupted_approvals: view.interrupted_approvals,
            reconciled_deliveries: view.reconciled_deliveries,
            reconciled_worker_histories: view.reconciled_worker_histories,
            unresolved_records: view.unresolved_records,
            issue_codes: view
                .issues
                .iter()
                .take(32)
                .map(|issue| issue.code)
                .collect(),
            issue_codes_truncated: view.issues_truncated || view.issues.len() > 32,
        }
    }
}
impl OperationalFacts {
    fn collect(state: &DesktopState) -> Self {
        // No runtime/store lock, Keychain access, provider probe or path read.
        // This remains usable while the application is cold or startup fails.
        let startup = state.startup.status().ok();
        let recovery = state.recovery.status().ok();
        Self {
            app_version: env!("CARGO_PKG_VERSION"),
            operating_system: std::env::consts::OS,
            architecture: std::env::consts::ARCH,
            kernel_release: kernel_release(),
            binary_supported_schema: codeswitch_storage::supported_schema_version(),
            adapter_expected_versions: {
                let [codex, claude] = crate::direct_chat::support_adapter_versions();
                AdapterPins { codex, claude }
            },
            startup_phase: startup.as_ref().map(|s| s.phase),
            startup_attempt: startup.as_ref().map(|s| s.attempt),
            startup_attempt_id: startup
                .as_ref()
                .and_then(|s| s.progress.as_ref().map(|p| p.attempt_id)),
            startup_stage: startup
                .as_ref()
                .and_then(|s| s.progress.as_ref().map(|p| p.stage)),
            startup_error_present: startup.as_ref().map(|s| s.error.is_some()),
            maintenance_busy: startup.as_ref().map(|s| s.maintenance_busy),
            recovery_phase: recovery.as_ref().map(|r| r.phase),
            recovery_error_present: recovery.as_ref().map(|r| r.error.is_some()),
            recovery_counters: recovery
                .as_ref()
                .and_then(|r| r.recovery.as_ref().map(RecoveryCounters::from_view)),
        }
    }
}

fn render(report_id: Uuid, facts: OperationalFacts) -> Result<String> {
    let captured = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "System clock is unavailable.")?
        .as_millis();
    let report = serde_json::json!({
        "format": "codeswitch.support", "version": 1, "reportId": report_id,
        "capturedAtUnixMs": captured, "facts": facts,
        "inclusions": [
            {"source":"application", "scope":"Compiled application version and binary-supported schema; no opened-store version is inferred."},
            {"source":"platform", "scope":"Operating system, architecture and screened kernel release; no host or user name."},
            {"source":"adapters", "scope":"Declared expected Codex and Claude versions; these are not observed installed runtimes or qualification results."},
            {"source":"startup", "scope":"Current typed phase, stage, attempt correlation IDs, maintenance-busy and error-present flags; unavailable facts are null."},
            {"source":"recovery", "scope":"Current typed phase, error-present flag, existing aggregate recovery counters and at most 32 typed issue codes; operation identities and text are excluded. No scan is started."}
        ],
        "omissions": [
            {"source":"credentials", "reason":"Always excluded: tokens, Keychain entries, callback codes, authentication data and environment variables."},
            {"source":"privateContent", "reason":"Excluded: prompts, replies, code, files, command output, memory, checkpoints, terminal history and clipboard."},
            {"source":"identities", "reason":"Excluded: account, user, host, project, repository and working-copy identities and paths."},
            {"source":"logsAndErrors", "reason":"Raw logs, error text and user-supplied metadata are never collected."},
            {"source":"installedRuntimes", "reason":"No provider process, login, network request or runtime probe is started for support export."},
            {"source":"store", "reason":"No database is opened or scanned. Actual schema, operation histories and performance metrics are not collected."}
        ],
        "limits": {"maximumBytes":MAX_REPORT_BYTES, "privateContentOptIn":false},
        "delivery": {"localOnly":true, "automaticUpload":false}
    });
    let content =
        serde_json::to_string_pretty(&report).map_err(|_| "Support serialization failed.")? + "\n";
    if content.len() > MAX_REPORT_BYTES {
        return Err("The support report exceeds its size limit. Nothing was saved.".into());
    }
    Ok(content)
}
fn screened_release(value: &[u8]) -> Option<String> {
    let value = value.split(|b| *b == 0).next()?;
    if value.is_empty()
        || value.len() > 32
        || !value.iter().all(|b| b.is_ascii_digit() || *b == b'.')
    {
        return None;
    }
    String::from_utf8(value.to_vec()).ok()
}
#[cfg(unix)]
fn kernel_release() -> Option<String> {
    let mut data = std::mem::MaybeUninit::<libc::utsname>::uninit();
    // SAFETY: uname initializes this correctly sized output buffer on success.
    if unsafe { libc::uname(data.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: success above initialized all fields. Only release is copied;
    // nodename and other potentially identifying fields are never serialized.
    let data = unsafe { data.assume_init() };
    screened_release(&data.release.iter().map(|b| *b as u8).collect::<Vec<_>>())
}
#[cfg(not(unix))]
fn kernel_release() -> Option<String> {
    None
}

#[tauri::command]
pub(crate) fn preview_support_bundle(
    state: State<'_, DesktopState>,
    broker: State<'_, SupportBroker>,
) -> Result<SupportPreview> {
    broker.preview(OperationalFacts::collect(&state))
}
#[tauri::command]
pub(crate) fn inspect_support_bundle(
    broker: State<'_, SupportBroker>,
    report_id: Uuid,
) -> Result<SaveStatus> {
    broker.inspect(report_id)
}
#[tauri::command]
pub(crate) async fn save_support_bundle(
    app: tauri::AppHandle,
    broker: State<'_, SupportBroker>,
    request: SaveRequest,
) -> Result<SaveStatus> {
    let work = broker.claim(&request)?;
    let outcome = native_export_save::save_bytes(
        app,
        "Save support report",
        format!("codeswitch-support-{}.json", work.report_id),
        work.content,
        work.hash,
        (),
    )
    .await;
    broker.finish(work.report_id, outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn facts() -> OperationalFacts {
        OperationalFacts {
            app_version: "0.1.0",
            operating_system: "macos",
            architecture: "aarch64",
            kernel_release: Some("25.0.0".into()),
            binary_supported_schema: codeswitch_storage::supported_schema_version(),
            adapter_expected_versions: AdapterPins {
                codex: "0.153.4",
                claude: "2.1.283",
            },
            startup_phase: Some(crate::startup::StartupPhase::Failed),
            startup_attempt: Some(3),
            startup_attempt_id: Some(Uuid::new_v4()),
            startup_stage: Some(crate::startup::StartupStage::Recovering),
            startup_error_present: Some(true),
            maintenance_busy: Some(false),
            recovery_phase: Some(crate::recovery::RecoveryJobPhase::RetryRequired),
            recovery_error_present: Some(true),
            recovery_counters: None,
        }
    }
    fn request(p: &SupportPreview) -> SaveRequest {
        SaveRequest {
            report_id: p.report_id,
            sha256: p.sha256.clone(),
        }
    }
    #[test]
    fn exact_preview_bytes_are_bounded_and_manifested() {
        let broker = SupportBroker::default();
        let p = broker.preview(facts()).unwrap();
        assert!(p.byte_length < MAX_REPORT_BYTES);
        assert_eq!(p.byte_length, p.content.len());
        let v: serde_json::Value = serde_json::from_str(&p.content).unwrap();
        assert_eq!(v["version"], 1);
        assert_eq!(v["omissions"].as_array().unwrap().len(), 6);
        assert_eq!(v["delivery"]["automaticUpload"], false);
        let work = broker.claim(&request(&p)).unwrap();
        assert_eq!(work.content, p.content);
        assert_eq!(work.hash, p.sha256);
        assert_eq!(
            format!("{:x}", Sha256::digest(work.content.as_bytes())),
            p.sha256
        );
    }
    #[test]
    fn changed_unknown_and_expired_previews_cannot_save() {
        let b = SupportBroker::default();
        let p = b.preview(facts()).unwrap();
        assert!(b
            .claim(&SaveRequest {
                report_id: p.report_id,
                sha256: "bad".into()
            })
            .is_err());
        assert!(b
            .claim(&SaveRequest {
                report_id: Uuid::new_v4(),
                sha256: p.sha256.clone()
            })
            .is_err());
        b.reports.lock().unwrap()[0].created =
            Instant::now() - PREVIEW_LIFETIME - Duration::from_secs(1);
        assert!(b.claim(&request(&p)).is_err());
        assert_eq!(b.inspect(p.report_id).unwrap().phase, SavePhase::Preview);
    }
    #[test]
    fn lost_reply_concurrent_save_and_restart_never_reopen_chooser() {
        let b = SupportBroker::default();
        let p = b.preview(facts()).unwrap();
        let second = b.preview(facts()).unwrap();
        let _work = b.claim(&request(&p)).unwrap();
        assert!(b.claim(&request(&p)).is_err());
        assert!(b.claim(&request(&second)).is_err());
        assert_eq!(
            b.inspect(p.report_id).unwrap().phase,
            SavePhase::ChoosingDestination
        );
        let result = b
            .finish(p.report_id, Ok(Some("report.json".into())))
            .unwrap();
        assert_eq!(result.phase, SavePhase::Saved);
        assert!(b.claim(&request(&p)).is_err());
        assert_eq!(
            b.inspect(p.report_id).unwrap().file_name.as_deref(),
            Some("report.json")
        );
        assert!(SupportBroker::default().claim(&request(&p)).is_err());
    }
    #[test]
    fn cancellation_and_partial_failure_require_a_new_review() {
        for result in [Ok(None), Err("/private/secret-token raw error".into())] {
            let b = SupportBroker::default();
            let p = b.preview(facts()).unwrap();
            b.claim(&request(&p)).unwrap();
            let status = b.finish(p.report_id, result).unwrap();
            assert!(matches!(
                status.phase,
                SavePhase::Cancelled | SavePhase::Uncertain
            ));
            assert!(!serde_json::to_string(&status)
                .unwrap()
                .contains("secret-token"));
            assert!(b.claim(&request(&p)).is_err());
        }
    }
    #[test]
    fn bounded_preview_churn_keeps_pending_work_and_forgets_without_authority() {
        let b = SupportBroker::default();
        let first = b.preview(facts()).unwrap();
        b.claim(&request(&first)).unwrap();
        let old = b.preview(facts()).unwrap();
        for _ in 0..40 {
            b.preview(facts()).unwrap();
        }
        assert_eq!(b.reports.lock().unwrap().len(), MAX_REPORTS);
        assert_eq!(
            b.inspect(first.report_id).unwrap().phase,
            SavePhase::ChoosingDestination
        );
        assert!(b.inspect(old.report_id).is_err());
        b.finish(first.report_id, Ok(None)).unwrap();
        assert!(b.claim(&request(&old)).is_err());
    }
    #[test]
    fn platform_release_cannot_embed_paths_names_or_credential_strings() {
        assert_eq!(screened_release(b"25.0.0\0ignored"), Some("25.0.0".into()));
        for input in [
            b"token=secret".as_slice(),
            b"/Users/name",
            b"25.0.0\nprivate",
            b"",
            b"12345678901234567890123456789012345",
        ] {
            assert_eq!(screened_release(input), None);
        }
    }
    #[test]
    fn recovery_metrics_bound_codes_and_omit_original_operation_identities() {
        use codeswitch_orchestrator::startup_recovery::{
            RecoveryIssue, RecoveryIssueCode, RecoveryPhase, StartupRecoveryView,
        };
        let private_id = Uuid::new_v4();
        let view = StartupRecoveryView {
            revision: 12,
            core_instance: private_id,
            core_generation: 15,
            phase: RecoveryPhase::NeedsAttention,
            inspected_records: 101,
            interrupted_approvals: 2,
            reconciled_deliveries: 3,
            reconciled_worker_histories: 4,
            unresolved_records: 5,
            current: None,
            issues: vec![
                RecoveryIssue {
                    code: RecoveryIssueCode::InvalidEvidence,
                    run_id: Some(private_id),
                    action_id: Some(private_id),
                    dispatch_id: Some(private_id)
                };
                100
            ],
            issues_truncated: false,
            execution_available: false,
        };
        let output = serde_json::to_value(RecoveryCounters::from_view(&view)).unwrap();
        assert_eq!(output["inspectedRecords"], 101);
        assert_eq!(output["issueCodes"].as_array().unwrap().len(), 32);
        assert_eq!(output["issueCodesTruncated"], true);
        assert!(!output.to_string().contains(&private_id.to_string()));
        assert!(output.get("current").is_none());
        assert!(output.get("coreGeneration").is_none());
    }
}
