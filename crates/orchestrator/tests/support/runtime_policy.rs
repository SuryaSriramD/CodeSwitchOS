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
pub fn install(service: &CoordinatorService, generation: u64, enabled: bool) {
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
pub fn uninstalled_coordinator(store: Store) -> CoordinatorService {
    CoordinatorService::with_runtime_policy_trust(store, NativePolicyTrust::pinned(KEYS))
}
pub fn coordinator(store: Store) -> CoordinatorService {
    let service = uninstalled_coordinator(store);
    install(&service, 1, true);
    service
}

pub fn admission(store: &Store) -> codeswitch_orchestrator::admission::AdmissionService<'_> {
    codeswitch_orchestrator::admission::AdmissionService::with_runtime_policy_trust(
        store,
        NativePolicyTrust::pinned(KEYS),
    )
}
