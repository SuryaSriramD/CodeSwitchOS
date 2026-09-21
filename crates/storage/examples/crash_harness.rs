//! Real SIGKILL qualification of the storage transaction, with a separately fsynced ACK journal.
//! Only synthetic fixtures are used. This is not the application/provider recovery release gate.

use codeswitch_storage::{CommitBoundary, NewEvent, Store};
use rand::{rngs::StdRng, seq::SliceRandom, Rng, SeedableRng};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashSet},
    error::Error,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

type HarnessResult<T> = Result<T, Box<dyn Error>>;
// A public fixture key, never used with application data or obtained from the Keychain.
const KEY: [u8; 32] = [0x43; 32];
const PROJECT: &str = "crash-fixture-project";
const PROJECTION: &str = "crash-fixture-state";
const BOUNDARIES: [&str; 7] = [
    "transaction_opened",
    "event_staged",
    "events_staged",
    "projection_staged",
    "before_commit",
    "committed",
    "ack_sent",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Ack {
    command_id: String,
    revision: u64,
    sequence: u64,
    event_id: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Message {
    Boundary { revision: u64, boundary: String },
    Ack { ack: Ack },
}

#[derive(Serialize)]
struct TrialResult {
    trial: usize,
    killed_at: String,
    target_revision: u64,
    exit_signal: i32,
    received_acknowledgments: usize,
    recovered_events: usize,
}

// Always reap a writer if verification or protocol handling fails.
struct Writer(Child);
impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("storage crash harness failed: {error}");
        std::process::exit(1);
    }
}

fn run() -> HarnessResult<()> {
    let mut args = std::env::args().skip(1);
    let mut trials = 25;
    let mut seed = 20260915;
    let mut output = None;
    let mut child_database = None;
    while let Some(argument) = args.next() {
        let value = args
            .next()
            .ok_or_else(|| io::Error::other("missing argument value"))?;
        match argument.as_str() {
            "--trials" => trials = value.parse::<usize>()?,
            "--seed" => seed = value.parse::<u64>()?,
            "--output" => output = Some(PathBuf::from(value)),
            "--child" => child_database = Some(PathBuf::from(value)),
            _ => return Err(io::Error::other(format!("unknown argument: {argument}")).into()),
        }
    }
    if let Some(database) = child_database {
        return child_writer(&database);
    }
    check((1..=100_000).contains(&trials), "trials must be 1..=100000")?;
    let output = output.unwrap_or_else(|| {
        std::env::temp_dir().join(format!(
            "codeswitch-storage-crashes-{}",
            uuid::Uuid::new_v4()
        ))
    });
    // Do not overwrite a prior qualification run or any user path.
    fs::create_dir(&output)?;
    let output = output.canonicalize()?;
    println!(
        "Storage-only SIGKILL harness: {trials} trials; artifacts: {}",
        output.display()
    );
    let mut rng = StdRng::seed_from_u64(seed);
    let mut order = BOUNDARIES;
    let mut results = Vec::with_capacity(trials);
    let mut coverage = BTreeMap::new();
    for trial in 0..trials {
        if trial % order.len() == 0 {
            order.shuffle(&mut rng);
        }
        let boundary = order[trial % order.len()];
        let revision = rng.gen_range(2..=12);
        let result = run_trial(&output, trial, boundary, revision)?;
        *coverage.entry(boundary.to_owned()).or_insert(0usize) += 1;
        results.push(result);
        if (trial + 1) % 25 == 0 || trial + 1 == trials {
            println!("Verified {}/{} killed writers", trial + 1, trials);
        }
    }
    let summary = json!({
        "scope": "storage_child_process_crash_harness",
        "passed": results.len(), "trials": trials, "seed": seed,
        "boundary_coverage": coverage, "results": results,
        "limitations": [
            "Controlled transaction and ACK boundaries; does not inject inside SQLite internals",
            "SIGKILL is not machine power loss or filesystem failure",
            "Does not test provider execution, the coordinator, Tauri IPC, or encrypted APFS lifecycle"
        ]
    });
    let mut report = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output.join("summary.json"))?;
    serde_json::to_writer_pretty(&mut report, &summary)?;
    report.write_all(b"\n")?;
    report.sync_all()?;
    File::open(&output)?.sync_all()?;
    println!("PASS: {}", output.join("summary.json").display());
    Ok(())
}

fn child_writer(database: &Path) -> HarnessResult<()> {
    let store = Store::open(database, &KEY)?;
    let mut output = io::stdout().lock();
    let mut input = io::stdin().lock();
    for revision in 1..=100u64 {
        let command_id = format!("command-{revision}");
        let result = store.commit_with_observer(
            PROJECTION,
            revision - 1,
            &command_id,
            &json!({"count": revision}),
            &[NewEvent::new(
                PROJECT,
                "fixture_commit",
                json!({"command_id": command_id, "revision": revision}),
            )],
            |boundary: CommitBoundary| {
                let boundary = serde_json::to_value(boundary)?;
                pause_at(
                    &mut input,
                    &mut output,
                    revision,
                    boundary.as_str().unwrap(),
                )
            },
        )?;
        let sequence = result
            .first_sequence
            .ok_or_else(|| io::Error::other("missing committed sequence"))?;
        let event = store.replay(PROJECT, sequence - 1, 1)?.remove(0);
        send(
            &mut output,
            &Message::Ack {
                ack: Ack {
                    command_id,
                    revision,
                    sequence,
                    event_id: event.id,
                },
            },
        )?;
        pause_at(&mut input, &mut output, revision, "ack_sent")?;
    }
    Err(io::Error::other("writer reached limit without being killed").into())
}

fn send(output: &mut impl Write, message: &Message) -> codeswitch_storage::Result<()> {
    serde_json::to_writer(&mut *output, message)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

fn pause_at(
    input: &mut impl BufRead,
    output: &mut impl Write,
    revision: u64,
    boundary: &str,
) -> codeswitch_storage::Result<()> {
    send(
        output,
        &Message::Boundary {
            revision,
            boundary: boundary.into(),
        },
    )?;
    let mut permission = String::new();
    input.read_line(&mut permission)?;
    if permission != "continue\n" {
        return Err(io::Error::other("parent disconnected or sent invalid continuation").into());
    }
    Ok(())
}

fn run_trial(
    output: &Path,
    trial: usize,
    boundary: &str,
    target_revision: u64,
) -> HarnessResult<TrialResult> {
    let directory = output.join(format!("trial-{trial:05}"));
    fs::create_dir(&directory)?;
    let database = directory.join("events.db");
    drop(Store::open(&database, &KEY)?);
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
        .open(directory.join("writer-stderr.log"))?;
    let mut writer = Writer(
        Command::new(std::env::current_exe()?)
            .arg("--child")
            .arg(&database)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .spawn()?,
    );
    let mut input = writer
        .0
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing writer stdin"))?;
    let output = writer
        .0
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing writer stdout"))?;
    let (sender, receiver) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    loop {
        let line = receiver.recv_timeout(Duration::from_secs(10))??;
        match serde_json::from_str::<Message>(&line)? {
            Message::Ack { ack } => {
                // Receipt is recorded solely from the explicit child message, before granting continuation.
                serde_json::to_writer(&mut journal, &ack)?;
                journal.write_all(b"\n")?;
                journal.sync_all()?;
            }
            Message::Boundary {
                revision,
                boundary: current,
            } => {
                if revision == target_revision && current == boundary {
                    // Child::kill uses SIGKILL on Unix. Require that exact observed exit signal below.
                    writer.0.kill()?;
                    break;
                }
                input.write_all(b"continue\n")?;
                input.flush()?;
            }
        }
    }
    let status = writer.0.wait()?;
    check(
        status.signal() == Some(libc::SIGKILL),
        "writer did not exit through SIGKILL",
    )?;
    drop(input);
    reader
        .join()
        .map_err(|_| io::Error::other("stdout reader panicked"))?;
    // Protocol pauses prevent any message after the selected boundary. Never discard a late ACK.
    check(
        receiver.try_iter().next().is_none(),
        "unexpected unread writer output",
    )?;
    journal.sync_all()?;
    drop(journal);
    let acknowledgments: Vec<Ack> = BufReader::new(File::open(&journal_path)?)
        .lines()
        .map(|line| Ok(serde_json::from_str(&line?)?))
        .collect::<HarnessResult<_>>()?;
    let recovered_events = verify_recovery(&database, &acknowledgments, boundary, target_revision)?;
    Ok(TrialResult {
        trial,
        killed_at: boundary.into(),
        target_revision,
        exit_signal: libc::SIGKILL,
        received_acknowledgments: acknowledgments.len(),
        recovered_events,
    })
}

fn verify_recovery(
    database: &Path,
    acknowledgments: &[Ack],
    boundary: &str,
    target_revision: u64,
) -> HarnessResult<usize> {
    let store = Store::open(database, &KEY)?;
    store.integrity_check()?;
    let events = store.replay(PROJECT, 0, 1_000)?;
    let outbox = store.pending_outbox(1_000)?;
    let projection = store
        .load_projection(PROJECTION)?
        .ok_or_else(|| io::Error::other("missing recovered projection"))?;
    let count = events.len() as u64;
    check(
        projection.revision == count && projection.value == json!({"count": count}),
        "projection/event divergence",
    )?;
    check(
        outbox.len() == events.len(),
        "outbox/event count divergence",
    )?;
    let persisted_ids: HashSet<_> = events.iter().map(|event| event.id.as_str()).collect();
    check(
        persisted_ids.len() == events.len(),
        "duplicate persisted event IDs",
    )?;
    for (index, event) in events.iter().enumerate() {
        let revision = index as u64 + 1;
        let command_id = format!("command-{revision}");
        check(event.sequence == revision, "unexpected fixture sequence")?;
        check(
            event.kind == "fixture_commit"
                && event.payload == json!({"command_id": command_id, "revision": revision}),
            "event payload divergence",
        )?;
        check(
            outbox[index].id == event.id && outbox[index].event == *event,
            "outbox/event identity divergence",
        )?;
        check(
            store.load_command_projection(PROJECTION, &command_id)?
                == Some(json!({"count": revision})),
            "command response/event divergence",
        )?;
    }
    let mut ack_ids = HashSet::new();
    for ack in acknowledgments {
        check(ack_ids.insert(&ack.event_id), "duplicate ACK receipt")?;
        let event = events
            .iter()
            .find(|event| event.id == ack.event_id)
            .ok_or_else(|| io::Error::other("received ACK event lost after SIGKILL"))?;
        check(
            event.sequence == ack.sequence
                && event.payload["revision"] == ack.revision
                && event.payload["command_id"] == ack.command_id,
            "received ACK/event mismatch",
        )?;
    }
    let committed_target = boundary == "committed" || boundary == "ack_sent";
    let expected_count = target_revision - u64::from(!committed_target);
    check(
        count == expected_count,
        "incorrect commit survival at selected boundary",
    )?;
    let expected_acks = target_revision - u64::from(boundary != "ack_sent");
    check(
        acknowledgments.len() as u64 == expected_acks,
        "missing protocol ACK receipt",
    )?;
    check(
        store
            .load_command_projection(PROJECTION, &format!("command-{}", count + 1))?
            .is_none(),
        "uncommitted command response survived",
    )?;
    let search = store.search(PROJECT, "fixture_commit", 1_000)?;
    check(
        search.len() == events.len()
            && search
                .iter()
                .all(|event| persisted_ids.contains(event.id.as_str())),
        "search/event divergence",
    )?;
    check(
        store
            .search("other-project", "fixture_commit", 1_000)?
            .is_empty(),
        "cross-project search leak",
    )?;
    Ok(events.len())
}

fn check(condition: bool, message: &str) -> HarnessResult<()> {
    if condition {
        Ok(())
    } else {
        Err(io::Error::other(message.to_owned()).into())
    }
}
