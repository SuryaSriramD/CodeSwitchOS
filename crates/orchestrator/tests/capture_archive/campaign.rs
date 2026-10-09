//! Opt-in real SIGKILL at original capture publication/ACK boundaries.
//! Synthetic repositories only; no provider, external service or activation.
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::process::ExitStatusExt,
    process::{Child, Command as ProcessCommand, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

type CampaignResult<T> = Result<T, Box<dyn std::error::Error>>;
const CHILD: &str = "crash_campaign::capture_crash_campaign_child";
const CHILD_ENV: &str = "CODESWITCH_CAPTURE_CAMPAIGN_CHILD";
const PREFIX: &str = "CODESWITCH_CAPTURE_CRASH_V1 ";
const POINTS: [&str; 7] = [
    "intent",
    "manifest",
    "partial",
    "last-chunk",
    "authenticated",
    "committed",
    "ack_sent",
];

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    request: CaptureRequest,
    two_chunks: bool,
    original_sha256: String,
    original_bytes: usize,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Frame {
    Boundary {
        request: String,
        point: String,
    },
    Ack {
        request: String,
        receipt_sha256: String,
    },
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Trial {
    trial: usize,
    point: String,
    request: String,
    received_acks: usize,
    exit_signal: i32,
    recoverable: bool,
    committed_before_recovery: bool,
    cold_reopens: usize,
    original_events: usize,
    original_sha256: String,
    recovered_receipt_sha256: Option<String>,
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
fn ensure(value: bool, message: &str) -> CampaignResult<()> {
    if value {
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
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn receipt_digest(receipt: &CaptureReceipt) -> CampaignResult<String> {
    // Duplicate is a recovery observation; capture and selection are immutable.
    Ok(digest(&serde_json::to_vec(&(
        &receipt.capture,
        &receipt.selection,
    ))?))
}
fn emit(frame: &Frame) -> CampaignResult<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(PREFIX.as_bytes())?;
    serde_json::to_writer(&mut stdout, frame)?;
    stdout.write_all(b"\n")?;
    stdout.flush()?;
    Ok(())
}
fn boundary(request: &str, point: &str) -> CampaignResult<()> {
    emit(&Frame::Boundary {
        request: request.into(),
        point: point.into(),
    })?;
    let mut line = String::new();
    io::stdin().lock().take(64).read_line(&mut line)?;
    ensure(line == "continue\n", "Original capture parent disconnected")
}

#[test]
#[ignore = "Private capture campaign child; invoke only through the seeded parent"]
fn capture_crash_campaign_child() {
    let directory =
        PathBuf::from(std::env::var_os(CHILD_ENV).expect("synthetic fixture directory"));
    let input: Input =
        serde_json::from_reader(File::open(directory.join("input.json")).unwrap()).unwrap();
    let service = CoordinatorService::new(Store::open(directory.join("archive.db"), &KEY).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let request = &input.request;
    let preparation = service
        .capture_archives()
        .prepare(&session, request)
        .unwrap();
    boundary(&request.command_id, "intent").unwrap();
    let blobs = BlobStore::open(directory.join("blobs"), &KEY).unwrap();
    let publication = preparation
        .publish_observed(&blobs, |event| {
            let point = match event {
                CapturePublicationBoundary::ManifestStaged => Some("manifest"),
                CapturePublicationBoundary::ChunkPublished(1) if input.two_chunks => {
                    Some("partial")
                }
                CapturePublicationBoundary::ChunkPublished(2) if input.two_chunks => {
                    Some("last-chunk")
                }
                CapturePublicationBoundary::ArchiveAuthenticated => Some("authenticated"),
                _ => None,
            };
            if let Some(point) = point {
                boundary(&request.command_id, point).unwrap();
            }
        })
        .unwrap();
    let receipt = service
        .capture_archives()
        .commit(&session, &publication)
        .unwrap();
    assert!(!receipt.duplicate);
    boundary(&request.command_id, "committed").unwrap();
    emit(&Frame::Ack {
        request: request.command_id.clone(),
        receipt_sha256: receipt_digest(&receipt).unwrap(),
    })
    .unwrap();
    boundary(&request.command_id, "ack_sent").unwrap();
    panic!("Original capture child passed its requested crash boundary");
}

fn original_uuid(seed: u64, trial: usize) -> Uuid {
    let hash = Sha256::digest(format!("capture-original-v1:{seed}:{trial}"));
    let mut bytes: [u8; 16] = hash[..16].try_into().unwrap();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}
fn event_count(path: &Path, project: Uuid) -> CampaignResult<usize> {
    let store = Store::open(path, &KEY)?;
    store.integrity_check()?;
    Ok(store
        .replay(&project.to_string(), 0, 1000)?
        .iter()
        .filter(|e| e.kind == "baselineCaptured")
        .count())
}
fn trial(output: &Path, seed: u64, number: usize, point: &str) -> CampaignResult<Trial> {
    let directory = output.join(format!("trial-{number:04}"));
    fs::create_dir(&directory)?;
    let directory = directory.canonicalize()?;
    let root = directory.join("source");
    git2::Repository::init(&root)?;
    let two_chunks = matches!(point, "partial" | "last-chunk");
    let entropy = Sha256::digest(format!("capture-payload-v1:{seed}:{number}"));
    let size = if two_chunks {
        CAPTURE_CHUNK_BYTES + 73 + usize::from(entropy[0])
    } else {
        73 + usize::from(entropy[0])
    };
    let original: Vec<u8> = (0..size).map(|i| entropy[i % entropy.len()]).collect();
    fs::write(root.join("file.txt"), &original)?;
    let database = directory.join("archive.db");
    let service = CoordinatorService::new(Store::open(&database, &KEY)?);
    let project: Uuid = service
        .execute(Command {
            command_id: "project".into(),
            expected_revision: 0,
            actor: Actor::User,
            operation: Operation::CreateProject {
                name: "Seeded capture fixture".into(),
                root_path: root
                    .to_str()
                    .ok_or_else(|| io::Error::other("fixture path"))?
                    .into(),
            },
        })?
        .project
        .ok_or_else(|| io::Error::other("fixture project"))?
        .id
        .parse()?;
    drop(service);
    let request = CaptureRequest {
        command_id: original_uuid(seed, number).to_string(),
        expected_project_id: project,
        expected_selection_revision: 0,
        selected_paths: vec!["file.txt".into()],
        limits: SnapshotLimits::default(),
    };
    let input = Input {
        request,
        two_chunks,
        original_sha256: digest(&original),
        original_bytes: size,
    };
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
    let owned = child.0.as_mut().unwrap();
    let mut stdin = owned
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("child stdin"))?;
    let stdout = owned
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("child stdout"))?;
    let mut raw = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("child-stdout.log"))?;
    // The reader emits at most 128 bounded lines; no join can block on a full queue.
    let (sender, receiver) = mpsc::channel();
    let reader = thread::spawn(move || {
        let mut source = BufReader::new(stdout);
        for _ in 0..128 {
            let mut line = String::new();
            match Read::by_ref(&mut source).take(4096).read_line(&mut line) {
                Ok(0) => return,
                Ok(_) => {
                    if let Err(error) = raw.write_all(line.as_bytes()).and_then(|_| raw.sync_all())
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
        let _ = sender.send(Err(io::Error::other("child protocol bound exceeded")));
    });
    let expected: Vec<_> = POINTS
        .into_iter()
        .filter(|p| two_chunks || !matches!(*p, "partial" | "last-chunk"))
        .collect();
    let mut observed = Vec::new();
    let mut ack = None;
    let protocol = (|| -> CampaignResult<()> {
        loop {
            let line = receiver.recv_timeout(Duration::from_secs(30))??;
            let Some((_, payload)) = line.split_once(PREFIX) else {
                continue;
            };
            match serde_json::from_str::<Frame>(payload.trim())? {
                Frame::Boundary {
                    request,
                    point: actual,
                } => {
                    ensure(
                        request == input.request.command_id,
                        "boundary original changed",
                    )?;
                    ensure(
                        expected.get(observed.len()).is_some_and(|p| *p == actual),
                        "boundary sequence changed",
                    )?;
                    observed.push(actual.clone());
                    if actual == point {
                        owned.kill()?;
                        return Ok(());
                    }
                    stdin.write_all(b"continue\n")?;
                    stdin.flush()?;
                }
                Frame::Ack {
                    request,
                    receipt_sha256,
                } => {
                    ensure(
                        point == "ack_sent"
                            && ack.is_none()
                            && observed.last().is_some_and(|p| p == "committed")
                            && request == input.request.command_id,
                        "unexpected ACK",
                    )?;
                    ensure(
                        receipt_sha256.len() == 64
                            && receipt_sha256.bytes().all(|c| c.is_ascii_hexdigit()),
                        "malformed ACK",
                    )?;
                    journal.write_all(payload.as_bytes())?;
                    journal.sync_all()?;
                    ack = Some(receipt_sha256);
                }
            }
        }
    })();
    // Even protocol failure reaps this same original and joins its reader.
    if protocol.is_err() {
        let _ = owned.kill();
    }
    let status = owned.wait()?;
    child.0.take();
    drop(stdin);
    let joined = reader
        .join()
        .map_err(|_| io::Error::other("protocol reader panicked"));
    write_new(&directory.join("boundaries.json"), &observed)?;
    protocol?;
    joined?;
    ensure(
        status.signal() == Some(libc::SIGKILL),
        "original was not killed with SIGKILL",
    )?;
    ensure(
        receiver.try_iter().next().is_none(),
        "late unrecorded protocol output",
    )?;
    ensure(
        ack.is_some() == (point == "ack_sent"),
        "missing received ACK",
    )?;
    journal.sync_all()?;
    drop(journal);
    let lines = BufReader::new(File::open(directory.join("received-acks.jsonl"))?)
        .lines()
        .collect::<io::Result<Vec<_>>>()?;
    ensure(
        lines.len() == usize::from(ack.is_some()),
        "ACK journal count mismatch",
    )?;
    for line in lines {
        match serde_json::from_str::<Frame>(&line)? {
            Frame::Ack {
                request,
                receipt_sha256,
            } => ensure(
                request == input.request.command_id && Some(receipt_sha256) == ack,
                "ACK journal identity mismatch",
            )?,
            _ => return Err(io::Error::other("non-ACK journal entry").into()),
        }
    }
    let committed = matches!(point, "committed" | "ack_sent");
    let recoverable = matches!(
        point,
        "last-chunk" | "authenticated" | "committed" | "ack_sent"
    );
    ensure(
        event_count(&database, project)? == usize::from(committed),
        "unexpected event before recovery",
    )?;
    // Only the synthetic source is removed. Recovery must use saved bytes; a
    // later changed source may never be silently recaptured by this request.
    fs::remove_dir_all(&root)?;
    let mut recovered_digest = None;
    for pass in 0..3 {
        let service = CoordinatorService::new(Store::open(&database, &KEY)?);
        let session = service.begin_execution_lifecycle()?;
        let blobs = BlobStore::open(directory.join("blobs"), &KEY)?;
        let request = &input.request;
        if pass == 0 {
            ensure(
                service.capture_archives().pending_requests(&session)?.len()
                    == usize::from(!committed),
                "original pending count mismatch",
            )?;
        }
        let publication = service
            .capture_archives()
            .prepare(&session, request)
            .and_then(|p| p.publish(&blobs));
        if recoverable {
            let publication = publication?;
            let bytes = bytes(publication.snapshot(), "file.txt");
            ensure(
                bytes == original && digest(&bytes) == input.original_sha256,
                "recovered original bytes changed",
            )?;
            let receipt = service.capture_archives().commit(&session, &publication)?;
            ensure(
                receipt.duplicate == (committed || pass > 0) && receipt.selection.revision == 1,
                "duplicate created a selection",
            )?;
            let observed = receipt_digest(&receipt)?;
            if let Some(expected) = &recovered_digest {
                ensure(*expected == observed, "cold original receipt changed")?;
            }
            if let Some(expected) = &ack {
                ensure(
                    *expected == observed,
                    "acknowledged receipt lost or changed",
                )?;
            }
            recovered_digest = Some(observed);
        } else {
            ensure(publication.is_err(), "incomplete original was recaptured")?;
            ensure(
                service.capture_archives().selection(project)?.is_none(),
                "incomplete original activated selection",
            )?;
        }
        ensure(
            service
                .capture_archives()
                .pending_requests(&session)?
                .is_empty(),
            "original pending recovery incomplete",
        )?;
        ensure(
            event_count(&database, project)? == usize::from(recoverable),
            "duplicate or missing capture event",
        )?;
        if pass == 0 {
            git2::Repository::init(&root)?;
            fs::write(
                root.join("file.txt"),
                b"changed source must never replace the original capture\n",
            )?;
        }
    }
    Ok(Trial {
        trial: number,
        point: point.into(),
        request: input.request.command_id,
        received_acks: usize::from(ack.is_some()),
        exit_signal: libc::SIGKILL,
        recoverable,
        committed_before_recovery: committed,
        cold_reopens: 3,
        original_events: usize::from(recoverable),
        original_sha256: input.original_sha256,
        recovered_receipt_sha256: recovered_digest,
    })
}

#[test]
#[ignore = "Opt-in seeded capture SIGKILL campaign; retains every synthetic fixture"]
fn seeded_capture_crash_campaign() {
    let seed: u64 = std::env::var("CODESWITCH_CAPTURE_CAMPAIGN_SEED")
        .unwrap_or_else(|_| "20261009".into())
        .parse()
        .expect("u64 seed");
    let count: usize = std::env::var("CODESWITCH_CAPTURE_CAMPAIGN_TRIALS")
        .unwrap_or_else(|_| "64".into())
        .parse()
        .expect("trial count");
    assert!((7..=1024).contains(&count));
    let output = std::env::temp_dir().join(format!(
        "codeswitch-capture-campaign-{seed}-{}",
        Uuid::new_v4()
    ));
    fs::create_dir(&output).unwrap();
    // Deterministic per-cycle hash ordering covers all seven real boundaries
    // before any repeats; the seed also changes request identity and payload.
    let schedule: Vec<_> = (0..count)
        .map(|n| {
            let mut order = POINTS;
            order.sort_by_key(|point| {
                digest(format!("capture-order-v1:{seed}:{}:{point}", n / POINTS.len()).as_bytes())
            });
            order[n % POINTS.len()]
        })
        .collect();
    eprintln!("Capture crash evidence: {}", output.display());
    write_new(&output.join("plan.json"), &serde_json::json!({"schemaVersion":1,"seed":seed,"trials":count,"schedule":schedule,"points":POINTS,"childTest":CHILD,"childBoundaryTimeoutSeconds":30,"scope":"Synthetic original capture publication, interrupted recovery and lost acknowledgments only"})).unwrap();
    let mut coverage = BTreeMap::<String, usize>::new();
    let mut results = Vec::new();
    for (number, point) in schedule.into_iter().enumerate() {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            trial(&output, seed, number, point)
        }))
        .unwrap_or_else(|_| {
            Err(io::Error::other(
                "Original trial panicked; retained child logs contain the failure",
            )
            .into())
        });
        match outcome {
            Ok(record) => {
                write_new(&output.join(format!("trial-{number:04}.json")), &record).unwrap();
                *coverage.entry(point.into()).or_default() += 1;
                results.push(record);
            }
            Err(error) => {
                write_new(&output.join("failure.json"), &serde_json::json!({"seed":seed,"trial":number,"point":point,"error":error.to_string(),"passed":results.len()})).unwrap();
                panic!("Capture campaign failed: {error}; {}", output.display());
            }
        }
    }
    write_new(&output.join("summary.json"), &serde_json::json!({"schemaVersion":1,"seed":seed,"trials":count,"passed":results.len(),"coverage":coverage,"results":results,"limitations":["Controlled process death at existing callbacks, not machine power loss","Synthetic project/native capture only; no provider inference","No handoff/activation, deletion, remote publication or reviewer campaign qualification"]})).unwrap();
    File::open(&output).unwrap().sync_all().unwrap();
}
