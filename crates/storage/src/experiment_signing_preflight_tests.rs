use super::*;
const GROUP: &str = "ABCDE12345.dev.codeswitchos.desktop";
fn metadata(
    app: MetadataValue<String>,
    groups: MetadataValue<Vec<String>>,
) -> Result<SigningMetadata, ()> {
    Ok(SigningMetadata {
        application_identifier: app,
        access_groups: groups,
    })
}
fn valid() -> Result<SigningMetadata, ()> {
    metadata(
        MetadataValue::Value(GROUP.into()),
        MetadataValue::Value(vec![GROUP.into()]),
    )
}
fn denied(result: ExperimentSigningPreflight, reason: ExperimentSigningPreflightReason) {
    assert_eq!(
        result.state,
        ExperimentSigningPreflightState::KnownUnavailable
    );
    assert!(result.reasons.contains(&reason));
    assert!(result.read_only);
    assert!(!result.keychain_acceptance_observed && !result.execution_available);
}
#[test]
fn exact_private_metadata_is_compatible_but_never_accepted_or_authorized() {
    let result = classify(valid());
    assert_eq!(
        result.state,
        ExperimentSigningPreflightState::MetadataCompatibleUnverified
    );
    assert!(result.reasons.is_empty());
    assert!(result.read_only);
    assert!(!result.keychain_acceptance_observed && !result.execution_available);
    let text = serde_json::to_string(&result).unwrap();
    assert!(!text.contains(GROUP));
    assert!(!text.contains("ready"));
}
#[test]
fn absent_application_or_groups_denies_before_any_enrollment() {
    denied(
        classify(metadata(
            MetadataValue::Missing,
            MetadataValue::Value(vec![GROUP.into()]),
        )),
        ExperimentSigningPreflightReason::ApplicationIdentifierMissing,
    );
    denied(
        classify(metadata(
            MetadataValue::Value(GROUP.into()),
            MetadataValue::Missing,
        )),
        ExperimentSigningPreflightReason::AccessGroupsMissing,
    );
}
#[test]
fn malformed_wrong_team_or_bundle_identifiers_fail_closed() {
    for value in [
        "",
        "ABCDE12345.dev.other.app",
        "abcde12345.dev.codeswitchos.desktop",
        "ABCDE1234.dev.codeswitchos.desktop",
        "ABCDE12345.*",
        "ABCDE12345.dev.codeswitchos.desktop\n",
    ] {
        denied(
            classify(metadata(
                MetadataValue::Value(value.into()),
                MetadataValue::Value(vec![value.into()]),
            )),
            ExperimentSigningPreflightReason::ApplicationIdentifierMalformed,
        );
    }
    denied(
        classify(metadata(
            MetadataValue::Malformed,
            MetadataValue::Value(vec![GROUP.into()]),
        )),
        ExperimentSigningPreflightReason::ApplicationIdentifierMalformed,
    );
}
#[test]
fn no_wildcard_default_or_foreign_access_group_substitution() {
    for groups in [
        vec![],
        vec!["ABCDE12345.*".into()],
        vec!["ABCDE12345.dev.other.app".into()],
        vec!["OTHER12345.dev.codeswitchos.desktop".into()],
    ] {
        denied(
            classify(metadata(
                MetadataValue::Value(GROUP.into()),
                MetadataValue::Value(groups),
            )),
            ExperimentSigningPreflightReason::ExactPrivateAccessGroupMissing,
        );
    }
}
#[test]
fn exact_group_need_not_be_first_and_still_proves_no_keychain_result() {
    let result = classify(metadata(
        MetadataValue::Value(GROUP.into()),
        MetadataValue::Value(vec!["ABCDE12345.other".into(), GROUP.into()]),
    ));
    assert_eq!(
        result.state,
        ExperimentSigningPreflightState::MetadataCompatibleUnverified
    );
    assert!(!result.keychain_acceptance_observed);
}
#[test]
fn array_count_string_bytes_types_and_control_values_are_bounded() {
    for groups in [
        vec![GROUP.into(); 33],
        vec!["x".repeat(129)],
        vec!["".into()],
        vec!["bad\nvalue".into()],
        vec!["é".into()],
    ] {
        denied(
            classify(metadata(
                MetadataValue::Value(GROUP.into()),
                MetadataValue::Value(groups),
            )),
            ExperimentSigningPreflightReason::AccessGroupsMalformed,
        );
    }
    denied(
        classify(metadata(
            MetadataValue::Value(GROUP.into()),
            MetadataValue::Malformed,
        )),
        ExperimentSigningPreflightReason::AccessGroupsMalformed,
    );
}
#[test]
fn read_failure_remains_unavailable_without_raw_error_or_partial_success() {
    let result = classify(Err(()));
    denied(
        result,
        ExperimentSigningPreflightReason::MetadataReadUnavailable,
    );
    denied(
        unavailable(ExperimentSigningPreflightReason::UnsupportedPlatform),
        ExperimentSigningPreflightReason::UnsupportedPlatform,
    );
}
