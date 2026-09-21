use super::*;

#[test]
fn request_shape_and_owner_issued_identity_are_strict() {
    assert!(matches!(
        serde_json::from_str::<Request>(r#"{"tool":"team.snapshot"}"#).unwrap(),
        Request::Snapshot { cursor: None }
    ));
    for input in [
        r#"{"tool":"team.snapshot","cursor":null}"#,
        r#"{"tool":"team.snapshot","recipient":"other"}"#,
        r#"{"tool":"evidence.read","sequence":1,"updateId":"a"}"#,
        r#"{"tool":"evidence.read","snapshotId":"x","sequence":1.5,"updateId":"a"}"#,
    ] {
        assert!(serde_json::from_str::<Request>(input).is_err(), "{input}");
    }
    let id = Uuid::parse_str("abcdefab-cdef-4abc-8abc-abcdefabcdef").unwrap();
    assert_eq!(canonical_uuid(&id.to_string()).unwrap(), id);
    for value in [
        id.simple().to_string(),
        id.to_string().to_uppercase(),
        Uuid::nil().to_string(),
        "../other".into(),
    ] {
        assert!(canonical_uuid(&value).is_err(), "{value}");
    }
}

#[test]
fn recent_page_ranges_are_bounded_and_old_pages_cannot_hide_the_new_head() {
    assert_eq!(page_lower(0), 0);
    assert_eq!(page_lower(1), 1);
    assert_eq!(page_lower(16), 1);
    assert_eq!(page_lower(17), 2);
    assert_eq!(page_lower(1000), 985);
    assert_eq!(page_lower(984), 969);
    assert_eq!(page_lower(1001), 986);
    assert_eq!(u64::MAX - page_lower(u64::MAX) + 1, PAGE);
}

#[test]
fn bounded_untrusted_text_redacts_and_preserves_utf8_and_truncation() {
    let secret = "sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890";
    let result = bounded(&format!("{secret} {}", "語".repeat(200)), 90);
    assert!(!result["text"].as_str().unwrap().contains(secret));
    assert!(result["text"].as_str().unwrap().len() <= 90);
    assert_eq!(result["truncated"], true);
    assert_eq!(bounded("observed, not validated", 100)["truncated"], false);
}
