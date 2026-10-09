//! Opt-in real process death at authenticated request-claim commit boundaries.
//! Synthetic dormant-store fixtures only: no archive activation or inference.
use super::*;
use rand::{rngs::StdRng, seq::SliceRandom, Rng, SeedableRng};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

type CampaignResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const CHILD: &str = "request_claims::tests::campaign::request_claim_crash_child";
const CHILD_ENV: &str = "CODESWITCH_REQUEST_CLAIM_CRASH_CHILD";
const PREFIX: &str = "CODESWITCH_CLAIM_CRASH_V1 ";
const POINTS: [&str; 7] = [
    "transaction_opened",
    "event_staged",
    "events_staged",
    "projection_staged",
    "before_commit",
    "committed",
    "ack_sent",
];

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    epoch: Uuid,
    root_revision: u64,
    request: Uuid,
    project: Uuid,
    conversation: Uuid,
    turn: Uuid,
    digest: String,
}
impl Input {
    fn spec(&self) -> RequestClaimSpec {
        RequestClaimSpec {
            epoch: self.epoch,
            expected_root_revision: self.root_revision,
            request_id: self.request,
            project_id: self.project,
            conversation_id: self.conversation,
            turn_id: self.turn,
            descriptor_digest: self.digest.clone(),
            lifecycle_guard: ProjectionGuard {
                key: format!("project.lifecycle.v1.{}", self.project),
                expected_revision: 0,
            },
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Frame {
    Boundary { point: String },
    Ack { request: Uuid, revision: u64 },
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Trial {
    trial: usize,
    point: String,
    original_request: Uuid,
    prior_claims: usize,
    received_acks: usize,
    exit_signal: i32,
    committed_before_recovery: bool,
    historical_retries: usize,
    recovered_original_event_count: usize,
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
fn write_json_new(path: &Path, value: &impl Serialize) -> CampaignResult<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    serde_json::to_writer(&mut file, value)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}
fn fixture_input(epoch: Uuid, revision: u64, rng: &mut StdRng) -> Input {
    fn id(rng: &mut StdRng) -> Uuid {
        let mut bytes = [0u8; 16];
        rng.fill(&mut bytes);
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        Uuid::from_bytes(bytes)
    }
    Input {
        epoch,
        root_revision: revision,
        request: id(rng),
        project: id(rng),
        conversation: id(rng),
        turn: id(rng),
        digest: hex::encode(Sha256::digest(rng.gen::<[u8; 32]>())),
    }
}
fn emit(frame: &Frame) -> Result<()> {
    let mut output = io::stdout().lock();
    output.write_all(PREFIX.as_bytes())?;
    serde_json::to_writer(&mut output, frame)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}
fn pause(point: &str) -> Result<()> {
    emit(&Frame::Boundary {
        point: point.into(),
    })?;
    let mut permission = String::new();
    io::stdin().lock().take(64).read_line(&mut permission)?;
    if permission != "continue\n" {
        return Err(io::Error::other("Original crash parent disconnected").into());
    }
    Ok(())
}

#[test]
#[ignore = "Private child entry; invoke only through the seeded claim campaign"]
fn request_claim_crash_child() {
    let directory = PathBuf::from(std::env::var_os(CHILD_ENV).expect("exact fixture directory"));
    let input: Input =
        serde_json::from_reader(File::open(directory.join("input.json")).unwrap()).unwrap();
    let store = Store::open(directory.join("claims.db"), &KEY).unwrap();
    let spec = input.spec();
    let result = claim_observed(&store, &spec, |boundary| {
        let point = serde_json::to_value(boundary)?;
        pause(point.as_str().expect("fixed native boundary"))
    })
    .unwrap();
    assert_fresh(result, &spec);
    emit(&Frame::Ack {
        request: input.request,
        revision: input.root_revision + 1,
    })
    .unwrap();
    pause("ack_sent").unwrap();
    panic!("Original child passed every boundary without its requested crash");
}

fn trial(output: &Path, number: usize, point: &str, rng: &mut StdRng) -> CampaignResult<Trial> {
    let directory = output.join(format!("trial-{number:04}"));
    fs::create_dir(&directory)?;
    let path = directory.join("claims.db");
    let store = Store::open(&path, &KEY)?;
    let epoch = Uuid::from_bytes([0x71; 16]);
    seed_empty_fixture(&store, epoch);
    let prior_count = rng.gen_range(1..=4);
    let mut prior = Vec::new();
    for n in 0..prior_count {
        let input = fixture_input(epoch, n as u64 + 1, rng);
        let spec = input.spec();
        assert_fresh(claim(&store, &spec)?, &spec);
        prior.push(input);
    }
    let input = fixture_input(epoch, prior_count as u64 + 1, rng);
    write_json_new(&directory.join("prior.json"), &prior)?;
    write_json_new(&directory.join("input.json"), &input)?;
    drop(store);
    let journal_path = directory.join("received-acks.jsonl");
    let mut journal = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&journal_path)?;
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
    let original = child.0.as_mut().expect("original child");
    let mut stdin = original
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing stdin"))?;
    let stdout = original
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing stdout"))?;
    let mut raw_output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("child-stdout.log"))?;
    let (sender, receiver) = mpsc::sync_channel(16);
    let reader = thread::spawn(move || {
        let mut source = BufReader::new(stdout);
        for _ in 0..128 {
            let mut line = String::new();
            let result = Read::by_ref(&mut source).take(4096).read_line(&mut line);
            match result {
                Ok(0) => return,
                Ok(_) => {
                    if let Err(error) = raw_output
                        .write_all(line.as_bytes())
                        .and_then(|_| raw_output.sync_all())
                    {
                        let _ = sender.send(Err(error));
                        return;
                    }
                    if sender.send(Ok(line)).is_err() {
                        return;
                    }
                }
                Err(error) => {
                    let _ = sender.send(Err(error));
                    return;
                }
            }
        }
        let _ = sender.send(Err(io::Error::other("child protocol line bound exceeded")));
    });
    let mut ack_count = 0;
    let mut observed = Vec::new();
    loop {
        let line = receiver.recv_timeout(Duration::from_secs(10))??;
        // The test harness may print its test label before the first frame.
        let Some((_, payload)) = line.split_once(PREFIX) else {
            continue;
        };
        match serde_json::from_str::<Frame>(payload.trim())? {
            Frame::Ack { request, revision } => {
                ensure(
                    request == input.request && revision == input.root_revision + 1,
                    "ACK identity changed",
                )?;
                ensure(
                    point == "ack_sent" && ack_count == 0,
                    "unexpected or duplicate ACK",
                )?;
                journal.write_all(payload.as_bytes())?;
                journal.sync_all()?;
                ack_count += 1;
            }
            Frame::Boundary { point: actual } => {
                ensure(POINTS.contains(&actual.as_str()), "unknown boundary")?;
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
    child.0.take(); // A reaped PID can never be signalled by cleanup.
    ensure(
        status.signal() == Some(libc::SIGKILL),
        "child did not die through SIGKILL",
    )?;
    drop(stdin);
    reader
        .join()
        .map_err(|_| io::Error::other("protocol reader panicked"))?;
    ensure(
        receiver.try_iter().next().is_none(),
        "late protocol output was not acknowledged",
    )?;
    journal.sync_all()?;
    drop(journal);
    write_json_new(&directory.join("boundaries.json"), &observed)?;
    ensure(
        ack_count == usize::from(point == "ack_sent"),
        "missing original ACK",
    )?;
    let mut saved_acks = 0;
    for line in BufReader::new(File::open(journal_path)?).lines() {
        match serde_json::from_str::<Frame>(&line?)? {
            Frame::Ack { request, revision } => ensure(
                request == input.request && revision == input.root_revision + 1,
                "saved ACK identity changed",
            )?,
            _ => return Err(io::Error::other("non-ACK in received journal").into()),
        }
        saved_acks += 1;
    }
    ensure(saved_acks == ack_count, "ACK journal disagrees")?;
    let store = Store::open(&path, &KEY)?;
    store.integrity_check()?;
    let spec = input.spec();
    let committed = matches!(point, "committed" | "ack_sent");
    match store.inspect_request_claim(input.project, input.request)? {
        RequestClaimInspection::Occupied {
            request_id,
            conversation_id,
            turn_id,
            descriptor_digest,
            ..
        } => {
            ensure(
                committed
                    && request_id == input.request
                    && conversation_id == input.conversation
                    && turn_id == input.turn
                    && descriptor_digest == input.digest,
                "occupied original mismatch",
            )?;
        }
        RequestClaimInspection::UnusedAtRoot { epoch, revision } => {
            ensure(
                !committed && epoch == input.epoch && revision == input.root_revision,
                "uncommitted root mismatch",
            )?;
            assert_no_request(&store, &spec);
        }
        RequestClaimInspection::Unavailable => {
            return Err(io::Error::other("original membership unavailable").into())
        }
    }
    let retry = claim(&store, &spec)?;
    if committed {
        assert_existing(retry);
    } else {
        assert_fresh(retry, &spec);
    }
    for original in &prior {
        assert_existing(claim(&store, &original.spec())?);
    }
    let before = store.inspect_request_claim(input.project, input.request)?;
    let events = store.replay(&input.project.to_string(), 0, 8)?;
    ensure(
        events.len() == 1
            && events[0].kind == "accepted-input"
            && events[0].payload == json!({"request":input.request.to_string()}),
        "original event missing or duplicated",
    )?;
    let expected_events = events.clone();
    drop(store);
    for _ in 0..2 {
        let reopened = Store::open(&path, &KEY)?;
        assert_eq!(
            reopened.inspect_request_claim(input.project, input.request)?,
            before
        );
        assert_existing(claim(&reopened, &spec)?);
        assert_eq!(
            reopened.replay(&input.project.to_string(), 0, 8)?,
            expected_events
        );
        let count: u64 = reopened.lock()?.query_row(
            "SELECT count(*) FROM commands WHERE command_id=?1",
            [input.request.to_string()],
            |r| r.get(0),
        )?;
        ensure(count == 1, "duplicate original receipt")?;
    }
    Ok(Trial {
        trial: number,
        point: point.into(),
        original_request: input.request,
        prior_claims: prior_count,
        received_acks: ack_count,
        exit_signal: libc::SIGKILL,
        committed_before_recovery: committed,
        historical_retries: 2 + usize::from(committed),
        recovered_original_event_count: events.len(),
    })
}

#[test]
#[ignore = "Opt-in seeded request-claim SIGKILL campaign; retains every synthetic fixture"]
fn seeded_request_claim_crash_campaign() {
    let seed: u64 = std::env::var("CODESWITCH_REQUEST_CLAIM_CRASH_SEED")
        .unwrap_or_else(|_| "20261009".into())
        .parse()
        .expect("u64 seed");
    let count: usize = std::env::var("CODESWITCH_REQUEST_CLAIM_CRASH_TRIALS")
        .unwrap_or_else(|_| "256".into())
        .parse()
        .expect("trial count");
    assert!((7..=1024).contains(&count));
    let output = std::env::temp_dir().join(format!(
        "codeswitch-request-claims-{seed}-{}",
        Uuid::new_v4()
    ));
    fs::create_dir(&output).unwrap();
    eprintln!("Request-claim crash evidence: {}", output.display());
    write_json_new(&output.join("plan.json"), &json!({
        "schemaVersion":1,"seed":seed,"trials":count,"points":POINTS,
        "scope":"synthetic dormant authenticated request claims; no provider dispatch or activated archive",
        "childTest":CHILD,"childBoundaryTimeoutSeconds":10,
    })).unwrap();
    let mut rng = StdRng::seed_from_u64(seed);
    let mut order = POINTS;
    let mut results = Vec::new();
    let mut coverage = BTreeMap::<String, usize>::new();
    for number in 0..count {
        if number % order.len() == 0 {
            order.shuffle(&mut rng);
        }
        let point = order[number % order.len()];
        match trial(&output, number, point, &mut rng) {
            Ok(record) => {
                write_json_new(&output.join(format!("trial-{number:04}.json")), &record).unwrap();
                *coverage.entry(point.into()).or_default() += 1;
                results.push(record);
            }
            Err(error) => {
                write_json_new(&output.join("failure.json"), &json!({"seed":seed,"trial":number,"point":point,"error":error.to_string(),"passed":results.len()})).unwrap();
                panic!(
                    "Request-claim campaign failed: {error}; {}",
                    output.display()
                );
            }
        }
    }
    write_json_new(&output.join("summary.json"), &json!({
        "schemaVersion":1,"seed":seed,"trials":count,"passed":results.len(),"coverage":coverage,"results":results,
        "limitations":["Controlled transaction and ACK boundaries, not machine power loss",
            "Synthetic genesis and raw test-only claim entry; no activation qualification",
            "No provider inference, deletion, handoff, remote publication or reviewer coverage"],
    })).unwrap();
    File::open(&output).unwrap().sync_all().unwrap();
}
