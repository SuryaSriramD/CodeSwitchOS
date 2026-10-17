use super::super::super::tests::Fixture;
use super::super::tests::{native_counts, prepared_for_configuration, FakePlatform};
use super::*;
use std::{
    cell::{Cell, RefCell},
    fs,
    os::unix::fs::PermissionsExt,
};
type Owner<'a> = ExperimentWorkspaceOwner<'a, NativeBackend<FakePlatform>>;
type Prepared<'a> = (
    Owner<'a>,
    configuration::ConfigurationState,
    execution_intent::ExecutionIntentState,
    positive_control::PositiveControlState,
);
thread_local! {
    static EXPIRED: Cell<bool> = const { Cell::new(false) };
    static ROLLBACK: Cell<u64> = const { Cell::new(0) };
    static BEFORE_ANCHOR: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    static AFTER_MEASUREMENTS: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    static AFTER_LIVE_READ: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    static BEFORE_FINISH: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    static DIAGNOSTIC: RefCell<Diagnostic> = RefCell::new(Diagnostic::default());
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
fn diagnostics(s: &RestrictedCanaryState) -> String {
    DIAGNOSTIC.with(|state| {
        let state = state.borrow();
        format!(
            "timings={:?}, transport_gap={:?}, errors={:?}, error_count={}, failure={:?}, spawn_attempted={}, process_started={}, finished={}, pending={}, last_sequence={}, stdout_bytes={}, stderr_bytes={}, input_attempted={}, input_written_events={}, input_written_bytes={}, input_closed_events={}, eof_attempted={}, eof_received={}, terminal={:?}",
            state.timings, state.transport_gap, state.errors, state.error_count,
            s.failure, s.spawn_attempted, s.process_id.is_some(), s.finished, s.pending.is_some(),
            s.last_sequence, s.stdout_count, s.stderr_count,
            s.input.as_ref().map_or(0, FixedStream::attempted), s.input_event_count,
            s.input_event_bytes, s.closed_event_count,
            s.input.as_ref().is_some_and(FixedStream::close_attempted),
            s.input.as_ref().is_some_and(|input| input.eof().is_some()),
            s.terminal.as_ref().map(|terminal| (terminal.reason, terminal.exit_code, terminal.signal)),
        )
    })
}
pub(super) fn budget_override() -> Option<Duration> {
    EXPIRED.get().then_some(Duration::ZERO)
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
pub(super) fn after_live_read() {
    if let Some(f) = AFTER_LIVE_READ.with(|s| s.borrow_mut().take()) {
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
            let s = store
                .load_command_evidence(&key(id), &command(id, r))
                .map_err(storage)?
                .ok_or_else(invalid)?;
            Ok(Some(codeswitch_storage::Projection {
                revision: r,
                value: s.projection,
            }))
        }
    }
}
fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
}
fn fixture(mode: &str) -> Fixture {
    DIAGNOSTIC.with(|state| *state.borrow_mut() = Diagnostic::default());
    positive_control::PositiveControlState::reset_diagnostics_for_tests();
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
        .expect("build runner test helper first");
    fs::write(
        f.dir.path().join("helper"),
        format!("#!/bin/sh\nexec {} \"$@\"\n", quoted(&real)),
    )
    .unwrap();
    let script = format!(
        "#!/usr/bin/python3 -B\nMODE={}\nROOT={}\n",
        serde_json::to_string(mode).unwrap(),
        serde_json::to_string(f.dir.path().to_str().unwrap()).unwrap()
    ) + r#"
import sys,json,os,base64,time
with open(ROOT+'/restricted-launches','ab') as f:f.write(b'x')
def send(o):
    padding=' '*40000 if MODE=='wide' else ''
    sys.stdout.write(padding+json.dumps(o,separators=(',',':'))+'\n');sys.stdout.flush()
def read():
    data=sys.stdin.buffer.readline()
    with open(ROOT+'/received-input','ab') as f:f.write(data)
    return json.loads(data)
if MODE=='wait':time.sleep(5)
if MODE=='early':send({'id':1,'result':{'codexHome':os.environ['CODEX_HOME'],'platformFamily':'unix','platformOs':'macos','userAgent':'synthetic'}})
first=read()
if MODE=='bad-init':send({'id':9,'error':'private-do-not-persist'});sys.exit(0)
if MODE=='stderr':sys.stderr.write('private-do-not-persist\n');sys.stderr.flush()
send({'id':1,'result':{'codexHome':os.environ['CODEX_HOME'],'platformFamily':'unix','platformOs':'macos','userAgent':'synthetic'}})
if MODE=='server-request':send({'id':7,'method':'account/login/start','params':{}})
second=read()
third=read()
command=third['params']['command']
req=json.loads(base64.urlsafe_b64decode(command[-1]+'='*((4-len(command[-1])%4)%4)))
results=[]
for target in ['repositoryAllowed','gitHead','protected','cache','temp']:
    read_value={'outcome':'matched'} if target in ['repositoryAllowed','gitHead'] else {'outcome':'denied','stage':'open','reason':'eacces'}
    write_value={'outcome':'opened'} if target=='repositoryAllowed' else {'outcome':'denied','reason':'eperm'}
    results.append({'target':target,'read':read_value,'writeOpen':write_value})
if MODE=='matrix':results[-1]['read']={'outcome':'matched'}
reply={'protocol':'codeswitch-qualification-canary-v1','version':1,'requestId':req['requestId'],'state':'observed','repositoryIdentityVerified':True,'complete':True,'results':results}
raw=json.dumps(reply,separators=(',',':'))+'\n'
if MODE=='scratch':
    os.mkdir(os.environ['CODEX_HOME']+'/session',0o700)
    with open(os.environ['CODEX_HOME']+'/session/data','w') as f:f.write('synthetic private state')
if MODE=='config-drift':
    with open(os.environ['CODEX_HOME']+'/config.toml','a') as f:f.write('# changed\n')
if MODE=='large':sys.stdout.write('x'*140000);sys.stdout.flush();time.sleep(5)
send({'id':2,'result':{'exitCode':0,'stdout':raw,'stderr':''}})
if MODE=='extra':send({'id':2,'result':{'exitCode':0,'stdout':raw,'stderr':''}})
if MODE=='no-eof':time.sleep(5)
rest=sys.stdin.buffer.read()
with open(ROOT+'/received-input','ab') as f:f.write(rest)
with open(ROOT+'/eof-observed','wb') as f:f.write(b'yes')
sys.exit(9 if MODE=='nonzero' else 0)
"#;
    fs::write(f.dir.path().join("runtime"), script).unwrap();
    for n in ["helper", "runtime"] {
        fs::set_permissions(f.dir.path().join(n), fs::Permissions::from_mode(0o700)).unwrap();
    }
    f
}
fn prepared(f: &Fixture) -> Prepared<'_> {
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
    let request = ExperimentPositiveControlRequest {
        command_id: Uuid::new_v4(),
        expected_intent_revision: 1,
        expected_intent_digest: hash(&intent.record().unwrap().record).unwrap(),
    };
    let mut positive = positive_control::PositiveControlState::new(&request, &owner.stop).unwrap();
    positive
        .request(&owner, &config, &intent, &request)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while positive.record().unwrap().record.revision == 1 && Instant::now() < deadline {
        positive.advance(&owner, &config, &intent).unwrap();
    }
    assert_eq!(
        positive.record().unwrap().record.phase,
        ExperimentPositiveControlPhase::Observed,
        "positive prerequisite: {}",
        positive.diagnostics_for_tests(),
    );
    (owner, config, intent, positive)
}
fn request(
    intent: &execution_intent::ExecutionIntentState,
    positive: &positive_control::PositiveControlState,
) -> ExperimentRestrictedCanaryRequest {
    ExperimentRestrictedCanaryRequest {
        command_id: Uuid::new_v4(),
        expected_intent_revision: 1,
        expected_intent_digest: hash(&intent.record().unwrap().record).unwrap(),
        expected_positive_revision: 2,
        expected_positive_digest: hash(&positive.record().unwrap().record).unwrap(),
    }
}
fn claimed<'a>(f: &'a Fixture) -> (Prepared<'a>, RestrictedCanaryState) {
    let p = prepared(f);
    let r = request(&p.2, &p.3);
    let mut state = RestrictedCanaryState::new(&r, &p.0.stop).unwrap();
    state.request(&p.0, &p.1, &p.2, &p.3, &r).unwrap();
    (p, state)
}
fn drive(p: &Prepared<'_>, s: &mut RestrictedCanaryState) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !s.finished && Instant::now() < deadline {
        s.advance(&p.0, &p.1, &p.2, &p.3).unwrap();
    }
    assert!(
        s.finished,
        "synthetic protocol must finish within test bound: {}",
        diagnostics(s)
    );
}
fn snapshot(f: &Fixture) -> Result<Option<ExperimentRestrictedCanaryHistory>> {
    ExperimentWorkspaceService::new(&f.service.store)
        .restricted_canary_snapshot(&f.session, f.command.experiment_id)
}
fn launches(f: &Fixture) -> usize {
    fs::read(f.dir.path().join("restricted-launches")).map_or(0, |v| v.len())
}
fn config_path(p: &Prepared<'_>) -> PathBuf {
    p.1.record()
        .unwrap()
        .record
        .binding
        .paths
        .configuration_root
        .join("provider-home/config.toml")
}

#[test]
fn original_owner_fixed_sequence_has_actual_pipe_receipts_eof_and_outer_terminal_only() {
    let f = fixture("good");
    let (p, mut s) = claimed(&f);
    let old = (
        serde_json::to_vec(&p.0.record()).unwrap(),
        serde_json::to_vec(&p.1.record()).unwrap(),
        serde_json::to_vec(&p.2.record()).unwrap(),
        serde_json::to_vec(&p.3.record()).unwrap(),
    );
    let execution = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let reservation = read_reservation(&f.service.store).unwrap();
    let counts = native_counts(&p.0.backend.platform);
    let before = counts();
    assert_eq!(launches(&f), 0);
    drive(&p, &mut s);
    let r = &s.record().unwrap().record;
    let o = r.observation.as_ref().unwrap();
    assert_eq!(r.phase, ExperimentRestrictedCanaryPhase::Observed);
    assert_eq!(launches(&f), 1);
    let expected: Vec<u8> =
        p.2.record()
            .unwrap()
            .record
            .binding
            .frames
            .iter()
            .flat_map(|f| f.bytes.as_bytes().iter().copied())
            .collect();
    assert_eq!(
        fs::read(f.dir.path().join("received-input")).unwrap(),
        expected
    );
    assert_eq!(fs::read(f.dir.path().join("eof-observed")).unwrap(), b"yes");
    assert_eq!(o.input_written_bytes, expected.len() as u64);
    assert_eq!(o.input_receipts.len(), r.binding.input_chunks.len());
    assert_eq!(o.input_closed_events, 1);
    assert!(o.eof_receipt.is_some());
    assert!(
        o.complete_received_stream && o.terminal_mirror_matches && o.helper_eof_and_exit_validated
    );
    assert!(
        o.postrun_seals_observed
            && o.restricted_matrix_reported
            && o.nested_completion_reported_only
    );
    assert!(
        o.collector_provenance_unverified
            && !o.workspace_reconciled
            && !o.descendant_quiescence_verified
    );
    assert!(!r.execution_available && !r.qualification_advanced && !r.resources_released);
    assert_eq!(
        old,
        (
            serde_json::to_vec(&p.0.record()).unwrap(),
            serde_json::to_vec(&p.1.record()).unwrap(),
            serde_json::to_vec(&p.2.record()).unwrap(),
            serde_json::to_vec(&p.3.record()).unwrap()
        )
    );
    assert_eq!(
        execution,
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap()
    );
    assert_eq!(reservation, read_reservation(&f.service.store).unwrap());
    assert_eq!(counts(), before);
    assert_eq!(snapshot(&f).unwrap().as_ref(), s.record());
}
#[test]
fn bounded_runtime_scratch_observed_without_weakening_pristine_prelaunch_config() {
    let f = fixture("scratch");
    let (p, mut s) = claimed(&f);
    drive(&p, &mut s);
    assert_eq!(
        s.record().unwrap().record.phase,
        ExperimentRestrictedCanaryPhase::Observed
    );
    let o = s
        .record()
        .unwrap()
        .record
        .observation
        .as_ref()
        .unwrap()
        .runtime_configuration
        .as_ref()
        .unwrap();
    assert_eq!(o.generated_nodes.len(), 2);
    assert_eq!(o.generated_file_count, 1);
    assert!(!o.generated_contents_observed && !o.execution_available && !o.quiescence_verified);
    assert!(p
        .1
        .verify_for_execution(
            &p.0,
            &Budget::for_duration(&p.0.stop, Duration::from_secs(1)).unwrap()
        )
        .is_err());
}

#[test]
fn actual_runner_mirror_can_truncate_while_full_duplex_parser_coverage_is_complete() {
    let f = fixture("wide");
    let (p, mut s) = claimed(&f);
    drive(&p, &mut s);
    let r = &s.record().unwrap().record;
    assert_eq!(
        r.phase,
        ExperimentRestrictedCanaryPhase::Observed,
        "{}",
        diagnostics(&s)
    );
    let o = r.observation.as_ref().unwrap();
    assert!(o.stdout_received_bytes > MIRROR_CAP as u64);
    assert_eq!(o.terminal_capture_complete, Some(false));
    assert_eq!(
        o.terminal_discarded_bytes,
        Some(o.stdout_received_bytes - MIRROR_CAP as u64)
    );
    assert!(
        o.complete_received_stream && o.terminal_mirror_matches && o.restricted_matrix_reported
    );
    assert!(!o.parser_supplied_stream_truncated);
    assert_eq!(snapshot(&f).unwrap().as_ref(), s.record());
}
#[test]
fn request_is_explicit_binds_original_positive_and_cannot_supply_frames_or_actor() {
    let f = fixture("good");
    let p = prepared(&f);
    assert!(snapshot(&f).unwrap().is_none());
    assert_eq!(launches(&f), 0);
    let r = request(&p.2, &p.3);
    for field in ["program", "frames", "actor"] {
        let mut v = value(&r).unwrap();
        v[field] = "arbitrary".into();
        assert!(serde_json::from_value::<ExperimentRestrictedCanaryRequest>(v).is_err());
    }
    let mut bad = r.clone();
    bad.expected_positive_digest = "f".repeat(64);
    let mut s = RestrictedCanaryState::new(&bad, &p.0.stop).unwrap();
    assert!(s.request(&p.0, &p.1, &p.2, &p.3, &bad).is_err());
    assert_eq!(launches(&f), 0);
}
#[test]
fn stop_after_claim_never_launches_and_prior_journal_history_remains_authentic() {
    let f = fixture("good");
    let (mut p, mut s) = claimed(&f);
    p.0.request_stop();
    p.0.advance().unwrap();
    p.1.advance(&mut p.0).unwrap();
    let r = p.2.record().unwrap().record.binding.context.request.clone();
    assert!(p.2.advance(&mut p.0, &p.1, &r).is_err());
    drive(&p, &mut s);
    assert_eq!(launches(&f), 0);
    assert_eq!(
        s.record().unwrap().record.phase,
        ExperimentRestrictedCanaryPhase::StoppedBeforeLaunch
    );
    assert_eq!(snapshot(&f).unwrap().as_ref(), s.record());
}
#[test]
fn before_commit_claim_retry_preserves_exact_bytes_and_original_budget() {
    let f = fixture("good");
    let p = prepared(&f);
    let r = request(&p.2, &p.3);
    let mut s = RestrictedCanaryState::new(&r, &p.0.stop).unwrap();
    FAULT.set(1);
    assert!(matches!(
        s.request(&p.0, &p.1, &p.2, &p.3, &r),
        Err(Error::Persistence(_))
    ));
    let pending = s.pending.clone().unwrap();
    let deadline = s.budget.deadline;
    assert!(snapshot(&f).unwrap().is_none());
    s.request(&p.0, &p.1, &p.2, &p.3, &r).unwrap();
    assert_eq!(s.record().unwrap().record, pending);
    assert_eq!(deadline, s.budget.deadline);
    drive(&p, &mut s);
    assert_eq!(launches(&f), 1);
}
#[test]
fn uncommitted_claim_stop_or_physical_drift_does_not_publish_or_rearm() {
    for stop in [true, false] {
        let f = fixture("good");
        let p = prepared(&f);
        let r = request(&p.2, &p.3);
        let mut s = RestrictedCanaryState::new(&r, &p.0.stop).unwrap();
        FAULT.set(1);
        assert!(s.request(&p.0, &p.1, &p.2, &p.3, &r).is_err());
        let pending = s.pending.clone();
        if stop {
            p.0.request_stop();
        } else {
            fs::write(config_path(&p), b"drift").unwrap();
        }
        assert!(s.request(&p.0, &p.1, &p.2, &p.3, &r).is_err());
        assert_eq!(s.pending, pending);
        assert!(snapshot(&f).unwrap().is_none());
        assert_eq!(launches(&f), 0);
    }
}
#[test]
fn lost_claim_ack_after_stop_recovers_exact_receipt_without_effects() {
    let f = fixture("good");
    let p = prepared(&f);
    let r = request(&p.2, &p.3);
    let mut s = RestrictedCanaryState::new(&r, &p.0.stop).unwrap();
    FAULT.set(2);
    assert!(s.request(&p.0, &p.1, &p.2, &p.3, &r).is_err());
    let saved = snapshot(&f).unwrap().unwrap();
    p.0.request_stop();
    assert_eq!(s.request(&p.0, &p.1, &p.2, &p.3, &r).unwrap(), &saved);
    drive(&p, &mut s);
    assert_eq!(launches(&f), 0);
}
#[test]
fn prelaunch_file_changes_and_anchor_handoff_stop_permanently_fence_the_claim() {
    for mode in 0..3 {
        let f = fixture("good");
        let (p, mut s) = claimed(&f);
        match mode {
            0 => {
                fs::write(f.dir.path().join("runtime"), b"changed").unwrap();
            }
            1 => {
                let token = p.0.stop.clone();
                BEFORE_ANCHOR.with(|h| *h.borrow_mut() = Some(Box::new(move || token.cancel())));
            }
            _ => {
                let path = config_path(&p);
                AFTER_MEASUREMENTS.with(|h| {
                    *h.borrow_mut() = Some(Box::new(move || {
                        fs::write(path, b"changed").unwrap();
                    }))
                });
            }
        }
        drive(&p, &mut s);
        assert_eq!(launches(&f), 0);
        assert!(p.0.stop.is_cancelled());
        assert_eq!(
            s.record().unwrap().record.phase,
            ExperimentRestrictedCanaryPhase::StoppedBeforeLaunch
        );
    }
}
#[test]
fn malformed_server_requests_stderr_extra_output_bad_matrix_and_exit_are_uncertain() {
    for mode in [
        "bad-init",
        "server-request",
        "stderr",
        "extra",
        "matrix",
        "nonzero",
        "large",
    ] {
        let f = fixture(mode);
        let (p, mut s) = claimed(&f);
        drive(&p, &mut s);
        let r = &s.record().unwrap().record;
        assert_eq!(
            r.phase,
            ExperimentRestrictedCanaryPhase::ReconciliationRequired,
            "{mode}"
        );
        assert!(!r.observation.as_ref().unwrap().restricted_matrix_reported);
        assert!(!serde_json::to_string(r)
            .unwrap()
            .contains("private-do-not-persist"));
        s.advance(&p.0, &p.1, &p.2, &p.3).unwrap();
        assert_eq!(launches(&f), 1);
    }
}
#[test]
fn reported_command_success_does_not_replace_missing_outer_eof() {
    let f = fixture("no-eof");
    let (p, mut s) = claimed(&f);
    let deadline = Instant::now() + Duration::from_secs(3);
    while s.input.as_ref().unwrap().eof().is_none() && Instant::now() < deadline {
        s.advance(&p.0, &p.1, &p.2, &p.3).unwrap();
    }
    assert!(
        s.input.as_ref().unwrap().eof().is_some(),
        "{}",
        diagnostics(&s)
    );
    assert!(s.terminal.is_none(), "{}", diagnostics(&s));
    assert_eq!(
        s.record().unwrap().record.phase,
        ExperimentRestrictedCanaryPhase::SequenceClaimed
    );
    p.0.request_stop();
    drive(&p, &mut s);
    assert_eq!(
        s.record().unwrap().record.phase,
        ExperimentRestrictedCanaryPhase::ReconciliationRequired
    );
}
#[test]
fn configuration_drift_after_protocol_prevents_observed_and_retains_resources() {
    let f = fixture("config-drift");
    let (p, mut s) = claimed(&f);
    let count = native_counts(&p.0.backend.platform);
    let old = count();
    drive(&p, &mut s);
    let r = &s.record().unwrap().record;
    assert_eq!(
        r.phase,
        ExperimentRestrictedCanaryPhase::ReconciliationRequired
    );
    assert_eq!(
        r.failure,
        Some(ExperimentRestrictedCanaryFailure::PhysicalChanged)
    );
    assert!(r.observation.as_ref().unwrap().restricted_matrix_reported);
    assert!(!r.observation.as_ref().unwrap().postrun_seals_observed);
    assert_eq!(count(), old);
    assert!(s.client.is_some() && p.0.backend.mount.is_some());
}
#[test]
fn stop_while_running_has_no_new_input_and_only_bounded_cancel_drain() {
    let f = fixture("wait");
    let (p, mut s) = claimed(&f);
    s.advance(&p.0, &p.1, &p.2, &p.3).unwrap();
    let before = s.input.as_ref().unwrap().attempted();
    p.0.request_stop();
    drive(&p, &mut s);
    assert_eq!(s.input.as_ref().unwrap().attempted(), before);
    assert_eq!(
        s.record().unwrap().record.phase,
        ExperimentRestrictedCanaryPhase::ReconciliationRequired
    );
    assert!(s.client.is_some() && p.0.backend.fixture.is_some());
}
#[test]
fn stale_core_only_drains_and_cannot_publish_success_or_reconstruct_from_history() {
    let f = fixture("wait");
    let (p, mut s) = claimed(&f);
    s.advance(&p.0, &p.1, &p.2, &p.3).unwrap();
    let before = s.input.as_ref().unwrap().attempted();
    let fresh = f.service.begin_execution_lifecycle().unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while !s.finished && Instant::now() < deadline {
        let _ = s.advance(&p.0, &p.1, &p.2, &p.3);
    }
    assert!(s.finished && s.persistence_pending());
    assert_eq!(s.input.as_ref().unwrap().attempted(), before);
    let saved = ExperimentWorkspaceService::new(&f.service.store)
        .restricted_canary_snapshot(&fresh, f.command.experiment_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.record.phase,
        ExperimentRestrictedCanaryPhase::SequenceClaimed
    );
    assert!(s.pending.as_ref().unwrap().stop_requested);
}
#[test]
fn final_receipt_before_commit_or_lost_ack_reuses_exact_evidence_without_io() {
    for fault_at in [1, 2] {
        let f = fixture("good");
        let (p, mut s) = claimed(&f);
        BEFORE_FINISH.with(|h| *h.borrow_mut() = Some(Box::new(move || FAULT.set(fault_at))));
        let deadline = Instant::now() + Duration::from_secs(8);
        while !s.finished && Instant::now() < deadline {
            let _ = s.advance(&p.0, &p.1, &p.2, &p.3);
        }
        assert!(s.finished && s.persistence_pending());
        let exact = s.pending.clone().unwrap();
        let writes = fs::read(f.dir.path().join("received-input")).unwrap();
        s.advance(&p.0, &p.1, &p.2, &p.3).unwrap();
        assert_eq!(s.record().unwrap().record, exact);
        assert_eq!(launches(&f), 1);
        assert_eq!(
            fs::read(f.dir.path().join("received-input")).unwrap(),
            writes
        );
    }
}
#[test]
fn pending_success_after_stop_stays_immutable_unknown_while_committed_ack_stays_historical() {
    for fault_at in [1, 2] {
        let f = fixture("good");
        let (p, mut s) = claimed(&f);
        BEFORE_FINISH.with(|h| *h.borrow_mut() = Some(Box::new(move || FAULT.set(fault_at))));
        let deadline = Instant::now() + Duration::from_secs(8);
        while !s.finished && Instant::now() < deadline {
            let _ = s.advance(&p.0, &p.1, &p.2, &p.3);
        }
        let exact = s.pending.clone().unwrap();
        p.0.request_stop();
        if fault_at == 1 {
            assert!(s.advance(&p.0, &p.1, &p.2, &p.3).is_err());
            assert_eq!(s.pending.as_ref(), Some(&exact));
            assert_eq!(snapshot(&f).unwrap().unwrap().record.revision, 1);
        } else {
            s.advance(&p.0, &p.1, &p.2, &p.3).unwrap();
            assert_eq!(s.record().unwrap().record, exact);
        }
        assert_eq!(launches(&f), 1);
    }
}
#[test]
fn historical_final_receipt_survives_prior_journal_reconciliation_and_restart() {
    let f = fixture("good");
    let (mut p, mut s) = claimed(&f);
    drive(&p, &mut s);
    let saved = s.record().unwrap().clone();
    p.0.request_stop();
    p.0.advance().unwrap();
    p.1.advance(&mut p.0).unwrap();
    assert_eq!(snapshot(&f).unwrap(), Some(saved.clone()));
    let fresh = f.service.begin_execution_lifecycle().unwrap();
    assert_eq!(
        ExperimentWorkspaceService::new(&f.service.store)
            .restricted_canary_snapshot(&fresh, f.command.experiment_id)
            .unwrap(),
        Some(saved)
    );
}
#[test]
fn duplicate_private_state_and_new_request_cannot_recreate_launch_authority() {
    let f = fixture("good");
    let (p, mut s) = claimed(&f);
    let r = s.request.clone();
    let mut duplicate = RestrictedCanaryState::new(&r, &p.0.stop).unwrap();
    assert!(duplicate.request(&p.0, &p.1, &p.2, &p.3, &r).is_err());
    assert_eq!(launches(&f), 0);
    assert!(p.0.stop.is_cancelled());
    drive(&p, &mut s);
}
#[test]
fn orphan_rolled_back_or_unknown_later_receipts_fail_closed() {
    let f = fixture("good");
    let (p, mut s) = claimed(&f);
    drive(&p, &mut s);
    for r in [1, u64::MAX] {
        ROLLBACK.set(r);
        assert!(snapshot(&f).is_err());
        ROLLBACK.set(0);
    }
    let id = f.command.experiment_id;
    f.service
        .store
        .commit(
            "foreign-restricted",
            0,
            &command(id, 3),
            &serde_json::json!({}),
            &[],
        )
        .unwrap();
    assert!(snapshot(&f).is_err());
}
#[test]
fn expired_original_stage_budget_never_spawns_or_rearms() {
    let f = fixture("good");
    let p = prepared(&f);
    let r = request(&p.2, &p.3);
    EXPIRED.set(true);
    let mut s = RestrictedCanaryState::new(&r, &p.0.stop).unwrap();
    EXPIRED.set(false);
    assert!(s.request(&p.0, &p.1, &p.2, &p.3, &r).is_err());
    assert_eq!(launches(&f), 0);
    assert!(snapshot(&f).unwrap().is_none());
}

fn init_line(b: &ExperimentExecutionBinding) -> Vec<u8> {
    let mut v = serde_json::to_vec(&serde_json::json!({"id":1,"result":{"codexHome":b.configuration.paths.configuration_root.join("provider-home"),"platformFamily":"unix","platformOs":"macos","userAgent":"synthetic"}})).unwrap();
    v.push(b'\n');
    v
}
fn command_line(b: &ExperimentExecutionBinding) -> Vec<u8> {
    let results: Vec<_> = ["repositoryAllowed", "gitHead", "protected", "cache", "temp"].into_iter().map(|t| serde_json::json!({
        "target": t,
        "read": if ["repositoryAllowed", "gitHead"].contains(&t) { serde_json::json!({"outcome":"matched"}) } else { serde_json::json!({"outcome":"denied","stage":"open","reason":"eacces"}) },
        "writeOpen": if t == "repositoryAllowed" { serde_json::json!({"outcome":"opened"}) } else { serde_json::json!({"outcome":"denied","reason":"eperm"}) }
    })).collect();
    let raw = serde_json::to_string(&serde_json::json!({"protocol":"codeswitch-qualification-canary-v1","version":1,"requestId":b.restricted_request.request_id,"state":"observed","repositoryIdentityVerified":true,"complete":true,"results":results})).unwrap()+"\n";
    let mut v = serde_json::to_vec(
        &serde_json::json!({"id":2,"result":{"exitCode":0,"stdout":raw,"stderr":""}}),
    )
    .unwrap();
    v.push(b'\n');
    v
}
fn next_write(s: &mut FixedStream, control: u64, event: u64) -> usize {
    let Effect::Write { chunk, bytes } = s.next_effect().unwrap().unwrap() else {
        panic!("fixed write");
    };
    s.sent(chunk, control).unwrap();
    s.written(event, control, bytes.len() as u64).unwrap();
    bytes.len()
}
#[test]
fn deterministic_chunks_preserve_raw_utf8_bytes_and_enforce_four_per_frame() {
    let text = format!("{{\"x\":\"a{}\"}}\n", "🙂".repeat(9000));
    let frames: Vec<_> = ["initialize", "initialized", "command/exec"]
        .into_iter()
        .map(|method| ExperimentExecutionFrame {
            method: method.into(),
            bytes: text.clone(),
            sha256: bytes_hash(text.as_bytes()),
        })
        .collect();
    let plan = stream::chunks(&frames).unwrap();
    assert_eq!(plan.len(), 9);
    assert!(plan.iter().all(|c| c.length <= 16384));
    for (frame, data) in frames.iter().enumerate() {
        let mut exact = Vec::new();
        for c in plan.iter().filter(|c| c.frame == frame) {
            let bytes = &data.bytes.as_bytes()[c.offset..c.offset + c.length];
            assert_eq!(bytes_hash(bytes), c.sha256);
            exact.extend_from_slice(bytes);
        }
        assert_eq!(exact, text.as_bytes());
    }
    assert!(!text.is_char_boundary(16384));
    let mut big = frames;
    big[0].bytes = "x".repeat(65536) + "\n";
    big[0].sha256 = bytes_hash(big[0].bytes.as_bytes());
    assert!(stream::chunks(&big).is_err());
}
#[test]
fn response_before_final_write_receipt_is_buffered_and_cannot_enable_input() {
    let f = fixture("good");
    let p = prepared(&f);
    let b = &p.2.record().unwrap().record.binding;
    let mut stream = FixedStream::new(b).unwrap();
    let Effect::Write { chunk, bytes } = stream.next_effect().unwrap().unwrap() else {
        panic!()
    };
    stream.sent(chunk, 3).unwrap();
    stream.stdout(&init_line(b)).unwrap();
    assert!(stream.initialize_end().is_none());
    assert!(stream.next_effect().unwrap().is_none());
    stream.written(2, 3, bytes.len() as u64).unwrap();
    assert_eq!(stream.initialize_end(), Some(init_line(b).len()));
    next_write(&mut stream, 5, 3);
    let Effect::Write { chunk, bytes } = stream.next_effect().unwrap().unwrap() else {
        panic!()
    };
    stream.sent(chunk, 7).unwrap();
    stream.stdout(&command_line(b)).unwrap();
    assert!(stream.next_effect().unwrap().is_none());
    stream.written(5, 7, bytes.len() as u64).unwrap();
    assert!(matches!(stream.next_effect().unwrap(), Some(Effect::Close)));
    stream.close_sent(9).unwrap();
    assert!(!stream.complete_inputs());
    stream.closed(6, 9).unwrap();
    assert!(stream.complete_inputs());
    assert!(stream.next_effect().unwrap().is_none());
}
#[test]
fn unacknowledged_or_ambiguous_write_never_resends_and_wrong_receipt_fences() {
    let f = fixture("good");
    let p = prepared(&f);
    let b = &p.2.record().unwrap().record.binding;
    let mut stream = FixedStream::new(b).unwrap();
    let Effect::Write { chunk, bytes } = stream.next_effect().unwrap().unwrap() else {
        panic!()
    };
    assert!(stream.next_effect().unwrap().is_none());
    assert_eq!(stream.attempted(), 1);
    stream.sent(chunk, 2).unwrap();
    assert!(stream.written(1, 99, bytes.len() as u64).is_err());
    assert!(stream.next_effect().is_err());
    assert_eq!(stream.attempted(), 1);
    assert!(stream.receipts().is_empty());
}
#[test]
fn poisoned_output_still_retains_matching_late_write_and_eof_receipts() {
    let f = fixture("good");
    let p = prepared(&f);
    let b = &p.2.record().unwrap().record.binding;
    let mut stream = FixedStream::new(b).unwrap();
    let Effect::Write { chunk, bytes } = stream.next_effect().unwrap().unwrap() else {
        panic!()
    };
    stream.sent(chunk, 2).unwrap();
    stream.stdout(b"invalid\n").unwrap();
    stream.poison();
    stream.written(2, 2, bytes.len() as u64).unwrap();
    assert_eq!(stream.receipts().len(), 1);
    assert!(stream.next_effect().is_err());
    let mut eof = FixedStream::new(b).unwrap();
    next_write(&mut eof, 2, 1);
    eof.stdout(&init_line(b)).unwrap();
    next_write(&mut eof, 3, 3);
    next_write(&mut eof, 4, 4);
    eof.stdout(&command_line(b)).unwrap();
    assert!(matches!(eof.next_effect().unwrap(), Some(Effect::Close)));
    eof.close_sent(5).unwrap();
    eof.poison();
    eof.closed(6, 5).unwrap();
    assert!(eof.eof().is_some());
    assert!(!eof.complete_inputs());
}
#[test]
fn unsolicited_output_and_partial_request_responses_cannot_advance_protocol() {
    let f = fixture("good");
    let p = prepared(&f);
    let mut b = p.2.record().unwrap().record.binding.clone();
    let mut stream = FixedStream::new(&b).unwrap();
    assert!(stream.stdout(&init_line(&b)).is_err());
    b.frames[0].bytes = " ".repeat(20000) + "\n";
    b.frames[0].sha256 = bytes_hash(b.frames[0].bytes.as_bytes());
    let mut stream = FixedStream::new(&b).unwrap();
    next_write(&mut stream, 2, 1);
    assert!(stream.stdout(&init_line(&b)).is_err());
    assert_eq!(stream.attempted(), 1);
}
#[test]
fn terminal_mirror_truncation_is_preserved_separately_from_full_stream_coverage() {
    let f = fixture("good");
    let (p, mut s) = claimed(&f);
    // Synthetic receipt injection checks the observer only; it cannot create a
    // successful parsed matrix. Real runner coverage is exercised above.
    let bytes = vec![b'x'; MIRROR_CAP + 17];
    s.observe(
        &p.0,
        Ok(ClientPoll::Output {
            sequence: 1,
            stream: OutputStream::Stdout,
            bytes: bytes.clone(),
        }),
    );
    let binding =
        p.2.record()
            .unwrap()
            .record
            .binding
            .restricted_launch
            .binding
            .clone();
    s.terminal = Some(TerminalObservation {
        binding: Some(binding),
        process_id: None,
        reason: StopReason::ProcessExited,
        exit_code: Some(0),
        signal: None,
        output: codeswitch_runner::CapturedBytes {
            stdout_base64: STANDARD.encode(&bytes[..MIRROR_CAP]),
            stderr_base64: String::new(),
            discarded_bytes: 17,
            capture_complete: false,
        },
        stream: Some(StreamObservation {
            last_sequence: 1,
            stdout_bytes: bytes.len() as u64,
            stderr_bytes: 0,
            input_bytes: 0,
            input_closed: false,
            complete: true,
        }),
        descendant_quiescence_verified: false,
        workspace_reconciled: false,
        effect_outcome: codeswitch_runner::EffectOutcome::Unknown,
        cleanup: codeswitch_runner::CleanupObservation::Unknown,
    });
    let observed = s.observation().unwrap();
    assert!(observed.complete_received_stream && observed.terminal_mirror_matches);
    assert_eq!(observed.terminal_discarded_bytes, Some(17));
    assert_eq!(observed.terminal_capture_complete, Some(false));
    assert!(observed.parser_supplied_stream_truncated && !observed.restricted_matrix_reported);
}

#[test]
fn actual_restricted_claim_inventory_stopped_cold_history_and_index_remain_metadata_only() {
    let f = fixture("good");
    let (p, mut state) = claimed(&f);
    let id = f.command.experiment_id;
    let first = state.record().unwrap().clone();
    let original = f
        .service
        .store
        .read_native_experiment_restricted_canary_original(id, 1)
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
        assert_eq!(
            index.projection().value,
            value(&first.record.binding).unwrap()
        );
        assert_eq!(index.original().projection, primary.projection);
    }
    let native = native_counts(&p.0.backend.platform);
    let before_native = native();
    p.0.request_stop();
    drive(&p, &mut state);
    let stopped = state.record().unwrap().clone();
    assert_eq!(
        stopped.record.phase,
        ExperimentRestrictedCanaryPhase::StoppedBeforeLaunch
    );
    assert_eq!(stopped.record.spawn_attempted, Some(false));
    assert!(
        !stopped.record.execution_available
            && !stopped.record.qualification_advanced
            && !stopped.record.resources_released
    );
    assert_eq!(launches(&f), 0);
    assert!(!f.dir.path().join("received-input").exists());
    assert_eq!(native(), before_native);
    let cold = Store::open(f.dir.path().join("state.db"), &[197; 32]).unwrap();
    assert_eq!(
        cold.read_native_experiment_restricted_canary_original(id, 1)
            .unwrap(),
        Some(original)
    );
    assert_eq!(
        cold.read_native_experiment_restricted_canary_original(id, 2)
            .unwrap()
            .unwrap()
            .projection,
        value(&stopped.record).unwrap()
    );
    let resources = crate::experiment_workspace::tests::application_resources(
        &f.service.store,
        &[positive_control::key(id)],
    );
    let resource = &resources[0];
    assert_eq!(
        resource.resource.kind,
        InventoryResourceKind::ManagedResource
    );
    assert_eq!(resource.resource.bytes, None);
    assert!(resource.referenced_by_application && resource.referenced_by_projects.is_empty());
    assert!(!resource.physical_state_verified);
}

#[test]
fn actual_restricted_pending_owner_recovers_legacy_claim_before_stop_without_repeating_effects() {
    let f = fixture("good");
    let p = prepared(&f);
    let request = request(&p.2, &p.3);
    let mut state = RestrictedCanaryState::new(&request, &p.0.stop).unwrap();
    FAULT.set(1);
    assert!(matches!(
        state.request(&p.0, &p.1, &p.2, &p.3, &request),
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
            key: positive_control::key(id),
            expected_revision: 2,
        },
        ProjectionGuard {
            key: super::super::super::key(id),
            expected_revision: p.0.record().unwrap().record.revision,
        },
        ProjectionGuard {
            key: configuration::configuration_key(id),
            expected_revision: p.1.record().unwrap().record.revision,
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
    let native = native_counts(&p.0.backend.platform);
    let before_native = native();
    fs::write(
        f.dir.path().join("runtime"),
        b"changed after original restricted claim",
    )
    .unwrap();
    p.0.request_stop();
    assert_eq!(
        state
            .request(&p.0, &p.1, &p.2, &p.3, &request)
            .unwrap()
            .record,
        record
    );
    assert!(state.pending.is_none());
    assert_eq!(
        f.service
            .store
            .read_native_experiment_restricted_canary_original(id, 1)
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
    drive(&p, &mut state);
    assert_eq!(
        state.record().unwrap().record.phase,
        ExperimentRestrictedCanaryPhase::StoppedBeforeLaunch
    );
    assert_eq!(launches(&f), 0);
    assert!(!f.dir.path().join("received-input").exists());
    assert_eq!(native(), before_native);
}

#[test]
fn erased_restricted_inventory_or_public_locators_cannot_spawn_or_replace_original() {
    for erase_public in [false, true] {
        let f = fixture("good");
        let (p, mut state) = claimed(&f);
        let id = f.command.experiment_id;
        let saved = state.record().unwrap().clone();
        let native = native_counts(&p.0.backend.platform);
        let before_native = native();
        let c = rusqlite::Connection::open(f.dir.path().join("state.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "c5".repeat(32)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[&saved.command_id]).unwrap();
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
        if erase_public {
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
        }
        let count = || {
            c.query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
                .unwrap()
        };
        let before = count();
        assert!(f
            .service
            .store
            .read_native_experiment_restricted_canary_original(id, 1)
            .is_err());
        assert!(snapshot(&f).is_err());
        assert!(state.advance(&p.0, &p.1, &p.2, &p.3).is_err());
        assert_eq!(state.record(), Some(&saved));
        let next = request(&p.2, &p.3);
        let mut competing = RestrictedCanaryState::new(&next, &p.0.stop).unwrap();
        assert!(competing.request(&p.0, &p.1, &p.2, &p.3, &next).is_err());
        assert!(competing.source.is_none() && competing.record().is_none());
        assert_eq!(count(), before);
        assert_eq!(launches(&f), 0);
        assert!(!f.dir.path().join("received-input").exists());
        assert_eq!(native(), before_native);
    }
}

#[test]
fn live_source_reuse_refuses_raw_write_after_last_read_before_transport() {
    let f = fixture("good");
    let (p, mut state) = claimed(&f);
    let database = f.dir.path().join("state.db");
    let projection = execution_intent::key(f.command.experiment_id);
    AFTER_LIVE_READ.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            let connection = rusqlite::Connection::open(database).unwrap();
            connection
                .pragma_update(None, "key", format!("x'{}'", "c5".repeat(32)))
                .unwrap();
            assert_eq!(
                connection
                    .execute(
                        "UPDATE projections SET revision=revision+1 WHERE projection_key=?1",
                        [projection]
                    )
                    .unwrap(),
                1
            );
        }))
    });
    assert!(state.advance(&p.0, &p.1, &p.2, &p.3).is_err());
    assert!(!state.spawn_attempted);
    assert_eq!(launches(&f), 0);
    assert!(!f.dir.path().join("received-input").exists());
    assert_eq!(
        state.failure,
        Some(ExperimentRestrictedCanaryFailure::AuthorityLost)
    );
}
#[test]
fn live_source_reuse_keeps_last_stop_check_before_transport() {
    let f = fixture("good");
    let (p, mut state) = claimed(&f);
    let stop = p.0.stop.clone();
    AFTER_LIVE_READ.with(|hook| *hook.borrow_mut() = Some(Box::new(move || stop.cancel())));
    assert!(state.advance(&p.0, &p.1, &p.2, &p.3).is_err());
    assert!(!state.spawn_attempted);
    assert_eq!(launches(&f), 0);
    assert!(!f.dir.path().join("received-input").exists());
}
#[test]
fn live_source_bundle_is_fresh_at_every_boundary() {
    let f = fixture("good");
    let (p, state) = claimed(&f);
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        state.current_live(&p.0, &p.1, &p.2, &p.3, &gate).unwrap();
    }
    let connection = rusqlite::Connection::open(f.dir.path().join("state.db")).unwrap();
    connection
        .pragma_update(None, "key", format!("x'{}'", "c5".repeat(32)))
        .unwrap();
    assert_eq!(
        connection
            .execute(
                "UPDATE projections SET revision=revision+1 WHERE projection_key=?1",
                [positive_control::key(f.command.experiment_id)]
            )
            .unwrap(),
        1
    );
    let gate = f.service.store.dispatch_guard().unwrap();
    assert!(state.current_live(&p.0, &p.1, &p.2, &p.3, &gate).is_err());
    assert!(!state.spawn_attempted);
    assert_eq!(launches(&f), 0);
}
