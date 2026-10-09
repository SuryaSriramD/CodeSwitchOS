//! A shared wire fixture, never a publisher key or installation capability.
use super::signature::{signing_bytes, ReleaseManifest};

#[test]
fn unsigned_packaging_handoff_matches_native_schema_two_canonical_bytes() {
    let json =
        include_str!("../../../../docs/fixtures/release-candidate-signing-v2.json").trim_end();
    let payload: ReleaseManifest = serde_json::from_str(json).unwrap();
    let mut expected = b"CodeSwitchOS\0publisher-release-manifest\0v2\0".to_vec();
    expected.extend_from_slice(json.as_bytes());
    assert_eq!(signing_bytes(&payload).unwrap(), expected);
    assert_eq!(payload.artifact.data_schema.writes, 9);
    assert_eq!(
        super::compatibility::RESOURCE,
        "CodeSwitchOS.app/Contents/Resources/resources/release-compatibility.json"
    );
    assert_eq!(
        payload.download.unwrap().api_url,
        "https://api.github.com/repos/example/CodeSwitchOS/releases/assets/123"
    );
}
