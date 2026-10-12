//! Effect-free, native-owned repository routing. Remote descriptions and tool
//! annotations never expand this read allowlist or choose an endpoint.
use super::{unavailable, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

pub const ADAPTER: &str = "github.read.v1";
pub const ENDPOINT: &str = "https://api.githubcopilot.com/mcp/readonly";
const CODEC: &str = "CodeSwitchOS/github-read-codec/v1/2026-10-11";
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GithubReadConfiguration {
    owner: String,
    repository: String,
    digest: String,
}
/// Digest of the closed native policy, independent of any remote MCP catalog.
pub fn adapter_digest() -> String {
    format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(CODEC, ADAPTER, ENDPOINT))
                .expect("fixed native strings serialize")
        )
    )
}
impl GithubReadConfiguration {
    pub fn for_repository(owner: &str, repository: &str) -> Result<Self> {
        if owner.is_empty()
            || owner.len() > 39
            || owner.starts_with('-')
            || owner.ends_with('-')
            || owner.contains("--")
            || !owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || repository.is_empty()
            || repository.len() > 100
            || matches!(repository, "." | "..")
            || !repository
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(unavailable());
        }
        let owner = owner.to_ascii_lowercase();
        let repository = repository.to_ascii_lowercase();
        let digest = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(CODEC, ADAPTER, ENDPOINT, &owner, &repository))
                    .map_err(super::persistence)?
            )
        );
        Ok(Self {
            owner,
            repository,
            digest,
        })
    }
    pub fn owner(&self) -> &str {
        &self.owner
    }
    pub fn repository(&self) -> &str {
        &self.repository
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub(super) fn validate(&self) -> Result<()> {
        if Self::for_repository(&self.owner, &self.repository)? != *self {
            return Err(unavailable());
        }
        Ok(())
    }
    /// Produces the complete arguments from closed native fields. Caller-supplied
    /// owner/repo, endpoints, authorization and unknown fields are rejected.
    pub fn read_arguments(&self, tool: &str, input: &Value) -> Result<Value> {
        self.validate()?;
        let object = input.as_object().ok_or_else(unavailable)?;
        if serde_json::to_vec(input).map_err(super::persistence)?.len() > 64 * 1024 {
            return Err(unavailable());
        }
        let mut out = Map::new();
        out.insert("owner".into(), Value::String(self.owner.clone()));
        out.insert("repo".into(), Value::String(self.repository.clone()));
        match tool {
            "issue_read" | "pull_request_read" => {
                let methods: &[&str] = if tool == "issue_read" {
                    &["get", "get_comments", "get_labels"]
                } else {
                    &[
                        "get",
                        "get_diff",
                        "get_status",
                        "get_files",
                        "get_commits",
                        "get_review_comments",
                        "get_reviews",
                        "get_comments",
                        "get_check_runs",
                    ]
                };
                exact_fields(
                    object,
                    &[
                        "method",
                        "issue_number",
                        "pullNumber",
                        "page",
                        "perPage",
                        "after",
                    ],
                )?;
                let method = object
                    .get("method")
                    .and_then(Value::as_str)
                    .filter(|v| methods.contains(v))
                    .ok_or_else(unavailable)?;
                out.insert("method".into(), Value::String(method.into()));
                let number = if tool == "issue_read" {
                    "issue_number"
                } else {
                    "pullNumber"
                };
                let other = if tool == "issue_read" {
                    "pullNumber"
                } else {
                    "issue_number"
                };
                if object.contains_key(other) {
                    return Err(unavailable());
                }
                integer(object, &mut out, number, 1, i32::MAX as u64, true)?;
                integer(object, &mut out, "page", 1, 1000, false)?;
                integer(object, &mut out, "perPage", 1, 50, false)?;
                if let Some(after) = object.get("after") {
                    let v = after
                        .as_str()
                        .filter(|v| {
                            !v.is_empty()
                                && v.len() <= 1024
                                && v.bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b))
                        })
                        .ok_or_else(unavailable)?;
                    out.insert("after".into(), Value::String(v.into()));
                }
            }
            "get_file_contents" => {
                exact_fields(object, &["path", "ref", "sha"])?;
                let path = object
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(unavailable)?;
                if path.is_empty()
                    || path.len() > 1024
                    || path.starts_with('/')
                    || path.contains('\\')
                    || path.chars().any(char::is_control)
                    || path
                        .split('/')
                        .any(|v| v.is_empty() || v == "." || v == "..")
                {
                    return Err(unavailable());
                }
                out.insert("path".into(), Value::String(path.into()));
                if object.contains_key("ref") && object.contains_key("sha") {
                    return Err(unavailable());
                }
                if let Some(v) = object.get("sha") {
                    let v = v
                        .as_str()
                        .filter(|v| {
                            v.len() == 40
                                && v.bytes()
                                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                        })
                        .ok_or_else(unavailable)?;
                    out.insert("sha".into(), Value::String(v.into()));
                }
                if let Some(v) = object.get("ref") {
                    let v = v
                        .as_str()
                        .filter(|v| {
                            v.len() <= 256
                                && ["refs/heads/", "refs/tags/", "refs/pull/"]
                                    .iter()
                                    .any(|prefix| v.starts_with(prefix) && v.len() > prefix.len())
                                && !v.contains("..")
                                && !v.contains("@{")
                                && !v.ends_with('/')
                                && !v.ends_with('.')
                                && !v.split('/').any(|part| {
                                    part.is_empty()
                                        || part.starts_with('.')
                                        || part.ends_with(".lock")
                                })
                                && v.bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b))
                        })
                        .ok_or_else(unavailable)?;
                    out.insert("ref".into(), Value::String(v.into()));
                }
            }
            _ => return Err(unavailable()),
        }
        Ok(Value::Object(out))
    }
}
fn exact_fields(object: &Map<String, Value>, allowed: &[&str]) -> Result<()> {
    if object.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err(unavailable());
    }
    Ok(())
}
fn integer(
    object: &Map<String, Value>,
    out: &mut Map<String, Value>,
    field: &str,
    min: u64,
    max: u64,
    required: bool,
) -> Result<()> {
    match object.get(field) {
        Some(v) => {
            let n = v
                .as_u64()
                .filter(|n| (min..=max).contains(n))
                .ok_or_else(unavailable)?;
            out.insert(field.into(), n.into());
        }
        None if required => return Err(unavailable()),
        None => (),
    }
    Ok(())
}
#[cfg(test)]
#[path = "external_connections_github_tests.rs"]
mod tests;
