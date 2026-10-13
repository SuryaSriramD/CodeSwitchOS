//! Opt-in process death at actual reviewer reservation boundaries. The fixture
//! supplies synthetic dormant storage metadata, never runtime qualification.
use super::*;
use rand::{rngs::StdRng, seq::SliceRandom, SeedableRng};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};
type CampaignResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const CHILD: &str = "request_claims::reviewer_namespace::import::tests::reservation_campaign::reviewer_reservation_crash_child";
const CHILD_ENV: &str = "CODESWITCH_REVIEWER_RESERVATION_CRASH_CHILD";
const PREFIX: &str = "CODESWITCH_REVIEWER_CRASH_V1 ";
const POINTS: [&str; 7] = [
    "identity_chosen",
    "prepared_validated",
    "companions_staged",
    "root_staged",
    "before_commit",
    "committed",
    "ack_sent",
];
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    project: Uuid,
    jobs: Vec<Uuid>,
    initial: Vec<Value>,
    counts: (u64, u64, u64),
}
impl Input {
    fn spec(&self) -> ReviewerReservationSpec {
        let binding = json!({"fixture":"no runtime authority"});
        ReviewerReservationSpec {
            project: self.project,
            job: self.jobs[0],
            expected_job_revision: 1,
            expected_settings_revision: 1,
            policy_digest: format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&binding).unwrap())
            ),
            admission_binding: binding,
            core_guard: ProjectionGuard {
                key: "execution.authority.v1".into(),
                expected_revision: 1,
            },
            lifecycle_guard: ProjectionGuard {
                key: format!("project.lifecycle.v1.{}", self.project),
                expected_revision: 0,
            },
            guards: vec![],
            admission_update: ProjectionUpdate {
                key: "execution.admission.v1".into(),
                expected_revision: 1,
                value: json!({"revision":2,"reviewerCapacity":{"bounded-fixture":{"active":1,"total":1}}}),
            },
        }
    }
    fn names(&self) -> [String; 4] {
        [
            format!("learning.review.job.v1.{}", self.jobs[0]),
            format!("learning.review.quota.v1.{}", self.project),
            "learning.review.scheduler.v1".into(),
            "execution.admission.v1".into(),
        ]
    }
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Frame {
    Boundary { point: String, original: Uuid },
    Ack { original: Uuid, job: Uuid },
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Trial {
    trial: usize,
    point: String,
    original_request: Uuid,
    job: Uuid,
    received_acks: usize,
    exit_signal: i32,
    committed_before_recovery: bool,
    cold_reopens: usize,
    historical_retries: usize,
    fresh_recoveries: usize,
    reserved_attempts: usize,
    quota_reservations: usize,
    global_slot_occupied: bool,
    admission_capacity: usize,
    protected_originals: usize,
}
struct OwnedChild(Option<Child>);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
fn ensure(condition: bool, message: &str) -> CampaignResult<()> {
    if condition {
        Ok(())
    } else {
        Err(io::Error::other(message).into())
    }
}
fn write_new(path: &Path, value: &impl Serialize) -> CampaignResult<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    serde_json::to_writer(&mut file, value)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}
fn emit(frame: &Frame) -> Result<()> {
    let mut output = io::stdout().lock();
    output.write_all(PREFIX.as_bytes())?;
    serde_json::to_writer(&mut output, frame)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}
fn pause(point: &str, original: Uuid) -> Result<()> {
    emit(&Frame::Boundary {
        point: point.into(),
        original,
    })?;
    let mut permission = String::new();
    io::stdin().lock().take(64).read_line(&mut permission)?;
    if permission != "continue\n" {
        return Err(io::Error::other("Original reviewer crash parent disconnected").into());
    }
    Ok(())
}
#[test]
#[ignore = "Private child entry; invoke only through the reviewer reservation campaign"]
fn reviewer_reservation_crash_child() {
    let directory = PathBuf::from(std::env::var_os(CHILD_ENV).expect("exact fixture"));
    let input: Input =
        serde_json::from_reader(File::open(directory.join("input.json")).unwrap()).unwrap();
    let store = Store::open(directory.join("import.db"), &KEY).unwrap();
    warm_reviewer_current(&store, input.project, &input.jobs);
    crate::request_claims::reviewer_reservation::fault::arm(pause);
    let gate = store.dispatch_guard().unwrap();
    let ReviewerAttemptReservation::Fresh { claim, receipt, .. } = store
        .reserve_reviewer_attempt_with_dispatch(&gate, &input.spec())
        .unwrap()
    else {
        panic!("original child did not reserve its first attempt")
    };
    assert!(!receipt.duplicate);
    let identity = claim.into_identity();
    emit(&Frame::Ack {
        original: identity.request_id,
        job: input.jobs[0],
    })
    .unwrap();
    pause("ack_sent", identity.request_id).unwrap();
    panic!("Original child passed its selected crash boundary");
}
fn counts(store: &Store) -> Result<(u64, u64, u64)> {
    Ok(store.lock()?.query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM request_claim_roots)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?)
}
fn recover(directory: &Path, input: &Input, original: Uuid, committed: bool) -> CampaignResult<()> {
    let mut exact = None;
    for _ in 0..3 {
        let store = Store::open(directory.join("import.db"), &KEY)?;
        store.integrity_check()?;
        let before = counts(&store)?;
        warm_reviewer_current(&store, input.project, &input.jobs);
        ensure(
            counts(&store)? == before,
            "current inspection wrote during recovery",
        )?;
        let gate = store.dispatch_guard()?;
        let projections: Vec<_> = input
            .names()
            .iter()
            .map(|name| {
                store
                    .load_projection(name)
                    .map(|v| v.expect("retained fixture projection").value)
            })
            .collect::<Result<_>>()?;
        let inspection =
            store.inspect_reviewer_request_with_dispatch(&gate, input.project, original)?;
        if committed {
            let ReviewerRequestInspection::Occupied {
                identity, receipt, ..
            } = inspection
            else {
                return Err(io::Error::other("committed reviewer identity lost").into());
            };
            ensure(
                identity.request_id == original
                    && identity.job_id == input.jobs[0]
                    && identity.project_id == input.project
                    && identity.domain == ReviewerRequestDomain::ReviewAttempt,
                "recovered attempt identity changed",
            )?;
            ensure(
                projections[0]["attempts"] == 1
                    && projections[0]["attempt"]["original"] == json!(original)
                    && projections[1]["reservations"].as_array().is_some_and(|r| {
                        r.len() == 1
                            && r[0]["original"] == json!(original)
                            && r[0]["unknown"] == true
                    })
                    && projections[2]["active"] == serde_json::to_value(&identity)?
                    && projections[3] == input.spec().admission_update.value,
                "job/quota/global slot/shared admission are not one original",
            )?;
            let ReviewerAttemptReservation::Existing {
                identity: recovered,
                receipt: old,
                ..
            } = store.reserve_reviewer_attempt_with_dispatch(&gate, &input.spec())?
            else {
                return Err(io::Error::other("cold replay recreated a fresh attempt").into());
            };
            ensure(
                recovered == identity && old.duplicate && old == receipt,
                "historical receipt changed",
            )?;
            let frozen = (identity, projections.clone(), before);
            if let Some(prior) = &exact {
                ensure(prior == &frozen, "cold reopen changed original evidence")?;
            }
            exact = Some(frozen);
            let mut second = input.spec();
            second.job = input.jobs[1];
            second.admission_update.expected_revision = 2;
            second.admission_update.value["revision"] = json!(3);
            ensure(
                store
                    .reserve_reviewer_attempt_with_dispatch(&gate, &second)
                    .is_err(),
                "unknown global slot admitted a second job",
            )?;
            ensure(
                before.2 == input.counts.2 + 1,
                "reservation created more than one claim root",
            )?;
        } else {
            ensure(
                inspection == ReviewerRequestInspection::Unavailable,
                "uncommitted attempt unexpectedly became occupied",
            )?;
            ensure(
                projections == input.initial && before == input.counts,
                "partial reservation survived atomic rollback",
            )?;
            // No reservation call here: reopening is read-only, and absence of
            // a committed attempt is not permission to restart the dead worker.
        }
        let command = original.to_string();
        let hash = hex::encode(Sha256::digest(command.as_bytes()));
        let protected: u64 = store.lock()?.query_row(
            "SELECT count(*) FROM commands WHERE command_id IN (?1,?2,?3)",
            params![
                command,
                format!("execution-continuity:receipt:v1:{hash}"),
                format!("execution-continuity:footprint:v1:{hash}")
            ],
            |r| r.get(0),
        )?;
        ensure(
            protected == if committed { 3 } else { 0 },
            "incomplete original continuity records",
        )?;
        ensure(
            counts(&store)? == before,
            "recovery or rejected second job mutated records",
        )?;
    }
    Ok(())
}
fn trial(output: &Path, number: usize, point: &str) -> CampaignResult<Trial> {
    let directory = tempfile::Builder::new()
        .prefix(&format!("trial-{number:04}-"))
        .tempdir_in(output)?;
    let (f, spec) = reservable_at(directory);
    let mut input = Input {
        project: f.project,
        jobs: f.jobs.clone(),
        initial: vec![],
        counts: f.counts(),
    };
    ensure(
        input.spec().policy_digest == spec.policy_digest && input.jobs[0] == spec.job,
        "original fixture recipe drifted",
    )?;
    input.initial = input
        .names()
        .iter()
        .map(|n| f.store.load_projection(n).map(|p| p.unwrap().value))
        .collect::<Result<_>>()?;
    let Fixture { dir, store, .. } = f;
    drop(store);
    let directory = dir.keep();
    write_new(&directory.join("input.json"), &input)?;
    let mut journal = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("received-acks.jsonl"))?;
    journal.sync_all()?;
    File::open(&directory)?.sync_all()?;
    let stderr = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("child-stderr.log"))?;
    let mut child = OwnedChild(Some(
        Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                CHILD,
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_ENV, &directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .spawn()?,
    ));
    let original = child.0.as_mut().unwrap();
    let mut stdin = original
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing child stdin"))?;
    let stdout = original
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing child stdout"))?;
    let mut raw = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("child-stdout.log"))?;
    let (sender, receiver) = mpsc::sync_channel(32);
    let reader = thread::spawn(move || {
        let mut source = BufReader::new(stdout);
        for _ in 0..128 {
            let mut line = String::new();
            match Read::by_ref(&mut source).take(4096).read_line(&mut line) {
                Ok(0) => return,
                Ok(_) => {
                    if let Err(e) = raw.write_all(line.as_bytes()).and_then(|_| raw.sync_all()) {
                        let _ = sender.send(Err(e));
                        return;
                    }
                    if sender.send(Ok(line)).is_err() {
                        return;
                    }
                }
                Err(e) => {
                    let _ = sender.send(Err(e));
                    return;
                }
            }
        }
        let _ = sender.send(Err(io::Error::other("child protocol line bound exceeded")));
    });
    let mut attempt = None;
    let mut observed = Vec::new();
    let mut acknowledgments = Vec::new();
    loop {
        let line = receiver.recv_timeout(Duration::from_secs(30))??;
        let Some((_, payload)) = line.split_once(PREFIX) else {
            continue;
        };
        let frame: Frame = serde_json::from_str(payload.trim())?;
        match frame {
            Frame::Ack { original, job } => {
                ensure(
                    attempt == Some(original) && job == input.jobs[0] && acknowledgments.is_empty(),
                    "ACK original changed",
                )?;
                serde_json::to_writer(&mut journal, &Frame::Ack { original, job })?;
                journal.write_all(b"\n")?;
                journal.sync_all()?;
                acknowledgments.push((original, job));
            }
            Frame::Boundary {
                point: actual,
                original: id,
            } => {
                ensure(
                    POINTS.get(observed.len()) == Some(&actual.as_str())
                        && !id.is_nil()
                        && id != input.jobs[0]
                        && attempt.is_none_or(|prior| prior == id),
                    "boundary identity or order changed",
                )?;
                attempt = Some(id);
                observed.push(actual.clone());
                if actual == point {
                    original.kill()?;
                    break;
                }
                stdin.write_all(b"continue\n")?;
                stdin.flush()?;
            }
        }
    }
    let status = original.wait()?;
    child.0.take();
    drop(stdin);
    ensure(
        status.signal() == Some(libc::SIGKILL),
        "child did not die through SIGKILL",
    )?;
    reader
        .join()
        .map_err(|_| io::Error::other("original protocol reader panicked"))?;
    ensure(
        receiver.try_iter().next().is_none(),
        "late child protocol frame",
    )?;
    journal.sync_all()?;
    drop(journal);
    write_new(&directory.join("boundaries.json"), &observed)?;
    let mut saved = Vec::new();
    for line in BufReader::new(File::open(directory.join("received-acks.jsonl"))?).lines() {
        if let Frame::Ack { original, job } = serde_json::from_str::<Frame>(&line?)? {
            saved.push((original, job));
        } else {
            return Err(io::Error::other("non-ACK in journal").into());
        }
    }
    ensure(
        saved == acknowledgments && saved.len() == usize::from(point == "ack_sent"),
        "saved ACK mismatch",
    )?;
    let attempt = attempt.ok_or_else(|| io::Error::other("original attempt absent"))?;
    let committed = matches!(point, "committed" | "ack_sent");
    recover(&directory, &input, attempt, committed)?;
    Ok(Trial {
        trial: number,
        point: point.into(),
        original_request: attempt,
        job: input.jobs[0],
        received_acks: saved.len(),
        exit_signal: libc::SIGKILL,
        committed_before_recovery: committed,
        cold_reopens: 3,
        historical_retries: if committed { 3 } else { 0 },
        fresh_recoveries: 0,
        reserved_attempts: usize::from(committed),
        quota_reservations: usize::from(committed),
        global_slot_occupied: committed,
        admission_capacity: usize::from(committed),
        protected_originals: if committed { 3 } else { 0 },
    })
}
#[test]
#[ignore = "Opt-in seeded reviewer reservation SIGKILL campaign; retains synthetic evidence"]
fn seeded_reviewer_reservation_crash_campaign() {
    let seed: u64 = std::env::var("CODESWITCH_REVIEWER_RESERVATION_CRASH_SEED")
        .unwrap_or_else(|_| "20261013".into())
        .parse()
        .unwrap();
    let count: usize = std::env::var("CODESWITCH_REVIEWER_RESERVATION_CRASH_TRIALS")
        .unwrap_or_else(|_| "7".into())
        .parse()
        .unwrap();
    assert!((7..=1024).contains(&count));
    let output = std::env::temp_dir().join(format!(
        "codeswitch-reviewer-reservation-{seed}-{}",
        Uuid::new_v4()
    ));
    fs::create_dir(&output).unwrap();
    fs::set_permissions(&output, fs::Permissions::from_mode(0o700)).unwrap();
    eprintln!("Reviewer-reservation crash evidence: {}", output.display());
    let mut rng = StdRng::seed_from_u64(seed);
    let mut order = POINTS;
    let schedule: Vec<_> = (0..count)
        .map(|n| {
            if n % order.len() == 0 {
                order.shuffle(&mut rng);
            }
            order[n % order.len()]
        })
        .collect();
    write_new(&output.join("plan.json"), &json!({"schemaVersion":1,"seed":seed,"trials":count,
        "points":POINTS,"schedule":schedule,"childTest":CHILD,"childBoundaryTimeoutSeconds":30,
        "scope":"actual storage reservation with synthetic dormant input; no runtime qualifier, inference or scheduler activation"})).unwrap();
    let mut results = Vec::new();
    let mut coverage = BTreeMap::<String, usize>::new();
    for (number, point) in schedule.iter().enumerate() {
        match trial(&output, number, point) {
            Ok(record) => {
                write_new(&output.join(format!("trial-{number:04}.json")), &record).unwrap();
                *coverage.entry((*point).into()).or_default() += 1;
                results.push(record);
            }
            Err(error) => {
                write_new(&output.join("failure.json"), &json!({"seed":seed,"trial":number,"point":point,"error":error.to_string(),"passed":results.len()})).unwrap();
                panic!(
                    "Reviewer reservation campaign failed: {error}; {}",
                    output.display()
                );
            }
        }
    }
    write_new(&output.join("summary.json"), &json!({"schemaVersion":1,"seed":seed,"trials":count,
        "passed":results.len(),"coverage":coverage,"results":results,
        "limitations":["SIGKILL at fixed transaction/ACK boundaries, not power loss",
            "Synthetic metadata is not reviewer qualification; no inference is attempted",
            "No automatic replay of uncommitted work; post-commit retries recover only history",
            "Does not cover reviewer transport, output persistence, deletion, migration or handoff"]})).unwrap();
    File::open(&output).unwrap().sync_all().unwrap();
}
