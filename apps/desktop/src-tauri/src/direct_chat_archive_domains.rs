//! Historical auxiliary maps use their actual desktop DTOs. Saved policy,
//! verification and settlement fields remain historical text, never authority.
use super::*;
use codeswitch_storage::ordinary_archive::legacy_proposal_domain_id;

fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| INVALID.into())
}
fn optional_uuid(value: &Value, key: &str) -> Result<()> {
    if let Some(value) = value.get(key).filter(|v| !v.is_null()) {
        uuid(value.as_str().ok_or(INVALID)?)?;
    }
    Ok(())
}
fn settlement(
    value: &continuation::SourceSettlement,
    project: Uuid,
    run: Option<Uuid>,
) -> Result<()> {
    let id = uuid(&value.run_id)?;
    checked(run.is_none_or(|run| run == id))?;
    binding(&value.working_copy, project)
}
fn handoff(value: &Value, project: Uuid, record: Uuid) -> Result<HistoricalDomain> {
    // Strict DTO deserialization covers all nested checkpoint/verification fields.
    let dto: continuation::HandoffRecord = decode(value)?;
    checked(id(value, "id")? == record && id(value, "projectId")? == project)?;
    id(value, "sourceId")?;
    let working_copy = decode(value.get("binding").ok_or(INVALID)?)?;
    binding(&working_copy, project)?;
    digest(string(value, "sourceDigest")?)?;
    digest(string(value, "digest")?)?;
    optional_uuid(value, "activatedConversation")?;
    let verification = value.get("verification").ok_or(INVALID)?;
    optional_uuid(verification, "commandId")?;
    let commands = value
        .get("commands")
        .and_then(Value::as_object)
        .ok_or(INVALID)?;
    for (command, kind) in commands {
        uuid(command)?;
        checked(matches!(
            kind.as_str(),
            Some("verify" | "cancel" | "create")
        ))?;
    }
    if let Some(source) = value.get("sourceSettlement").filter(|v| !v.is_null()) {
        settlement(&decode(source)?, project, None)?;
    }
    if let Some(target) = value.get("targetIdentity").filter(|v| !v.is_null()) {
        let target: NativeSession = decode(target)?;
        let expected: ChatProvider = decode(value.get("targetProvider").ok_or(INVALID)?)?;
        checked(
            target.provider == expected
                && !target.id.is_empty()
                && !target.runtime_version.is_empty()
                && !target.account.is_empty(),
        )?;
    }
    Ok(HistoricalDomain::Handoff(Box::new(dto)))
}
fn policy(value: &Value) -> Result<HistoricalDomain> {
    let dto: continuation::PolicyRecord = decode(value)?;
    let saved = value.get("policy").ok_or(INVALID)?;
    let revision = saved
        .get("revision")
        .and_then(Value::as_u64)
        .ok_or(INVALID)?;
    checked(saved.get("maxAutomaticAttempts").and_then(Value::as_u64) == Some(1))?;
    let mut revisions = BTreeSet::new();
    for (command, receipt) in value
        .get("receipts")
        .and_then(Value::as_object)
        .ok_or(INVALID)?
    {
        uuid(command)?;
        let expected = receipt
            .get("expectedRevision")
            .and_then(Value::as_u64)
            .ok_or(INVALID)?;
        let result = receipt.get("result").ok_or(INVALID)?;
        let observed = result
            .get("revision")
            .and_then(Value::as_u64)
            .ok_or(INVALID)?;
        checked(
            expected.checked_add(1) == Some(observed)
                && observed <= revision
                && revisions.insert(observed)
                && receipt.get("enabled") == result.get("enabled")
                && result.get("maxAutomaticAttempts").and_then(Value::as_u64) == Some(1)
                && (observed != revision || result == saved),
        )?;
    }
    // No availability or additional attempts are inferred from enabled=true.
    Ok(HistoricalDomain::FailoverPolicy(dto))
}
fn only_fields(value: &Value, fields: &[&str]) -> Result<()> {
    checked(
        value
            .as_object()
            .ok_or(INVALID)?
            .keys()
            .all(|key| fields.contains(&key.as_str())),
    )
}
fn proposal(value: &Value) -> Result<HistoricalDomain> {
    // These older DTOs intentionally use snake_case. Their existing serde
    // definitions do not deny unknown fields, so reject them here explicitly.
    only_fields(value, &["digest", "phase", "children"])?;
    let dto: parallel::ProposalReceipt = decode(value)?;
    digest(string(value, "digest")?)?;
    checked(matches!(string(value, "phase")?, "preparing" | "recorded"))?;
    let children = value
        .get("children")
        .and_then(Value::as_array)
        .ok_or(INVALID)?;
    checked(!children.is_empty() && children.len() <= 3)?;
    let (mut names, mut runs, mut tasks, mut commands) = (
        BTreeSet::new(),
        BTreeSet::new(),
        BTreeSet::new(),
        BTreeSet::new(),
    );
    for child in children {
        only_fields(
            child,
            &[
                "id",
                "command_id",
                "run_id",
                "task_id",
                "depends_on",
                "conversation_id",
                "error",
                "accepted",
            ],
        )?;
        let name = string(child, "id")?;
        checked(!name.is_empty() && name.len() <= 64 && names.insert(name))?;
        checked(commands.insert(id(child, "command_id")?) && tasks.insert(id(child, "task_id")?))?;
        let run = id(child, "run_id")?;
        let dependencies = child
            .get("depends_on")
            .and_then(Value::as_array)
            .ok_or(INVALID)?;
        let mut seen = BTreeSet::new();
        for dependency in dependencies {
            let dependency = uuid(dependency.as_str().ok_or(INVALID)?)?;
            // Receipts were constructed in topological order. This checks both
            // unknown dependencies and cycles without launching any children.
            checked(runs.contains(&dependency) && seen.insert(dependency))?;
        }
        checked(runs.insert(run))?;
        optional_uuid(child, "conversation_id")?;
    }
    Ok(HistoricalDomain::ParallelProposal(dto))
}
pub(super) fn map(
    kind: ArchiveDomainKind,
    key: &str,
    project: Option<Uuid>,
    record: Option<Uuid>,
    parent: Option<Uuid>,
    body: &[u8],
) -> Result<DecodedItem> {
    // In particular, an orphan proposal is quarantined. An arbitrary caller
    // project or a turn observed in another revision cannot fill this hole.
    let (project, record) = (project.ok_or(INVALID)?, record.ok_or(INVALID)?);
    checked(!project.is_nil() && !record.is_nil())?;
    let value = source_value(body)?;
    let (decoded, evidence) = match kind {
        ArchiveDomainKind::Handoff => {
            checked(uuid(key)? == record && parent.is_none())?;
            (handoff(&value, project, record)?, None)
        }
        ArchiveDomainKind::SourceSettlement => {
            checked(uuid(key)? == record && parent == Some(record))?;
            let dto = decode(&value)?;
            settlement(&dto, project, Some(record))?;
            (HistoricalDomain::SourceSettlement(dto), None)
        }
        ArchiveDomainKind::FailoverPolicy => {
            checked(uuid(key)? == project && record == project && parent.is_none())?;
            (policy(&value)?, None)
        }
        ArchiveDomainKind::ParallelProposal => {
            let (parent_key, _) = key.split_once(':').ok_or(INVALID)?;
            let parent_id = uuid(parent_key)?;
            checked(
                parent == Some(parent_id)
                    && legacy_proposal_domain_id(project, key).map_err(|_| INVALID)? == record,
            )?;
            (
                proposal(&value)?,
                Some(NativeEvidenceRequired::ProposalParentRun {
                    project_id: project,
                    parent_run_id: parent_id,
                }),
            )
        }
    };
    Ok(DecodedItem::Domain {
        body: HistoricalBody {
            original: body.to_vec(),
            decoded,
        },
        project_id: project,
        record_id: record,
        evidence,
    })
}
