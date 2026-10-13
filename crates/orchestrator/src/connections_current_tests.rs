use super::*;
use codeswitch_storage::{BlobStore, RetainedApplicationLock, Store};
/// Actual creation/cohort/Core/namespace metadata. Synthetic policy trust can be
/// used by caller tests, but no runtime qualification or inference is created.
pub(crate) fn fixture_service(
    root: &std::path::Path,
    key: &[u8; 32],
) -> (CoordinatorService, CoreSession, RetainedApplicationLock) {
    let lock = RetainedApplicationLock::acquire(root).unwrap();
    let lease = lock.lease().unwrap();
    let store = Store::open(root.join("projects.db"), key).unwrap();
    let blobs = BlobStore::open(root.join("blobs"), key).unwrap();
    let mut creation = {
        let gate = store.dispatch_guard().unwrap();
        let mut fresh = store.take_fresh_creation(&gate).unwrap();
        let archive = fresh.take_archive_bootstrap(&gate, &blobs).unwrap();
        let provider = fresh
            .take_provider_connections_bootstrap(&gate, &blobs)
            .unwrap();
        let base = store.release_base_with_dispatch(&gate, &lease).unwrap();
        store
            .prepare_release_cohort_enrollment(&gate, base, fresh)
            .unwrap()
            .persist(&gate)
            .unwrap();
        let base = store.release_base_with_dispatch(&gate, &lease).unwrap();
        drop(
            store
                .prepare_fresh_archive_bootstrap(&gate, &base, archive)
                .unwrap(),
        );
        provider
    };
    let service =
        CoordinatorService::with_runtime_policy_trust(store, crate::runtime_policy::tests::TRUST);
    let session = service.begin_execution_lifecycle().unwrap();
    let mut census = service
        .prepare_provider_connection_initialization(&session, creation.original_request_id())
        .unwrap();
    for _ in 0..1000 {
        if census.progress().unwrap().complete {
            break;
        }
        service
            .advance_provider_connection_initialization(&session, &mut census)
            .unwrap();
    }
    assert!(census.progress().unwrap().complete);
    service
        .finish_fresh_provider_connection_initialization(
            &session,
            &mut census,
            &mut creation,
            &lease,
        )
        .unwrap();
    warm(&service, &session);
    (service, session, lock)
}
pub(crate) fn warm(service: &CoordinatorService, session: &CoreSession) {
    let mut current = service
        .prepare_provider_connection_inspection(session)
        .unwrap()
        .unwrap();
    for _ in 0..1000 {
        if current.progress().complete {
            return;
        }
        if service
            .advance_provider_connection_inspection(session, &mut current)
            .unwrap()
            .complete
        {
            return;
        }
    }
    panic!(
        "provider current proof did not complete within 1000 original pages: {:?}",
        current.progress()
    );
}
fn directory() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}
#[test]
fn fresh_original_read_is_separate_from_cold_current_and_history() {
    let d = directory();
    let (service, session, _lock) = fixture_service(d.path(), &[210; 32]);
    assert_eq!(service.connections().unwrap().revision, 1);
    let history = service
        .connection_history(ConnectionHistoryRequest::default())
        .unwrap();
    assert!(history.historical);
    assert_eq!(history.entries.len(), 1);
    assert_eq!(history.entries[0].registry.revision, 1);
    let original = Uuid::parse_str(
        history.entries[0]
            .original
            .strip_prefix("native-provider-connections-bootstrap:v1:")
            .unwrap(),
    )
    .unwrap();
    let reopened =
        CoordinatorService::new(Store::open(d.path().join("projects.db"), &[210; 32]).unwrap());
    let next = reopened.begin_execution_lifecycle().unwrap();
    assert!(reopened.connections().is_err());
    assert_eq!(
        reopened
            .connection_history(ConnectionHistoryRequest::default())
            .unwrap()
            .entries[0]
            .registry
            .revision,
        1
    );
    assert_eq!(
        reopened
            .read_original_provider_connection_initialization(&next, original)
            .unwrap()
            .unwrap()
            .revision,
        1
    );
    warm(&reopened, &next);
    assert_eq!(reopened.connections().unwrap().revision, 1);
    assert!(
        service
            .inspect_current_provider_connections(&session)
            .is_err(),
        "old Core does not adopt new current cache"
    );
}
#[test]
fn unactivated_store_has_no_default_or_positive_connection_but_history_is_read_only() {
    let d = directory();
    let service =
        CoordinatorService::new(Store::open(d.path().join("projects.db"), &[211; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    assert!(service.connections().is_err());
    assert!(service
        .inspect_current_provider_connections(&session)
        .is_err());
    let history = service
        .connection_history(ConnectionHistoryRequest::default())
        .unwrap();
    assert!(history.historical && history.entries.is_empty());
    assert!(!history.omissions.is_empty());
    let command = ConnectionCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: 0,
        actor: Actor::User,
        operation: ConnectionOperation::Disconnect {
            provider: ProviderKind::Codex,
        },
    };
    assert!(service.preflight_connection(&command).is_err());
}

#[test]
fn completed_provider_inspection_cannot_rebind_after_new_native_connection() {
    let d = directory();
    let (service, core, _lock) = fixture_service(d.path(), &[212; 32]);
    let mut original = service
        .prepare_provider_connection_inspection(&core)
        .unwrap()
        .unwrap();
    for _ in 0..1000 {
        if original.progress().complete {
            break;
        }
        service
            .advance_provider_connection_inspection(&core, &mut original)
            .unwrap();
    }
    assert!(original.progress().complete);
    assert_eq!(
        service
            .inspect_original_provider_connections(&core, &original)
            .unwrap()
            .revision,
        1
    );
    let observation = codeswitch_providers::ConnectionObservation {
        provider: codeswitch_providers::ProviderKind::Codex,
        installed: true,
        version: Some("metadata-test".into()),
        authentication: codeswitch_providers::AuthenticationState::Authenticated,
        auth_mode: codeswitch_providers::ConnectionAuthMode::Subscription,
        account_fingerprint: Some("a".repeat(64)),
        account_label: None,
        observed_at: chrono::Utc::now().to_rfc3339(),
        billing_source: codeswitch_providers::BillingSource::Unknown,
        credential_precedence_verified: false,
        execution_eligible: false,
        detail: "Metadata only".into(),
    };
    let result = service
        .update_connection(
            &super::super::ConnectionCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 1,
                actor: crate::Actor::User,
                operation: super::super::ConnectionOperation::Connect {
                    provider: observation.provider,
                    expected_fingerprint: observation.account_fingerprint.clone().unwrap(),
                    expected_runtime_version: observation.version.clone().unwrap(),
                },
            },
            Some(&observation),
        )
        .unwrap();
    assert_eq!(service.connections().unwrap(), result);
    assert!(service
        .inspect_original_provider_connections(&core, &original)
        .is_err());
    let foreign =
        CoordinatorService::new(Store::open(d.path().join("projects.db"), &[212; 32]).unwrap());
    assert!(foreign
        .inspect_original_provider_connections(&core, &original)
        .is_err());
}
