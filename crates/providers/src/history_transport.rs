use super::{
    protocol::{self, Request},
    *,
};
use crate::{
    runner::{CapturedOutput, CommandSpec, NativeRunner},
    JsonLineDecoder,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsString,
    fs,
    os::unix::fs::MetadataExt,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(8);
#[derive(Clone, PartialEq, Eq, Serialize)]
struct ExecutableStamp {
    path: String,
    device: u64,
    inode: u64,
    size: u64,
    mode: u32,
    modified: i64,
    modified_ns: i64,
    changed: i64,
    changed_ns: i64,
}
fn stamp(path: &Path) -> Result<ExecutableStamp> {
    let p = path
        .to_str()
        .filter(|s| bounded(s, 4096, false, false))
        .ok_or(HistoryReadError::RuntimeUnavailable)?;
    if !path.is_absolute()
        || path
            .canonicalize()
            .map_err(|_| HistoryReadError::RuntimeUnavailable)?
            != path
    {
        return Err(HistoryReadError::RuntimeUnavailable);
    }
    let m = fs::symlink_metadata(path).map_err(|_| HistoryReadError::RuntimeUnavailable)?;
    if !m.is_file() || m.mode() & 0o111 == 0 || m.len() == 0 {
        return Err(HistoryReadError::RuntimeUnavailable);
    }
    Ok(ExecutableStamp {
        path: p.into(),
        device: m.dev(),
        inode: m.ino(),
        size: m.len(),
        mode: m.mode(),
        modified: m.mtime(),
        modified_ns: m.mtime_nsec(),
        changed: m.ctime(),
        changed_ns: m.ctime_nsec(),
    })
}
#[derive(Clone)]
pub(super) struct Launch {
    spec: CommandSpec,
    stamp: ExecutableStamp,
    runtime: HistoryRuntimeIdentity,
}
impl Launch {
    fn validate(&self) -> Result<()> {
        if stamp(&self.spec.program).map_err(|_| HistoryReadError::RuntimeChanged)? != self.stamp {
            return Err(HistoryReadError::RuntimeChanged);
        }
        Ok(())
    }
    fn new(fixture: Option<&CommandSpec>, deadline: Instant) -> Result<Self> {
        let (spec, version, synthetic) = if let Some(spec) = fixture {
            let mut spec = spec.clone();
            spec.max_output_bytes = HISTORY_STREAM_LIMIT;
            (spec, "synthetic-history-fixture-v1".into(), true)
        } else {
            let program =
                crate::locate_codex_executable().ok_or(HistoryReadError::RuntimeUnavailable)?;
            let before = stamp(&program)?;
            // History reads need no API credential environment. The provider
            // owns its startup behavior; this is not a zero-cache-write claim.
            let environment: BTreeMap<OsString, OsString> = [
                "HOME",
                "PATH",
                "USER",
                "LOGNAME",
                "TMPDIR",
                "LANG",
                "LC_ALL",
                "CODEX_HOME",
            ]
            .into_iter()
            .filter_map(|n| env::var_os(n).map(|v| (n.into(), v)))
            .collect();
            let probe = CommandSpec {
                program: program.clone(),
                args: vec!["--version".into()],
                cwd: "/".into(),
                environment: environment.clone(),
                max_output_bytes: 4096,
            };
            let timeout = remaining(deadline)?.min(Duration::from_secs(4));
            let mut outcome = NativeRunner::spawn(&probe)
                .map_err(|_| HistoryReadError::StartFailed)?
                .wait(timeout)
                .map_err(|_| HistoryReadError::CleanupFailed)?;
            let version = std::str::from_utf8(&outcome.output.stdout)
                .ok()
                .map(str::trim)
                .filter(|s| valid_version(s))
                .map(str::to_owned);
            outcome.output.stdout.fill(0);
            outcome.output.stderr.fill(0);
            if outcome.timed_out {
                return Err(HistoryReadError::TimedOut);
            }
            if !outcome.status.success()
                || !outcome.output.capture_complete
                || outcome.output.discarded_bytes != 0
            {
                return Err(HistoryReadError::RuntimeUnavailable);
            }
            if stamp(&program)? != before {
                return Err(HistoryReadError::RuntimeChanged);
            }
            (
                CommandSpec {
                    program,
                    args: vec![
                        "app-server".into(),
                        "--stdio".into(),
                        "-c".into(),
                        "analytics.enabled=false".into(),
                    ],
                    cwd: PathBuf::from("/"),
                    environment,
                    max_output_bytes: HISTORY_STREAM_LIMIT,
                },
                version.ok_or(HistoryReadError::RuntimeUnavailable)?,
                false,
            )
        };
        remaining(deadline)?;
        let stamp = stamp(&spec.program)?;
        let arg_strings = spec
            .args
            .iter()
            .map(|s| s.to_str().ok_or(HistoryReadError::InvalidInput))
            .collect::<Result<Vec<_>>>()?;
        let env_strings = spec
            .environment
            .iter()
            .map(|(k, v)| {
                Ok((
                    k.to_str().ok_or(HistoryReadError::InvalidInput)?,
                    v.to_str().ok_or(HistoryReadError::InvalidInput)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let identity_digest = digest(&(
            "codeswitchos.history.runtime.v1",
            &stamp,
            &version,
            synthetic,
            &arg_strings,
            &env_strings,
            spec.cwd.to_str().ok_or(HistoryReadError::InvalidInput)?,
        ))?;
        Ok(Self {
            spec,
            stamp,
            runtime: HistoryRuntimeIdentity {
                version,
                identity_digest,
                synthetic,
            },
        })
    }
}
// Match the existing status observer stable numeric grammar. Prereleases need
// an explicit dialect review; they are not silently treated as compatible.
fn valid_version(s: &str) -> bool {
    s.strip_prefix("codex-cli ").is_some_and(|s| {
        let parts = s.split('.').collect::<Vec<_>>();
        parts.len() == 3
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.len() <= 8 && p.bytes().all(|b| b.is_ascii_digit()))
    })
}
fn remaining(deadline: Instant) -> Result<Duration> {
    let n = deadline.saturating_duration_since(Instant::now());
    if n.is_zero() {
        Err(HistoryReadError::TimedOut)
    } else {
        Ok(n)
    }
}
pub(super) fn discover(
    query: HistoryQuery,
    cursor: Option<&str>,
    fixture: Option<&CommandSpec>,
) -> Result<DiscoveredHistoryPage> {
    let deadline = Instant::now() + DEADLINE;
    let launch = Launch::new(fixture, deadline)?;
    let runtime = launch.runtime.clone();
    let binding_digest = digest(&(
        "codeswitchos.history.query.v1",
        HISTORY_SCHEMA_VERSION,
        &query,
        &runtime,
    ))?;
    let mut rpc = Rpc::start(&launch, deadline)?;
    let response = rpc.request(Request::List {
        query: &query,
        cursor,
    })?;
    let (rows, next_cursor) = protocol::page(&response)?;
    if next_cursor.as_deref() == cursor && cursor.is_some() {
        return Err(HistoryReadError::InvalidResponse);
    }
    let mut ids = BTreeSet::new();
    let mut sources = Vec::new();
    for row in rows {
        let summary = protocol::summary(row, &query)?;
        if !row["turns"].as_array().is_some_and(Vec::is_empty)
            || !ids.insert(summary.native_id.clone())
        {
            return Err(HistoryReadError::InvalidResponse);
        }
        let source_digest = digest(&("codeswitchos.history.source.v1", &binding_digest, &summary))?;
        sources.push(DiscoveredHistorySource {
            summary,
            query: query.clone(),
            runtime: runtime.clone(),
            binding_digest: binding_digest.clone(),
            source_digest,
            launch: launch.clone(),
        });
    }
    rpc.finish()?;
    launch.validate()?;
    remaining(deadline)?;
    Ok(DiscoveredHistoryPage {
        sources,
        next_cursor,
        query,
        runtime,
        binding_digest,
    })
}
pub(super) fn capture(source: &DiscoveredHistorySource) -> Result<CapturedProviderHistory> {
    let deadline = Instant::now() + DEADLINE;
    source.launch.validate()?;
    if source.launch.runtime != source.runtime
        || digest(&(
            "codeswitchos.history.query.v1",
            HISTORY_SCHEMA_VERSION,
            &source.query,
            &source.runtime,
        ))? != source.binding_digest
        || digest(&(
            "codeswitchos.history.source.v1",
            &source.binding_digest,
            &source.summary,
        ))? != source.source_digest
    {
        return Err(HistoryReadError::SourceChanged);
    }
    let mut rpc = Rpc::start(&source.launch, deadline)?;
    let id = &source.summary.native_id;
    let first = rpc.request(Request::Read { id, turns: false })?;
    protocol::metadata_matches(&first, source)?;
    let mut projected = protocol::Projection::default();
    match source.summary.history_mode {
        HistoryMode::Legacy => {
            let full = rpc.request(Request::Read { id, turns: true })?;
            let thread = protocol::thread(&full)?;
            if protocol::summary(thread, &source.query)? != source.summary {
                return Err(HistoryReadError::SourceChanged);
            }
            let turns = thread["turns"]
                .as_array()
                .ok_or(HistoryReadError::InvalidResponse)?;
            if turns.len() > 65536 {
                return Err(HistoryReadError::OutputLimit);
            }
            let mut ids = BTreeSet::new();
            for turn in turns {
                remaining(deadline)?;
                let turn_id = protocol::turn(turn, true)?;
                if !ids.insert(turn_id.clone()) {
                    return Err(HistoryReadError::InvalidResponse);
                }
                for item in turn["items"]
                    .as_array()
                    .ok_or(HistoryReadError::InvalidResponse)?
                {
                    projected.item(item, &turn_id)?;
                }
            }
        }
        HistoryMode::Paginated => {
            let mut turns = BTreeSet::new();
            let mut cursor = None;
            let mut seen = BTreeSet::new();
            loop {
                let response = rpc.request(Request::Turns {
                    id,
                    cursor: cursor.as_deref(),
                })?;
                let (rows, next) = protocol::page(&response)?;
                for row in rows {
                    let turn_id = protocol::turn(row, false)?;
                    if turns.len() >= 65536 || !turns.insert(turn_id) {
                        return Err(HistoryReadError::InvalidResponse);
                    }
                }
                match next {
                    None => break,
                    Some(next) => {
                        if !seen.insert(next.clone()) {
                            return Err(HistoryReadError::InvalidResponse);
                        }
                        cursor = Some(next);
                    }
                }
            }
            let mut cursor = None;
            let mut seen = BTreeSet::new();
            loop {
                let response = rpc.request(Request::Items {
                    id,
                    cursor: cursor.as_deref(),
                })?;
                let (rows, next) = protocol::page(&response)?;
                for row in rows {
                    remaining(deadline)?;
                    let turn_id = protocol::identity(row, "turnId")?;
                    if !turns.contains(&turn_id) {
                        return Err(HistoryReadError::SourceChanged);
                    }
                    projected.item(
                        row.get("item").ok_or(HistoryReadError::InvalidResponse)?,
                        &turn_id,
                    )?;
                }
                match next {
                    None => break,
                    Some(next) => {
                        if !seen.insert(next.clone()) {
                            return Err(HistoryReadError::InvalidResponse);
                        }
                        cursor = Some(next);
                    }
                }
            }
        }
    }
    let last = rpc.request(Request::Read { id, turns: false })?;
    protocol::metadata_matches(&last, source)?;
    // Second-resolution metadata cannot establish an atomic provider snapshot.
    let captured_response_digest = rpc.digest();
    rpc.finish()?;
    source.launch.validate()?;
    remaining(deadline)?;
    if projected.text.is_empty() {
        return Err(HistoryReadError::EmptyProjection);
    }
    Ok(CapturedProviderHistory {
        file_name: format!("codex-history-{}.txt", &source.source_digest[..24]),
        cwd: source.query.cwd.clone(),
        provenance: ProviderHistoryProvenance {
            provider: ProviderKind::Codex,
            native_id: id.clone(),
            runtime_version: source.runtime.version.clone(),
            schema_version: HISTORY_SCHEMA_VERSION,
            captured_response_digest,
            derived_text_hash: hash(projected.text.as_bytes()),
            omission_counts: projected.omitted,
            non_atomic: true,
        },
        text: projected.text,
    })
}

struct Rpc {
    runner: Option<NativeRunner>,
    decoder: JsonLineDecoder,
    deadline: Instant,
    bytes: usize,
    messages: usize,
    next: u64,
    transcript: Sha256,
}
impl Rpc {
    fn start(launch: &Launch, deadline: Instant) -> Result<Self> {
        remaining(deadline)?;
        launch.validate()?;
        let mut transcript = Sha256::new();
        transcript.update(b"codeswitchos.history.capture.responses.v1\0");
        let mut rpc = Self {
            runner: Some(
                NativeRunner::spawn_private_stdio(&launch.spec)
                    .map_err(|_| HistoryReadError::StartFailed)?,
            ),
            decoder: JsonLineDecoder::default(),
            deadline,
            bytes: 0,
            messages: 0,
            next: 0,
            transcript,
        };
        let initialized = rpc.request(Request::Initialize)?;
        for field in ["userAgent", "platformFamily", "platformOs", "codexHome"] {
            protocol::string(&initialized, field, 4096, false, false)?;
        }
        rpc.send(&crate::codex_initialized())?;
        Ok(rpc)
    }
    fn send(&mut self, value: &Value) -> Result<()> {
        let timeout = remaining(self.deadline)?.min(Duration::from_secs(1));
        let mut bytes = serde_json::to_vec(value).map_err(|_| HistoryReadError::InvalidInput)?;
        bytes.push(b'\n');
        self.runner
            .as_mut()
            .ok_or(HistoryReadError::CleanupFailed)?
            .write_private_stdin(&bytes, timeout)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::TimedOut {
                    HistoryReadError::TimedOut
                } else {
                    HistoryReadError::CleanupFailed
                }
            })
    }
    fn request(&mut self, request: Request<'_>) -> Result<Value> {
        remaining(self.deadline)?;
        if self.next >= HISTORY_MESSAGE_LIMIT as u64 {
            return Err(HistoryReadError::OutputLimit);
        }
        let expected = self.next;
        self.next += 1;
        let frame = request.frame(expected);
        self.send(&frame)?;
        loop {
            remaining(self.deadline)?;
            let runner = self
                .runner
                .as_mut()
                .ok_or(HistoryReadError::CleanupFailed)?;
            let exited = runner
                .poll()
                .map_err(|_| HistoryReadError::CleanupFailed)?
                .is_some();
            let closed = runner.stdout_closed();
            let output = runner.take_private_output();
            if let Some(value) = self.accept(output, Some(expected))? {
                if !matches!(request, Request::Initialize) {
                    let canonical =
                        serde_json::to_vec(&(request.method(), &frame["params"], &value))
                            .map_err(|_| HistoryReadError::InvalidResponse)?;
                    self.transcript
                        .update((canonical.len() as u64).to_be_bytes());
                    self.transcript.update(canonical);
                }
                return Ok(value);
            }
            if exited || closed {
                return Err(HistoryReadError::InvalidResponse);
            }
            thread::sleep(Duration::from_millis(3));
        }
    }
    fn accept(
        &mut self,
        mut output: CapturedOutput,
        expected: Option<u64>,
    ) -> Result<Option<Value>> {
        self.bytes = self
            .bytes
            .checked_add(output.stdout.len())
            .and_then(|n| n.checked_add(output.stderr.len()))
            .ok_or(HistoryReadError::OutputLimit)?;
        output.stderr.fill(0);
        if output.discarded_bytes != 0 || self.bytes > HISTORY_STREAM_LIMIT {
            output.stdout.fill(0);
            return Err(HistoryReadError::OutputLimit);
        }
        let frames = self
            .decoder
            .push(&output.stdout)
            .map_err(|_| HistoryReadError::InvalidResponse);
        output.stdout.fill(0);
        let mut response = None;
        for mut frame in frames? {
            remaining(self.deadline)?;
            self.messages += 1;
            if self.messages > HISTORY_MESSAGE_LIMIT {
                frame.fill(0);
                return Err(HistoryReadError::OutputLimit);
            }
            let value = protocol::parse(&frame);
            frame.fill(0);
            let value = value?;
            if value.get("jsonrpc").is_some_and(|v| v != "2.0") {
                return Err(HistoryReadError::InvalidResponse);
            }
            if value.get("method").is_some() {
                if protocol::passive_notification(&value)? {
                    continue;
                }
                // No provider request supplies authority; Drop closes/stops the
                // original reader without sending an answer or retrying.
                return Err(HistoryReadError::RequestRejected);
            }
            if expected.is_none()
                || value.get("id").and_then(Value::as_u64) != expected
                || response.is_some()
            {
                return Err(HistoryReadError::ResponseMismatch);
            }
            if value.get("result").is_some() == value.get("error").is_some() {
                return Err(HistoryReadError::InvalidResponse);
            }
            if value.get("error").is_some() {
                return Err(HistoryReadError::RequestRejected);
            }
            response = value.get("result").cloned();
        }
        Ok(response)
    }
    fn digest(&self) -> String {
        format!("{:x}", self.transcript.clone().finalize())
    }
    fn finish(mut self) -> Result<()> {
        self.runner
            .as_mut()
            .ok_or(HistoryReadError::CleanupFailed)?
            .close_private_stdin();
        let deadline = self.deadline.min(Instant::now() + Duration::from_secs(1));
        loop {
            remaining(deadline).map_err(|_| HistoryReadError::CleanupFailed)?;
            let runner = self
                .runner
                .as_mut()
                .ok_or(HistoryReadError::CleanupFailed)?;
            let exited = runner
                .poll()
                .map_err(|_| HistoryReadError::CleanupFailed)?
                .is_some();
            let output = runner.take_private_output();
            self.accept(output, None)?;
            if exited {
                break;
            }
            thread::sleep(Duration::from_millis(3));
        }
        let outcome = self
            .runner
            .take()
            .ok_or(HistoryReadError::CleanupFailed)?
            .wait(Duration::from_millis(100))
            .map_err(|_| HistoryReadError::CleanupFailed)?;
        let valid = outcome.status.success()
            && !outcome.timed_out
            && outcome.output.capture_complete
            && outcome.output.discarded_bytes == 0;
        self.accept(outcome.output, None)?;
        self.decoder
            .finish()
            .map_err(|_| HistoryReadError::InvalidResponse)?;
        if !valid {
            return Err(HistoryReadError::CleanupFailed);
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn test_receiver_limits() {
    let build = || Rpc {
        runner: None,
        decoder: JsonLineDecoder::default(),
        deadline: Instant::now() + Duration::from_secs(1),
        bytes: 0,
        messages: 0,
        next: 0,
        transcript: Sha256::new(),
    };
    let mut rpc = build();
    rpc.bytes = HISTORY_STREAM_LIMIT;
    assert_eq!(
        rpc.accept(
            CapturedOutput {
                stdout: vec![b'x'],
                ..Default::default()
            },
            Some(1)
        ),
        Err(HistoryReadError::OutputLimit)
    );
    let mut rpc = build();
    rpc.messages = HISTORY_MESSAGE_LIMIT;
    assert_eq!(
        rpc.accept(
            CapturedOutput {
                stdout: b"{\"id\":1,\"result\":{}}\n".to_vec(),
                ..Default::default()
            },
            Some(1)
        ),
        Err(HistoryReadError::OutputLimit)
    );
    let mut rpc = build();
    rpc.deadline = Instant::now() - Duration::from_millis(1);
    assert_eq!(
        rpc.accept(
            CapturedOutput {
                stdout: b"{\"id\":1,\"result\":{}}\n".to_vec(),
                ..Default::default()
            },
            Some(1)
        ),
        Err(HistoryReadError::TimedOut)
    );
}
#[cfg(test)]
pub(super) fn test_expired_launch(spec: &CommandSpec, deadline: Instant) -> Result<()> {
    Launch::new(Some(spec), deadline).map(|_| ())
}

#[cfg(test)]
pub(super) fn test_version_grammar() {
    assert!(valid_version("codex-cli 0.153.4"));
    for value in [
        "codex-cli 0.153.4-alpha.1",
        "codex-cli 1.2",
        "codex-cli 1.2.3 extra",
        "secret",
        "codex-cli 999999999.2.3",
    ] {
        assert!(!valid_version(value));
    }
}
