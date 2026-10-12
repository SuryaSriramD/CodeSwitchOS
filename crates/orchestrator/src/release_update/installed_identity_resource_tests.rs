use super::*;
use crate::release_update::BinaryCompatibilityObservation;
use serde_json::json;
fn actual() -> BundleCompatibilityObservation {
    let binary = |uuid: &str| BinaryCompatibilityObservation {
        build_uuid: uuid.repeat(16),
        version: ReleaseVersion {
            major: 0,
            minor: 1,
            patch: 0,
        },
        schema_min: 1,
        schema_max: 9,
        indexed_record_format: 2,
        default_journal_format: 2,
        activated_journal_format: 3,
        recognized_journal_formats: vec![2, 3],
        recognized_request_claim_archive_formats: None,
        recognized_canonical_chat_evidence_formats: None,
        recognized_conversation_admission_formats: None,
        ordinary_activation_supported: false,
        runner_protocols: vec![3, 4, 5, 6, 7, 8, 9],
    };
    BundleCompatibilityObservation {
        format: 1,
        platform: "macos_aarch64".into(),
        application: binary("01"),
        helper: binary("02"),
    }
}
fn bytes() -> Vec<u8> {
    include_bytes!("../../../../docs/fixtures/release-identity-v1.json").to_vec()
}
#[test]
fn packaging_fixture_matches_exact_separate_passive_binary_identities() {
    let value = ReleaseIdentityResource::parse(&bytes(), &actual()).unwrap();
    assert_eq!(value.release_sequence, 12);
    assert_eq!(value.channel, ReleaseChannel::LocalBeta);
    assert_eq!(
        RESOURCE,
        "CodeSwitchOS.app/Contents/Resources/resources/release-identity.json"
    );
    assert_eq!(
        serde_json::to_value(value).unwrap(),
        serde_json::from_slice::<serde_json::Value>(&bytes()).unwrap()
    );
}
#[test]
fn identity_matches_new_passive_format_without_changing_release_identity_bytes() {
    let mut actual = actual();
    actual.format = 2;
    actual.application.recognized_request_claim_archive_formats = Some(vec![1]);
    actual.helper.recognized_request_claim_archive_formats = Some(vec![]);
    assert!(ReleaseIdentityResource::parse(&bytes(), &actual).is_ok());
    actual.format = 3;
    actual
        .application
        .recognized_canonical_chat_evidence_formats = Some(vec![1, 2]);
    actual.helper.recognized_canonical_chat_evidence_formats = Some(vec![]);
    assert!(ReleaseIdentityResource::parse(&bytes(), &actual).is_ok());
    actual.format = 4;
    actual.application.recognized_conversation_admission_formats = Some(vec![1, 2]);
    actual.helper.recognized_conversation_admission_formats = Some(vec![]);
    assert!(ReleaseIdentityResource::parse(&bytes(), &actual).is_ok());
    actual.format = 5;
    assert!(ReleaseIdentityResource::parse(&bytes(), &actual).is_err());
}
#[test]
fn missing_development_unknown_duplicate_and_oversized_metadata_refuse() {
    for bytes in [
        vec![],
        b"{\"format\":0,\"status\":\"development-unprovisioned\"}".to_vec(),
        vec![b' '; MAX_BYTES + 1],
        b"null".to_vec(),
    ] {
        assert!(ReleaseIdentityResource::parse(&bytes, &actual()).is_err());
    }
    let original = String::from_utf8(bytes()).unwrap();
    let duplicate = original.replacen("\"format\": 1", "\"format\": 1, \"format\": 1", 1);
    assert!(ReleaseIdentityResource::parse(duplicate.as_bytes(), &actual()).is_err());
    let mut unknown: serde_json::Value = serde_json::from_slice(&bytes()).unwrap();
    unknown["rolloutId"] = json!("renderer-value");
    assert!(
        ReleaseIdentityResource::parse(&serde_json::to_vec(&unknown).unwrap(), &actual()).is_err()
    );
}
#[test]
fn changed_version_uuid_platform_channel_and_sequence_refuse() {
    for (key, bad) in [
        ("format", json!(2)),
        ("releaseSequence", json!(0)),
        ("releaseSequence", json!(MAX_SEQUENCE + 1)),
        ("channel", json!("development")),
        ("platform", json!("macos_x86_64")),
        ("applicationBuildUuid", json!("03".repeat(16))),
        ("helperBuildUuid", json!("00".repeat(16))),
        ("version", json!({"major":0,"minor":1,"patch":1})),
    ] {
        let mut value: serde_json::Value = serde_json::from_slice(&bytes()).unwrap();
        value[key] = bad;
        assert!(
            ReleaseIdentityResource::parse(&serde_json::to_vec(&value).unwrap(), &actual())
                .is_err(),
            "{key}"
        );
    }
    let mut foreign = actual();
    foreign.helper.runner_protocols.push(9);
    assert!(ReleaseIdentityResource::parse(&bytes(), &foreign).is_err());
    foreign = actual();
    foreign.helper.version.patch += 1;
    assert!(ReleaseIdentityResource::parse(&bytes(), &foreign).is_err());
}
