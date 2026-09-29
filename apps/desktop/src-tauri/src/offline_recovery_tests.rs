//! Native admission checks. These fixtures never open Keychain or user files.
use super::*;
use crate::startup::Startup;
use codeswitch_storage::{ManagedRootKind, RestoredGeneration, RestoredRootMapping};
use std::sync::Arc;

struct Inspection {
    session: Uuid,
    request: Uuid,
    generation: Uuid,
}
impl Inspection {
    fn new() -> Self {
        let value = Self {
            session: Uuid::new_v4(),
            request: Uuid::new_v4(),
            generation: Uuid::new_v4(),
        };
        let directory =
            PathBuf::from("/native-fixture/restored-stores").join(value.generation.to_string());
        let generation = RestoredGeneration {
            id: value.generation,
            directory: directory.clone(),
            active: false,
            managed_workspaces: true,
            copies: vec![],
            artifacts: vec![],
            root_mappings: vec![RestoredRootMapping {
                kind: ManagedRootKind::Workspaces,
                source_prefix: "/original/workspaces".into(),
                restored_prefix: directory.join("workspaces"),
            }],
        };
        REQUESTS.lock().unwrap().insert(
            value.request,
            (
                RecoveryRequest {
                    session_id: value.session,
                    request_id: value.request,
                    operation: RecoveryOperation::InspectRestored,
                },
                RecoveryStatus {
                    request_id: value.request,
                    operation: RecoveryOperation::InspectRestored,
                    phase: "succeeded".into(),
                    message: None,
                    inspection: Some(generation),
                },
            ),
        );
        value
    }
    fn read(&self) -> RestoredReadRequest {
        RestoredReadRequest {
            session_id: self.session,
            request_id: self.request,
            kind: ManagedRootKind::Workspaces,
            relative_path: "draft.ts".into(),
            cursor: None,
        }
    }
    fn update(&self, f: impl FnOnce(&mut RecoveryRequest, &mut RecoveryStatus)) {
        let mut held = REQUESTS.lock().unwrap();
        let (original, status) = held.get_mut(&self.request).unwrap();
        f(original, status);
    }
}
impl Drop for Inspection {
    fn drop(&mut self) {
        REQUESTS.lock().unwrap().remove(&self.request);
    }
}

#[test]
fn exact_completed_inspection_resolves_only_its_native_generation() {
    let one = Inspection::new();
    let two = Inspection::new();
    assert_ne!(one.generation, two.generation);
    assert_eq!(inspected_id(&one.read()).unwrap(), one.generation);
    assert_eq!(inspected_id(&two.read()).unwrap(), two.generation);
    let mut changed = one.read();
    changed.request_id = two.request;
    assert!(inspected_id(&changed).is_err());
    changed.request_id = Uuid::new_v4();
    assert!(inspected_id(&changed).is_err());
    changed.request_id = Uuid::nil();
    assert!(inspected_id(&changed).is_err());
}
#[test]
fn changed_session_cannot_reuse_an_authenticated_inspection() {
    let fixture = Inspection::new();
    let mut request = fixture.read();
    request.session_id = Uuid::new_v4();
    assert!(inspected_id(&request).is_err());
    request.session_id = Uuid::nil();
    assert!(inspected_id(&request).is_err());
    assert_eq!(inspected_id(&fixture.read()).unwrap(), fixture.generation);
}
#[test]
fn other_recovery_operations_never_authorize_restored_file_reads() {
    for operation in [
        RecoveryOperation::ExportKey,
        RecoveryOperation::ImportKey,
        RecoveryOperation::ActivateRestored,
        RecoveryOperation::TrashRestored,
    ] {
        let fixture = Inspection::new();
        fixture.update(|original, status| {
            original.operation = operation;
            status.operation = operation;
        });
        // Even a cached generation cannot turn another successful operation
        // into inspection authority.
        assert!(inspected_id(&fixture.read()).is_err());
    }
}
#[test]
fn unfinished_failed_cancelled_or_missing_inspections_do_not_admit_reads() {
    for phase in ["running", "failed", "cancelled", "unknown"] {
        let fixture = Inspection::new();
        fixture.update(|_, status| status.phase = phase.into());
        assert!(inspected_id(&fixture.read()).is_err());
    }
    let fixture = Inspection::new();
    fixture.update(|_, status| status.inspection = None);
    assert!(inspected_id(&fixture.read()).is_err());
}
#[test]
fn only_root_kinds_present_in_the_inspected_generation_are_admitted() {
    let fixture = Inspection::new();
    let mut request = fixture.read();
    for kind in [
        ManagedRootKind::PeerIntegrations,
        ManagedRootKind::LearningEvaluations,
    ] {
        request.kind = kind;
        assert!(inspected_id(&request).is_err());
    }
    assert_eq!(inspected_id(&fixture.read()).unwrap(), fixture.generation);
}
#[test]
fn renderer_cannot_choose_a_generation_or_native_root_through_read_requests() {
    let request = serde_json::json!({"sessionId":Uuid::new_v4(),"requestId":Uuid::new_v4(),"kind":"workspaces","relativePath":"draft.ts"});
    assert!(serde_json::from_value::<RestoredReadRequest>(request.clone()).is_ok());
    for key in [
        "generationId",
        "root",
        "path",
        "sourcePrefix",
        "restoredPrefix",
        "key",
        "passphrase",
    ] {
        let mut changed = request.clone();
        changed[key] = serde_json::json!("renderer supplied");
        assert!(serde_json::from_value::<RestoredReadRequest>(changed).is_err());
    }
    let mut changed = request;
    changed["kind"] = serde_json::json!("arbitrary-root");
    assert!(serde_json::from_value::<RestoredReadRequest>(changed).is_err());
}
#[test]
fn cached_inspection_still_requires_current_exclusive_maintenance_admission() {
    let startup = Arc::new(Startup::<()>::new());
    let session = startup.enter_maintenance().unwrap().maintenance_id.unwrap();
    let fixture = Inspection::new();
    fixture.update(|original, _| original.session_id = session);
    let mut request = fixture.read();
    request.session_id = session;
    assert_eq!(inspected_id(&request).unwrap(), fixture.generation);
    let guard = startup
        .acquire_maintenance_operation(request.session_id)
        .unwrap();
    assert!(startup.acquire_maintenance_operation(session).is_err());
    assert!(startup.leave_maintenance(session).is_err());
    assert!(startup
        .start(|| panic!("an inspection must exclude normal startup"))
        .is_err());
    drop(guard);
    startup.leave_maintenance(session).unwrap();
    let replacement = startup.enter_maintenance().unwrap().maintenance_id.unwrap();
    assert_ne!(replacement, session);
    // The cached record is intentionally still present. The second native
    // check closes the race between resolving its identity and starting IO.
    assert_eq!(inspected_id(&request).unwrap(), fixture.generation);
    assert!(startup
        .acquire_maintenance_operation(request.session_id)
        .is_err());
    request.session_id = replacement;
    assert!(inspected_id(&request).is_err());
}
