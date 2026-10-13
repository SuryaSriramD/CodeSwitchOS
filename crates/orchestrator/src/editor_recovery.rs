//! Encrypted editor checkpoints. A checkpoint acknowledges only durable text;
//! restoring it never writes project files or revives process authority.
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    service::CoordinatorService,
    working_copy::WorkingCopyBinding,
    Error, Result,
};
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryOwnership, ProjectionGuard,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const KEY: &str = "editor.recovery.v1";
const MAX_DOCUMENTS: usize = 64;
const MAX_TEXT: usize = 1024 * 1024;
const MAX_CHECKPOINT: usize = 3 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditorDraft {
    pub binding: WorkingCopyBinding,
    pub path: String,
    pub content: String,
    pub base_content: String,
    pub base_version: String,
    pub selection_line: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum EditorDraftChange {
    Upsert {
        document: EditorDraft,
    },
    Remove {
        binding: WorkingCopyBinding,
        path: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditorCheckpointRequest {
    pub renderer_id: Uuid,
    pub epoch: u64,
    pub sequence: u64,
    pub changes: Vec<EditorDraftChange>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorRecoveryView {
    pub epoch: u64,
    pub sequence: u64,
    pub documents: Vec<EditorDraft>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record {
    revision: u64,
    renderer_id: Uuid,
    view: EditorRecoveryView,
    digest: String,
}
fn problem(message: impl std::fmt::Display) -> Error {
    Error::InvalidState(message.to_string())
}
fn key_matches(a: &EditorDraft, binding: &WorkingCopyBinding, path: &str) -> bool {
    a.binding == *binding && a.path == path
}
fn validate_path(path: &str) -> Result<()> {
    if path.is_empty()
        || path.len() > 4096
        || path.contains('\0')
        || std::path::Path::new(path)
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(name) if name != ".git"))
    {
        return Err(problem(
            "Editor recovery requires a relative project file path.",
        ));
    }
    Ok(())
}
fn core(service: &CoordinatorService, session: &CoreSession) -> Result<u64> {
    let current = ExecutionAuthority::new(&service.store).snapshot()?;
    if current.core_instance != Some(session.instance())
        || current.core_generation != session.generation()
    {
        return Err(problem("Editor recovery belongs to another app session."));
    }
    Ok(current.revision)
}
fn load(service: &CoordinatorService) -> Result<Record> {
    if let Some(projection) = service.store.load_projection(KEY).map_err(problem)? {
        let record: Record = serde_json::from_value(projection.value).map_err(problem)?;
        if record.revision != projection.revision {
            return Err(problem("Editor checkpoint revision is inconsistent."));
        }
        Ok(record)
    } else {
        Ok(Record {
            revision: 0,
            renderer_id: Uuid::nil(),
            view: EditorRecoveryView {
                epoch: 0,
                sequence: 0,
                documents: vec![],
            },
            digest: String::new(),
        })
    }
}
fn persist(
    service: &CoordinatorService,
    session: &CoreSession,
    mut record: Record,
) -> Result<EditorRecoveryView> {
    let core_revision = core(service, session)?;
    let previous = record.revision;
    record.revision = previous
        .checked_add(1)
        .ok_or_else(|| problem("Editor checkpoint revision exhausted."))?;
    let value = serde_json::to_value(&record).map_err(problem)?;
    if serde_json::to_vec(&value).map_err(problem)?.len() > MAX_CHECKPOINT {
        return Err(problem("Unsaved editor recovery exceeds 3 MiB. Save or close some drafts; their current text is still in the editor."));
    }
    let mut projects: Vec<_> = record
        .view
        .documents
        .iter()
        .map(|document| document.binding.project_id)
        .collect();
    if projects.iter().any(Uuid::is_nil) {
        return Err(problem(
            "Editor checkpoint project identity is unavailable.",
        ));
    }
    projects.sort();
    projects.dedup();
    let owner = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: projects.into_iter().map(|id| id.to_string()).collect(),
        },
        resources: vec![],
    };
    let inventory = CommitInventory {
        primary: owner.clone(),
        command: owner,
        companions: Default::default(),
        events: vec![],
    };
    service
        .store
        .commit_with_inventory(
            KEY,
            previous,
            &Uuid::new_v4().to_string(),
            &value,
            &[],
            &[],
            &[ProjectionGuard {
                key: crate::execution::KEY.into(),
                expected_revision: core_revision,
            }],
            &inventory,
        )
        .map_err(problem)?;
    Ok(record.view)
}
impl CoordinatorService {
    /// An exact renderer retry returns the same epoch; a replacement renderer
    /// fences all old in-flight checkpoints while retaining recoverable drafts.
    pub fn open_editor_recovery(
        &self,
        session: &CoreSession,
        renderer_id: Uuid,
    ) -> Result<EditorRecoveryView> {
        core(self, session)?;
        if renderer_id.is_nil() {
            return Err(problem("Invalid editor renderer identity."));
        }
        let mut record = load(self)?;
        if record.renderer_id == renderer_id {
            return Ok(record.view);
        }
        record.renderer_id = renderer_id;
        record.view.epoch = record
            .view
            .epoch
            .checked_add(1)
            .ok_or_else(|| problem("Editor recovery epoch exhausted."))?;
        record.view.sequence = 0;
        record.digest.clear();
        persist(self, session, record)
    }
    pub fn checkpoint_editor_recovery(
        &self,
        session: &CoreSession,
        request: &EditorCheckpointRequest,
    ) -> Result<EditorRecoveryView> {
        core(self, session)?;
        if request.sequence == 0 || request.changes.len() > MAX_DOCUMENTS {
            return Err(problem("Invalid editor checkpoint sequence or size."));
        }
        let mut record = load(self)?;
        if request.renderer_id != record.renderer_id || request.epoch != record.view.epoch {
            return Err(problem(
                "This editor was replaced. Its old checkpoint cannot overwrite newer drafts.",
            ));
        }
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(request).map_err(problem)?)
        );
        if request.sequence == record.view.sequence && record.digest == digest {
            return Ok(record.view);
        }
        if request.sequence <= record.view.sequence {
            return Err(problem("A newer editor checkpoint is already saved."));
        }
        let catalog = self.project_catalog(session)?;
        for change in &request.changes {
            let (binding, path) = match change {
                EditorDraftChange::Upsert { document } => {
                    (&document.binding, document.path.as_str())
                }
                EditorDraftChange::Remove { binding, path } => (binding, path.as_str()),
            };
            validate_path(path)?;
            if binding.project_id.is_nil()
                || binding.working_copy_id.is_empty()
                || binding.working_copy_id.len() > 256
                || binding.root_generation.is_empty()
                || binding.root_generation.len() > 256
            {
                return Err(problem("Invalid editor working-copy identity."));
            }
            let existing = record
                .view
                .documents
                .iter()
                .any(|draft| key_matches(draft, binding, path));
            if !existing
                && !catalog
                    .projects
                    .iter()
                    .any(|project| project.id == binding.project_id.to_string())
            {
                return Err(problem("This editor project is no longer registered."));
            }
            if let EditorDraftChange::Upsert { document } = change {
                if document.content.len() > MAX_TEXT
                    || document.base_content.len() > MAX_TEXT
                    || document.content.contains('\0')
                    || document.base_content.contains('\0')
                    || document.base_version.len() > 256
                    || document.selection_line == 0
                {
                    return Err(problem("This editor draft cannot be checkpointed."));
                }
                // Existing drafts remain checkpointable if their root is temporarily
                // missing; a new binding must resolve through the native registry.
                if !existing {
                    self.verify_working_copy(session, binding)?;
                }
            }
            record
                .view
                .documents
                .retain(|draft| !key_matches(draft, binding, path));
            if let EditorDraftChange::Upsert { document } = change {
                record.view.documents.push(document.clone());
            }
        }
        if record.view.documents.len() > MAX_DOCUMENTS {
            return Err(problem(
                "Close or save a draft before opening more than 64 recoverable files.",
            ));
        }
        record.view.sequence = request.sequence;
        record.digest = digest;
        persist(self, session, record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Actor, Command, Operation};
    use codeswitch_storage::Store;
    fn setup() -> (
        tempfile::TempDir,
        CoordinatorService,
        CoreSession,
        WorkingCopyBinding,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let service = CoordinatorService::new(
            Store::open(directory.path().join("state.db"), &[42; 32]).unwrap(),
        );
        let session = service.begin_execution_lifecycle().unwrap();
        let snapshot = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Recovery fixture".into(),
                    root_path: root.to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let binding = service
            .resolve_working_copy(
                &session,
                snapshot.project.unwrap().id.parse().unwrap(),
                "original",
            )
            .unwrap()
            .binding;
        (directory, service, session, binding)
    }
    fn draft(binding: WorkingCopyBinding) -> EditorDraft {
        EditorDraft {
            binding,
            path: "a.ts".into(),
            content: "private unsaved recovery marker".into(),
            base_content: "base".into(),
            base_version: "base-hash".into(),
            selection_line: 7,
        }
    }
    #[test]
    fn acknowledged_drafts_survive_reopen_encrypted_and_removed_drafts_cannot_resurrect() {
        let (directory, service, session, binding) = setup();
        let renderer = Uuid::new_v4();
        let view = service.open_editor_recovery(&session, renderer).unwrap();
        let mut request = EditorCheckpointRequest {
            renderer_id: renderer,
            epoch: view.epoch,
            sequence: 1,
            changes: vec![EditorDraftChange::Upsert {
                document: draft(binding.clone()),
            }],
        };
        service
            .checkpoint_editor_recovery(&session, &request)
            .unwrap();
        assert_eq!(
            service
                .checkpoint_editor_recovery(&session, &request)
                .unwrap()
                .sequence,
            1
        );
        let retained = service
            .store
            .authenticated_latest_projection(KEY)
            .unwrap()
            .unwrap();
        assert_eq!(
            retained.ownership,
            InventoryOwnership {
                application: true,
                projects: vec![binding.project_id.to_string()]
            }
        );
        let old = request.clone();
        request.sequence = 2;
        request.changes = vec![EditorDraftChange::Remove {
            binding,
            path: "a.ts".into(),
        }];
        assert!(service
            .checkpoint_editor_recovery(&session, &request)
            .unwrap()
            .documents
            .is_empty());
        assert!(service.checkpoint_editor_recovery(&session, &old).is_err());
        let current = service
            .store
            .authenticated_latest_projection(KEY)
            .unwrap()
            .unwrap();
        assert_eq!(
            current.ownership,
            InventoryOwnership {
                application: true,
                projects: vec![]
            }
        );
        let historical = service
            .store
            .authenticated_command_projection(KEY, &retained.command_id)
            .unwrap()
            .unwrap();
        assert_eq!(historical.ownership, retained.ownership);
        assert_eq!(historical.projection, retained.projection);

        let raw = std::fs::read(directory.path().join("state.db")).unwrap();
        let marker = b"private unsaved recovery marker";
        assert!(!raw.windows(marker.len()).any(|part| part == marker));
        drop(service);
        let reopened = CoordinatorService::new(
            Store::open(directory.path().join("state.db"), &[42; 32]).unwrap(),
        );
        let session = reopened.begin_execution_lifecycle().unwrap();
        assert!(reopened
            .open_editor_recovery(&session, Uuid::new_v4())
            .unwrap()
            .documents
            .is_empty());
    }
    #[test]
    fn replacement_renderer_fences_old_checkpoints_and_retains_the_original_draft() {
        let (directory, service, session, binding) = setup();
        let renderer = Uuid::new_v4();
        let view = service.open_editor_recovery(&session, renderer).unwrap();
        let request = EditorCheckpointRequest {
            renderer_id: renderer,
            epoch: view.epoch,
            sequence: 1,
            changes: vec![EditorDraftChange::Upsert {
                document: draft(binding),
            }],
        };
        service
            .checkpoint_editor_recovery(&session, &request)
            .unwrap();
        drop(service);
        let reopened = CoordinatorService::new(
            Store::open(directory.path().join("state.db"), &[42; 32]).unwrap(),
        );
        let next = reopened.begin_execution_lifecycle().unwrap();
        let restored = reopened
            .open_editor_recovery(&next, Uuid::new_v4())
            .unwrap();
        assert_eq!(
            restored.documents[0].content,
            "private unsaved recovery marker"
        );
        assert!(reopened
            .checkpoint_editor_recovery(&next, &request)
            .is_err());
    }
}
