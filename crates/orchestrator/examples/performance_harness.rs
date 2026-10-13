//! Offline encrypted-backend benchmark. No providers, Keychain, GUI or qualification.
//! Usage: performance_harness --output NEW_DIRECTORY [--events 10000] [--iterations 100]
//! The public, nonsecret fixture key below is suitable only for this disposable dataset.
use codeswitch_orchestrator::{
    admission::AdmissionService,
    context::{ContextEvidence, ContextPackage, ContextPhase, OmissionReason},
    context_preview::ContextPreviewRequest,
    execution::ExecutionAuthority,
    service::{projects::ProjectEvidenceRequest, CoordinatorService},
    simulation_commands::{SimulationOperation, SimulationRequest},
    Actor, AppSnapshot, Command, Operation, Provider,
};
use codeswitch_storage::Store;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const KEY: [u8; 32] = [0x50; 32];
const WARMUPS: usize = 5;
const CONTEXT_BYTES: usize = 128 * 1024;
const SETUP_LIMIT: Duration = Duration::from_secs(30 * 60);
const TOTAL_LIMIT: Duration = Duration::from_secs(60 * 60);

struct Options {
    output: PathBuf,
    events: usize,
    iterations: usize,
}

impl Options {
    fn parse() -> Result<Self> {
        let mut args = std::env::args().skip(1);
        let mut output = None;
        let mut events = 10_000;
        let mut iterations = 100;
        let mut seen = BTreeSet::new();
        while let Some(flag) = args.next() {
            require(seen.insert(flag.clone()), "duplicate argument")?;
            let value = args.next().ok_or("each flag requires a value")?;
            match flag.as_str() {
                "--output" => output = Some(PathBuf::from(value)),
                "--events" => events = value.parse()?,
                "--iterations" => iterations = value.parse()?,
                _ => return Err(format!("unknown argument: {flag}").into()),
            }
        }
        require((4..=10_000).contains(&events), "events must be 4..10000")?;
        require(
            (20..=200).contains(&iterations),
            "iterations must be 20..200",
        )?;
        Ok(Self {
            output: output.ok_or("--output NEW_DIRECTORY is required")?,
            events,
            iterations,
        })
    }
}

fn require(ok: bool, message: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(message.into())
    }
}

fn ns(duration: Duration) -> Result<u64> {
    Ok(duration.as_nanos().try_into()?)
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn fresh_file(path: &Path) -> Result<File> {
    Ok(OpenOptions::new().write(true).create_new(true).open(path)?)
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut file = fresh_file(path)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}

fn private_directory(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?; // Exclusive creation; never chmod or reuse an existing directory.
    Ok(())
}

struct Run {
    started: Instant,
    phase: String,
    committed_events: usize,
    samples: File,
    metrics: Vec<Value>,
}

impl Run {
    fn deadline(&self, setup: bool) -> Result<()> {
        let limit = if setup { SETUP_LIMIT } else { TOTAL_LIMIT };
        require(
            self.started.elapsed() < limit,
            "declared run deadline exceeded",
        )
    }

    fn measure(
        &mut self,
        name: &str,
        iterations: usize,
        threshold_ns: u64,
        expected: &[u8],
        mut read: impl FnMut() -> Result<(Vec<u8>, u64)>,
    ) -> Result<()> {
        self.phase = name.into();
        eprintln!("measuring {name}: {WARMUPS} warmups + {iterations} samples");
        let mut durations = Vec::with_capacity(iterations);
        for index in 0..WARMUPS + iterations {
            self.deadline(false)?;
            // The closure reports its exact timing boundary; verification/logging are excluded.
            let call_start = Instant::now();
            let outcome = read();
            let record = match &outcome {
                Ok((bytes, elapsed)) => json!({"metric":name,"warmup":index<WARMUPS,
                    "index":index,"durationNs":elapsed,"serializedBytes":bytes.len(),
                    "exactResultMatches":bytes==expected}),
                Err(error) => json!({"metric":name,"warmup":index<WARMUPS,
                    "index":index,"failedCallIncludingUnwindNs":ns(call_start.elapsed())?,
                    "error":error.to_string()}),
            };
            serde_json::to_writer(&mut self.samples, &record)?;
            self.samples.write_all(b"\n")?;
            self.samples.flush()?;
            let (bytes, elapsed) = outcome?;
            require(
                bytes == expected,
                "read result changed or failed exact validation",
            )?;
            self.deadline(false)?;
            if index >= WARMUPS {
                durations.push(elapsed);
                if durations.len() % 25 == 0 {
                    eprintln!("measured {name}: {}/{iterations}", durations.len());
                }
            }
        }
        let mut sorted = durations.clone();
        sorted.sort_unstable();
        let p95 = sorted[(95 * sorted.len()).div_ceil(100) - 1];
        self.metrics
            .push(json!({"name":name,"samplesNs":durations,"p95Ns":p95,
            "thresholdNs":threshold_ns,"strictlyBelowThreshold":p95<threshold_ns,
            "serializedBytes":expected.len(),"serializedSha256":digest(expected)}));
        Ok(())
    }
}

fn timed_json<T: Serialize>(read: impl FnOnce() -> Result<T>) -> Result<(Vec<u8>, u64)> {
    let start = Instant::now();
    let value = read()?;
    let bytes = serde_json::to_vec(&value)?;
    let elapsed = ns(start.elapsed())?;
    Ok((bytes, elapsed))
}

fn validate_snapshot(snapshot: &AppSnapshot, events: usize) -> Result<()> {
    let team = snapshot.team.as_ref().ok_or("missing team")?;
    let conversation = format!("simulation:{}", team.id);
    require(
        snapshot.mode == "simulation" && snapshot.storage == "encrypted",
        "wrong fixture mode",
    )?;
    require(
        snapshot.events.len() == events && snapshot.revision == events as u64,
        "genuine event/revision count mismatch",
    )?;
    require(
        snapshot.deliveries.is_empty(),
        "benchmark unexpectedly delivered context",
    )?;
    require(
        team.supervisor.generation == (events - 2) as u64,
        "supervisor generation mismatch",
    )?;
    let mut ids = BTreeSet::new();
    for (index, event) in snapshot.events.iter().enumerate() {
        require(
            ids.insert(&event.id)
                && event.simulation
                && event.sequence == (index + 1) as u64
                && event.source_revision == Some((index + 1) as u64),
            "invalid original evidence",
        )?;
        require(
            if index == 0 {
                event.team_id.is_none() && event.conversation_id.is_none()
            } else {
                event.team_id.as_ref() == Some(&team.id)
                    && event.conversation_id.as_ref() == Some(&conversation)
            },
            "event crossed the original team/conversation",
        )?;
    }
    Ok(())
}

fn validate_context(package: &ContextPackage, snapshot: &AppSnapshot) -> Result<Value> {
    let manifest = &package.manifest;
    let binding = &manifest.binding;
    let project = snapshot.project.as_ref().ok_or("missing project")?;
    let team = snapshot.team.as_ref().ok_or("missing team")?;
    require(
        binding.phase == ContextPhase::Simulation
            && binding.simulation
            && binding.project_id == project.id
            && binding.team_id == team.id
            && binding.conversation_id == format!("simulation:{}", team.id)
            && binding.recipient_id == team.supervisor.id
            && binding.supervisor_generation == team.supervisor.generation
            && binding.source_revision == snapshot.revision
            && binding.evidence_watermark == snapshot.events.len() as u64
            && binding.assignment_id.is_none()
            && binding.assignment_generation.is_none()
            && binding.account_binding_id.is_none()
            && binding.account_generation.is_none()
            && binding.workspace_id.is_none()
            && binding.workspace_generation.is_none()
            && binding.policy_revision == 0
            && binding.approved_plan_revision == team.plan.revision,
        "context binding differs from the original simulation",
    )?;
    require(
        manifest.max_bytes == CONTEXT_BYTES
            && manifest.actual_bytes == package.provider_input.len()
            && manifest.actual_bytes <= CONTEXT_BYTES
            && manifest.delivery_status == "notDelivered"
            && manifest.token_count.is_none(),
        "context size or delivery claim is invalid",
    )?;
    let source: BTreeMap<_, _> = snapshot
        .events
        .iter()
        .skip(1)
        .map(|event| (event.id.as_str(), event.sequence))
        .collect();
    let mut accounted = BTreeSet::new();
    for id in &manifest.included_event_ids {
        require(
            source.contains_key(id.as_str()) && accounted.insert(id.as_str()),
            "invalid included ID",
        )?;
    }
    for omission in &manifest.omissions {
        require(
            source.get(omission.event_id.as_str()) == Some(&omission.sequence)
                && accounted.insert(omission.event_id.as_str())
                && omission.reason == OmissionReason::SizeBudget,
            "invalid or duplicated omission",
        )?;
    }
    require(
        accounted == source.keys().copied().collect(),
        "incomplete context source accounting",
    )?;
    let envelope: Value = serde_json::from_str(&package.provider_input)?;
    let included = envelope["evidence"]
        .as_array()
        .ok_or("missing provider evidence")?;
    require(!included.is_empty(), "context omitted all fixture evidence")?;
    if snapshot.events.len() == 10_000 {
        require(
            !manifest.omissions.is_empty(),
            "full fixture did not exercise omissions",
        )?;
    }
    for wire in included {
        let id = wire["eventId"]
            .as_str()
            .ok_or("missing included identity")?;
        let original = snapshot
            .events
            .iter()
            .find(|event| event.id == id)
            .ok_or("included evidence has no original source")?;
        let expected = ContextEvidence {
            event_id: original.id.clone(),
            project_id: project.id.clone(),
            conversation_id: original
                .conversation_id
                .clone()
                .ok_or("missing original conversation")?,
            actor_id: original.actor_id.clone(),
            sequence: original.sequence,
            source_revision: original
                .source_revision
                .ok_or("missing original revision")?,
            kind: original.kind,
            title: original.title.clone(),
            detail: original.detail.clone(),
            simulation: original.simulation,
            required: original.required_context,
            priority: 0,
        };
        require(
            *wire == serde_json::to_value(expected)?,
            "included evidence differs from original source",
        )?;
    }
    let wire_ids: Vec<_> = included.iter().map(|v| v["eventId"].as_str()).collect();
    let manifest_ids: Vec<_> = manifest
        .included_event_ids
        .iter()
        .map(|id| Some(id.as_str()))
        .collect();
    require(
        wire_ids == manifest_ids
            && envelope["binding"] == serde_json::to_value(binding)?
            && envelope["omittedCount"] == json!(manifest.omissions.len()),
        "provider bytes differ from manifest",
    )?;
    let hash_input = serde_json::to_vec(&(
        &package.provider_input,
        &manifest.omissions,
        manifest.max_bytes,
    ))?;
    require(
        digest(&hash_input) == manifest.content_hash,
        "context manifest hash mismatch",
    )?;
    Ok(
        json!({"sourceEvents":source.len(),"includedEvents":manifest.included_event_ids.len(),
        "omittedEvents":manifest.omissions.len(),"providerInputBytes":manifest.actual_bytes,
        "providerInputSha256":digest(package.provider_input.as_bytes()),"manifestHash":manifest.content_hash,
        "deliveryStatus":manifest.delivery_status,"binding":binding}),
    )
}

// Full public replay plus public authority snapshots detect logical changes outside timers.
fn logical_fingerprint(database: &Path, snapshot: &AppSnapshot) -> Result<String> {
    let store = Store::open(database, &KEY)?;
    store.integrity_check()?;
    let project = snapshot.project.as_ref().ok_or("missing project")?;
    let mut hasher = Sha256::new();
    let mut after = 0;
    let mut count = 0;
    loop {
        let page = store.replay(&project.id, after, 1000)?;
        if page.is_empty() {
            break;
        }
        for record in page {
            require(
                record.kind == "evidence"
                    && record.project_id == project.id
                    && record.sequence > after,
                "unexpected persisted project record",
            )?;
            require(
                count < snapshot.events.len()
                    && record.payload == serde_json::to_value(&snapshot.events[count])?,
                "persisted evidence mismatch",
            )?;
            after = record.sequence;
            hasher.update(serde_json::to_vec(&record)?);
            count += 1;
        }
    }
    require(
        count == snapshot.events.len(),
        "persisted event count mismatch",
    )?;
    let execution = ExecutionAuthority::new(&store).snapshot()?;
    let admission = AdmissionService::new(&store).snapshot()?;
    require(
        execution.runs.is_empty()
            && execution.check_runs.is_empty()
            && execution.supervisor_runs.is_empty()
            && admission.attempts.is_empty()
            && admission.profiles.is_empty()
            && admission.policies.is_empty()
            && admission.account_limits.is_empty()
            && admission.acknowledgments.is_empty(),
        "benchmark unexpectedly created execution/admission authority",
    )?;
    hasher.update(serde_json::to_vec(&execution)?);
    hasher.update(serde_json::to_vec(&admission)?);
    Ok(format!("{:x}", hasher.finalize()))
}

fn benchmark(options: &Options, run: &mut Run) -> Result<Value> {
    let database = options.output.join("fixture.db");
    let project_root = options.output.join("project");
    private_directory(&project_root)?;
    let root = fs::canonicalize(&project_root)?;
    let service = CoordinatorService::new(Store::open(&database, &KEY)?);
    let session = service.begin_execution_lifecycle()?;
    let seed_start = Instant::now();
    let mut snapshot = service.snapshot()?;
    for index in 0..options.events {
        run.deadline(true)?;
        let operation = match index {
            0 => Operation::CreateProject {
                name: "Offline performance fixture".into(),
                root_path: root.to_str().ok_or("fixture path must be UTF-8")?.into(),
            },
            1 => Operation::ProposeDemoPlan {
                objective: "Measure the local simulation backend".into(),
                supervisor_provider: Provider::Codex,
                worker_providers: [Provider::Codex, Provider::Claude],
            },
            2 => Operation::ConfirmPlan,
            _ => Operation::RestartSupervisor,
        };
        let command_id = Uuid::new_v4();
        let next = if let Operation::CreateProject { .. } = operation {
            service.execute(Command {
                command_id: command_id.to_string(),
                expected_revision: snapshot.revision,
                actor: Actor::User,
                operation,
            })?
        } else {
            let operation = match operation {
                Operation::ProposeDemoPlan {
                    objective,
                    supervisor_provider,
                    worker_providers,
                } => SimulationOperation::ProposeDemoPlan {
                    objective,
                    supervisor_provider,
                    worker_providers,
                },
                Operation::ConfirmPlan => SimulationOperation::ConfirmPlan,
                Operation::RestartSupervisor => SimulationOperation::RestartSupervisor,
                _ => return Err("unexpected benchmark operation".into()),
            };
            let request = SimulationRequest {
                command_id,
                expected_revision: snapshot.revision,
                operation,
            };
            let stopped = std::sync::atomic::AtomicBool::new(false);
            let mut owner = service.prepare_simulation_command(&session, &request, &stopped)?;
            // Count all actual source inspection and dispatch costs in setup,
            // under the unchanged benchmark and original-owner deadlines.
            while !owner.complete() {
                run.deadline(true)?;
                service.advance_simulation_command(&session, &mut owner, &stopped)?;
            }
            let result = service
                .simulation_command_dispatch(&session, &mut owner, &stopped)?
                .commit()?;
            result
        };
        run.committed_events = next.events.len();
        require(
            next.events.len() == index + 1 && next.revision == (index + 1) as u64,
            "seed command did not commit exactly one event",
        )?;
        if let Some(team) = &snapshot.team {
            require(
                next.team.as_ref().map(|t| &t.id) == Some(&team.id),
                "seed replaced the original team",
            )?;
        }
        snapshot = next;
        if (index + 1) % 500 == 0 || index + 1 == options.events {
            eprintln!(
                "seeded {}/{} events in {:.2}s",
                index + 1,
                options.events,
                seed_start.elapsed().as_secs_f64()
            );
        }
        run.deadline(true)?;
    }
    let seed_ns = ns(seed_start.elapsed())?;
    validate_snapshot(&snapshot, options.events)?;
    let expected_snapshot = serde_json::to_vec(&snapshot)?;
    let before = logical_fingerprint(&database, &snapshot)?;
    run.deadline(true)?;
    let setup_ns = ns(run.started.elapsed())?;
    drop(service);

    run.measure(
        "reopenedConnectionSnapshotAndSerialization",
        options.iterations,
        2_000_000_000,
        &expected_snapshot,
        || {
            let start = Instant::now();
            let reopened = CoordinatorService::new(Store::open(&database, &KEY)?);
            let bytes = serde_json::to_vec(&reopened.snapshot()?)?;
            let elapsed = ns(start.elapsed())?; // Close/destruction is outside the measured boundary.
            Ok((bytes, elapsed))
        },
    )?;
    let service = CoordinatorService::new(Store::open(&database, &KEY)?);
    run.measure(
        "warmSnapshotAndSerialization",
        options.iterations,
        2_000_000_000,
        &expected_snapshot,
        || timed_json(|| Ok(service.snapshot()?)),
    )?;
    let project_id = Uuid::parse_str(&snapshot.project.as_ref().ok_or("missing project")?.id)?;
    let mut search_results = Vec::new();
    for (label, query, title, expected_count) in [
        (
            "broad",
            "recovered",
            "Supervisor recovered",
            (options.events - 3).min(100),
        ),
        ("rare", "registered", "Project registered", 1),
        ("missing", "codeswitchmissingbenchmarkterm", "", 0),
    ] {
        let request = ProjectEvidenceRequest {
            expected_project_id: project_id,
            expected_project_revision: snapshot.revision,
            query: query.into(),
        };
        let view = service.project_evidence(&session, &request)?;
        require(
            view.project_id == project_id
                && view.project_revision == snapshot.revision
                && view.events.len() == expected_count,
            "scoped search count/binding mismatch",
        )?;
        let mut ids = BTreeSet::new();
        for event in &view.events {
            let original = snapshot
                .events
                .iter()
                .find(|v| v.id == event.id)
                .ok_or("search returned foreign event")?;
            require(
                ids.insert(&event.id)
                    && event.title == title
                    && event.simulation
                    && serde_json::to_vec(event)? == serde_json::to_vec(original)?,
                "search returned altered/duplicate evidence",
            )?;
        }
        let bytes = serde_json::to_vec(&view)?;
        search_results.push(
            json!({"label":label,"query":query,"count":view.events.len(),
            "eventIds":view.events.iter().map(|e| &e.id).collect::<Vec<_>>(),"limit":100}),
        );
        run.measure(
            &format!("projectEvidence{label}"),
            options.iterations,
            300_000_000,
            &bytes,
            || timed_json(|| Ok(service.project_evidence(&session, &request)?)),
        )?;
    }
    let request = ContextPreviewRequest {
        recipient_id: snapshot
            .team
            .as_ref()
            .ok_or("missing team")?
            .supervisor
            .id
            .clone(),
        expected_revision: snapshot.revision,
        max_bytes: CONTEXT_BYTES,
        excluded_event_ids: BTreeSet::new(),
    };
    let package = service.preview_context(&request)?;
    let context = validate_context(&package, &snapshot)?;
    let package_bytes = serde_json::to_vec(&package)?;
    run.measure(
        "previewContextRetrievalCompileAndSerialization",
        options.iterations,
        5_000_000_000,
        &package_bytes,
        || timed_json(|| Ok(service.preview_context(&request)?)),
    )?;
    run.phase = "finalValidation".into();
    require(
        serde_json::to_vec(&service.snapshot()?)? == expected_snapshot,
        "read workload changed project state",
    )?;
    require(
        logical_fingerprint(&database, &snapshot)? == before,
        "read workload changed logical evidence/authority",
    )?;
    run.deadline(false)?;
    let thresholds_met = run
        .metrics
        .iter()
        .all(|m| m["strictlyBelowThreshold"] == true);
    Ok(
        json!({"schemaVersion":1,"status":if thresholds_met {"complete"} else {"thresholdExceeded"},
        "thresholdsMet":thresholds_met,"full10000EventWorkload":options.events==10000,
        "seedEvents":options.events,"contextSourceEvents":options.events-1,
        "commands":{"createProject":1,"proposeDemoPlan":1,"confirmPlan":1,"restartSupervisor":options.events-3},
        "seedNs":seed_ns,"setupNs":setup_ns,"totalNs":ns(run.started.elapsed())?,
        "warmupsPerMetric":WARMUPS,"measuredSamplesPerMetric":options.iterations,
        "percentile":"nearest-rank: sorted[ceil(0.95 * N) - 1]","metrics":run.metrics,
        "search":search_results,"context":context,"logicalFingerprint":before,
        "logicalStateUnchanged":true,"snapshotSha256":digest(&expected_snapshot),
        "fixtureKey":"32 public bytes of 0x50; disposable fixture only",
        "limits":{"setupSeconds":SETUP_LIMIT.as_secs(),"totalSeconds":TOTAL_LIMIT.as_secs(),
            "deadlineEnforcement":"Checked between synchronous public calls; a single blocking call cannot be preempted."},
        "timing":"Public API plus JSON serialization. Correctness checks, JSONL logging and connection destruction are excluded. Five warmups precede each metric; none are counted or substituted.",
        "scope":"Encrypted backend simulation fixture only. Reopened SQLite connection is not cold OS cache. No Keychain, process startup, application lock, IPC, GUI render, native/production context, provider inference or qualification is measured.",
        "desktopPerformanceGatesProven":false,"executionAvailable":false}),
    )
}

fn main() {
    if let Err(error) = main_result() {
        eprintln!("performance harness failed: {error}");
        std::process::exit(1);
    }
}

fn main_result() -> Result<()> {
    let options = Options::parse()?;
    private_directory(&options.output)?;
    let mut run = Run {
        started: Instant::now(),
        phase: "setup".into(),
        committed_events: 0,
        samples: fresh_file(&options.output.join("samples.jsonl"))?,
        metrics: vec![],
    };
    match benchmark(&options, &mut run) {
        Ok(report) => {
            run.samples.sync_all()?;
            write_json(&options.output.join("report.json"), &report)?;
            require(
                report["thresholdsMet"] == true,
                "one or more backend p95 thresholds exceeded",
            )?;
            eprintln!("complete: {}", options.output.join("report.json").display());
            Ok(())
        }
        Err(error) => {
            let failure = json!({"schemaVersion":1,"status":"failed","phase":run.phase,
                "error":error.to_string(),"committedEvents":run.committed_events,
                "elapsedNs":ns(run.started.elapsed())?,"completedMetrics":run.metrics,
                "partialSamples":"samples.jsonl","desktopPerformanceGatesProven":false});
            run.samples.sync_all()?;
            write_json(&options.output.join("failure.json"), &failure)?;
            Err(error)
        }
    }
}
