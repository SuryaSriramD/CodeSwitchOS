//! Opt-in native read benchmark over mixed, synthetic project activity persisted
//! by the real public coordinator APIs. No model, app data, Keychain or GUI.
#[path = "../tests/support/project_selection.rs"]
mod project_selection_fixture;
use codeswitch_orchestrator::{
    execution::{CoreSession, ExecutionAuthority},
    project_activity::ProjectRunInput,
    project_activity::{ActivityKind, ActivityUpdate, ProjectActivityEvent, RunOutcome, RunPhase},
    service::{
        projects::{OpenProjectRequest, ProjectOpenOperation},
        CoordinatorService,
    },
    Actor, Command, Operation, Provider,
};
use codeswitch_storage::{EventRecord, Store};
use codeswitch_workspace::source_control::{GitEngine, HistoryPage};
use project_selection_fixture::ProjectSelectionFixture as _;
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
const KEY: [u8; 32] = [0x71; 32]; // Public disposable-fixture key, never an app key.
const RUNS: usize = 20;
const EVENTS_PER_RUN: usize = 500; // Queue + start + 497 publications + final result.
const EVENTS: usize = RUNS * EVENTS_PER_RUN;
const COMMITS: usize = 120;
const WARMUPS: usize = 5;
const SAMPLES: usize = 100;
const GIB: u64 = 1024 * 1024 * 1024;
const MIN_FREE: u64 = 12 * GIB;
const MAX_DATABASE: u64 = 10 * GIB;
const SETUP_LIMIT: Duration = Duration::from_secs(45 * 60);
const TOTAL_LIMIT: Duration = Duration::from_secs(60 * 60);

fn ensure(ok: bool, message: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(message.into())
    }
}
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn ns(value: Duration) -> Result<u64> {
    Ok(value.as_nanos().try_into()?)
}
fn fresh(path: &Path) -> Result<File> {
    Ok(OpenOptions::new().write(true).create_new(true).open(path)?)
}
fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut file = fresh(path)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}
fn available(path: &Path) -> Result<u64> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let name = CString::new(path.as_os_str().as_bytes())?;
    let mut info = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // The NUL-terminated path and writable statvfs allocation outlive the call.
    if unsafe { libc::statvfs(name.as_ptr(), info.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let info = unsafe { info.assume_init() };
    Ok((info.f_bavail as u64).saturating_mul(info.f_frsize))
}
fn database_bytes(output: &Path) -> Result<u64> {
    let mut total = 0;
    for name in ["fixture.db", "fixture.db-wal", "fixture.db-shm"] {
        match fs::metadata(output.join(name)) {
            Ok(metadata) => total += metadata.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(total)
}
struct Run {
    output: PathBuf,
    started: Instant,
    phase: String,
    seeded: usize,
    samples: File,
    metrics: Vec<Value>,
}
impl Run {
    fn deadline(&self, setup: bool) -> Result<()> {
        ensure(
            self.started.elapsed() < if setup { SETUP_LIMIT } else { TOTAL_LIMIT },
            "fixture deadline exceeded between synchronous API calls",
        )
    }
    fn space(&self) -> Result<()> {
        ensure(
            available(&self.output)? >= 2 * GIB,
            "less than 2 GiB remains on fixture volume",
        )?;
        ensure(
            database_bytes(&self.output)? < MAX_DATABASE,
            "fixture database reached 10 GiB limit",
        )
    }
    fn measure(
        &mut self,
        name: &str,
        threshold_ns: u64,
        expected: &[u8],
        mut call: impl FnMut() -> Result<(Vec<u8>, u64)>,
    ) -> Result<()> {
        self.phase = name.into();
        eprintln!("{name}: {WARMUPS} warmups + {SAMPLES} measured samples");
        let mut durations = Vec::with_capacity(SAMPLES);
        for i in 0..WARMUPS + SAMPLES {
            self.deadline(false)?;
            let value = call();
            let record = match &value {
                Ok((bytes, elapsed)) => json!({"metric":name,"index":i,"warmup":i<WARMUPS,
                    "durationNs":elapsed,"exactResultMatches":bytes==expected,"serializedBytes":bytes.len()}),
                Err(error) => {
                    json!({"metric":name,"index":i,"warmup":i<WARMUPS,"error":error.to_string()})
                }
            };
            serde_json::to_writer(&mut self.samples, &record)?;
            self.samples.write_all(b"\n")?;
            self.samples.flush()?;
            let (bytes, elapsed) = value?;
            ensure(
                bytes == expected,
                "sample differs from validated original result",
            )?;
            if i >= WARMUPS {
                durations.push(elapsed);
            }
        }
        let mut sorted = durations.clone();
        sorted.sort_unstable();
        let p95 = sorted[(95 * SAMPLES).div_ceil(100) - 1];
        self.metrics
            .push(json!({"name":name,"samplesNs":durations,"p95Ns":p95,
            "thresholdNs":threshold_ns,"strictlyBelowThreshold":p95<threshold_ns,
            "resultSha256":sha(expected),"serializedBytes":expected.len()}));
        Ok(())
    }
}
fn timed<T: Serialize>(call: impl FnOnce() -> Result<T>) -> Result<(Vec<u8>, u64)> {
    let start = Instant::now();
    let value = call()?;
    let bytes = serde_json::to_vec(&value)?;
    let elapsed = ns(start.elapsed())?;
    Ok((bytes, elapsed))
}

/// Real local commits, distinct trees, fixed dates, branch and tag decorations.
/// Intentionally linear: frontend lane layout and merge-heavy history are separate gates.
fn git_fixture(root: &Path) -> Result<Vec<String>> {
    let repo = git2::Repository::init_opts(
        root,
        git2::RepositoryInitOptions::new().initial_head("main"),
    )?;
    fs::create_dir(root.join("src"))?;
    fs::create_dir(root.join("notes"))?;
    let mut config = repo.config()?;
    config.set_str("user.name", "Performance Fixture")?;
    config.set_str("user.email", "fixture@example.invalid")?;
    config.set_bool("commit.gpgsign", false)?;
    config.set_str("core.hooksPath", "/dev/null")?;
    let mut ids = Vec::with_capacity(COMMITS);
    for i in 0..COMMITS {
        let path = format!("src/module-{:02}.txt", i % 12);
        fs::write(
            root.join(&path),
            format!("fixture commit {i:03}\nmodule={}\n", i % 12),
        )?;
        let mut index = repo.index()?;
        index.add_path(Path::new(&path))?;
        index.write()?;
        let tree = repo.find_tree(index.write_tree()?)?;
        let sig = git2::Signature::new(
            "Performance Fixture",
            "fixture@example.invalid",
            &git2::Time::new(1_700_000_000 + i as i64 * 60, 0),
        )?;
        let parent = ids
            .last()
            .map(|id: &String| repo.find_commit(git2::Oid::from_str(id)?))
            .transpose()?;
        let parents: Vec<_> = parent.iter().collect();
        let id = repo.commit(
            Some("HEAD"),
            &sig,
            &sig,
            &format!("Fixture {i:03}: update module {:02}", i % 12),
            &tree,
            &parents,
        )?;
        ids.push(id.to_string());
        if i == 39 {
            repo.tag_lightweight("fixture-v1", &repo.find_object(id, None)?, false)?;
        }
        if i == 79 {
            repo.branch("fixture-checkpoint", &repo.find_commit(id)?, false)?;
        }
    }
    Ok(ids)
}

struct Expected {
    run_id: Uuid,
    kind: ActivityKind,
    text: String,
    paths: Vec<String>,
    references: Vec<String>,
}
fn remember(expected: &mut Vec<Expected>, run_id: Uuid, update: &ActivityUpdate) {
    expected.push(Expected {
        run_id,
        kind: update.kind.clone(),
        text: update.text.clone(),
        paths: update.affected_paths.clone(),
        references: update.evidence_refs.clone(),
    });
}
fn plain(kind: ActivityKind, text: impl Into<String>) -> ActivityUpdate {
    ActivityUpdate {
        kind,
        text: text.into(),
        affected_paths: vec![],
        evidence_refs: vec![],
    }
}
fn seed(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    revision: u64,
    root: &Path,
    run: &mut Run,
) -> Result<Vec<Expected>> {
    let domains = [
        "editor parser",
        "transport retry",
        "storage recovery",
        "git history",
        "accessibility focus",
        "approval scope",
        "context retrieval",
        "extension activation",
    ];
    let mut expected = Vec::with_capacity(EVENTS);
    for r in 0..RUNS {
        run.deadline(true)?;
        run.space()?;
        let writer =
            service.reserve_direct_chat_writer(session, project, revision, Uuid::new_v4())?;
        let handle = service.register_project_run(
            session,
            &writer,
            ProjectRunInput {
                conversation_id: format!("synthetic-fixture-conversation-{r:02}"),
                task_id: None,
                parent_run_id: None,
                provider: if r % 2 == 0 {
                    Provider::Codex
                } else {
                    Provider::Claude
                },
                objective: format!(
                    "Synthetic native activity fixture for {}; no provider launched",
                    domains[r % domains.len()]
                ),
                depends_on: vec![],
                parallel_enabled: false,
            },
        )?;
        remember(
            &mut expected,
            handle.run_id,
            &plain(ActivityKind::Progress, "Conversation queued."),
        );
        ensure(
            service.try_start_project_run(session, &handle)?,
            "fixture run not admitted",
        )?;
        remember(
            &mut expected,
            handle.run_id,
            &plain(ActivityKind::Started, "Provider process admitted."),
        );
        let path = format!("notes/run-{r:02}.txt");
        let mut file_bytes = format!("synthetic run {r:02} initial note\n").into_bytes();
        fs::write(root.join(&path), &file_bytes)?;
        for i in 0..EVENTS_PER_RUN - 3 {
            run.deadline(true)?;
            let domain = domains[(r + i) % domains.len()];
            let mut update = if i % 100 == 0 {
                plain(
                    ActivityKind::Progress,
                    "nativefixture rankprobe bounded original observation",
                )
            } else if r == 0 && i == 3 {
                plain(
                    ActivityKind::Progress,
                    "nativefixture rarecanaryomega archived original observation",
                )
            } else if i % 100 == 98 {
                plain(ActivityKind::Decision, format!("nativefixture {domain}: preserve input identity and explicit user approval in fixture run {r:02}, step {i:03}."))
            } else if i % 100 == 99 {
                plain(ActivityKind::Blocker, format!("nativefixture {domain}: synthetic missing dependency at run {r:02}, step {i:03}; not a provider failure."))
            } else if i % 50 == 47 {
                // An actual bounded local assertion, not an assistant claim that tests passed.
                let observed = fs::read(root.join(&path))?;
                ensure(observed == file_bytes, "fixture file digest check failed")?;
                let mut update = plain(ActivityKind::CheckResult,
                    format!("nativefixture {domain}: local fixture byte equality check passed for {path}; {} bytes; no external test command.", observed.len()));
                update
                    .evidence_refs
                    .push(format!("fixture-sha256:{}", sha(&observed)));
                update
            } else if i % 10 == 2 {
                file_bytes = format!("synthetic run {r:02}, actual note write {i:03}\n{domain}\n")
                    .into_bytes();
                fs::write(root.join(&path), &file_bytes)?;
                let mut update = plain(
                    ActivityKind::FilesChanged,
                    format!("nativefixture {domain}: wrote fixture note {path}, revision {i:03}."),
                );
                update.affected_paths.push(path.clone());
                update
                    .evidence_refs
                    .push(format!("fixture-sha256:{}", sha(&file_bytes)));
                update
            } else if i % 5 == 1 {
                plain(ActivityKind::Intention, format!("nativefixture {domain}: proposed inspection for run {r:02}, step {i:03}; intention is not execution evidence."))
            } else {
                plain(ActivityKind::Progress, format!("nativefixture {domain}: synthetic observation {r:02}/{i:03}. {}",
                    "Fixture context retains identifiers, file paths and bounded observations. ".repeat(1 + i%7)))
            };
            // Keep explicit original source identities, except the deliberately tied rank probe.
            if i % 100 != 0 {
                update
                    .evidence_refs
                    .push(format!("fixture:run-{r:02}:step-{i:03}"));
            }
            let sequence = service.publish_project_activity(session, &handle, update.clone())?;
            remember(&mut expected, handle.run_id, &update);
            ensure(
                sequence == expected.len() as u64,
                "activity sequence skipped or duplicated",
            )?;
            run.seeded = expected.len();
            if run.seeded.is_multiple_of(100) {
                run.space()?;
            }
        }
        let (outcome, label) = match r % 10 {
            8 => (RunOutcome::Failed, "failed synthetic scenario"),
            9 => (RunOutcome::Stopped, "stopped synthetic scenario"),
            _ => (RunOutcome::Completed, "completed synthetic scenario"),
        };
        let summary =
            format!("nativefixture {label} {r:02}; no model or provider process was launched.");
        service.finish_project_run(session, &handle, outcome, &summary)?;
        remember(
            &mut expected,
            handle.run_id,
            &plain(ActivityKind::Result, summary),
        );
        // This fixture launched no native provider or command process. Its synchronous writes ended.
        service.finish_direct_chat_writer(session, &writer, true)?;
        run.seeded = expected.len();
        eprintln!(
            "seeded {}/{} native activity events; database {} MiB",
            run.seeded,
            EVENTS,
            database_bytes(&run.output)? / (1024 * 1024)
        );
    }
    ensure(expected.len() == EVENTS, "wrong fixture event count")?;
    Ok(expected)
}

fn replay(store: &Store, scope: &str) -> Result<Vec<EventRecord>> {
    let mut all = Vec::new();
    let mut cursor = 0;
    loop {
        let page = store.replay(scope, cursor, 1000)?;
        if page.is_empty() {
            break;
        }
        for row in &page {
            ensure(
                row.project_id == scope && row.sequence > cursor,
                "replay order/scope mismatch",
            )?;
            cursor = row.sequence;
        }
        all.extend(page);
    }
    Ok(all)
}
fn validate_events(
    rows: &[EventRecord],
    project: Uuid,
    expected: &[Expected],
) -> Result<BTreeMap<String, usize>> {
    ensure(
        rows.len() == EVENTS && rows.len() == expected.len(),
        "persisted history is incomplete",
    )?;
    let mut ids = BTreeSet::new();
    let mut kinds = BTreeMap::new();
    for (i, (row, original)) in rows.iter().zip(expected).enumerate() {
        let event: ProjectActivityEvent = serde_json::from_value(row.payload.clone())?;
        ensure(
            row.kind == "projectActivity"
                && ids.insert(event.id)
                && event.project_id == project
                && event.sequence == i as u64 + 1
                && event.run_id == Some(original.run_id)
                && event.kind == original.kind
                && event.text == original.text
                && event.affected_paths == original.paths
                && event.evidence_refs == original.references,
            "stored event differs from original fixture publication",
        )?;
        *kinds.entry(format!("{:?}", event.kind)).or_insert(0) += 1;
    }
    Ok(kinds)
}
fn hydrate(service: &CoordinatorService, session: &CoreSession, project: Uuid) -> Result<Value> {
    Ok(
        json!({"snapshot":service.snapshot()?,"catalog":service.project_catalog(session)?,
        "activity":service.project_activity(session, project)?,
        "firstEvidencePage":service.read_project_activity_evidence(session, project, 0, 100)?}),
    )
}
fn git_page(root: &Path) -> Result<(String, HistoryPage)> {
    // Same native engine discovery/open/page sequence as ide_workspace::history.
    let engine = GitEngine::discover()?;
    let repo = engine.open(root)?;
    Ok((repo.id().into(), engine.history_page(&repo, None, 100)?))
}
fn verify_git(page: &HistoryPage, ids: &[String]) -> Result<()> {
    ensure(
        page.commits.len() == 100
            && page
                .next_cursor
                .as_ref()
                .is_some_and(|c| c.offset == 100 && c.refs_token == page.refs_token),
        "Git first-page/cursor mismatch",
    )?;
    for (offset, commit) in page.commits.iter().enumerate() {
        let index = COMMITS - 1 - offset;
        ensure(
            commit.id == ids[index]
                && commit.parents == vec![ids[index - 1].clone()]
                && commit.author == "Performance Fixture"
                && commit.subject == format!("Fixture {index:03}: update module {:02}", index % 12),
            "Git row differs from original real commit",
        )?;
    }
    ensure(
        page.commits[0]
            .refs
            .iter()
            .any(|name| name.contains("main"))
            && page
                .commits
                .iter()
                .any(|c| c.refs.iter().any(|r| r.contains("fixture-v1")))
            && page
                .commits
                .iter()
                .any(|c| c.refs.iter().any(|r| r.contains("fixture-checkpoint"))),
        "Git decoration evidence missing",
    )
}
fn fingerprint(
    store: &Store,
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    shadow: Uuid,
) -> Result<String> {
    let mut hasher = Sha256::new();
    for scope in [
        format!("project-activity:{project}"),
        format!("project-activity:{shadow}"),
        project.to_string(),
        shadow.to_string(),
        "application:projects".into(),
        "application:execution".into(),
        "application:direct-chat-reservations".into(),
    ] {
        hasher.update(serde_json::to_vec(&replay(store, &scope)?)?);
    }
    hasher.update(serde_json::to_vec(&hydrate(service, session, project)?)?);
    hasher.update(serde_json::to_vec(
        &service.project_activity(session, shadow)?,
    )?);
    hasher.update(serde_json::to_vec(
        &ExecutionAuthority::new(store).snapshot()?,
    )?);
    Ok(format!("{:x}", hasher.finalize()))
}

fn benchmark(run: &mut Run) -> Result<Value> {
    let root = run.output.join("project");
    let commits = git_fixture(&root)?;
    let database = run.output.join("fixture.db");
    let service = CoordinatorService::new(Store::open(&database, &KEY)?);
    let session = service.begin_execution_lifecycle()?;
    let snapshot = service.execute(Command {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: 0,
        actor: Actor::User,
        operation: Operation::CreateProject {
            name: "Mixed native activity performance fixture".into(),
            root_path: fs::canonicalize(&root)?
                .to_str()
                .ok_or("non-UTF8 root")?
                .into(),
        },
    })?;
    let project = Uuid::parse_str(&snapshot.project.as_ref().ok_or("project missing")?.id)?;
    let expected = seed(&service, &session, project, snapshot.revision, &root, run)?;
    let shadow_root = run.output.join("shadow-project");
    fs::create_dir(&shadow_root)?;
    let catalog = service.project_catalog(&session)?;
    let shadow_receipt = service.open_project_fixture(
        &session,
        &OpenProjectRequest {
            command_id: Uuid::new_v4().to_string(),
            expected_project_id: Some(project),
            expected_project_revision: catalog.project_revision,
            expected_catalog_revision: catalog.revision,
            operation: ProjectOpenOperation::Register {
                name: "Scope exclusion fixture".into(),
                root_path: fs::canonicalize(&shadow_root)?
                    .to_str()
                    .ok_or("non-UTF8 shadow")?
                    .into(),
            },
        },
    )?;
    let shadow = shadow_receipt.project_id;
    for i in 0..32 {
        service.publish_project_decision(
            &session,
            shadow,
            &format!("nativefixture rankprobe rarecanaryomega shadow exclusion {i:02}"),
        )?;
    }
    service.open_project_fixture(
        &session,
        &OpenProjectRequest {
            command_id: Uuid::new_v4().to_string(),
            expected_project_id: Some(shadow),
            expected_project_revision: shadow_receipt.project_revision,
            expected_catalog_revision: shadow_receipt.catalog_revision,
            operation: ProjectOpenOperation::Select {
                project_id: project,
            },
        },
    )?;
    let store = Store::open(&database, &KEY)?;
    store.integrity_check()?;
    let scope = format!("project-activity:{project}");
    let rows = replay(&store, &scope)?;
    let counts = validate_events(&rows, project, &expected)?;
    let activity = service.project_activity(&session, project)?;
    ensure(
        activity.latest_sequence == EVENTS as u64
            && activity.events.len() == 512
            && activity.checkpoint.archived_event_count == (EVENTS - 512) as u64
            && activity.runs.len() == RUNS
            && activity.runs.iter().all(|r| {
                matches!(
                    r.phase,
                    RunPhase::Completed | RunPhase::Failed | RunPhase::Stopped
                ) && r.delivery.is_none()
                    && r.delivered_through_sequence == 0
            }),
        "activity projection invariant failed",
    )?;
    // Public evidence pagination must reconstruct all 10,000 original rows, beyond the 512 window.
    let mut cursor = 0;
    let mut offset = 0;
    loop {
        run.deadline(true)?;
        let page = service.read_project_activity_evidence(&session, project, cursor, 100)?;
        ensure(!page.entries.is_empty(), "unexpected empty activity page")?;
        for event in &page.entries {
            ensure(
                rows.get(offset).map(|r| &r.payload) == Some(&serde_json::to_value(event)?),
                "coordinator evidence page changed original content",
            )?;
            offset += 1;
        }
        ensure(
            page.next_storage_cursor > cursor,
            "evidence cursor did not advance",
        )?;
        cursor = page.next_storage_cursor;
        if !page.has_more {
            break;
        }
    }
    ensure(
        offset == EVENTS,
        "coordinator evidence pagination lost events",
    )?;
    let hydration = serde_json::to_vec(&hydrate(&service, &session, project)?)?;
    let before = fingerprint(&store, &service, &session, project, shadow)?;
    let setup_ns = ns(run.started.elapsed())?;
    run.space()?;
    run.measure(
        "reopenedStoreNativeProjectReadModelAndSerialization",
        2_000_000_000,
        &hydration,
        || {
            let start = Instant::now();
            let reopened = CoordinatorService::new(Store::open(&database, &KEY)?);
            let bytes = serde_json::to_vec(&hydrate(&reopened, &session, project)?)?;
            let elapsed = ns(start.elapsed())?; // Connection destruction is excluded.
            Ok((bytes, elapsed))
        },
    )?;
    run.measure(
        "warmNativeProjectReadModelAndSerialization",
        2_000_000_000,
        &hydration,
        || timed(|| hydrate(&service, &session, project)),
    )?;
    let original: BTreeMap<_, _> = rows.iter().map(|row| (row.id.as_str(), row)).collect();
    let mut queries = vec![];
    for (name, query, total) in [
        ("broad", "nativefixture", EVENTS - RUNS * 2),
        ("ties", "rankprobe", RUNS * 5),
        ("archivedRare", "rarecanaryomega", 1),
        ("absent", "neverstoredcanaryterm", 0),
    ] {
        let expected_ids: BTreeSet<_> = rows
            .iter()
            .filter(|row| {
                row.payload["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(query))
            })
            .map(|r| r.id.as_str())
            .collect();
        ensure(
            expected_ids.len() == total,
            "query fixture cardinality mismatch",
        )?;
        let hits = store.search_kind(&scope, "projectActivity", query, 100)?;
        ensure(hits.len() == total.min(100), "search count mismatch")?;
        let mut seen = BTreeSet::new();
        for hit in &hits {
            ensure(
                seen.insert(hit.id.as_str())
                    && expected_ids.contains(hit.id.as_str())
                    && original
                        .get(hit.id.as_str())
                        .is_some_and(|original| *original == hit),
                "search returned changed, foreign, duplicate or nonmatching evidence",
            )?;
        }
        if total <= 100 {
            ensure(
                seen == expected_ids,
                "search omitted exact matching identities",
            )?;
        }
        let bytes = serde_json::to_vec(&hits)?;
        queries.push(json!({"name":name,"query":query,"matchingOriginalEvents":total,
            "returnedEvents":hits.len(),"eventIds":hits.iter().map(|r| &r.id).collect::<Vec<_>>(),
            "rankingValidation":"Original rows and cardinality independently checked; every timed ordered result must match these validated bytes. BM25 algorithm equivalence belongs to storage ranking tests."}));
        run.measure(
            &format!("nativeActivityStorageSearch_{name}"),
            300_000_000,
            &bytes,
            || timed(|| Ok(store.search_kind(&scope, "projectActivity", query, 100)?)),
        )?;
    }
    let page = git_page(&root)?;
    verify_git(&page.1, &commits)?;
    let engine = GitEngine::discover()?;
    let repo = engine.open(&root)?;
    let tail = engine.history_page(&repo, page.1.next_cursor.as_ref(), 100)?;
    ensure(
        tail.next_cursor.is_none()
            && tail
                .commits
                .iter()
                .map(|c| &c.id)
                .eq(commits[..20].iter().rev()),
        "Git second page did not prove all 120 commits",
    )?;
    let git_bytes = serde_json::to_vec(&page)?;
    run.measure(
        "nativeGitDiscoverOpenFirst100AndSerialization",
        2_000_000_000,
        &git_bytes,
        || timed(|| git_page(&root)),
    )?;
    ensure(
        serde_json::to_vec(&git_page(&root)?)? == git_bytes,
        "Git refs/rows changed during timing",
    )?;
    ensure(
        fingerprint(&store, &service, &session, project, shadow)? == before,
        "read workload changed measured evidence, authority or read models",
    )?;
    store.integrity_check()?;
    let passed = run
        .metrics
        .iter()
        .all(|m| m["strictlyBelowThreshold"] == true);
    Ok(
        json!({"schemaVersion":1,"status":if passed {"complete"} else {"thresholdExceeded"},
        "thresholdsMet":passed,"seedNsIncludingValidation":setup_ns,"totalNs":ns(run.started.elapsed())?,
        "warmupsPerMetric":WARMUPS,"measuredSamplesPerMetric":SAMPLES,
        "percentile":"nearest rank sorted[ceil(0.95*N)-1]","metrics":run.metrics,
        "fixture":{"nativeActivityEvents":EVENTS,"nativeBookkeepingRuns":RUNS,
            "activityKinds":counts,"liveWindow":activity.events.len(),
            "archivedEvents":activity.checkpoint.archived_event_count,
            "retainedCheckpointEvents":activity.checkpoint.decisions_and_blockers.len(),
            "shadowProjectEvents":32,"realGitCommits":commits.len(),"gitTopology":"linear with branch and tag decorations",
            "gitObjectIds":commits,"activityRowsSha256":sha(&serde_json::to_vec(&rows)?),
            "publicKey":"32 bytes of 0x71; disposable data only","databaseBytes":database_bytes(&run.output)?},
        "search":queries,"measuredStateFingerprint":before,"measuredStateUnchanged":true,
        "timing":"Public native APIs plus JSON serialization. Fixture creation, correctness checks, logging and connection destruction excluded. Reopened connections use warm OS cache.",
        "scope":"Synthetic but mixed activity written through real coordinator lifecycle APIs. Provider labels are inert fixture metadata; no model or provider process ran. Search is Store::search_kind over native projectActivity records. Project hydration reads snapshot, catalog, activity and first 100 durable evidence rows; it does not call the mutating open_project navigation command in each timed sample. Git uses the IDE's native discover/open/history_page backend sequence; no Wry, IPC, app startup, Keychain, graph layout or rendering.",
        "limitations":{"savedChatSearchMeasured":false,"savedChatReason":"Direct-chat journal persists an opaque projection with zero search events; desktop project_evidence queries legacy evidence, not projectActivity. This fixture neither injects chat JSON nor changes indexing contracts.",
            "nativeCheckpointAssemblyMeasured":false,"desktopProjectOpenGateProven":false,
            "desktopSearchGateProven":false,"desktopGitGraphGateProven":false,
            "mergeHeavyGitMeasured":false,"coldCacheMeasured":false},
        "bounds":{"setupSeconds":SETUP_LIMIT.as_secs(),"totalSeconds":TOTAL_LIMIT.as_secs(),
            "maxDatabaseBytes":MAX_DATABASE,"minimumStartFreeBytes":MIN_FREE,
            "minimumRemainingFreeBytes":2*GIB,"enforcement":"Checked between synchronous calls; no hard preemption of a blocked call. Disk checks every 100 activity publications and run boundary."}}),
    )
}

fn provenance() -> Result<Value> {
    macro_rules! source {
        ($path:literal) => {
            ($path, sha(include_bytes!(concat!("../../../", $path))))
        };
    }
    let sources = [
        source!("Cargo.lock"),
        source!("crates/orchestrator/examples/mixed_project_performance.rs"),
        source!("crates/orchestrator/src/project_activity.rs"),
        source!("crates/orchestrator/src/projects.rs"),
        source!("crates/orchestrator/src/direct_chat.rs"),
        source!("crates/orchestrator/src/service.rs"),
        source!("crates/orchestrator/src/execution.rs"),
        source!("crates/storage/src/lib.rs"),
        source!("crates/workspace/src/source_control.rs"),
        source!("crates/workspace/src/source_control_history.rs"),
        source!("crates/workspace/src/source_control_process.rs"),
    ];
    Ok(
        json!({"embeddedSelectedSourceSha256":sources.into_iter().collect::<BTreeMap<_,_>>(),
        "executableSha256":sha(&fs::read(std::env::current_exe()?)?),
        "architecture":std::env::consts::ARCH,"os":std::env::consts::OS,
        "debugAssertions":cfg!(debug_assertions),"crateVersion":env!("CARGO_PKG_VERSION"),
        "sourceCoverage":"Selected compile-time inputs only, not a complete reproducible-build attestation. Retain Cargo command, compiler version, host/OS and build log with this run."}),
    )
}
fn main_result() -> Result<()> {
    ensure(
        std::env::var("CODESWITCH_VERIFY_MIXED_PERFORMANCE").as_deref() == Ok("1"),
        "set CODESWITCH_VERIFY_MIXED_PERFORMANCE=1 for the explicit disposable fixture run",
    )?;
    let args: Vec<_> = std::env::args().skip(1).collect();
    ensure(
        args.len() == 2 && args[0] == "--output",
        "usage: --output NEW_ABSOLUTE_DIRECTORY",
    )?;
    let output = PathBuf::from(&args[1]);
    ensure(
        output.is_absolute() && !output.exists(),
        "output must be a new absolute directory",
    )?;
    ensure(
        available(output.parent().ok_or("output parent missing")?)? >= MIN_FREE,
        "fixture output volume needs at least 12 GiB available; no data or caches will be deleted",
    )?;
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(&output)?;
    write_json(&output.join("provenance.json"), &provenance()?)?;
    let mut run = Run {
        samples: fresh(&output.join("samples.jsonl"))?,
        output,
        started: Instant::now(),
        phase: "setup".into(),
        seeded: 0,
        metrics: vec![],
    };
    match benchmark(&mut run) {
        Ok(report) => {
            run.samples.sync_all()?;
            write_json(&run.output.join("report.json"), &report)?;
            ensure(
                report["thresholdsMet"] == true,
                "native backend comparison threshold exceeded",
            )
        }
        Err(error) => {
            run.samples.sync_all()?;
            write_json(
                &run.output.join("failure.json"),
                &json!({"status":"failed","phase":run.phase,
                "error":error.to_string(),"seededNativeActivityEvents":run.seeded,
                "elapsedNs":ns(run.started.elapsed())?,"completedMetrics":run.metrics,
                "databaseBytes":database_bytes(&run.output).ok(),"desktopGatesProven":false}),
            )?;
            Err(error)
        }
    }
}
fn main() {
    if let Err(error) = main_result() {
        eprintln!("mixed project performance fixture failed: {error}");
        std::process::exit(1);
    }
}
