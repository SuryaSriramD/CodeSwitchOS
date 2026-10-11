//! Public synthetic Ed25519 fixture; never part of production trust.
use super::*;
use ed25519_dalek::{Signer, SigningKey};
const SEED: [u8; 32] = [
    0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60, 0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec, 0x2c, 0xc4,
    0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19, 0x70, 0x3b, 0xac, 0x03, 0x1c, 0xae, 0x7f, 0x60,
];
use crate::runtime_policy::tests::TRUST;
const ADAPTER: &str = "github.read.v1";
const ENDPOINT: &str = "https://api.githubcopilot.com/mcp/readonly";
fn payload(generation: u64, enabled: bool) -> ConnectorPolicyPayload {
    ConnectorPolicyPayload {
        schema: 1,
        generation,
        issued_at_ms: now() - 1_000,
        expires_at_ms: now() + 3_600_000,
        reviewer: "Synthetic policy fixture".into(),
        reviewed_on: "2026-10-10".into(),
        source_references: vec!["https://example.invalid/connector-policy-fixture".into()],
        connections_enabled: enabled,
        permitted: vec![ConnectorPermission {
            adapter: ADAPTER.into(),
            adapter_digest: "a".repeat(64),
            endpoint: ENDPOINT.into(),
        }],
    }
}
fn sign(p: ConnectorPolicyPayload) -> Vec<u8> {
    let signature = SigningKey::from_bytes(&SEED).sign(&signing_bytes(&p).unwrap());
    serde_json::to_vec(&SignedConnectorPolicy {
        key_id: "synthetic-rfc8032-test-only".into(),
        payload: p,
        signature_hex: signature
            .to_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    })
    .unwrap()
}
struct Fixture {
    directory: tempfile::TempDir,
    service: CoordinatorService,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let service = CoordinatorService::with_runtime_policy_trust(
            Store::open(directory.path().join("policy.db"), &[71; 32]).unwrap(),
            TRUST,
        );
        Self { directory, service }
    }
    fn sql(&self) -> rusqlite::Connection {
        let c = rusqlite::Connection::open(self.directory.path().join("policy.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        c
    }
    fn counts(&self) -> (u64, u64, u64) {
        self.sql().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM projections WHERE projection_key LIKE 'project.external.grant.v1.%')",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
}

#[test]
fn domain_signature_and_compiled_trust_are_mandatory_without_key_nomination() {
    let original = sign(payload(1, true));
    assert!(verify(&original, TRUST).is_ok());
    assert!(verify(&original, crate::runtime_policy::PRODUCTION_TRUST).is_err());
    let mut envelope: SignedConnectorPolicy = serde_json::from_slice(&original).unwrap();
    envelope.payload.connections_enabled = false;
    assert!(verify(&serde_json::to_vec(&envelope).unwrap(), TRUST).is_err());
    let p = payload(1, true);
    envelope.payload = p.clone();
    let mut wrong_domain = b"CodeSwitchOS\0publisher-runtime-policy\0v1\0".to_vec();
    wrong_domain.extend(serde_json::to_vec(&p).unwrap());
    envelope.signature_hex = SigningKey::from_bytes(&SEED)
        .sign(&wrong_domain)
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert!(verify(&serde_json::to_vec(&envelope).unwrap(), TRUST).is_err());
    let extra =
        String::from_utf8(original)
            .unwrap()
            .replacen('{', "{\"publicKey\":\"nominated\",", 1);
    assert!(verify(extra.as_bytes(), TRUST).is_err());
}

#[test]
fn exact_adapter_digest_endpoint_time_and_disabled_policy_are_independent_refusals() {
    let p = payload(1, true);
    let start = p.issued_at_ms;
    let end = p.expires_at_ms;
    let verified = verify(&sign(p), TRUST).unwrap();
    let hash = "a".repeat(64);
    assert!(verified.permits(ADAPTER, &hash, ENDPOINT, start).is_ok());
    for (adapter, digest, endpoint, instant) in [
        ("github.write.v1", hash.as_str(), ENDPOINT, start),
        (ADAPTER, "b", ENDPOINT, start),
        (
            ADAPTER,
            hash.as_str(),
            "https://api.githubcopilot.com/mcp",
            start,
        ),
        (ADAPTER, hash.as_str(), ENDPOINT, start - 1),
        (ADAPTER, hash.as_str(), ENDPOINT, end),
    ] {
        assert!(verified
            .permits(adapter, digest, endpoint, instant)
            .is_err());
    }
    assert!(verify(&sign(payload(2, false)), TRUST)
        .unwrap()
        .permits(ADAPTER, &hash, ENDPOINT, now())
        .is_err());
}

#[test]
fn unknown_fields_noncanonical_duplicates_and_input_bounds_refuse_before_install() {
    for mode in 0..6 {
        let mut p = payload(1, true);
        match mode {
            0 => p.generation = 0,
            1 => p.source_references.push(p.source_references[0].clone()),
            2 => p.permitted.push(p.permitted[0].clone()),
            3 => p.permitted[0].adapter_digest = "A".repeat(64),
            4 => p.expires_at_ms = p.issued_at_ms + MAX_VALIDITY_MS + 1,
            _ => p.reviewer = "x".repeat(257),
        }
        assert!(signing_bytes(&p).is_err());
    }
    let f = Fixture::new();
    let before = f.counts();
    assert!(f
        .service
        .install_connector_policy(Uuid::new_v4(), &vec![b' '; MAX_BYTES + 1])
        .is_err());
    let text = String::from_utf8(sign(payload(1, true))).unwrap();
    let extra = text.replacen(
        "\"payload\":{",
        "\"payload\":{\"credential\":\"not-accepted\",",
        1,
    );
    assert!(f
        .service
        .install_connector_policy(Uuid::new_v4(), extra.as_bytes())
        .is_err());
    assert_eq!(f.counts(), before);
}

#[test]
fn lost_commit_reply_recovers_original_exact_document_without_any_new_write_or_project_grant() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let document = sign(payload(1, true));
    let before = f.counts();
    assert!(f
        .service
        .install_connector_policy_observed(id, &document, || Err(refusal()))
        .is_err());
    let committed = f.counts();
    assert!(committed.0 > before.0);
    assert_eq!((committed.1, committed.2), (before.1, 0));
    let receipt = f.service.install_connector_policy(id, &document).unwrap();
    assert_eq!(receipt.request_id, id);
    assert_eq!(receipt.binding.revision, 1);
    assert_eq!(f.counts(), committed);
    assert!(f
        .service
        .install_connector_policy(id, &sign(payload(2, false)))
        .is_err());
    assert_eq!(f.counts(), committed);
    let cold = CoordinatorService::with_runtime_policy_trust(
        Store::open(f.directory.path().join("policy.db"), &[71; 32]).unwrap(),
        TRUST,
    );
    assert_eq!(
        cold.install_connector_policy(id, &document).unwrap(),
        receipt
    );
    assert_eq!(f.counts(), committed);
}

#[test]
fn policy_disable_invalidates_queued_binding_but_keeps_exact_old_receipt_inspectable() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let first = sign(payload(1, true));
    let receipt = f.service.install_connector_policy(id, &first).unwrap();
    let gate = f.service.store.dispatch_guard().unwrap();
    let (bound, guard) = f
        .service
        .bind_connector_policy(&gate, ADAPTER, &"a".repeat(64), ENDPOINT)
        .unwrap();
    assert_eq!(bound, receipt.binding);
    assert_eq!(guard.key, KEY);
    assert_eq!(guard.expected_revision, 1);
    drop(gate);
    f.service
        .install_connector_policy(Uuid::new_v4(), &sign(payload(2, false)))
        .unwrap();
    let gate = f.service.store.dispatch_guard().unwrap();
    assert!(f
        .service
        .recheck_connector_policy(&gate, &bound, ADAPTER, &"a".repeat(64), ENDPOINT)
        .is_err());
    drop(gate);
    assert_eq!(
        f.service.install_connector_policy(id, &first).unwrap(),
        receipt
    );
    assert!(!f.service.connector_policy_readiness().connections_enabled);
    let before = f.counts();
    for generation in [1, 2] {
        assert!(f
            .service
            .install_connector_policy(Uuid::new_v4(), &sign(payload(generation, true)))
            .is_err());
    }
    assert_eq!(f.counts(), before);
}

#[test]
fn foreign_store_guard_and_replaced_signed_policy_identity_never_satisfy_original_binding() {
    let f = Fixture::new();
    let other = Fixture::new();
    let first = f
        .service
        .install_connector_policy(Uuid::new_v4(), &sign(payload(1, true)))
        .unwrap();
    let wrong = other.service.store.dispatch_guard().unwrap();
    assert!(f
        .service
        .bind_connector_policy(&wrong, ADAPTER, &"a".repeat(64), ENDPOINT)
        .is_err());
    drop(wrong);
    f.service
        .install_connector_policy(Uuid::new_v4(), &sign(payload(2, true)))
        .unwrap();
    let gate = f.service.store.dispatch_guard().unwrap();
    assert!(f
        .service
        .recheck_connector_policy(&gate, &first.binding, ADAPTER, &"a".repeat(64), ENDPOINT)
        .is_err());
    assert_eq!(
        f.service
            .bind_connector_policy(&gate, ADAPTER, &"a".repeat(64), ENDPOINT)
            .unwrap()
            .0
            .generation,
        2
    );
}

#[test]
fn missing_original_or_tampered_current_projection_never_means_an_unrestricted_policy() {
    for original in [false, true] {
        let f = Fixture::new();
        let id = Uuid::new_v4();
        f.service
            .install_connector_policy(id, &sign(payload(1, true)))
            .unwrap();
        if original {
            let corruption = f.sql();
            corruption
                .pragma_update(None, "foreign_keys", false)
                .unwrap();
            assert_eq!(
                corruption
                    .execute("DELETE FROM commands WHERE command_id=?1", [command(id)])
                    .unwrap(),
                1
            );
        } else {
            f.sql()
                .execute(
                    "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
                    [KEY],
                )
                .unwrap();
        }
        let before = f.counts();
        assert!(!f.service.connector_policy_readiness().connections_enabled);
        let gate = f.service.store.dispatch_guard().unwrap();
        assert!(f
            .service
            .bind_connector_policy(&gate, ADAPTER, &"a".repeat(64), ENDPOINT)
            .is_err());
        drop(gate);
        assert!(f
            .service
            .install_connector_policy(Uuid::new_v4(), &sign(payload(2, true)))
            .is_err());
        assert_eq!(f.counts(), before);
    }
}

#[test]
fn missing_protected_original_or_private_footprint_refuses_every_policy_use_and_retry() {
    for private in [false, true] {
        let f = Fixture::new();
        let original = Uuid::new_v4();
        let document = sign(payload(1, true));
        let receipt = f
            .service
            .install_connector_policy(original, &document)
            .unwrap();
        let corruption = f.sql();
        corruption
            .pragma_update(None, "foreign_keys", false)
            .unwrap();
        let (protected, value): (String, String) = corruption.query_row(
            "SELECT command_id,projection_json FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1",
            [command(original)], |row| Ok((row.get(0)?, row.get(1)?))
        ).unwrap();
        let q: serde_json::Value = serde_json::from_str(&value).unwrap();
        let remove = if private {
            q["footprint"]["command"].as_str().unwrap()
        } else {
            &protected
        };
        assert_eq!(
            corruption
                .execute("DELETE FROM commands WHERE command_id=?1", [remove])
                .unwrap(),
            1
        );
        drop(corruption);
        let before = f.counts();
        assert!(!f.service.connector_policy_readiness().connections_enabled);
        let gate = f.service.store.dispatch_guard().unwrap();
        assert!(f
            .service
            .bind_connector_policy(&gate, ADAPTER, &"a".repeat(64), ENDPOINT)
            .is_err());
        assert!(f
            .service
            .recheck_connector_policy(&gate, &receipt.binding, ADAPTER, &"a".repeat(64), ENDPOINT)
            .is_err());
        drop(gate);
        assert!(f
            .service
            .install_connector_policy(original, &document)
            .is_err());
        assert!(f
            .service
            .install_connector_policy(Uuid::new_v4(), &sign(payload(2, true)))
            .is_err());
        assert_eq!(
            f.counts(),
            before,
            "refusal neither repairs an original nor installs another policy"
        );
    }
}
