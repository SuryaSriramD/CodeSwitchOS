//! Fixed physical-resource journals. Authentication accounts for metadata, not
//! a helper's exit or the current state of an image, mount or repository.
use super::*;
const STORAGE: &str = "workspace.storage.volume.v1:";
pub(super) const MOUNT: &str = "workspace.managed.mount.v1:";
pub(super) const REPOSITORY: &str = "workspace.managed.repository.v1:";
const DETACH: &str = "workspace.managed.detach.v1:";

pub(super) fn step(
    h: &mut History,
    o: &ExecutionContinuityOriginal,
    core: &ExecutionSnapshot,
) -> Result<bool> {
    let key = o.primary_key();
    if key.starts_with(STORAGE) {
        storage(h, o)?;
    } else if key.starts_with(MOUNT) {
        managed(h, o, true)?;
    } else if key.starts_with(REPOSITORY) {
        managed(h, o, false)?;
    } else if key.starts_with(DETACH) {
        detach(h, o, core)?;
    } else {
        return Ok(false);
    }
    Ok(true)
}
fn storage(h: &mut History, o: &ExecutionContinuityOriginal) -> Result<()> {
    let id = key_id(o.primary_key(), STORAGE)?;
    let v = o.projection();
    only_fields(
        v,
        &[
            "snapshot",
            "bindingFingerprint",
            "createIntentRecorded",
            "activeCommand",
            "lastCommandDigest",
        ],
    )?;
    let s = field(v, "snapshot")?;
    let typed: crate::workspace_storage::WorkspaceStorageSnapshot = canonical(s)?;
    require(
        typed.volume_id == id && typed.revision == o.result().revision && !typed.execution_eligible,
    )?;
    require(valid_hash(string(v, "lastCommandDigest")?))?;
    if let Some(fingerprint) = field(v, "bindingFingerprint")?.as_str() {
        require(valid_hash(fingerprint))?;
    }
    let active = field(v, "activeCommand")?;
    let kind = if active.is_null() {
        let previous = h.prior(o.primary_key()).ok_or_else(invalid)?;
        let command = field(&previous.value, "activeCommand")?;
        require(
            string(command, "id")? == o.command_id()
                && field(command, "digest")? == field(v, "lastCommandDigest")?,
        )?;
        "workspace.storage.commandCompleted"
    } else {
        only_fields(active, &["id", "digest"])?;
        require(field(active, "digest")? == field(v, "lastCommandDigest")?)?;
        let prefix = format!("_workspace-storage:{}:", text_hash(string(active, "id")?));
        match o.command_id().strip_prefix(&prefix).ok_or_else(invalid)? {
            "admission" => "workspace.storage.enrollmentIntent",
            "key-ready" => {
                require(
                    string(s, "phase")? == "keyReady" && field(s, "keyEnrolled")? == &json!(true),
                )?;
                "workspace.storage.keyReady"
            }
            "create-intent" => {
                require(
                    string(s, "phase")? == "createIntent"
                        && field(v, "createIntentRecorded")? == &json!(true)
                        && field(s, "creationMayHaveStarted")? == &json!(true),
                )?;
                "workspace.storage.createIntent"
            }
            _ => return Err(invalid()),
        }
    };
    if let Some(previous) = h.prior(o.primary_key()) {
        let old = field(&previous.value, "snapshot")?;
        for name in ["volumeId", "appOwnedRoot", "sizeMib"] {
            require(field(old, name)? == field(s, name)?)?;
        }
        for (name, parent) in [
            ("createIntentRecorded", v),
            ("creationMayHaveStarted", s),
            ("keyEnrolled", s),
        ] {
            let old = if name == "createIntentRecorded" {
                &previous.value
            } else {
                old
            };
            require(field(old, name)? != &json!(true) || field(parent, name)? == &json!(true))?;
        }
        if !field(&previous.value, "bindingFingerprint")?.is_null() {
            require(
                field(&previous.value, "bindingFingerprint")? == field(v, "bindingFingerprint")?,
            )?;
        }
    } else {
        require(kind == "workspace.storage.enrollmentIntent" && o.result().revision == 1)?;
    }
    one_event(
        o,
        "application:workspace-storage",
        kind,
        &json!({"volumeId":id,"revision":o.result().revision,"phase":field(s,"phase")?,"blockage":field(s,"blockage")?,"executionEligible":false}),
    )?;
    h.primary(o, Some(WorkspaceReservationKind::VolumeStorage))
}
fn managed(h: &mut History, o: &ExecutionContinuityOriginal, mount: bool) -> Result<()> {
    let v = o.projection();
    only_fields(v, &["snapshot", "digest", "active_command"])?;
    let s = field(v, "snapshot")?;
    let id = key_id(o.primary_key(), if mount { MOUNT } else { REPOSITORY })?;
    if mount {
        let record: crate::managed_workspace::MountSnapshot = canonical(s)?;
        require(
            record.volume_id == id
                && record.revision == o.result().revision
                && !record.execution_eligible,
        )?;
        let enrollment = h.prior(&format!("{STORAGE}{id}")).ok_or_else(invalid)?;
        require(number(s, "enrollmentRevision")? == enrollment.revision)?;
    } else {
        let record: crate::managed_workspace::ManagedWorkspaceSnapshot = canonical(s)?;
        require(
            record.binding.workspace_id == id
                && record.revision == o.result().revision
                && !record.execution_eligible,
        )?;
    }
    require(valid_hash(string(v, "digest")?))?;
    let active = field(v, "active_command")?;
    let phase = string(s, "phase")?;
    let event_kind = if let Some(command) = active.as_str() {
        require(o.command_id() == format!("_managed-workspace:{}:intent", text_hash(command)))?;
        require(
            phase
                == if mount {
                    "intent"
                } else {
                    "materializationIntent"
                },
        )?;
        if mount {
            "workspace.mount.intent"
        } else {
            "workspace.repository.intent"
        }
    } else {
        require(active.is_null())?;
        let old = h.prior(o.primary_key()).ok_or_else(invalid)?;
        require(
            field(&old.value, "active_command")? == &json!(o.command_id())
                && field(&old.value, "digest")? == field(v, "digest")?,
        )?;
        require(if mount {
            matches!(phase, "observedMounted" | "observedDetached")
        } else {
            matches!(phase, "verifiedBaseline" | "observedAbsent")
        })?;
        if mount {
            "workspace.mount.observed"
        } else {
            "workspace.repository.observed"
        }
    };
    if let Some(prior) = h.prior(o.primary_key()) {
        equal_except(
            field(&prior.value, "snapshot")?,
            s,
            if mount {
                &[
                    "revision",
                    "phase",
                    "volumeUuid",
                    "mountPath",
                    "enrollmentRevision",
                ]
            } else {
                &["revision", "phase", "repository", "rootIdentity"]
            },
        )?;
    }
    one_event(
        o,
        "application:managed-workspaces",
        event_kind,
        &json!({"workspaceRecord":o.primary_key(),"revision":o.result().revision,"executionEligible":false}),
    )?;
    h.primary(
        o,
        Some(if mount {
            WorkspaceReservationKind::ManagedMount
        } else {
            WorkspaceReservationKind::ManagedRepository
        }),
    )
}
fn detach(
    h: &mut History,
    o: &ExecutionContinuityOriginal,
    core: &ExecutionSnapshot,
) -> Result<()> {
    let v = o.projection();
    let record: crate::managed_workspace::ManagedDetachRecord = canonical(v)?;
    let command = string(v, "commandId")?;
    require(
        o.primary_key() == format!("{DETACH}{}", text_hash(command))
            && record.revision == o.result().revision
            && !record.execution_available,
    )?;
    same_core(v, "coreInstance", "coreGeneration", core)?;
    let original = field(v, "originalMount")?;
    let volume = value_id(field(v, "volumeId")?)?;
    require(field(original, "volumeId")? == &json!(volume))?;
    let mount_key = format!("{MOUNT}{volume}");
    let old = h.prior(&mount_key).ok_or_else(invalid)?.clone();
    let mut snapshot = original.clone();
    let digest = string(v, "requestDigest")?;
    require(valid_hash(digest))?;
    let (kind, active) = match o.result().revision {
        1 => {
            require(
                o.command_id() == format!("detach-intent.{}", text_hash(command))
                    && string(v, "phase")? == "intent"
                    && field(v, "observedMount")?.is_null(),
            )?;
            require(field(&old.value, "snapshot")? == original)?;
            snapshot["revision"] = json!(old.revision.checked_add(1).ok_or_else(invalid)?);
            snapshot["phase"] = json!("intent");
            ("managedDetachIntent", json!(command))
        }
        2 => {
            let prior = h.prior(o.primary_key()).ok_or_else(invalid)?;
            equal_except(&prior.value, v, &["revision", "phase", "observedMount"])?;
            require(o.command_id() == command && string(v, "phase")? == "observedDetached")?;
            snapshot["revision"] = json!(old.revision.checked_add(1).ok_or_else(invalid)?);
            snapshot["phase"] = json!("observedDetached");
            require(
                field(v, "observedMount")? == &snapshot
                    && field(&old.value, "active_command")? == &json!(command),
            )?;
            ("managedDetachObserved", Value::Null)
        }
        _ => return Err(invalid()),
    };
    one_event(o, "application:managed-workspaces", kind, v)?;
    h.insert(
        mount_key,
        number(&snapshot, "revision")?,
        json!({"snapshot":snapshot,"digest":digest,"active_command":active}),
    )?;
    h.primary(o, Some(WorkspaceReservationKind::ManagedDetach))
}
