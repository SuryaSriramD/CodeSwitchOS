//! Provider capability discovery never submits a prompt or starts a coding turn.
//! The catalogue reads only the retained encrypted conversation journal.
use super::*;
use codeswitch_providers::{
    runner::{NativeRunner, ProcessStream},
    JsonLineDecoder,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, ffi::OsString, os::unix::fs::MetadataExt};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelSettings {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
}
impl ModelSettings {
    pub(super) fn validate_shape(&self) -> Result<()> {
        for value in [&self.model, &self.effort].into_iter().flatten() {
            if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
                return Err("Model and effort must be available provider choices".into());
            }
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelChoice {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    pub is_default: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Models {
    pub provider: ChatProvider,
    pub runtime_version: Option<String>,
    pub models: Vec<ModelChoice>,
    pub unavailable_reason: Option<String>,
}
impl Models {
    pub(super) fn validate(&self, selection: &ModelSettings) -> Result<()> {
        selection.validate_shape()?;
        if selection == &ModelSettings::default() {
            return Ok(());
        }
        let model = self.models.iter().find(|m| selection.model.as_ref().map_or(m.is_default, |id| m.id == *id)).ok_or_else(|| {
            self.unavailable_reason.clone().unwrap_or_else(|| "The selected model is no longer available. Refresh models or choose Provider default.".into())
        })?;
        if selection
            .effort
            .as_ref()
            .is_some_and(|e| !model.efforts.contains(e))
        {
            return Err(
                "The selected effort is not supported by this model. Select an available effort."
                    .into(),
            );
        }
        Ok(())
    }
    pub(super) fn resolve(
        &self,
        requested: &ModelSettings,
        previous: &ModelSettings,
    ) -> Result<ModelSettings> {
        self.validate(requested)?;
        if requested == &ModelSettings::default() && previous == &ModelSettings::default() {
            return Ok(requested.clone());
        }
        let model = self.models.iter().find(|m| requested.model.as_ref().map_or(m.is_default, |id| m.id == *id))
            .ok_or("The provider did not advertise its default model. Select an available model explicitly to continue this session.")?;
        let effort = requested
            .effort
            .clone()
            .or_else(|| model.default_effort.clone());
        if effort.is_none() && previous.effort.is_some() {
            return Err("The provider did not advertise a default effort for this model. Select an available effort explicitly to reset this session.".into());
        }
        Ok(ModelSettings {
            model: Some(model.id.clone()),
            effort,
        })
    }
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelsRequest {
    pub provider: ChatProvider,
    #[serde(default)]
    pub refresh: bool,
}
struct CacheEntry {
    stamp: String,
    account: String,
    at: Instant,
    result: Models,
}
#[derive(Default)]
pub(super) struct ModelCache {
    entries: BTreeMap<ChatProvider, CacheEntry>,
}
impl ModelCache {
    pub(super) fn invalidate(&mut self, provider: ChatProvider) {
        self.entries.remove(&provider);
    }
}

fn identity_stamp(tools: &Tools, provider: ChatProvider) -> String {
    // No credential content is read or returned. A runtime replacement or official
    // auth/config-file change invalidates even a still-fresh account-bound cache.
    let paths = [
        provider.program(tools),
        Some(tools.home.join(".codex/auth.json")),
        Some(tools.home.join(".claude.json")),
        Some(tools.home.join(".claude/.credentials.json")),
    ];
    let mut digest = Sha256::new();
    for path in paths.into_iter().flatten() {
        digest.update(path.as_os_str().as_encoded_bytes());
        if let Ok(m) = std::fs::metadata(path) {
            digest.update(format!(
                "{}:{}:{}:{}:{}:{}",
                m.dev(),
                m.ino(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime_nsec()
            ));
        }
    }
    format!("{:x}", digest.finalize())
}
impl ChatService {
    pub(super) fn models(&self, request: ModelsRequest) -> Result<Models> {
        self.require_legacy_source()?;
        let mut cache = self
            .model_cache
            .lock()
            .map_err(|_| "Model discovery is unavailable")?;
        let stamp = identity_stamp(&self.tools, request.provider);
        if !request.refresh {
            if let Some(entry) = cache.entries.get(&request.provider) {
                if entry.stamp == stamp
                    && entry.at.elapsed() < Duration::from_secs(300)
                    && !entry.account.is_empty()
                {
                    return Ok(entry.result.clone());
                }
            }
        }
        self.inspect(request.provider, request.refresh)?;
        let runtime = self
            .inner
            .lock()
            .map_err(|_| "Provider status is unavailable")?
            .runtime
            .get(&request.provider)
            .cloned()
            .unwrap_or_default();
        let mut result = Models {
            provider: request.provider,
            runtime_version: runtime.runtime_version,
            models: vec![],
            unavailable_reason: runtime.error,
        };
        let mut account = String::new();
        if runtime.signed_in {
            match discover(&self.tools, request.provider) {
                Ok((identity, models)) => {
                    account = identity;
                    result.models = models;
                    result.unavailable_reason = result.models.is_empty().then(|| "This runtime did not advertise qualified model choices. Provider default remains available.".into());
                }
                Err(error) => result.unavailable_reason = Some(error),
            }
        }
        // Failures are cached too, without retaining account secrets or probing
        // authentication for each project row. Explicit Refresh bypasses this.
        if account.is_empty() {
            account = format!("unavailable:{stamp}");
        }
        cache.entries.insert(
            request.provider,
            CacheEntry {
                stamp,
                account,
                at: Instant::now(),
                result: result.clone(),
            },
        );
        Ok(result)
    }
}
fn bounded_string(value: Option<&Value>, max: usize) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty() && v.len() <= max && !v.chars().any(char::is_control))
        .map(str::to_owned)
}
fn choices(provider: ChatProvider, rows: &Value) -> Result<Vec<ModelChoice>> {
    let rows = rows
        .as_array()
        .ok_or("Provider did not advertise model choices")?;
    if rows.len() > 100 {
        return Err("Provider model catalogue exceeds its supported size".into());
    }
    let mut seen = BTreeSet::new();
    let mut models = vec![];
    for row in rows {
        if row["hidden"] == true || row["disabled"] == true {
            continue;
        }
        let id = bounded_string(
            row.get(if provider == ChatProvider::Codex {
                "model"
            } else {
                "value"
            }),
            256,
        )
        .ok_or("Provider advertised an invalid model identity")?;
        if !seen.insert(id.clone()) {
            return Err("Provider model catalogue repeats a model identity".into());
        }
        let effort_rows = if provider == ChatProvider::Codex {
            row.get("supportedReasoningEfforts")
        } else {
            row.get("supportedEffortLevels")
        };
        let mut efforts = vec![];
        if let Some(rows) = effort_rows.and_then(Value::as_array) {
            if rows.len() > 16 {
                return Err("Provider advertised too many effort levels".into());
            }
            for item in rows {
                let value = if provider == ChatProvider::Codex {
                    item.get("reasoningEffort")
                } else {
                    Some(item)
                };
                let effort = bounded_string(value, 32)
                    .ok_or("Provider advertised an invalid effort level")?;
                let allowed = if provider == ChatProvider::Claude {
                    ["low", "medium", "high", "xhigh", "max"].contains(&effort.as_str())
                } else {
                    [
                        "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
                    ]
                    .contains(&effort.as_str())
                };
                if allowed && !efforts.contains(&effort) {
                    efforts.push(effort);
                }
            }
        }
        let default_effort = bounded_string(
            row.get(if provider == ChatProvider::Codex {
                "defaultReasoningEffort"
            } else {
                "defaultEffort"
            }),
            32,
        )
        .filter(|v| efforts.contains(v));
        let label = bounded_string(row.get("displayName"), 256).unwrap_or_else(|| id.clone());
        models.push(ModelChoice {
            id,
            label,
            description: bounded_string(row.get("description"), 2048),
            efforts,
            default_effort,
            is_default: row["isDefault"] == true,
        });
    }
    Ok(models)
}
pub(super) fn discover(
    tools: &Tools,
    provider: ChatProvider,
) -> Result<(String, Vec<ModelChoice>)> {
    let program = provider
        .program(tools)
        .ok_or("The official provider runtime is unavailable")?;
    let mut account = if provider == ChatProvider::Claude {
        provider::claude_account(tools, &program)?
    } else {
        String::new()
    };
    let args: Vec<OsString> = if provider == ChatProvider::Codex {
        [
            "app-server",
            "--stdio",
            "-c",
            "analytics.enabled=false",
            "-c",
            "model_provider=\"openai\"",
            "-c",
            "mcp_servers={}",
            "-c",
            "features.multi_agent=false",
        ]
        .map(OsString::from)
        .to_vec()
    } else {
        [
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--safe-mode",
            "--disable-slash-commands",
            "--no-chrome",
            "--setting-sources",
            "",
            "--tools",
            "",
            "--strict-mcp-config",
            "--mcp-config",
            "{\"mcpServers\":{}}",
        ]
        .map(OsString::from)
        .to_vec()
    };
    let spec = provider::command_spec(tools, program, &tools.home, args);
    let mut runner =
        NativeRunner::spawn_duplex(&spec).map_err(|_| "Model discovery could not start")?;
    let init_id = Uuid::new_v4().to_string();
    let initial = if provider == ChatProvider::Codex {
        json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"codeswitchos","version":"0.1.0"},"capabilities":{"experimentalApi":true}}})
    } else {
        json!({"type":"control_request","request_id":init_id,"request":{"subtype":"initialize","hooks":null}})
    };
    let encode = |v: Value| -> Vec<u8> {
        let mut b = serde_json::to_vec(&v).expect("JSON");
        b.push(b'\n');
        b
    };
    let mut queue = std::collections::VecDeque::from([encode(initial)]);
    let mut offset = 0;
    let mut decoder = JsonLineDecoder::default();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut model_rows = vec![];
    let mut cursors = BTreeSet::new();
    let mut expected_id = 1;
    let result = (|| loop {
        if Instant::now() >= deadline {
            return Err("Model discovery timed out. Provider default remains available; refresh to try again.".into());
        }
        if let Some(bytes) = queue.front() {
            match runner.try_write_stdin(&bytes[offset..]) {
                Ok(0) => return Err("Model discovery input closed".into()),
                Ok(n) => {
                    offset += n;
                    if offset == bytes.len() {
                        queue.pop_front();
                        offset = 0;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return Err("Model discovery input failed".into()),
            }
        }
        let exited = runner
            .poll()
            .map_err(|_| "Model discovery process could not be observed")?
            .is_some();
        for chunk in runner.take_stream_chunks() {
            if chunk.stream != ProcessStream::Stdout {
                continue;
            }
            for bytes in decoder
                .push(&chunk.bytes)
                .map_err(|_| "Model catalogue exceeded its frame limit")?
            {
                let v: Value = serde_json::from_slice(&bytes)
                    .map_err(|_| "Model discovery returned malformed data")?;
                if provider == ChatProvider::Claude {
                    if v["type"] == "control_response" && v["response"]["request_id"] == init_id {
                        if v["response"]["subtype"] != "success" {
                            return Err("Claude rejected model discovery".into());
                        }
                        let rows = &v["response"]["response"]["models"];
                        return Ok((account.clone(), choices(provider, rows)?));
                    }
                    continue;
                }
                let Some(id) = v["id"].as_u64() else { continue };
                if id != expected_id {
                    return Err("Model catalogue response identity changed".into());
                }
                if let Some(message) = v.pointer("/error/message").and_then(Value::as_str) {
                    return Err(safe(message.as_bytes(), 2048));
                }
                match id {
                    1 => {
                        queue.push_back(encode(json!({"method":"initialized"})));
                        queue.push_back(encode(
                            json!({"id":2,"method":"account/read","params":{"refreshToken":false}}),
                        ));
                        expected_id = 2;
                    }
                    2 => {
                        let a = &v["result"]["account"];
                        if a["type"] != "chatgpt" {
                            return Err("Sign in with ChatGPT to discover Codex models; API billing is not enabled.".into());
                        }
                        account =
                            provider::account_hash(&json!({"type":a["type"],"email":a["email"]}));
                        expected_id = 3;
                        queue.push_back(encode(json!({"id":3,"method":"model/list","params":{"limit":100,"includeHidden":false}})));
                    }
                    _ => {
                        let page = choices(provider, &v["result"]["data"])?;
                        if page.iter().any(|model| {
                            model_rows
                                .iter()
                                .any(|old: &ModelChoice| old.id == model.id)
                        }) {
                            return Err(
                                "Provider model catalogue repeats a model across pages".into()
                            );
                        }
                        model_rows.extend(page);
                        if model_rows.len() > 100 {
                            return Err(
                                "Provider model catalogue exceeds its supported size".into()
                            );
                        }
                        let next = v.pointer("/result/nextCursor");
                        if next.is_none_or(Value::is_null) {
                            return Ok((account.clone(), model_rows));
                        }
                        let cursor = bounded_string(next, 4096)
                            .ok_or("Provider returned an invalid model catalogue cursor")?;
                        if cursors.len() >= 8 || !cursors.insert(cursor.clone()) {
                            return Err("Provider model catalogue pagination repeated or exceeded its limit".into());
                        }
                        expected_id += 1;
                        queue.push_back(encode(json!({"id":expected_id,"method":"model/list","params":{"limit":100,"includeHidden":false,"cursor":cursor}})));
                    }
                }
            }
        }
        if exited {
            return Err("Provider exited before returning its model catalogue".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    })();
    let outcome = runner
        .stop_with_stream(Duration::from_millis(100), &mut |_| Ok(()))
        .map_err(|_| "Model discovery cleanup could not be confirmed")?;
    if !outcome.stream.is_some_and(|s| s.complete) {
        return Err("Model discovery cleanup could not be confirmed".into());
    }
    result
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatalogueRequest {
    pub conversation_id: Option<String>,
    pub project_ids: Option<Vec<String>>,
    pub query: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogueSummary {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub updated_at: u64,
    pub provider: ChatProvider,
    pub phase: Option<Phase>,
    pub needs_attention: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalogue {
    pub conversations: Vec<CatalogueSummary>,
    pub next_cursor: Option<String>,
}
impl ChatService {
    pub(super) fn catalogue(&self, request: CatalogueRequest) -> Result<Catalogue> {
        self.require_legacy_source()?;
        if let Some(id) = &request.conversation_id {
            uuid(id)?;
        }
        let catalog = self
            .backend
            .service
            .project_catalog(&self.backend.session)
            .map_err(|e| e.to_string())?;
        let available: BTreeSet<_> = catalog.projects.into_iter().map(|p| p.id).collect();
        let projects = match request.project_ids {
            Some(ids) => {
                if ids.len() > 64 {
                    return Err("Select at most 64 projects".into());
                }
                let mut selected = BTreeSet::new();
                for id in ids {
                    uuid(&id)?;
                    if !available.contains(&id) || !selected.insert(id) {
                        return Err("Conversation catalogue project selection is invalid".into());
                    }
                }
                selected
            }
            None => available,
        };
        let query = request.query.unwrap_or_default().trim().to_lowercase();
        if query.len() > 256 || query.chars().any(char::is_control) {
            return Err("Search conversation titles with up to 256 characters".into());
        }
        let limit = request.limit.unwrap_or(50);
        if !(1..=100).contains(&limit) {
            return Err("Conversation page size must be between 1 and 100".into());
        }
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Conversation history is unavailable")?;
        catalogue_page(
            &inner.journal,
            &projects,
            &query,
            request.conversation_id.as_deref(),
            request.cursor.as_deref(),
            limit,
        )
    }
}
fn catalogue_page(
    journal: &Journal,
    projects: &BTreeSet<String>,
    query: &str,
    conversation_id: Option<&str>,
    cursor: Option<&str>,
    limit: usize,
) -> Result<Catalogue> {
    let mut rows: Vec<_> = journal
        .conversations
        .iter()
        .filter(|c| {
            projects.contains(&c.project_id)
                && c.title.to_lowercase().contains(query)
                && conversation_id.is_none_or(|id| c.id == id)
        })
        .map(|c| {
            let turn = c.turns.last();
            CatalogueSummary {
                id: c.id.clone(),
                project_id: c.project_id.clone(),
                title: c.title.clone(),
                updated_at: c.updated_at,
                provider: c.provider,
                phase: turn.map(|t| t.phase.clone()),
                needs_attention: turn.is_some_and(|t| {
                    matches!(t.phase, Phase::Failed | Phase::Interrupted)
                        || t.requests.iter().any(|r| r.state == RequestState::Awaiting)
                }),
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    let fingerprint = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(&projects, query, conversation_id, limit, &rows))
                .map_err(|_| "Conversation catalogue could not be encoded")?
        )
    );
    let start = if let Some(cursor) = cursor {
        if cursor.len() > 100 {
            return Err("Conversation catalogue cursor is invalid".into());
        }
        let (digest, offset) = cursor
            .split_once(':')
            .ok_or("Conversation catalogue cursor is invalid")?;
        if digest != fingerprint {
            return Err("Conversation catalogue changed. Refresh its first page.".into());
        }
        let index = offset
            .parse::<usize>()
            .map_err(|_| "Conversation catalogue cursor is invalid")?;
        if index == 0 || index >= rows.len() || index % limit != 0 {
            return Err("Conversation catalogue cursor is invalid".into());
        }
        index
    } else {
        0
    };
    let end = (start + limit).min(rows.len());
    let next_cursor = (end < rows.len()).then(|| format!("{fingerprint}:{end}"));
    Ok(Catalogue {
        conversations: rows.drain(start..end).collect(),
        next_cursor,
    })
}
#[cfg(test)]
#[path = "direct_chat_models_tests.rs"]
mod tests;
