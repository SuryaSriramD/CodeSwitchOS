//! Fixed repository-scoped REST material and observations. None of these data
//! types grants a credential, native transport, approval or retry permission.
use super::{
    persistence, publication::PublicationPreview,
    publication_profile::GithubPublicationConfiguration, unavailable, Result,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{FixedOffset, SecondsFormat, TimeZone};
use codeswitch_workspace::source_control::{
    NativePublicationGitData, PublicationGitIdentity, PublicationGitObject,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
const API_VERSION: &str = "2022-11-28";
const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_TOTAL: usize = 96 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationRestManifest {
    pub format: u32,
    pub api_version: String,
    pub configuration_digest: String,
    pub git_data_digest: String,
    pub object_requests: usize,
    pub serialized_body_bytes: usize,
    pub object_requests_digest: String,
    pub branch_request_digest: String,
    pub pull_request_digest: String,
    pub draft_body: String,
    pub digest: String,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PublicationRestKind {
    Blob,
    Tree,
    Commit,
    NewBranch,
    DraftPullRequest,
}
/// Constructed only from the native bundle and exact local preview. Bodies may
/// contain repository text; never expose this type through renderer IPC/logs.
pub struct PublicationRestRequest {
    kind: PublicationRestKind,
    path: String,
    body: Vec<u8>,
    digest: String,
    expected_oid: String,
}
impl PublicationRestRequest {
    pub fn kind(&self) -> PublicationRestKind {
        self.kind
    }
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn body(&self) -> &[u8] {
        &self.body
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn expected_oid(&self) -> &str {
        &self.expected_oid
    }
}
/// Borrowed immutable material; it cannot execute or rebuild native approval.
pub struct PublicationRestPlan<'a> {
    bundle: &'a NativePublicationGitData,
    preview: &'a PublicationPreview,
    configuration: GithubPublicationConfiguration,
    manifest: PublicationRestManifest,
}
impl PublicationRestPlan<'_> {
    pub fn manifest(&self) -> &PublicationRestManifest {
        &self.manifest
    }
    pub fn request_count(&self) -> usize {
        self.bundle.objects().len() + 2
    }
    pub fn request(&self, index: usize) -> Result<PublicationRestRequest> {
        request(self.bundle, self.preview, &self.configuration, index)
    }
}
fn hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn request_digest(path: &str, body: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(b"CodeSwitchOS/github-rest-request/v1\0");
    for part in [
        API_VERSION.as_bytes(),
        b"POST",
        super::publication_profile::ENDPOINT.as_bytes(),
        path.as_bytes(),
        body,
    ] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part);
    }
    format!("{:x}", digest.finalize())
}
fn request(
    bundle: &NativePublicationGitData,
    preview: &PublicationPreview,
    configuration: &GithubPublicationConfiguration,
    index: usize,
) -> Result<PublicationRestRequest> {
    let prefix = format!(
        "/repos/{}/{}",
        configuration.owner(),
        configuration.repository()
    );
    let (kind, suffix, body, expected_oid) = match bundle.objects().get(index) {
        Some(PublicationGitObject::Blob { oid, bytes }) => (
            PublicationRestKind::Blob,
            "/git/blobs",
            json!({"content":STANDARD.encode(bytes),"encoding":"base64"}),
            oid.clone(),
        ),
        Some(PublicationGitObject::Tree { oid, entries }) => {
            let mut tree = Vec::with_capacity(entries.len());
            for entry in entries {
                let (mode, kind) = match entry.mode {
                    0o040000 => ("040000", "tree"),
                    0o100644 => ("100644", "blob"),
                    0o100755 => ("100755", "blob"),
                    _ => return Err(unavailable()),
                };
                tree.push(json!({"path":entry.name,"mode":mode,"type":kind,"sha":entry.oid}));
            }
            (
                PublicationRestKind::Tree,
                "/git/trees",
                json!({"tree":tree}),
                oid.clone(),
            )
        }
        Some(PublicationGitObject::Commit(commit)) => (
            PublicationRestKind::Commit,
            "/git/commits",
            json!({"message":commit.message,"tree":commit.tree,"parents":commit.parents,"author":identity(&commit.author)?,"committer":identity(&commit.committer)?}),
            commit.oid.clone(),
        ),
        None if index == bundle.objects().len() => (
            PublicationRestKind::NewBranch,
            "/git/refs",
            json!({"ref":format!("refs/heads/{}",preview.head_branch),"sha":preview.snapshot.commit}),
            preview.snapshot.commit.clone(),
        ),
        None if index == bundle.objects().len() + 1 => (
            PublicationRestKind::DraftPullRequest,
            "/pulls",
            json!({"base":preview.base_branch,"head":preview.head_branch,"title":preview.title,"body":draft_body(preview,bundle.manifest().digest.as_str()),"draft":true,"maintainer_can_modify":false}),
            preview.snapshot.commit.clone(),
        ),
        _ => return Err(unavailable()),
    };
    let body = serde_json::to_vec(&body).map_err(persistence)?;
    if body.len() > MAX_BODY {
        return Err(unavailable());
    }
    let path = format!("{prefix}{suffix}");
    Ok(PublicationRestRequest {
        kind,
        digest: request_digest(&path, &body),
        path,
        body,
        expected_oid,
    })
}
fn identity(who: &PublicationGitIdentity) -> Result<Value> {
    let seconds = who.offset_minutes.checked_mul(60).ok_or_else(unavailable)?;
    let offset = FixedOffset::east_opt(seconds).ok_or_else(unavailable)?;
    let date = offset
        .timestamp_opt(who.timestamp, 0)
        .single()
        .ok_or_else(unavailable)?;
    let date = date.to_rfc3339_opts(SecondsFormat::Secs, false);
    if date.len() != 25 {
        return Err(unavailable());
    }
    Ok(json!({"name":who.name,"email":who.email,"date":date}))
}
fn draft_body(preview: &PublicationPreview, object_digest: &str) -> String {
    format!(
        "{}\n\n<!-- CodeSwitchOS publication {}; Git Data {} -->",
        preview.body, preview.original, object_digest
    )
}
pub(super) fn freeze<'a>(
    bundle: &'a NativePublicationGitData,
    preview: &'a PublicationPreview,
) -> Result<PublicationRestPlan<'a>> {
    let configuration =
        GithubPublicationConfiguration::for_repository(&preview.owner, &preview.repository)?;
    if configuration.owner() != preview.owner
        || configuration.repository() != preview.repository
        || preview.git_data.as_ref() != Some(bundle.manifest())
        || preview.snapshot.base_commit != bundle.manifest().base_commit
        || bundle.manifest().commits.last().is_none_or(|commit| {
            commit.oid != preview.snapshot.commit || commit.tree != preview.snapshot.tree
        })
        || preview.head_branch != format!("codeswitch/{}", preview.original)
    {
        return Err(unavailable());
    }
    let mut digest = Sha256::new();
    digest.update(b"CodeSwitchOS/github-rest-object-requests/v1\0");
    let mut total = 0usize;
    for index in 0..bundle.objects().len() {
        let request = request(bundle, preview, &configuration, index)?;
        total = total
            .checked_add(request.body.len())
            .ok_or_else(unavailable)?;
        if total > MAX_TOTAL {
            return Err(unavailable());
        }
        digest.update((index as u64).to_be_bytes());
        digest.update(request.digest.as_bytes());
    }
    let branch = request(bundle, preview, &configuration, bundle.objects().len())?;
    let pr = request(bundle, preview, &configuration, bundle.objects().len() + 1)?;
    total = total
        .checked_add(branch.body.len())
        .and_then(|v| v.checked_add(pr.body.len()))
        .ok_or_else(unavailable)?;
    if total > MAX_TOTAL {
        return Err(unavailable());
    }
    let mut manifest = PublicationRestManifest {
        format: 1,
        api_version: API_VERSION.into(),
        configuration_digest: configuration.digest().into(),
        git_data_digest: bundle.manifest().digest.clone(),
        object_requests: bundle.objects().len(),
        serialized_body_bytes: total,
        object_requests_digest: format!("{:x}", digest.finalize()),
        branch_request_digest: branch.digest,
        pull_request_digest: pr.digest,
        draft_body: draft_body(preview, &bundle.manifest().digest),
        digest: String::new(),
    };
    manifest.digest = hex(&serde_json::to_vec(&manifest).map_err(persistence)?);
    if preview
        .rest_plan
        .as_ref()
        .is_some_and(|saved| saved != &manifest)
    {
        return Err(unavailable());
    }
    Ok(PublicationRestPlan {
        bundle,
        preview,
        configuration,
        manifest,
    })
}

/// Observations never permit a second request. In particular an immediate 404
/// or empty pull-request list cannot settle a previously uncertain submission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", deny_unknown_fields)]
pub enum PublicationRemoteObservation {
    Unresolved,
    Conflict,
    Object { oid: String },
    Branch { oid: String },
    PullRequest { number: u64, closed: bool },
}
impl PublicationRestRequest {
    /// Qualified caller supplies the exact original response, never a remote URL
    /// selected by response data. This classifier performs no HTTP operation.
    pub fn observe_object_or_ref(
        &self,
        status: u16,
        body: &[u8],
    ) -> Result<PublicationRemoteObservation> {
        use PublicationRemoteObservation::*;
        if body.len() > MAX_BODY {
            return Err(unavailable());
        }
        if status == 404 {
            return Ok(Unresolved);
        }
        if !matches!(status, 200 | 201) {
            return Ok(Unresolved);
        }
        let value: Value = serde_json::from_slice(body).map_err(persistence)?;
        if self.kind == PublicationRestKind::DraftPullRequest {
            return Err(unavailable());
        }
        if self.kind == PublicationRestKind::NewBranch {
            let sent: Value = serde_json::from_slice(&self.body).map_err(persistence)?;
            return Ok(
                if value.get("ref") == sent.get("ref")
                    && value.pointer("/object/type").and_then(Value::as_str) == Some("commit")
                    && value.pointer("/object/sha").and_then(Value::as_str)
                        == Some(self.expected_oid.as_str())
                {
                    Branch {
                        oid: self.expected_oid.clone(),
                    }
                } else {
                    Conflict
                },
            );
        }
        Ok(
            if value.get("sha").and_then(Value::as_str) == Some(self.expected_oid.as_str()) {
                Object {
                    oid: self.expected_oid.clone(),
                }
            } else {
                Conflict
            },
        )
    }
}
impl PublicationRestPlan<'_> {
    /// Reconcile a bounded, exact-head/base lookup response. Empty/ambiguous or
    /// changed remote state remains unresolved/conflicting, never retryable.
    pub fn observe_pull_requests(
        &self,
        status: u16,
        body: &[u8],
    ) -> Result<PublicationRemoteObservation> {
        use PublicationRemoteObservation::*;
        if body.len() > MAX_BODY {
            return Err(unavailable());
        }
        if status != 200 {
            return Ok(Unresolved);
        }
        let value: Value = serde_json::from_slice(body).map_err(persistence)?;
        let rows = value
            .as_array()
            .filter(|a| a.len() <= 100)
            .ok_or_else(unavailable)?;
        if rows.is_empty() {
            return Ok(Unresolved);
        }
        if rows.len() != 1 {
            return Ok(Conflict);
        }
        let row = &rows[0];
        let full = format!(
            "{}/{}",
            self.configuration.owner(),
            self.configuration.repository()
        );
        let expected_body = draft_body(self.preview, &self.bundle.manifest().digest);
        let string = |path: &str| row.pointer(path).and_then(Value::as_str);
        let Some(number) = row
            .get("number")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0 && *n <= i32::MAX as u64)
        else {
            return Ok(Conflict);
        };
        if string("/head/ref") != Some(self.preview.head_branch.as_str())
            || string("/head/sha") != Some(self.preview.snapshot.commit.as_str())
            || string("/head/repo/full_name") != Some(full.as_str())
            || string("/base/ref") != Some(self.preview.base_branch.as_str())
            || string("/base/repo/full_name") != Some(full.as_str())
            || string("/title") != Some(self.preview.title.as_str())
            || string("/body") != Some(expected_body.as_str())
            || row.get("draft") != Some(&Value::Bool(true))
            || !matches!(string("/state"), Some("open" | "closed"))
        {
            return Ok(Conflict);
        }
        Ok(PullRequest {
            number,
            closed: string("/state") == Some("closed"),
        })
    }
}

/// Only the retained workflow uses this after freeze authenticated the complete
/// sealed native bundle. Rebuilding one body avoids reserializing all objects
/// for every intent while retaining exact repository and manifest binding.
pub(super) fn frozen_request(
    bundle: &NativePublicationGitData,
    preview: &PublicationPreview,
    index: usize,
) -> Result<PublicationRestRequest> {
    let saved = preview.rest_plan.as_ref().ok_or_else(unavailable)?;
    let configuration =
        GithubPublicationConfiguration::for_repository(&preview.owner, &preview.repository)?;
    if preview.git_data.as_ref() != Some(bundle.manifest())
        || saved.git_data_digest != bundle.manifest().digest
        || saved.configuration_digest != configuration.digest()
        || saved.object_requests != bundle.objects().len()
    {
        return Err(unavailable());
    }
    request(bundle, preview, &configuration, index)
}

impl PublicationRestPlan<'_> {
    /// A POST /pulls result is a single object; reconciliation is a separate
    /// bounded exact-head/base list. Both bind the identical frozen PR content.
    pub fn observe_created_pull_request(
        &self,
        status: u16,
        body: &[u8],
    ) -> Result<PublicationRemoteObservation> {
        if body.len() > MAX_BODY {
            return Err(unavailable());
        }
        if status != 201 {
            return Ok(PublicationRemoteObservation::Unresolved);
        }
        let row: Value = serde_json::from_slice(body).map_err(persistence)?;
        let rows = serde_json::to_vec(&vec![row]).map_err(persistence)?;
        self.observe_pull_requests(200, &rows)
    }
}
