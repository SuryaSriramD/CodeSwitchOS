//! Explicit synthetic key/manifest for native fixture processes only. This
//! module is absent from production builds (including --all-features).
use codeswitch_orchestrator::{runtime_policy::*, service::CoordinatorService};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::Store;
use ed25519_dalek::{Signer, SigningKey};
use uuid::Uuid;
const SEED: [u8; 32] = [
    0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60, 0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec, 0x2c, 0xc4,
    0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19, 0x70, 0x3b, 0xac, 0x03, 0x1c, 0xae, 0x7f, 0x60,
];
const KEYS: &[NativePolicyKey] = &[NativePolicyKey {
    id: "synthetic-rfc8032-test-only",
    ed25519: [
        0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64, 0x07,
        0x3a, 0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68, 0xf7, 0x07,
        0x51, 0x1a,
    ],
}];
pub(crate) fn install(service: &CoordinatorService, generation: u64, enabled: bool) {
    let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
    let mut permitted = vec![];
    for provider in [ProviderKind::Codex, ProviderKind::Claude] {
        for version in ["0.153.4", "2.1.283"] {
            permitted.push(RuntimePermission {
                provider,
                runtime_version: version.into(),
                authentication: PolicyAuthMode::ProviderSubscription,
            });
        }
    }
    permitted.sort_by_key(|p| serde_json::to_vec(p).unwrap());
    let payload = RuntimePolicyPayload {
        schema: 1,
        generation,
        issued_at_ms: now - 1000,
        expires_at_ms: now + 3_600_000,
        reviewer: "Synthetic native fixture".into(),
        reviewed_on: "2026-10-07".into(),
        source_references: vec!["https://example.invalid/native-fixture".into()],
        inference_enabled: enabled,
        permitted,
    };
    let mut signed = b"CodeSwitchOS\0publisher-runtime-policy\0v1\0".to_vec();
    signed.extend(serde_json::to_vec(&payload).unwrap());
    let signature_hex = SigningKey::from_bytes(&SEED)
        .sign(&signed)
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let envelope = SignedRuntimePolicy {
        key_id: KEYS[0].id.into(),
        payload,
        signature_hex,
    };
    service
        .install_runtime_policy(Uuid::new_v4(), &serde_json::to_vec(&envelope).unwrap())
        .unwrap();
}
pub(crate) fn coordinator(store: Store) -> CoordinatorService {
    let service =
        CoordinatorService::with_runtime_policy_trust(store, NativePolicyTrust::pinned(KEYS));
    install(&service, 1, true);
    service
}

pub(crate) struct ProviderCurrentFixture {
    pub(crate) service: std::sync::Arc<CoordinatorService>,
    pub(crate) session: std::sync::Arc<codeswitch_orchestrator::execution::CoreSession>,
    pub(crate) blobs: std::sync::Arc<codeswitch_storage::BlobStore>,
    pub(crate) workspace_root: std::path::PathBuf,
    pub(crate) _application_lock: crate::application_lock::ApplicationLockLease,
}

/// Real provider metadata initialization on a fresh private application base.
/// Only policy signing is synthetic; no provider/runtime qualification is made.
pub(crate) fn provider_current_backend(
    root: &std::path::Path,
    key: &[u8; 32],
) -> ProviderCurrentFixture {
    use crate::application_lock::ApplicationLockLease;
    use codeswitch_storage::{BlobStore, RetainedApplicationLock};
    use std::{os::unix::fs::PermissionsExt, sync::Arc};
    let root = root.canonicalize().unwrap();
    assert_eq!(
        std::fs::metadata(&root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let owner = RetainedApplicationLock::acquire(&root).unwrap();
    let locks = ApplicationLockLease::Retained {
        selected: None,
        base: owner.lease().unwrap(),
    };
    let store = Store::open(root.join("projects.db"), key).unwrap();
    let blobs = Arc::new(BlobStore::open(root.join("blobs"), key).unwrap());
    let startup = crate::startup::provider_fixture_control();
    let creation = startup
        .retain_release_cohort_and_prepare_provider(&store, &locks, &blobs)
        .unwrap();
    let original = creation.original_request_id();
    // Keep creation/cohort/Core/provider ordering identical to actual startup.
    // Installing the signed fixture policy before this point would consume the
    // fresh creation cut rather than exercise the genuine fixed initializer.
    let service = Arc::new(CoordinatorService::with_runtime_policy_trust(
        store,
        NativePolicyTrust::pinned(KEYS),
    ));
    let session = Arc::new(service.begin_execution_lifecycle().unwrap());
    startup.initialize_provider_connections(&service, &session, &locks, Some(creation));
    let current = service
        .inspect_current_provider_connections(&session)
        .unwrap();
    assert_eq!(current.revision, 1);
    assert!(current.connections.is_empty());
    assert_eq!(
        service
            .read_original_provider_connection_initialization(&session, original)
            .unwrap(),
        Some(current)
    );
    install(&service, 1, true);
    crate::startup::initialize_admission_fixture(&service, &session);
    ProviderCurrentFixture {
        service,
        session,
        blobs,
        workspace_root: root.join("workspaces"),
        _application_lock: locks,
    }
}

/// Setup-only recollection after a second actual Store writes archive fixtures.
/// This performs the real bounded native namespace scans; it creates no grants.
pub(crate) fn warm_provider_current(
    service: &CoordinatorService,
    session: &codeswitch_orchestrator::execution::CoreSession,
    locks: &crate::application_lock::ApplicationLockLease,
) {
    let startup = crate::startup::provider_fixture_control();
    startup.initialize_provider_connections(service, session, locks, None);
    service
        .inspect_current_provider_connections(session)
        .unwrap();
    crate::startup::initialize_admission_fixture(service, session);
}
