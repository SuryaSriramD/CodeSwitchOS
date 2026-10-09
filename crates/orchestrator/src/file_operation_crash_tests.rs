//! Actual SIGKILL at Explorer intent/effect/result/release boundaries.
//! Opt-in disposable fixtures only; no normal Store or external file access.
use super::*;
use crate::{Actor, Command, Operation};
use codeswitch_storage::Store;
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::process::ExitStatusExt,
    path::PathBuf,
    process::{Child, Command as ProcessCommand, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

type CampaignResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const KEY: [u8; 32] = [37; 32];
const CHILD: &str = "file_operations::crash_campaign::file_entry_crash_child";
const CHILD_ENV: &str = "CODESWITCH_FILE_ENTRY_CRASH_CHILD";
const PREFIX: &str = "CODESWITCH_FILE_ENTRY_CRASH_V1 ";
const POINTS: [&str; 7] = [
    "intent",
    "writer_reserved",
    "running",
    "effect_synced",
    "result_committed",
    "writer_released",
    "ack_sent",
];
thread_local! {
    // Only this private test thread can arm the hook; production has no hook,
    // environment switch, injected callback or altered return path.
    static ARMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
pub(super) fn boundary(point: &str) -> Result<()> {
    if ARMED.with(|armed| armed.get()) {
        pause(point)
            .map_err(|error| invalid(&format!("Crash fixture protocol failed: {error}")))?;
    }
    Ok(())
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    request: FileEntryRequest,
    content: String,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Frame {
    Boundary {
        point: String,
    },
    Ack {
        request: Uuid,
        result_digest: String,
    },
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Trial {
    trial: usize,
    point: String,
    original_request: Uuid,
    received_acks: usize,
    acknowledged_result_sha256: Option<String>,
    exit_signal: i32,
    effect_present: bool,
    effect_sha256: Option<String>,
    original_observations: usize,
    cold_reopens: usize,
    historical_retries: usize,
    redispatches: usize,
    result_committed: bool,
    writer_release_observed: bool,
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
fn emit(frame: &Frame) -> CampaignResult<()> {
    let mut output = io::stdout().lock();
    output.write_all(PREFIX.as_bytes())?;
    serde_json::to_writer(&mut output, frame)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}
fn pause(point: &str) -> CampaignResult<()> {
    ensure(POINTS.contains(&point), "unknown child boundary")?;
    emit(&Frame::Boundary {
        point: point.into(),
    })?;
    let mut permission = String::new();
    io::stdin().lock().take(64).read_line(&mut permission)?;
    ensure(
        permission == "continue\n",
        "Original crash parent disconnected",
    )
}
fn seeded_id(seed: u64, trial: usize) -> Uuid {
    let mut hash = Sha256::new();
    hash.update(b"codeswitch-file-entry-crash-v1");
    hash.update(seed.to_le_bytes());
    hash.update((trial as u64).to_le_bytes());
    let digest = hash.finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}
fn schedule(seed: u64, count: usize) -> Vec<&'static str> {
    let mut result = Vec::with_capacity(count);
    for cycle in 0..count.div_ceil(POINTS.len()) {
        let mut points = POINTS;
        points.sort_by_key(|point| {
            let mut hash = Sha256::new();
            hash.update(seed.to_le_bytes());
            hash.update((cycle as u64).to_le_bytes());
            hash.update(point.as_bytes());
            <[u8; 32]>::from(hash.finalize())
        });
        result.extend(points.into_iter().take(count - result.len()));
    }
    result
}
#[test]
fn seeded_schedule_covers_every_real_boundary_and_preserves_originals() {
    let a = schedule(7, 17);
    assert_eq!(a, schedule(7, 17));
    for cycle in a.as_chunks::<7>().0 {
        assert!(POINTS.iter().all(|point| cycle.contains(point)));
    }
    let ids: std::collections::BTreeSet<_> = (0..1024).map(|n| seeded_id(7, n)).collect();
    assert_eq!(ids.len(), 1024);
    assert!(!ids.contains(&Uuid::nil()));
    assert_ne!(schedule(7, 17), schedule(8, 17));
}
#[test]
#[ignore = "Private original child entry; invoke through the seeded file-entry campaign"]
fn file_entry_crash_child() {
    let directory = PathBuf::from(std::env::var_os(CHILD_ENV).expect("exact fixture directory"));
    let input: Input =
        serde_json::from_reader(File::open(directory.join("input.json")).unwrap()).unwrap();
    let service = CoordinatorService::new(Store::open(directory.join("state.db"), &KEY).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    ARMED.with(|armed| armed.set(true));
    let view = service
        .perform_file_entry(&session, &input.request, |root| {
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(root.join("result.txt"))
                .unwrap();
            output.write_all(input.content.as_bytes()).unwrap();
            output.sync_all().unwrap();
            File::open(root).unwrap().sync_all().unwrap();
            pause("effect_synced").unwrap();
            FileEntryOutcome::Completed(FileEntryChange {
                project_id: input.request.project_id,
                command_id: input.request.command_id,
                path: "result.txt".into(),
                destination: None,
            })
        })
        .unwrap();
    assert_eq!(view.phase, FileEntryPhase::Completed);
    assert!(!view.write_fence_retained);
    emit(&Frame::Ack {
        request: input.request.command_id,
        result_digest: digest(&view).unwrap(),
    })
    .unwrap();
    pause("ack_sent").unwrap();
    panic!("Original child passed its selected crash boundary");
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
fn trial(output: &Path, seed: u64, number: usize, point: &str) -> CampaignResult<Trial> {
    let directory = output.join(format!("trial-{number:04}"));
    fs::create_dir(&directory)?;
    let root = directory.join("project");
    fs::create_dir(&root)?;
    let db = directory.join("state.db");
    let service = CoordinatorService::new(Store::open(&db, &KEY)?);
    let session = service.begin_execution_lifecycle()?;
    let snapshot = service.execute(Command {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: 0,
        actor: Actor::User,
        operation: Operation::CreateProject {
            name: "Crash fixture".into(),
            root_path: root.to_string_lossy().into(),
        },
    })?;
    let project_id = Uuid::parse_str(
        &snapshot
            .project
            .ok_or_else(|| io::Error::other("missing project"))?
            .id,
    )?;
    let binding = service
        .resolve_working_copy(&session, project_id, "original")?
        .binding;
    let input = Input {
        request: FileEntryRequest {
            project_id,
            original_project_revision: snapshot.revision,
            requested_binding: Some(binding),
            command_id: seeded_id(seed, number),
            operation: FileEntryOperation::CreateFile {
                path: "result.txt".into(),
            },
        },
        content: format!("original file effect: {seed}:{number}\n"),
    };
    write_json_new(&directory.join("input.json"), &input)?;
    drop(service);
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
    let mut owned = OwnedChild(Some(
        ProcessCommand::new(std::env::current_exe()?)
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
    let original = owned.0.as_mut().expect("original child");
    let mut stdin = original
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing stdin"))?;
    let stdout = original
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing stdout"))?;
    let mut raw = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("child-stdout.log"))?;
    let (sender, receiver) = mpsc::sync_channel(32);
    let reader = thread::spawn(move || {
        let mut source = BufReader::new(stdout);
        for _ in 0..64 {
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
        let _ = sender.send(Err(io::Error::other("protocol line bound exceeded")));
    });
    let mut observed = Vec::new();
    let mut ack_count = 0;
    let mut ack_digest = None;
    loop {
        let line = receiver.recv_timeout(Duration::from_secs(30))??;
        let Some((_, payload)) = line.split_once(PREFIX) else {
            continue;
        };
        match serde_json::from_str::<Frame>(payload.trim())? {
            Frame::Boundary { point: actual } => {
                ensure(
                    POINTS.get(observed.len()) == Some(&actual.as_str()),
                    "original boundaries reordered or repeated",
                )?;
                observed.push(actual.clone());
                if actual == point {
                    original.kill()?;
                    break;
                }
                stdin.write_all(b"continue\n")?;
                stdin.flush()?;
            }
            Frame::Ack {
                request,
                result_digest,
            } => {
                ensure(
                    point == "ack_sent"
                        && ack_count == 0
                        && observed.len() == 6
                        && request == input.request.command_id
                        && result_digest.len() == 64
                        && result_digest.bytes().all(|b| b.is_ascii_hexdigit()),
                    "original ACK mismatch",
                )?;
                journal.write_all(payload.as_bytes())?;
                journal.sync_all()?;
                ack_count += 1;
                ack_digest = Some(result_digest);
            }
        }
    }
    let status = original.wait()?;
    owned.0.take();
    ensure(
        status.signal() == Some(libc::SIGKILL),
        "original child was not killed at its boundary",
    )?;
    drop(stdin);
    reader
        .join()
        .map_err(|_| io::Error::other("protocol reader panicked"))?;
    ensure(
        receiver.try_iter().next().is_none(),
        "unacknowledged late child output",
    )?;
    journal.sync_all()?;
    drop(journal);
    write_json_new(&directory.join("boundaries.json"), &observed)?;
    ensure(
        ack_count == usize::from(point == "ack_sent"),
        "missing original ACK",
    )?;
    let index = POINTS
        .iter()
        .position(|p| *p == point)
        .ok_or_else(|| io::Error::other("unknown point"))?;
    let effect_present = index >= 3;
    let committed = index >= 4;
    let released = index >= 5;
    let expected_observations = if index < 2 {
        1
    } else if index < 4 {
        2
    } else {
        3
    };
    let result_path = root.join("result.txt");
    let expected_effect = if effect_present {
        Some(input.content.as_bytes().to_vec())
    } else {
        None
    };
    let redispatches = AtomicUsize::new(0);
    let mut original_records = None;
    for _ in 0..3 {
        let service = CoordinatorService::new(Store::open(&db, &KEY)?);
        service.store.integrity_check()?;
        let session = service.begin_execution_lifecycle()?;
        let current = fs::read(&result_path).map(Some).or_else(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(e)
            }
        })?;
        ensure(
            current == expected_effect,
            "original filesystem effect changed",
        )?;
        let before = service
            .store
            .command_ids_with_prefix(&format!("file-entry:{}:", input.request.command_id), 4)?;
        ensure(
            before.len() == expected_observations,
            "original observation count mismatch",
        )?;
        if let Some(expected) = &original_records {
            ensure(&before == expected, "original command identities changed")?;
        } else {
            original_records = Some(before.clone());
        }
        let inspected = service
            .inspect_file_entry(&session, project_id, input.request.command_id)?
            .ok_or_else(|| io::Error::other("original receipt unavailable"))?;
        if let Some(expected) = &ack_digest {
            let mut original_ack = inspected.clone();
            original_ack.original_core_matches = true;
            ensure(
                digest(&original_ack)? == *expected,
                "saved ACK differs from authenticated original receipt",
            )?;
        }
        ensure(
            !inspected.execution_available
                && !inspected.original_core_matches
                && inspected.write_fence_retained != released,
            "recovery recreated authority or released uncertain writer",
        )?;
        ensure(
            inspected.phase
                == if committed {
                    FileEntryPhase::Completed
                } else {
                    FileEntryPhase::Unknown
                },
            "cold original phase mismatch",
        )?;
        let retry = service.perform_file_entry(&session, &input.request, |_| {
            redispatches.fetch_add(1, Ordering::SeqCst);
            panic!("cold original redispatched filesystem work");
        })?;
        ensure(
            serde_json::to_value(&retry)? == serde_json::to_value(&inspected)?,
            "exact historical retry changed original evidence",
        )?;
        ensure(
            service
                .store
                .command_ids_with_prefix(&format!("file-entry:{}:", input.request.command_id), 4)?
                == before,
            "retry appended another original record",
        )?;
        let after = fs::read(&result_path).map(Some).or_else(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(e)
            }
        })?;
        ensure(
            after == expected_effect,
            "historical retry changed filesystem effect",
        )?;
        if !released {
            let other = FileEntryRequest {
                command_id: Uuid::new_v4(),
                ..input.request.clone()
            };
            ensure(
                service
                    .perform_file_entry(&session, &other, |_| {
                        panic!("uncertain original fence admitted another file effect")
                    })
                    .is_err(),
                "unresolved original allowed new file work",
            )?;
        }
    }
    ensure(
        redispatches.load(Ordering::SeqCst) == 0,
        "duplicate native effects",
    )?;
    Ok(Trial {
        trial: number,
        point: point.into(),
        original_request: input.request.command_id,
        received_acks: ack_count,
        acknowledged_result_sha256: ack_digest,
        exit_signal: libc::SIGKILL,
        effect_present,
        effect_sha256: expected_effect.map(|b| format!("{:x}", Sha256::digest(b))),
        original_observations: expected_observations,
        cold_reopens: 3,
        historical_retries: 3,
        redispatches: 0,
        result_committed: committed,
        writer_release_observed: released,
    })
}
#[test]
#[ignore = "Opt-in seeded Explorer SIGKILL campaign; retains all disposable original fixtures"]
fn seeded_file_entry_crash_campaign() {
    let seed: u64 = std::env::var("CODESWITCH_FILE_ENTRY_CRASH_SEED")
        .unwrap_or_else(|_| "20261010".into())
        .parse()
        .expect("u64 seed");
    let count: usize = std::env::var("CODESWITCH_FILE_ENTRY_CRASH_TRIALS")
        .unwrap_or_else(|_| "256".into())
        .parse()
        .expect("trial count");
    assert!((7..=1024).contains(&count));
    let output = std::env::temp_dir().join(format!(
        "codeswitch-file-entry-campaign-{seed}-{}",
        Uuid::new_v4()
    ));
    fs::create_dir(&output).unwrap();
    eprintln!("File-entry crash evidence: {}", output.display());
    let schedule = schedule(seed, count);
    write_json_new(&output.join("plan.json"),&serde_json::json!({"schemaVersion":1,"seed":seed,"trials":count,"points":POINTS,"schedule":schedule,"childTest":CHILD,"childBoundaryTimeoutSeconds":30,"scope":"disposable original Explorer create-file operations only; no installed/provider/remote action qualification"})).unwrap();
    let mut results = Vec::new();
    let mut coverage = BTreeMap::<String, usize>::new();
    for (number, point) in schedule.into_iter().enumerate() {
        let original = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            trial(&output, seed, number, point)
        }));
        let outcome = match original {
            Ok(outcome) => outcome,
            Err(panic) => {
                write_json_new(&output.join("failure.json"), &serde_json::json!({"seed":seed,"trial":number,"point":point,"error":"Original trial panicked; inspect the preserved panic output and fixture", "passed":results.len()})).unwrap();
                std::panic::resume_unwind(panic);
            }
        };
        match outcome {
            Ok(record) => {
                write_json_new(&output.join(format!("trial-{number:04}.json")), &record).unwrap();
                *coverage.entry(point.into()).or_default() += 1;
                results.push(record);
            }
            Err(error) => {
                write_json_new(&output.join("failure.json"),&serde_json::json!({"seed":seed,"trial":number,"point":point,"error":error.to_string(),"passed":results.len()})).unwrap();
                panic!("File-entry campaign failed: {error}; {}", output.display());
            }
        }
    }
    write_json_new(&output.join("summary.json"),&serde_json::json!({"schemaVersion":1,"seed":seed,"trials":count,"passed":results.len(),"coverage":coverage,"results":results})).unwrap();
}
