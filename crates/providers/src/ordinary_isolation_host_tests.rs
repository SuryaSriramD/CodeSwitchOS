use super::*;
use serde_json::json;

#[test]
fn sdk_absence_is_distinct_from_error_wrong_type_and_disabled() {
    for (query, value, expected) in [
        (1, 0, Entitlement::Absent),
        (2, 0, Entitlement::Unknown),
        (0, 0, Entitlement::Unknown),
        (1, 3, Entitlement::InvalidType),
        (1, 2, Entitlement::Disabled),
        (1, 1, Entitlement::Present),
        (2, 1, Entitlement::Unknown),
        (1, 99, Entitlement::Unknown),
    ] {
        let observation = from_sdk(HostFacts {
            support: 1,
            entitlement_query: query,
            entitlement_value: value,
        });
        assert_eq!(observation.entitlement, expected);
        assert_eq!(observation.execution, Execution::Unavailable);
        assert!(observation
            .refusal_message()
            .contains("No message was prepared or submitted"));
    }
}
#[test]
fn unsupported_unavailable_and_unknown_support_never_become_success() {
    for (raw, expected) in [
        (0, Support::Unknown),
        (1, Support::Supported),
        (2, Support::Unsupported),
        (3, Support::ApiUnavailable),
        (99, Support::Unknown),
    ] {
        let observation = from_sdk(HostFacts {
            support: raw,
            entitlement_query: 1,
            entitlement_value: 1,
        });
        assert_eq!(observation.virtualization, expected);
        assert_eq!(
            observation.provisioning,
            Provisioning::NativeGuestOwnerUnavailable
        );
        assert_eq!(observation.execution, Execution::Unavailable);
        assert!(observation
            .refusal_message()
            .starts_with("Continuity sending is unavailable"));
    }
}
#[test]
fn affirmative_sdk_facts_remain_negative_only_even_after_historical_roundtrip() {
    let observation = from_sdk(HostFacts {
        support: 1,
        entitlement_query: 1,
        entitlement_value: 1,
    });
    let expected = json!({"scope":"currentProcess","platform":"macos","virtualization":"supported",
        "entitlement":"present","provisioning":"nativeGuestOwnerUnavailable","execution":"unavailable"});
    assert_eq!(serde_json::to_value(&observation).unwrap(), expected);
    let historical: ContinuityIsolationObservation = serde_json::from_value(expected).unwrap();
    assert!(historical.is_consistent());
    assert_eq!(historical, observation);
    assert!(historical
        .refusal_message()
        .contains("Host support and app permissions alone cannot enable sending"));
}
#[test]
fn historical_types_have_no_accepting_or_provisioned_variant() {
    let original = serde_json::to_value(from_sdk(HostFacts::default())).unwrap();
    for (key, value) in [
        ("execution", json!("eligible")),
        ("execution", json!(true)),
        ("provisioning", json!("provisioned")),
        ("scope", json!("provider")),
        ("entitlement", json!(true)),
        ("virtualization", json!("qualified")),
        ("unexpected", json!("capability")),
    ] {
        let mut changed = original.clone();
        changed[key] = value;
        assert!(serde_json::from_value::<ContinuityIsolationObservation>(changed).is_err());
    }
    let mut contradiction = original;
    contradiction["platform"] = json!("unsupported");
    contradiction["virtualization"] = json!("supported");
    assert!(
        !serde_json::from_value::<ContinuityIsolationObservation>(contradiction)
            .unwrap()
            .is_consistent()
    );
}
#[test]
fn actual_readonly_host_observation_never_creates_a_guest_or_execution_state() {
    // Runs only when the parent invokes this test. No provider command, VM,
    // configuration, guest disk, network attachment or enrollment is requested.
    let observation = observe_continuity_isolation_host();
    assert!(observation.is_consistent());
    assert_eq!(
        observation.provisioning,
        Provisioning::NativeGuestOwnerUnavailable
    );
    assert_eq!(observation.execution, Execution::Unavailable);
    assert!(observation
        .refusal_message()
        .contains("No message was prepared or submitted"));
}
