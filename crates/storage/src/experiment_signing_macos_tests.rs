use super::super::signing_preflight::MetadataValue;
use super::*;
#[test]
fn native_metadata_conversion_bounds_cf_types_without_sec_task_or_keychain() {
    assert!(matches!(bounded_identifier(None), MetadataValue::Missing));
    assert!(matches!(
        bounded_identifier(Some(CFBoolean::true_value().into_CFType())),
        MetadataValue::Malformed
    ));
    assert!(matches!(
        bounded_identifier(Some(CFString::new(&"x".repeat(129)).into_CFType())),
        MetadataValue::Malformed
    ));
    assert!(matches!(
        bounded_identifier(Some(CFString::new(&"é".repeat(100)).into_CFType())),
        MetadataValue::Malformed
    ));
    assert!(matches!(
        bounded_identifier(Some(
            CFString::new("ABCDE12345.dev.codeswitchos.desktop").into_CFType()
        )),
        MetadataValue::Value(_)
    ));
}
#[test]
fn native_array_conversion_rejects_wrong_types_and_oversized_groups() {
    assert!(matches!(bounded_groups(None), MetadataValue::Missing));
    assert!(matches!(
        bounded_groups(Some(CFString::new("wrong-type").into_CFType())),
        MetadataValue::Malformed
    ));
    let entries = vec![CFString::new("ABCDE12345.dev.codeswitchos.desktop").into_CFType(); 33];
    assert!(matches!(
        bounded_groups(Some(CFArray::from_CFTypes(&entries).into_CFType())),
        MetadataValue::Malformed
    ));
    let entries = vec![CFBoolean::true_value().into_CFType()];
    assert!(matches!(
        bounded_groups(Some(CFArray::from_CFTypes(&entries).into_CFType())),
        MetadataValue::Malformed
    ));
    let entries = vec![CFString::new("ABCDE12345.dev.codeswitchos.desktop").into_CFType()];
    let MetadataValue::Value(result) =
        bounded_groups(Some(CFArray::from_CFTypes(&entries).into_CFType()))
    else {
        panic!("bounded group")
    };
    assert_eq!(result, vec!["ABCDE12345.dev.codeswitchos.desktop"]);
}
