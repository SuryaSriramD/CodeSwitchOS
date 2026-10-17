use super::super::super::tests::Fixture;
use super::super::tests::{native_counts, prepared_for_configuration, FakePlatform};
use super::*;
use std::{
    cell::{Cell, RefCell},
    fs,
    os::unix::fs::PermissionsExt,
};
type Owner<'a> = ExperimentWorkspaceOwner<'a, NativeBackend<FakePlatform>>;
thread_local! {
    static DIAGNOSTIC: RefCell<Diagnostic> = RefCell::new(Diagnostic::default());
    static EXPIRED: Cell<bool> = const { Cell::new(false) };
    static ROLLBACK: Cell<u64> = const { Cell::new(0) };
    static BEFORE_SPAWN: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    static BEFORE_ANCHOR: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    static AFTER_MEASUREMENTS: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    static BEFORE_FINISH: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}
// Test-only metadata: no command, path, identity, environment or runtime output.
// Fixed call-site labels and hard caps keep a stalled fixture's report bounded.
const MAX_DIAGNOSTIC_STAGES: usize = 16;
const MAX_DIAGNOSTIC_ERRORS: usize = 8;
#[derive(Debug, Default)]
struct DiagnosticTiming {
    calls: u64,
    total: Duration,
    max: Duration,
}
impl DiagnosticTiming {
    fn add(&mut self, elapsed: Duration) {
        self.calls = self.calls.saturating_add(1);
        self.total = self.total.saturating_add(elapsed);
        self.max = self.max.max(elapsed);
    }
}
#[derive(Default)]
struct Diagnostic {
    timings: Vec<(&'static str, DiagnosticTiming)>,
    errors: Vec<(&'static str, Option<codeswitch_runner::ClientError>)>,
    error_count: u64,
    last_transport_end: Option<Instant>,
    transport_gap: DiagnosticTiming,
}
pub(super) struct DiagnosticSpan {
    stage: &'static str,
    started: Instant,
    transport: bool,
}
pub(super) fn diagnostic_span(stage: &'static str, transport: bool) -> DiagnosticSpan {
    let started = Instant::now();
    if transport {
        DIAGNOSTIC.with(|state| {
            let mut state = state.borrow_mut();
            if let Some(previous) = state.last_transport_end {
                state
                    .transport_gap
                    .add(started.saturating_duration_since(previous));
            }
        });
    }
    DiagnosticSpan {
        stage,
        started,
        transport,
    }
}
impl Drop for DiagnosticSpan {
    fn drop(&mut self) {
        let ended = Instant::now();
        let elapsed = ended.saturating_duration_since(self.started);
        DIAGNOSTIC.with(|state| {
            let mut state = state.borrow_mut();
            if let Some((_, timing)) = state
                .timings
                .iter_mut()
                .find(|(stage, _)| *stage == self.stage)
            {
                timing.add(elapsed);
            } else if state.timings.len() < MAX_DIAGNOSTIC_STAGES {
                let mut timing = DiagnosticTiming::default();
                timing.add(elapsed);
                state.timings.push((self.stage, timing));
            }
            if self.transport {
                state.last_transport_end = Some(ended);
            }
        });
    }
}
fn diagnostic_error(stage: &'static str, error: Option<codeswitch_runner::ClientError>) {
    DIAGNOSTIC.with(|state| {
        let mut state = state.borrow_mut();
        state.error_count = state.error_count.saturating_add(1);
        if state.errors.len() < MAX_DIAGNOSTIC_ERRORS {
            state.errors.push((stage, error));
        }
    });
}
pub(super) fn diagnostic_client_result<T>(
    stage: &'static str,
    result: &std::result::Result<T, codeswitch_runner::ClientError>,
) {
    if let Err(error) = result {
        diagnostic_error(stage, Some(*error));
    }
}
pub(super) fn diagnostic_local_result<T>(stage: &'static str, result: &Result<T>) {
    if result.is_err() {
        diagnostic_error(stage, None);
    }
}
pub(super) fn reset_diagnostics() {
    DIAGNOSTIC.with(|state| *state.borrow_mut() = Diagnostic::default());
}
pub(super) fn diagnostics(s: &PositiveControlState) -> String {
    DIAGNOSTIC.with(|state| {
        let state = state.borrow();
        format!(
            "timings={:?}, transport_gap={:?}, errors={:?}, error_count={}, phase={:?}, failure={:?}, spawn_attempted={}, process_started={}, finished={}, pending={}, cancel_attempted={}, last_sequence={}, stdout_bytes={}, stderr_bytes={}, terminal={:?}, stream={:?}, observed={:?}",
            state.timings, state.transport_gap, state.errors, state.error_count,
            s.committed.as_ref().map(|saved| saved.record.phase),
            s.failure, s.spawn_attempted, s.process_id.is_some(), s.finished, s.pending.is_some(),
            s.cancel_attempted, s.last_sequence, s.stdout_count, s.stderr_count,
            s.terminal.as_ref().map(|terminal| (terminal.reason, terminal.exit_code, terminal.signal)),
            s.terminal.as_ref().and_then(|terminal| terminal.stream.as_ref()).map(|stream| (stream.complete, stream.last_sequence, stream.stdout_bytes, stream.stderr_bytes, stream.input_bytes, stream.input_closed)),
            s.committed.as_ref().and_then(|saved| saved.record.observation.as_ref()).map(|observation| (observation.complete_received_stream, observation.terminal_mirror_matches, observation.positive_matrix_observed, observation.postrun_seals_observed)),
        )
    })
}
pub(super) fn budget_override() -> Option<Duration> {
    EXPIRED.get().then_some(Duration::ZERO)
}
pub(super) fn before_spawn() {
    if let Some(f) = BEFORE_SPAWN.with(|s| s.borrow_mut().take()) {
        f();
    }
}
pub(super) fn before_anchor() {
    if let Some(f) = BEFORE_ANCHOR.with(|s| s.borrow_mut().take()) {
        f();
    }
}
pub(super) fn after_measurements() {
    if let Some(f) = AFTER_MEASUREMENTS.with(|s| s.borrow_mut().take()) {
        f();
    }
}
pub(super) fn before_finish() {
    if let Some(f) = BEFORE_FINISH.with(|s| s.borrow_mut().take()) {
        f();
    }
}
pub(super) fn projection_read(
    store: &Store,
    id: Uuid,
    p: Option<codeswitch_storage::Projection>,
) -> Result<Option<codeswitch_storage::Projection>> {
    match ROLLBACK.get() {
        0 => Ok(p),
        u64::MAX => Ok(None),
        r => {
            let saved = store
                .load_command_evidence(&key(id), &command(id, r))
                .map_err(storage)?
                .ok_or_else(invalid)?;
            Ok(Some(codeswitch_storage::Projection {
                revision: r,
                value: saved.projection,
            }))
        }
    }
}
fn quoted(path: &std::path::Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
}
fn fixture(mode: &str) -> Fixture {
    PositiveControlState::reset_diagnostics_for_tests();
    let f = Fixture::new();
    let real = std::env::var_os("CODESWITCH_RUNNER_TEST_HELPER")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("codeswitch-runner")
        })
        .canonicalize()
        .expect("build the runner test helper first");
    let marker = f.dir.path().join("control-launches");
    let action = match mode {
        "good" | "helper-nonzero" => format!("exec {} \"$@\"", quoted(&real)),
        "malformed" => "printf '%s\\n' '{\"privateError\":\"do-not-persist\"}'".into(),
        "extra" => format!("{} \"$@\"; printf 'extra\\n'", quoted(&real)),
        "matrix" => format!("{} \"$@\" | /usr/bin/sed 's/\"outcome\":\"matched\"/\"outcome\":\"readFailed\",\"failure\":\"otherIo\"/'", quoted(&real)),
        "stderr" => "printf 'private-stderr-do-not-persist\\n' >&2".into(),
        "large" => "i=0; while [ \"$i\" -lt 10000 ]; do printf x; i=$((i+1)); done".into(),
        "wait" => format!("/bin/sleep 5; exec {} \"$@\"", quoted(&real)),
        "no-eof" => format!("{} \"$@\"; /bin/sleep 5", quoted(&real)),
        "failed-launch" => "exit 9".into(),
        _ => panic!("fixed synthetic scenario"),
    };
    let helper = if mode == "failed-launch" {
        "exit 17".into()
    } else if mode == "helper-nonzero" {
        format!("{}; exit 17", quoted(&real))
    } else {
        format!("exec {}", quoted(&real))
    };
    let script = format!(
        "#!/bin/sh\nif [ \"$#\" -gt 0 ]; then\n printf x >> {}\n {}\nelse\n {}\nfi\n",
        quoted(&marker),
        action,
        helper
    );
    fs::write(f.dir.path().join("helper"), script).unwrap();
    fs::set_permissions(
        f.dir.path().join("helper"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    f
}
fn prepared(
    f: &Fixture,
) -> (
    Owner<'_>,
    configuration::ConfigurationState,
    execution_intent::ExecutionIntentState,
) {
    let mut owner = prepared_for_configuration(f, true);
    let mut config = configuration::ConfigurationState::new(&owner).unwrap();
    for _ in 0..3 {
        config.advance(&mut owner).unwrap();
    }
    let r = ExperimentExecutionIntentRequest {
        command_id: Uuid::new_v4(),
        attempt_id: Uuid::new_v4(),
        expected_configuration_revision: 3,
        expected_binding_digest: config
            .record()
            .unwrap()
            .record
            .binding
            .binding_digest
            .clone(),
    };
    let mut intent = execution_intent::ExecutionIntentState::new(&r).unwrap();
    intent.advance(&mut owner, &config, &r).unwrap();
    (owner, config, intent)
}
fn request(intent: &execution_intent::ExecutionIntentState) -> ExperimentPositiveControlRequest {
    ExperimentPositiveControlRequest {
        command_id: Uuid::new_v4(),
        expected_intent_revision: 1,
        expected_intent_digest: hash(&intent.record().unwrap().record).unwrap(),
    }
}
fn claimed<'a>(
    f: &'a Fixture,
) -> (
    Owner<'a>,
    configuration::ConfigurationState,
    execution_intent::ExecutionIntentState,
    PositiveControlState,
) {
    let (owner, config, intent) = prepared(f);
    let r = request(&intent);
    let mut state = PositiveControlState::new(&r, &owner.stop).unwrap();
    state.request(&owner, &config, &intent, &r).unwrap();
    (owner, config, intent, state)
}
fn drive(
    state: &mut PositiveControlState,
    owner: &Owner<'_>,
    config: &configuration::ConfigurationState,
    intent: &execution_intent::ExecutionIntentState,
) {
    let until = Instant::now() + Duration::from_secs(8);
    while !state.finished && Instant::now() < until {
        state.advance(owner, config, intent).unwrap();
    }
    assert!(
        state.finished,
        "bounded synthetic control must finish: {}",
        diagnostics(state)
    );
}
fn snapshot(f: &Fixture) -> Result<Option<ExperimentPositiveControlHistory>> {
    ExperimentWorkspaceService::new(&f.service.store)
        .positive_control_snapshot(&f.session, f.command.experiment_id)
}
fn launch_count(f: &Fixture) -> usize {
    fs::read(f.dir.path().join("control-launches")).map_or(0, |b| b.len())
}

#[test]
fn fixed_real_runner_control_has_exact_full_native_stream_and_no_input_or_authority_changes() {
    let f = fixture("good");
    let (owner, config, intent, mut state) = claimed(&f);
    let old = (
        serde_json::to_vec(owner.record().unwrap()).unwrap(),
        serde_json::to_vec(config.record().unwrap()).unwrap(),
        serde_json::to_vec(intent.record().unwrap()).unwrap(),
    );
    let authority = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let reservation = read_reservation(&f.service.store).unwrap();
    let counts = native_counts(&owner.backend.platform);
    assert_eq!(launch_count(&f), 0);
    drive(&mut state, &owner, &config, &intent);
    assert_eq!(launch_count(&f), 1);
    let record = &state.record().unwrap().record;
    assert_eq!(
        record.phase,
        ExperimentPositiveControlPhase::Observed,
        "{}",
        diagnostics(&state)
    );
    let o = record.observation.as_ref().unwrap();
    assert!(
        o.complete_received_stream && o.terminal_mirror_matches && o.helper_eof_and_exit_validated
    );
    assert!(o.postrun_seals_observed && o.positive_matrix_observed);
    assert_eq!(o.stream.as_ref().unwrap().input_bytes, 0);
    assert!(!o.stream.as_ref().unwrap().input_closed);
    assert_eq!(
        o.stdout_received_sha256,
        bytes_hash(o.accepted_stdout_line.as_ref().unwrap().as_bytes())
    );
    assert!(
        !record.execution_available && !record.qualification_advanced && !record.resources_released
    );
    assert_eq!(snapshot(&f).unwrap().as_ref(), state.record());
    assert_eq!(counts(), (1, 1, 1, 0));
    assert_eq!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
        authority
    );
    assert_eq!(read_reservation(&f.service.store).unwrap(), reservation);
    assert_eq!(serde_json::to_vec(owner.record().unwrap()).unwrap(), old.0);
    assert_eq!(serde_json::to_vec(config.record().unwrap()).unwrap(), old.1);
    assert_eq!(serde_json::to_vec(intent.record().unwrap()).unwrap(), old.2);
    state.advance(&owner, &config, &intent).unwrap();
    assert_eq!(launch_count(&f), 1);
}
#[test]
fn no_implicit_effect_and_request_shape_cannot_supply_a_launch_or_actor() {
    let f = fixture("good");
    let (owner, _, intent) = prepared(&f);
    assert_eq!(launch_count(&f), 0);
    assert!(snapshot(&f).unwrap().is_none());
    let r = request(&intent);
    let mut v = serde_json::to_value(&r).unwrap();
    v["program"] = "/bin/sh".into();
    assert!(serde_json::from_value::<ExperimentPositiveControlRequest>(v).is_err());
    let mut bad = r.clone();
    bad.expected_intent_revision = 2;
    assert!(PositiveControlState::new(&bad, &owner.stop).is_err());
}
#[test]
fn stopped_claim_never_spawns_and_old_before_launch_mutation_is_fenced() {
    let f = fixture("good");
    let (mut owner, mut config, mut intent, mut state) = claimed(&f);
    let intent_request = intent
        .record()
        .unwrap()
        .record
        .binding
        .context
        .request
        .clone();
    owner.request_stop();
    assert!(intent
        .advance(&mut owner, &config, &intent_request)
        .is_err());
    owner.advance().unwrap();
    config.advance(&mut owner).unwrap();
    drive(&mut state, &owner, &config, &intent);
    assert_eq!(
        state.record().unwrap().record.phase,
        ExperimentPositiveControlPhase::StoppedBeforeLaunch
    );
    assert_eq!(launch_count(&f), 0);
    assert_eq!(snapshot(&f).unwrap().as_ref(), state.record());
    assert_eq!(
        intent.record().unwrap().record.phase,
        ExperimentExecutionIntentPhase::Intent
    );
}
#[test]
fn prior_journal_reconciliation_after_observed_does_not_erase_original_control_history() {
    let f = fixture("good");
    let (mut owner, mut config, mut intent, mut state) = claimed(&f);
    drive(&mut state, &owner, &config, &intent);
    let saved = state.record().unwrap().clone();
    owner.request_stop();
    owner.advance().unwrap();
    config.advance(&mut owner).unwrap();
    let request = intent
        .record()
        .unwrap()
        .record
        .binding
        .context
        .request
        .clone();
    assert!(intent.advance(&mut owner, &config, &request).is_err());
    assert_eq!(snapshot(&f).unwrap(), Some(saved));
}
#[test]
fn claim_before_commit_retry_preserves_bytes_budget_and_has_no_spawn() {
    let f = fixture("good");
    let (owner, config, intent) = prepared(&f);
    let r = request(&intent);
    let mut state = PositiveControlState::new(&r, &owner.stop).unwrap();
    FAULT.set(1);
    assert!(matches!(
        state.request(&owner, &config, &intent, &r),
        Err(Error::Persistence(_))
    ));
    let pending = state.pending.clone().unwrap();
    assert!(snapshot(&f).unwrap().is_none());
    state.request(&owner, &config, &intent, &r).unwrap();
    assert_eq!(state.record().unwrap().record, pending);
    assert_eq!(launch_count(&f), 0);
    drive(&mut state, &owner, &config, &intent);
    assert_eq!(launch_count(&f), 1);
}
#[test]
fn lost_claim_ack_stop_recovers_only_original_receipt_then_stops_without_launch() {
    let f = fixture("good");
    let (owner, config, intent) = prepared(&f);
    let r = request(&intent);
    let mut state = PositiveControlState::new(&r, &owner.stop).unwrap();
    FAULT.set(2);
    assert!(matches!(
        state.request(&owner, &config, &intent, &r),
        Err(Error::Persistence(_))
    ));
    let original = snapshot(&f).unwrap().unwrap();
    owner.request_stop();
    assert_eq!(
        state.request(&owner, &config, &intent, &r).unwrap(),
        &original
    );
    drive(&mut state, &owner, &config, &intent);
    assert_eq!(launch_count(&f), 0);
    assert_eq!(
        state.record().unwrap().record.phase,
        ExperimentPositiveControlPhase::StoppedBeforeLaunch
    );
}
#[test]
fn changed_helper_config_fixture_or_stop_after_claim_denies_spawn() {
    for mode in 0..4 {
        let f = fixture("good");
        let (owner, config, intent, mut state) = claimed(&f);
        match mode {
            0 => fs::write(f.dir.path().join("helper"), b"changed").unwrap(),
            1 => fs::write(
                config
                    .record()
                    .unwrap()
                    .record
                    .binding
                    .paths
                    .configuration_root
                    .join("provider-home/config.toml"),
                b"changed",
            )
            .unwrap(),
            2 => fs::write(
                owner
                    .backend
                    .fixture
                    .as_ref()
                    .unwrap()
                    .record()
                    .root
                    .join("repository/allowed.txt"),
                b"changed",
            )
            .unwrap(),
            _ => owner.request_stop(),
        }
        let _ = state.advance(&owner, &config, &intent);
        assert_eq!(launch_count(&f), 0);
        assert!(!state.spawn_attempted);
        assert!(owner.stop.is_cancelled());
        assert_eq!(
            state.record().unwrap().record.phase,
            ExperimentPositiveControlPhase::StoppedBeforeLaunch
        );
    }
}
#[test]
fn post_read_stop_and_file_substitution_are_rechecked_before_spawn() {
    for stop in [true, false] {
        let f = fixture("good");
        let (owner, config, intent, mut state) = claimed(&f);
        let token = owner.stop.clone();
        let path = f.dir.path().join("helper");
        BEFORE_SPAWN.with(|h| {
            *h.borrow_mut() = Some(Box::new(move || {
                if stop {
                    token.cancel()
                } else {
                    fs::write(path, b"changed").unwrap()
                }
            }))
        });
        let _ = state.advance(&owner, &config, &intent);
        assert!(!state.spawn_attempted);
        assert_eq!(launch_count(&f), 0);
    }
}
#[test]
fn malformed_extra_stderr_and_oversize_streams_are_rejected_without_raw_diagnostics_in_history() {
    for mode in ["malformed", "extra", "matrix", "stderr", "large"] {
        let f = fixture(mode);
        let (owner, config, intent, mut state) = claimed(&f);
        drive(&mut state, &owner, &config, &intent);
        let record = &state.record().unwrap().record;
        assert_eq!(
            record.phase,
            ExperimentPositiveControlPhase::ReconciliationRequired,
            "{mode}"
        );
        let o = record.observation.as_ref().unwrap();
        assert!(o.accepted_stdout_line.is_none());
        let text = serde_json::to_string(record).unwrap();
        assert!(!text.contains("do-not-persist"));
        assert!(o.stdout_received_bytes > 0 || o.stderr_received_bytes > 0);
        assert_eq!(launch_count(&f), 1);
        assert!(!o.workspace_reconciled);
    }
}
#[test]
fn nonzero_helper_and_failed_spawn_never_become_success_or_relaunch() {
    for mode in ["helper-nonzero", "failed-launch"] {
        let f = fixture(mode);
        let (owner, config, intent, mut state) = claimed(&f);
        drive(&mut state, &owner, &config, &intent);
        assert_eq!(
            state.record().unwrap().record.phase,
            ExperimentPositiveControlPhase::ReconciliationRequired
        );
        let count = launch_count(&f);
        state.advance(&owner, &config, &intent).unwrap();
        assert_eq!(launch_count(&f), count);
        assert!(
            !state
                .record()
                .unwrap()
                .record
                .observation
                .as_ref()
                .unwrap()
                .positive_matrix_observed
        );
    }
}
#[test]
fn stop_while_running_uses_cancel_drain_and_retains_original_resources() {
    let f = fixture("wait");
    let (owner, config, intent, mut state) = claimed(&f);
    state.advance(&owner, &config, &intent).unwrap();
    assert!(state.client.is_some());
    let counts = native_counts(&owner.backend.platform);
    owner.request_stop();
    drive(&mut state, &owner, &config, &intent);
    assert_eq!(
        state.record().unwrap().record.phase,
        ExperimentPositiveControlPhase::ReconciliationRequired
    );
    assert!(state.client.is_some());
    assert_eq!(counts(), (1, 1, 1, 0));
    assert!(owner.backend.mount.is_some());
}
#[test]
fn core_loss_permits_only_cancel_drain_and_never_publishes_new_success() {
    let f = fixture("wait");
    let (owner, config, intent, mut state) = claimed(&f);
    state.advance(&owner, &config, &intent).unwrap();
    let next = f.service.begin_execution_lifecycle().unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !state.finished && Instant::now() < until {
        let _ = state.advance(&owner, &config, &intent);
    }
    assert!(state.finished && state.pending.is_some());
    assert!(owner.stop.is_cancelled());
    let history = ExperimentWorkspaceService::new(&f.service.store)
        .positive_control_snapshot(&next, f.command.experiment_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        history.record.phase,
        ExperimentPositiveControlPhase::LaunchClaimed
    );
    assert!(state.client.is_some());
}
#[test]
fn final_commit_failures_keep_exact_native_evidence_and_do_not_reexecute() {
    for fault in [1, 2] {
        let f = fixture("good");
        let (owner, config, intent, mut state) = claimed(&f);
        FAULT.set(fault);
        let until = Instant::now() + Duration::from_secs(8);
        loop {
            let result = state.advance(&owner, &config, &intent);
            if result.is_err() {
                assert!(matches!(result, Err(Error::Persistence(_))));
                break;
            }
            assert!(Instant::now() < until);
        }
        let pending = state.pending.clone().unwrap();
        assert!(state.terminal.is_some());
        assert_eq!(launch_count(&f), 1);
        state.advance(&owner, &config, &intent).unwrap();
        assert_eq!(state.record().unwrap().record, pending);
        assert_eq!(launch_count(&f), 1);
    }
}
#[test]
fn post_terminal_physical_change_prevents_observed_and_preserves_full_transcript_coverage() {
    let f = fixture("good");
    let (owner, config, intent, mut state) = claimed(&f);
    let path = owner
        .backend
        .fixture
        .as_ref()
        .unwrap()
        .record()
        .root
        .join("repository/allowed.txt");
    BEFORE_FINISH
        .with(|h| *h.borrow_mut() = Some(Box::new(move || fs::write(path, b"changed").unwrap())));
    drive(&mut state, &owner, &config, &intent);
    let r = &state.record().unwrap().record;
    assert_eq!(
        r.phase,
        ExperimentPositiveControlPhase::ReconciliationRequired
    );
    assert!(r.observation.as_ref().unwrap().positive_matrix_observed);
    assert!(!r.observation.as_ref().unwrap().postrun_seals_observed);
}
#[test]
fn new_ids_and_restart_history_cannot_recreate_live_launch_eligibility() {
    let f = fixture("good");
    let (owner, config, intent, mut state) = claimed(&f);
    let mut r = state.request.clone();
    r.command_id = Uuid::new_v4();
    assert!(state.request(&owner, &config, &intent, &r).is_err());
    let mut other = PositiveControlState::new(&r, &owner.stop).unwrap();
    assert!(other.request(&owner, &config, &intent, &r).is_err());
    assert_eq!(launch_count(&f), 0);
    drop(other);
    drop(state);
    drop(intent);
    drop(config);
    drop(owner);
    let fresh = CoordinatorForRestart::open(&f);
    assert_eq!(
        fresh.record.phase,
        ExperimentPositiveControlPhase::LaunchClaimed
    );
    assert_eq!(launch_count(&f), 0);
}
struct CoordinatorForRestart;
impl CoordinatorForRestart {
    fn open(f: &Fixture) -> ExperimentPositiveControlHistory {
        let store = Store::open(f.dir.path().join("state.db"), &[197; 32]).unwrap();
        let service = crate::service::CoordinatorService::new(store);
        let session = service.begin_execution_lifecycle().unwrap();
        ExperimentWorkspaceService::new(&service.store)
            .positive_control_snapshot(&session, f.command.experiment_id)
            .unwrap()
            .unwrap()
    }
}
#[test]
fn missing_head_rollback_orphans_and_unknown_receipts_fail_closed() {
    let f = fixture("good");
    let (owner, config, intent, mut state) = claimed(&f);
    drive(&mut state, &owner, &config, &intent);
    ROLLBACK.set(u64::MAX);
    assert!(snapshot(&f).is_err());
    ROLLBACK.set(1);
    assert!(snapshot(&f).is_err());
    ROLLBACK.set(0);
    let id = f.command.experiment_id;
    f.service
        .store
        .commit(
            &format!("extra-{id}"),
            0,
            &command(id, 99),
            &serde_json::json!({}),
            &[],
        )
        .unwrap();
    assert!(snapshot(&f).is_err());
}
#[test]
fn deadline_uses_original_sticky_token_and_cannot_be_reset_by_claim_ack_retry() {
    let f = fixture("good");
    let (owner, config, intent) = prepared(&f);
    let r = request(&intent);
    EXPIRED.set(true);
    let state = PositiveControlState::new(&r, &owner.stop);
    EXPIRED.set(false);
    if let Ok(mut state) = state {
        assert!(state.request(&owner, &config, &intent, &r).is_err());
    }
    assert!(owner.stop.is_cancelled());
    assert_eq!(launch_count(&f), 0);
    let f = fixture("good");
    let (owner, config, intent, mut state) = claimed(&f);
    state.budget.deadline = Instant::now();
    let _ = state.advance(&owner, &config, &intent);
    assert_eq!(launch_count(&f), 0);
    assert!(owner.stop.is_cancelled());
}

#[test]
fn anchor_handoff_stop_or_substitution_is_one_shot_and_cannot_be_restored_for_retry() {
    for stop in [true, false] {
        let f = fixture("good");
        let (owner, config, intent, mut state) = claimed(&f);
        let token = owner.stop.clone();
        let path = owner
            .backend
            .fixture
            .as_ref()
            .unwrap()
            .record()
            .root
            .join("repository/allowed.txt");
        let saved = fs::read(&path).unwrap();
        let changed = path.clone();
        BEFORE_ANCHOR.with(|h| {
            *h.borrow_mut() = Some(Box::new(move || {
                if stop {
                    token.cancel();
                } else {
                    fs::write(changed, b"changed").unwrap();
                }
            }))
        });
        state.advance(&owner, &config, &intent).unwrap();
        assert_eq!(
            state.record().unwrap().record.phase,
            ExperimentPositiveControlPhase::StoppedBeforeLaunch
        );
        fs::write(path, saved).unwrap();
        state.advance(&owner, &config, &intent).unwrap();
        assert_eq!(launch_count(&f), 0);
        assert!(owner.stop.is_cancelled());
    }
}
#[test]
fn configuration_change_during_file_measurement_is_rechecked_before_native_launch() {
    let f = fixture("good");
    let (owner, config, intent, mut state) = claimed(&f);
    let path = config
        .record()
        .unwrap()
        .record
        .binding
        .paths
        .configuration_root
        .join("provider-home/config.toml");
    AFTER_MEASUREMENTS
        .with(|h| *h.borrow_mut() = Some(Box::new(move || fs::write(path, b"changed").unwrap())));
    assert!(state.advance(&owner, &config, &intent).is_err());
    assert_eq!(launch_count(&f), 0);
    assert!(owner.stop.is_cancelled());
    assert_eq!(
        state.record().unwrap().record.phase,
        ExperimentPositiveControlPhase::StoppedBeforeLaunch
    );
}

#[test]
fn valid_canary_line_without_terminal_and_eof_does_not_become_an_observation() {
    let f = fixture("no-eof");
    let (owner, config, intent, mut state) = claimed(&f);
    let until = Instant::now() + Duration::from_secs(3);
    while state.stdout.is_empty() && Instant::now() < until {
        state.advance(&owner, &config, &intent).unwrap();
    }
    assert!(!state.stdout.is_empty());
    assert!(state.terminal.is_none());
    assert_eq!(
        state.record().unwrap().record.phase,
        ExperimentPositiveControlPhase::LaunchClaimed
    );
    owner.request_stop();
    drive(&mut state, &owner, &config, &intent);
    assert_eq!(
        state.record().unwrap().record.phase,
        ExperimentPositiveControlPhase::ReconciliationRequired
    );
    assert!(
        !state
            .record()
            .unwrap()
            .record
            .observation
            .as_ref()
            .unwrap()
            .positive_matrix_observed
    );
}

#[test]
fn orphan_events_without_claim_or_after_a_head_are_never_read_as_clean_history() {
    for claim in [false, true] {
        let f = fixture("good");
        let (owner, config, intent) = prepared(&f);
        let r = request(&intent);
        let mut state = PositiveControlState::new(&r, &owner.stop).unwrap();
        if claim {
            state.request(&owner, &config, &intent, &r).unwrap();
        }
        f.service
            .store
            .commit(
                "orphan",
                0,
                "orphan-event",
                &serde_json::json!({}),
                &[NewEvent::new(
                    domain(f.command.experiment_id),
                    "orphan",
                    serde_json::json!({}),
                )],
            )
            .unwrap();
        assert!(snapshot(&f).is_err());
        assert_eq!(launch_count(&f), 0);
    }
}
#[test]
fn corrupted_index_and_head_do_not_relabel_authentic_claims() {
    for index in [false, true] {
        let f = fixture("good");
        let (_owner, _config, _intent, _state) = claimed(&f);
        let k = if index {
            index_key(f.command.experiment_id)
        } else {
            key(f.command.experiment_id)
        };
        f.service
            .store
            .commit(
                &k,
                1,
                "tamper-control",
                &serde_json::json!({"executionAvailable":true}),
                &[],
            )
            .unwrap();
        assert!(snapshot(&f).is_err());
        assert_eq!(launch_count(&f), 0);
    }
}

#[test]
fn actual_positive_claim_inventory_and_stopped_history_keep_original_source_and_no_release() {
    let f = fixture("good");
    let (owner, config, intent, mut state) = claimed(&f);
    let id = f.command.experiment_id;
    let first = state.record().unwrap().clone();
    let original = f
        .service
        .store
        .read_native_experiment_positive_control_original(id, 1)
        .unwrap()
        .unwrap();
    assert_eq!(original.projection, value(&first.record).unwrap());
    let primary = f
        .service
        .store
        .authenticated_command_projection(&key(id), &first.command_id)
        .unwrap()
        .unwrap();
    let application = codeswitch_storage::InventoryOwnership {
        application: true,
        projects: vec![],
    };
    assert_eq!(primary.ownership, application);
    assert_eq!(
        f.service
            .store
            .event_ownership(first.event_sequence)
            .unwrap(),
        Some(application.clone())
    );
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        let index = f
            .service
            .store
            .authenticated_projection_from_original_primary(
                &gate,
                &key(id),
                &first.command_id,
                &index_key(id),
            )
            .unwrap();
        assert_eq!(index.ownership(), &application);
        assert_eq!(index.projection().revision, 1);
        assert_eq!(
            index.projection().value,
            value(&first.record.binding).unwrap()
        );
        assert_eq!(index.original().projection, primary.projection);
    }
    let native = native_counts(&owner.backend.platform);
    let before_native = native();
    owner.request_stop();
    drive(&mut state, &owner, &config, &intent);
    let stopped = state.record().unwrap().clone();
    assert_eq!(
        stopped.record.phase,
        ExperimentPositiveControlPhase::StoppedBeforeLaunch
    );
    assert_eq!(stopped.record.spawn_attempted, Some(false));
    assert!(
        !stopped.record.execution_available
            && !stopped.record.qualification_advanced
            && !stopped.record.resources_released
    );
    assert_eq!(launch_count(&f), 0);
    assert_eq!(native(), before_native);
    assert_eq!(
        f.service
            .store
            .read_native_experiment_positive_control_original(id, 1)
            .unwrap(),
        Some(original.clone())
    );
    let reopened = Store::open(f.dir.path().join("state.db"), &[197; 32]).unwrap();
    assert_eq!(
        reopened
            .read_native_experiment_positive_control_original(id, 1)
            .unwrap(),
        Some(original)
    );
    assert_eq!(
        reopened
            .read_native_experiment_positive_control_original(id, 2)
            .unwrap()
            .unwrap()
            .projection,
        value(&stopped.record).unwrap()
    );
    let resources = crate::experiment_workspace::tests::application_resources(
        &f.service.store,
        &[execution_intent::key(id)],
    );
    let resource = &resources[0];
    assert_eq!(
        resource.resource.kind,
        InventoryResourceKind::ManagedResource
    );
    assert_eq!(resource.resource.bytes, None);
    assert!(resource.referenced_by_application);
    assert!(resource.referenced_by_projects.is_empty());
    assert!(!resource.physical_state_verified);
}

#[test]
fn actual_positive_pending_owner_recovers_legacy_claim_before_stop_and_physical_drift() {
    let f = fixture("good");
    let (owner, config, intent) = prepared(&f);
    let request = request(&intent);
    let mut state = PositiveControlState::new(&request, &owner.stop).unwrap();
    FAULT.set(1);
    assert!(matches!(
        state.request(&owner, &config, &intent, &request),
        Err(Error::Persistence(_))
    ));
    let record = state.pending.as_ref().unwrap().clone();
    let id = f.command.experiment_id;
    let guards = [
        current(&f.service.store, &f.session).unwrap(),
        ProjectionGuard {
            key: execution_intent::key(id),
            expected_revision: 1,
        },
        ProjectionGuard {
            key: super::super::super::key(id),
            expected_revision: owner.record().unwrap().record.revision,
        },
        ProjectionGuard {
            key: configuration::configuration_key(id),
            expected_revision: config.record().unwrap().record.revision,
        },
    ];
    f.service
        .store
        .commit_with_updates(
            &key(id),
            0,
            &command(id, 1),
            &value(&record).unwrap(),
            &[event(&record).unwrap()],
            &[ProjectionUpdate {
                key: index_key(id),
                expected_revision: 0,
                value: value(&record.binding).unwrap(),
            }],
            &guards,
        )
        .unwrap();
    let original = f
        .service
        .store
        .load_command_evidence(&key(id), &command(id, 1))
        .unwrap()
        .unwrap();
    let project = Uuid::new_v4().to_string();
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&project)
        .unwrap();
    let native = native_counts(&owner.backend.platform);
    let before_native = native();
    fs::write(f.dir.path().join("helper"), b"changed after original claim").unwrap();
    owner.request_stop();
    assert_eq!(
        state
            .request(&owner, &config, &intent, &request)
            .unwrap()
            .record,
        record
    );
    assert!(state.pending.is_none());
    assert_eq!(
        f.service
            .store
            .read_native_experiment_positive_control_original(id, 1)
            .unwrap(),
        Some(original)
    );
    assert_eq!(
        f.service
            .store
            .project_deletion_inventory(&project)
            .unwrap(),
        inventory
    );
    assert!(matches!(
        f.service
            .store
            .authenticated_command_projection(&key(id), &command(id, 1)),
        Err(codeswitch_storage::Error::IntegrityFailed)
    ));
    drive(&mut state, &owner, &config, &intent);
    assert_eq!(
        state.record().unwrap().record.phase,
        ExperimentPositiveControlPhase::StoppedBeforeLaunch
    );
    assert_eq!(launch_count(&f), 0);
    assert_eq!(native(), before_native);
}

#[test]
fn actual_positive_owner_refuses_erased_inventory_before_spawn_or_new_receipt() {
    let f = fixture("good");
    let (owner, config, intent, mut state) = claimed(&f);
    let id = f.command.experiment_id;
    let saved = state.record().unwrap().clone();
    let native = native_counts(&owner.backend.platform);
    let before_native = native();
    let c = rusqlite::Connection::open(f.dir.path().join("state.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "c5".repeat(32)))
        .unwrap();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)", [&saved.command_id]).unwrap();
    c.execute(
        "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
        [&saved.command_id],
    )
    .unwrap();
    assert_eq!(
        c.execute(
            "DELETE FROM data_inventory_commits WHERE command_id=?1",
            [&saved.command_id]
        )
        .unwrap(),
        1
    );
    let count = || {
        c.query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
            .unwrap()
    };
    let before = count();
    assert!(f
        .service
        .store
        .read_native_experiment_positive_control_original(id, 1)
        .is_err());
    assert!(snapshot(&f).is_err());
    assert!(state.advance(&owner, &config, &intent).is_err());
    assert_eq!(state.record(), Some(&saved));
    assert_eq!(count(), before);
    assert_eq!(launch_count(&f), 0);
    assert_eq!(native(), before_native);
}

#[test]
fn hidden_positive_claim_still_fences_earlier_intent_and_cannot_create_new_owner() {
    let f = fixture("good");
    let (mut owner, config, mut intent, state) = claimed(&f);
    let id = f.command.experiment_id;
    let saved = state.record().unwrap().clone();
    let native = native_counts(&owner.backend.platform);
    let before_native = native();
    let c = rusqlite::Connection::open(f.dir.path().join("state.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "c5".repeat(32)))
        .unwrap();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    c.execute(
        "DELETE FROM outbox WHERE event_sequence=?1",
        [saved.event_sequence],
    )
    .unwrap();
    c.execute(
        "DELETE FROM event_search WHERE rowid=?1",
        [saved.event_sequence],
    )
    .unwrap();
    assert_eq!(
        c.execute(
            "DELETE FROM events WHERE sequence=?1",
            [saved.event_sequence]
        )
        .unwrap(),
        1
    );
    c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)", [&saved.command_id]).unwrap();
    c.execute(
        "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
        [&saved.command_id],
    )
    .unwrap();
    c.execute(
        "DELETE FROM data_inventory_commits WHERE command_id=?1",
        [&saved.command_id],
    )
    .unwrap();
    assert_eq!(
        c.execute(
            "DELETE FROM commands WHERE command_id=?1",
            [&saved.command_id]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        c.execute(
            "DELETE FROM projections WHERE projection_key IN (?1,?2)",
            [key(id), index_key(id)]
        )
        .unwrap(),
        2
    );
    let count = || {
        c.query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
            .unwrap()
    };
    let before = count();
    assert!(fence_exists(&f.service.store, id).is_err());
    assert!(snapshot(&f).is_err());
    let prior_request = intent
        .record()
        .unwrap()
        .record
        .binding
        .context
        .request
        .clone();
    owner.request_stop();
    assert!(intent.advance(&mut owner, &config, &prior_request).is_err());
    let next = request(&intent);
    let mut competing = PositiveControlState::new(&next, &owner.stop).unwrap();
    assert!(competing.request(&owner, &config, &intent, &next).is_err());
    assert!(competing.source.is_none());
    assert!(competing.record().is_none());
    assert_eq!(count(), before);
    assert_eq!(launch_count(&f), 0);
    assert_eq!(native(), before_native);
}
