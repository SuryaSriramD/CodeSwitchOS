//! Explicit synthetic publisher fixtures. This key is not compiled into a
//! production/all-features library or accepted by PRODUCTION_TRUST.
use super::*;
use crate::{admission::AdmissionService, service::CoordinatorService};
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
pub(crate) const TRUST: NativePolicyTrust = NativePolicyTrust::pinned(KEYS);
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
pub(crate) fn payload(generation: u64, enabled: bool) -> RuntimePolicyPayload {
    let mut permitted = vec![];
    for provider in [ProviderKind::Claude, ProviderKind::Codex] {
        for version in ["0.153.4", "2.1.283", "fixture-runtime", "test", "fixture"] {
            permitted.push(RuntimePermission {
                provider,
                runtime_version: version.into(),
                authentication: PolicyAuthMode::ProviderSubscription,
            });
        }
    }
    permitted.sort_by_key(|p| serde_json::to_vec(p).unwrap());
    RuntimePolicyPayload {
        schema: 1,
        generation,
        issued_at_ms: now() - 1000,
        expires_at_ms: now() + 3_600_000,
        reviewer: "Synthetic native test fixture".into(),
        reviewed_on: "2026-10-07".into(),
        source_references: vec!["https://example.invalid/synthetic-policy".into()],
        inference_enabled: enabled,
        permitted,
    }
}
pub(crate) fn sign(payload: RuntimePolicyPayload) -> Vec<u8> {
    let key = SigningKey::from_bytes(&SEED);
    let bytes = signature::signing_bytes(&payload).unwrap();
    let signature = key.sign(&bytes);
    let signature_hex = signature
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    serde_json::to_vec(&SignedRuntimePolicy {
        key_id: KEYS[0].id.into(),
        payload,
        signature_hex,
    })
    .unwrap()
}
pub(crate) fn fixture_service(store: Store) -> CoordinatorService {
    let service = CoordinatorService::with_runtime_policy_trust(store, TRUST);
    service
        .install_runtime_policy(Uuid::new_v4(), &sign(payload(1, true)))
        .unwrap();
    service
}
pub(crate) fn fixture_admission(store: &Store) -> AdmissionService<'_> {
    if store
        .authenticated_latest_projection("application.signed-runtime-policy.v1")
        .unwrap()
        .is_none()
    {
        storage::install(store, TRUST, Uuid::new_v4(), &sign(payload(1, true))).unwrap();
    }
    AdmissionService::with_runtime_policy_trust(store, TRUST)
}
fn store(directory: &tempfile::TempDir) -> Store {
    Store::open(directory.path().join("policy.db"), &[71; 32]).unwrap()
}

#[test]
fn strict_signature_and_domain_are_required_and_production_rejects_fixture_keys() {
    let original = sign(payload(1, true));
    assert!(signature::verify(&original, TRUST).is_ok());
    assert!(signature::verify(&original, PRODUCTION_TRUST).is_err());
    let mut envelope: SignedRuntimePolicy = serde_json::from_slice(&original).unwrap();
    envelope.payload.inference_enabled = false;
    assert!(signature::verify(&serde_json::to_vec(&envelope).unwrap(), TRUST).is_err());
    envelope.signature_hex = SigningKey::from_bytes(&SEED)
        .sign(&serde_json::to_vec(&envelope.payload).unwrap())
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert!(signature::verify(&serde_json::to_vec(&envelope).unwrap(), TRUST).is_err());
    envelope.signature_hex = "00".repeat(64);
    assert!(signature::verify(&serde_json::to_vec(&envelope).unwrap(), TRUST).is_err());
}
#[test]
fn rejects_weak_keys_unknown_fields_duplicates_bounds_and_noncanonical_lists() {
    static WEAK: &[NativePolicyKey] = &[NativePolicyKey {
        id: "synthetic-rfc8032-test-only",
        ed25519: [0; 32],
    }];
    let bytes = sign(payload(1, true));
    assert!(signature::verify(&bytes, NativePolicyTrust::pinned(WEAK)).is_err());
    let text = String::from_utf8(bytes.clone()).unwrap();
    let extra = text.replacen('{', "{\"publicKey\":\"attacker\",", 1);
    assert!(signature::verify(extra.as_bytes(), TRUST).is_err());
    let duplicate = text.replacen("\"schema\":1", "\"schema\":1,\"schema\":1", 1);
    assert!(signature::verify(duplicate.as_bytes(), TRUST).is_err());
    assert!(signature::verify(&vec![b' '; 65 * 1024], TRUST).is_err());
    let mut p = payload(1, true);
    p.permitted.reverse();
    assert!(signature::signing_bytes(&p).is_err());
    p = payload(1, true);
    p.permitted.push(p.permitted[0].clone());
    assert!(signature::signing_bytes(&p).is_err());
}
#[test]
fn expiry_future_disable_and_exact_matrix_narrow_without_granting_profile_authority() {
    let mut p = payload(1, true);
    p.expires_at_ms = now() - 1;
    p.issued_at_ms = p.expires_at_ms - 1000;
    assert!(signature::verify(&sign(p), TRUST)
        .unwrap()
        .current(now())
        .is_err());
    let mut p = payload(1, true);
    p.issued_at_ms = now() + 1000;
    assert!(signature::verify(&sign(p), TRUST)
        .unwrap()
        .current(now())
        .is_err());
    for enabled in [true, false] {
        let v = signature::verify(&sign(payload(1, enabled)), TRUST).unwrap();
        assert_eq!(
            v.permits(
                ProviderKind::Codex,
                "0.153.4",
                PolicyAuthMode::ProviderSubscription,
                now()
            )
            .is_ok(),
            enabled
        );
        assert!(v
            .permits(
                ProviderKind::Codex,
                "0.153.5",
                PolicyAuthMode::ProviderSubscription,
                now()
            )
            .is_err());
        assert!(v
            .permits(
                ProviderKind::Codex,
                "0.153.4",
                PolicyAuthMode::ApiOrCloud,
                now()
            )
            .is_err());
    }
}
#[test]
fn absent_policy_fails_closed_and_install_has_exact_original_receipt_and_monotonic_generation() {
    let d = tempfile::tempdir().unwrap();
    let service = CoordinatorService::with_runtime_policy_trust(store(&d), TRUST);
    assert!(!service.runtime_policy_readiness().inference_enabled);
    assert!(storage::bind(
        &service.store,
        &service.store.dispatch_guard().unwrap(),
        TRUST,
        ProviderKind::Codex,
        "0.153.4",
        PolicyAuthMode::ProviderSubscription
    )
    .is_err());
    let id = Uuid::new_v4();
    let original = sign(payload(1, true));
    let first = service.install_runtime_policy(id, &original).unwrap();
    assert_eq!(
        first,
        service.install_runtime_policy(id, &original).unwrap()
    );
    assert!(service
        .install_runtime_policy(id, &sign(payload(2, false)))
        .is_err());
    assert!(service
        .install_runtime_policy(Uuid::new_v4(), &original)
        .is_err());
    let binding = storage::bind(
        &service.store,
        &service.store.dispatch_guard().unwrap(),
        TRUST,
        ProviderKind::Codex,
        "0.153.4",
        PolicyAuthMode::ProviderSubscription,
    )
    .unwrap();
    service
        .install_runtime_policy(Uuid::new_v4(), &sign(payload(2, false)))
        .unwrap();
    assert!(!service.runtime_policy_readiness().inference_enabled);
    assert!(storage::recheck(
        &service.store,
        &service.store.dispatch_guard().unwrap(),
        TRUST,
        Some(&binding),
        ProviderKind::Codex,
        "0.153.4",
        PolicyAuthMode::ProviderSubscription
    )
    .is_err());
    assert_eq!(
        first,
        service.install_runtime_policy(id, &original).unwrap()
    );
    service
        .install_runtime_policy(Uuid::new_v4(), &sign(payload(3, true)))
        .unwrap();
    assert!(storage::recheck(
        &service.store,
        &service.store.dispatch_guard().unwrap(),
        TRUST,
        Some(&binding),
        ProviderKind::Codex,
        "0.153.4",
        PolicyAuthMode::ProviderSubscription
    )
    .is_err());
}
#[test]
fn production_constructor_cannot_accept_a_copied_synthetic_policy() {
    let d = tempfile::tempdir().unwrap();
    let service = fixture_service(store(&d));
    assert!(service.runtime_policy_readiness().inference_enabled);
    drop(service);
    let production = CoordinatorService::new(store(&d));
    assert!(
        !production
            .runtime_policy_readiness()
            .publisher_keys_provisioned
    );
    assert!(storage::bind(
        &production.store,
        &production.store.dispatch_guard().unwrap(),
        PRODUCTION_TRUST,
        ProviderKind::Codex,
        "0.153.4",
        PolicyAuthMode::ProviderSubscription
    )
    .is_err());
}

#[test]
fn missing_rolled_back_or_uninventoried_policy_heads_never_restore_inference() {
    for corruption in ["missing", "rollback", "both-absent", "foreign-owner"] {
        let directory = tempfile::tempdir().unwrap();
        let service = fixture_service(store(&directory));
        let old = service
            .store
            .load_projection("application.signed-runtime-policy.v1")
            .unwrap()
            .unwrap();
        service
            .install_runtime_policy(Uuid::new_v4(), &sign(payload(2, false)))
            .unwrap();
        let sql = rusqlite::Connection::open(directory.path().join("policy.db")).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        // This separate adversarial fixture deliberately damages retained
        // rows; production Store connections keep foreign keys enabled.
        sql.pragma_update(None, "foreign_keys", "OFF").unwrap();
        match corruption {
            "missing" => {
                sql.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    ["application.signed-runtime-policy.v1"],
                )
                .unwrap();
            }
            "rollback" => {
                sql.execute(
                    "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
                    rusqlite::params![
                        old.revision,
                        serde_json::to_string(&old.value).unwrap(),
                        "application.signed-runtime-policy.v1"
                    ],
                )
                .unwrap();
            }
            "both-absent" => {
                sql.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    ["application.signed-runtime-policy.v1"],
                )
                .unwrap();
                sql.execute(
                    "DELETE FROM commands WHERE projection_key=?1",
                    ["application.signed-runtime-policy.v1"],
                )
                .unwrap();
            }
            "foreign-owner" => {
                sql.execute("UPDATE data_inventory_records SET ownership_json=?1 WHERE record_kind='projection' AND record_id=?2",rusqlite::params!["{\"application\":false,\"projects\":[]}","application.signed-runtime-policy.v1"]).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            storage::bind(
                &service.store,
                &service.store.dispatch_guard().unwrap(),
                TRUST,
                ProviderKind::Codex,
                "0.153.4",
                PolicyAuthMode::ProviderSubscription
            )
            .is_err(),
            "{corruption}"
        );
        assert!(
            service
                .install_runtime_policy(Uuid::new_v4(), &sign(payload(3, true)))
                .is_err(),
            "{corruption}"
        );
    }
}

struct OriginalFixture {
    directory: tempfile::TempDir,
    service: CoordinatorService,
    original: Uuid,
    document: Vec<u8>,
    receipt: storage::PolicyReceipt,
}
impl OriginalFixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let service = CoordinatorService::with_runtime_policy_trust(store(&directory), TRUST);
        let original = Uuid::new_v4();
        let document = sign(payload(1, true));
        let receipt = service.install_runtime_policy(original, &document).unwrap();
        Self {
            directory,
            service,
            original,
            document,
            receipt,
        }
    }
    fn sql(&self) -> rusqlite::Connection {
        let sql = rusqlite::Connection::open(self.directory.path().join("policy.db")).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        sql
    }
    fn counts(&self) -> (u64, u64, u64, u64) {
        self.sql().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM projections),(SELECT count(*) FROM outbox)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap()
    }
    fn delete_original_proof(&self, private: bool) {
        let sql = self.sql();
        sql.pragma_update(None, "foreign_keys", false).unwrap();
        let (protected,value):(String,String)=sql.query_row("SELECT command_id,projection_json FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1",[format!("runtime-policy:{}",self.original)],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        let value: serde_json::Value = serde_json::from_str(&value).unwrap();
        let remove = if private {
            value["footprint"]["command"].as_str().unwrap()
        } else {
            &protected
        };
        assert_eq!(
            sql.execute("DELETE FROM commands WHERE command_id=?1", [remove])
                .unwrap(),
            1
        );
    }
    fn assert_all_uses_refuse_without_writes(&self) {
        let before = self.counts();
        assert!(!self.service.runtime_policy_readiness().inference_enabled);
        let gate = self.service.store.dispatch_guard().unwrap();
        assert!(storage::bind(
            &self.service.store,
            &gate,
            TRUST,
            ProviderKind::Codex,
            "0.153.4",
            PolicyAuthMode::ProviderSubscription
        )
        .is_err());
        assert!(storage::recheck(
            &self.service.store,
            &gate,
            TRUST,
            Some(&self.receipt.binding),
            ProviderKind::Codex,
            "0.153.4",
            PolicyAuthMode::ProviderSubscription
        )
        .is_err());
        drop(gate);
        assert!(self
            .service
            .install_runtime_policy(self.original, &self.document)
            .is_err());
        assert!(self
            .service
            .install_runtime_policy(Uuid::new_v4(), &sign(payload(2, true)))
            .is_err());
        assert_eq!(
            self.counts(),
            before,
            "refusal cannot repair evidence or install a replacement"
        );
    }
}
#[test]
fn missing_protected_original_and_private_footprint_deny_current_use_and_original_retry() {
    for private in [false, true] {
        let f = OriginalFixture::new();
        f.delete_original_proof(private);
        f.assert_all_uses_refuse_without_writes();
    }
}
#[test]
fn original_event_schema_payload_and_kind_are_authenticated_before_policy_use() {
    for corruption in ["schema", "payload", "kind"] {
        let f = OriginalFixture::new();
        let sql = f.sql();
        // Deliberately damage a real original event through a separate fixture connection.
        sql.pragma_update(None, "ignore_check_constraints", true)
            .unwrap();
        let update=match corruption {
            "schema"=>"UPDATE events SET schema_version=2 WHERE kind='signedRuntimePolicyInstalled'",
            "payload"=>"UPDATE events SET payload_json='{}' WHERE kind='signedRuntimePolicyInstalled'",
            "kind"=>"UPDATE events SET kind='differentPolicyEvent' WHERE kind='signedRuntimePolicyInstalled'",
            _=>unreachable!(),
        };
        assert_eq!(sql.execute(update, []).unwrap(), 1);
        drop(sql);
        f.assert_all_uses_refuse_without_writes();
    }
}
#[test]
fn policy_reads_refuse_a_dispatch_guard_from_another_store() {
    let f = OriginalFixture::new();
    let other_directory = tempfile::tempdir().unwrap();
    let other = store(&other_directory);
    let before = f.counts();
    let wrong = other.dispatch_guard().unwrap();
    assert!(storage::bind(
        &f.service.store,
        &wrong,
        TRUST,
        ProviderKind::Codex,
        "0.153.4",
        PolicyAuthMode::ProviderSubscription
    )
    .is_err());
    assert!(storage::recheck(
        &f.service.store,
        &wrong,
        TRUST,
        Some(&f.receipt.binding),
        ProviderKind::Codex,
        "0.153.4",
        PolicyAuthMode::ProviderSubscription
    )
    .is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn historical_policy_retry_authenticates_its_own_original_after_a_newer_install() {
    let f = OriginalFixture::new();
    f.service
        .install_runtime_policy(Uuid::new_v4(), &sign(payload(2, true)))
        .unwrap();
    assert_eq!(
        f.service
            .install_runtime_policy(f.original, &f.document)
            .unwrap(),
        f.receipt
    );
    f.delete_original_proof(true);
    let before = f.counts();
    // A valid newer policy must not be substituted for the damaged original receipt.
    assert!(f
        .service
        .install_runtime_policy(f.original, &f.document)
        .is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn genuinely_inventoried_policy_with_a_different_event_recipe_cannot_be_adopted() {
    use codeswitch_storage::{CommitInventory, InventoryAttribution, InventoryOwnership, NewEvent};
    let f = OriginalFixture::new();
    let original = Uuid::new_v4();
    let document = sign(payload(2, true));
    let verified = signature::verify(&document, TRUST).unwrap();
    let receipt = storage::PolicyReceipt {
        request_id: original,
        revision: 2,
        binding: storage::PolicyBinding {
            generation: 2,
            digest: verified.digest,
        },
        installed_at_ms: now(),
    };
    let attribution = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    let inventory = CommitInventory {
        primary: attribution.clone(),
        companions: Default::default(),
        command: attribution.clone(),
        events: vec![attribution],
    };
    let projection = serde_json::json!({"receipt":receipt,"envelope":serde_json::from_slice::<SignedRuntimePolicy>(&document).unwrap()});
    let gate = f.service.store.dispatch_guard().unwrap();
    f.service
        .store
        .commit_with_inventory_with_dispatch(
            &gate,
            "application.signed-runtime-policy.v1",
            1,
            &format!("runtime-policy:{original}"),
            &projection,
            &[NewEvent::new(
                "application",
                "differentPolicyEvent",
                serde_json::to_value(&receipt).unwrap(),
            )],
            &[],
            &[],
            &inventory,
        )
        .unwrap();
    drop(gate);
    let before = f.counts();
    assert!(!f.service.runtime_policy_readiness().inference_enabled);
    assert!(f
        .service
        .install_runtime_policy(original, &document)
        .is_err());
    assert!(f
        .service
        .install_runtime_policy(Uuid::new_v4(), &sign(payload(3, true)))
        .is_err());
    assert_eq!(f.counts(), before);
}
