use super::*;
use std::fs;

fn put(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn wide(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}
fn fixture(kind: Kind) -> Vec<u8> {
    let mut bytes = vec![0; 512];
    put(&mut bytes, 0, 0xfeedfacf);
    put(&mut bytes, 4, 0x0100000c);
    put(&mut bytes, 12, 2);
    put(&mut bytes, 16, 2);
    put(&mut bytes, 20, 176);
    put(&mut bytes, 32, 0x1b);
    put(&mut bytes, 36, 24);
    bytes[40..56].fill(kind.number());
    let c = 56;
    put(&mut bytes, c, 0x19);
    put(&mut bytes, c + 4, 152);
    bytes[c + 8..c + 20].copy_from_slice(b"__DATA_CONST");
    wide(&mut bytes, c + 40, 256);
    wide(&mut bytes, c + 48, 256);
    put(&mut bytes, c + 64, 1);
    let s = c + 72;
    let name = kind.section();
    bytes[s..s + name.len()].copy_from_slice(name);
    bytes[s + 16..s + 28].copy_from_slice(b"__DATA_CONST");
    wide(&mut bytes, s + 40, 128);
    put(&mut bytes, s + 48, 256);
    let stamp = match kind {
        Kind::Application => compiled_application_capabilities("0.1.0"),
        Kind::Helper => codeswitch_runner::build_compatibility::RUNNER_CAPABILITIES,
    };
    bytes[256..384].copy_from_slice(&stamp);
    bytes
}
fn parse_bytes(bytes: &[u8], kind: Kind) -> Result<BinaryCompatibilityObservation> {
    parse(bytes.len() as u64, kind, |at, out| {
        let at = at as usize;
        let input = bytes.get(at..at + out.len()).ok_or_else(bad)?;
        out.copy_from_slice(input);
        Ok(())
    })
}
#[test]
fn passive_fields_bind_actual_native_constants_without_activation() {
    let app = parse_bytes(&fixture(Kind::Application), Kind::Application).unwrap();
    assert_eq!(
        app.schema_max,
        codeswitch_storage::supported_schema_version() as u32
    );
    assert_eq!(
        app.indexed_record_format,
        codeswitch_storage::ordinary_archive::INDEXED_RECORD_FORMAT
    );
    assert_eq!(app.runner_protocols, vec![3, 4, 5, 6, 7, 8, 9, 10, 11]);
    assert!(!app.ordinary_activation_supported);
    assert_eq!(app.default_journal_format, 2);
    assert_eq!(app.activated_journal_format, 3);
    assert_eq!(app.recognized_journal_formats, vec![2, 3]);
    assert_eq!(
        app.recognized_request_claim_archive_formats,
        Some(vec![1, 2])
    );
    assert_eq!(
        app.recognized_canonical_chat_evidence_formats,
        Some(vec![1, 2])
    );
    assert_eq!(
        app.recognized_conversation_admission_formats,
        Some(vec![1, 2, 3, 4])
    );
    assert_eq!(app.build_uuid, "01".repeat(16));
    let helper = parse_bytes(&fixture(Kind::Helper), Kind::Helper).unwrap();
    assert_eq!(helper.schema_max, 0);
    assert!(!helper.ordinary_activation_supported);
    let mut retained = fixture(Kind::Application);
    put(&mut retained, 192, 0x1000_0000);
    assert_eq!(parse_bytes(&retained, Kind::Application).unwrap(), app);
}
#[test]
fn exact_protocol_set_refuses_old_or_unknown_future_capabilities() {
    for kind in [Kind::Application, Kind::Helper] {
        for mask in [504u64, 1016, 2040, 8184] {
            let mut bytes = fixture(kind);
            wide(&mut bytes, 288, mask);
            assert!(parse_bytes(&bytes, kind).is_err());
        }
    }
}
#[test]
fn request_claim_support_is_explicit_and_never_inferred_from_legacy_schema() {
    let mut legacy = fixture(Kind::Application);
    legacy[256..272].copy_from_slice(LEGACY_MAGIC);
    legacy[274] = 1;
    legacy[345..384].fill(0);
    let observed = parse_bytes(&legacy, Kind::Application).unwrap();
    assert_eq!(
        observed.schema_max,
        codeswitch_storage::supported_schema_version() as u32
    );
    assert_eq!(observed.recognized_request_claim_archive_formats, None);
    assert!(serde_json::to_value(&observed)
        .unwrap()
        .get("recognizedRequestClaimArchiveFormats")
        .is_none());
    let mut current = fixture(Kind::Application);
    wide(&mut current, 345, 6);
    assert_eq!(
        parse_bytes(&current, Kind::Application)
            .unwrap()
            .recognized_request_claim_archive_formats,
        Some(vec![1, 2])
    );
    for mask in [0, 1, 4, 8, u64::MAX] {
        wide(&mut current, 345, mask);
        assert!(parse_bytes(&current, Kind::Application).is_err());
    }
    let mut helper = fixture(Kind::Helper);
    wide(&mut helper, 345, 2);
    assert!(parse_bytes(&helper, Kind::Helper).is_err());
    legacy[274] = 2;
    assert!(parse_bytes(&legacy, Kind::Application).is_err());
}
#[test]
fn malformed_architecture_commands_and_sections_are_bounded() {
    for (at, value) in [
        (0, 0xcafebabe),
        (4, 0x01000007),
        (12, 6),
        (16, 1025),
        (20, 1024 * 1024 + 1),
        (36, 16),
        (60, 144),
        (120, 2),
        (176, 32),
        (192, 1),
    ] {
        let mut bytes = fixture(Kind::Application);
        put(&mut bytes, at, value);
        assert!(
            parse_bytes(&bytes, Kind::Application).is_err(),
            "field {at}"
        );
    }
    let mut calls = 0;
    assert!(parse(1024 * 1024 * 1024 + 1, Kind::Application, |_, _| {
        calls += 1;
        Ok(())
    })
    .is_err());
    assert_eq!(calls, 0);
}
#[test]
fn duplicate_or_absent_build_identity_and_wrong_section_fail_closed() {
    let mut bytes = fixture(Kind::Application);
    bytes[40..56].fill(0);
    assert!(parse_bytes(&bytes, Kind::Application).is_err());
    let mut bytes = fixture(Kind::Application);
    bytes[128..144].fill(0);
    assert!(parse_bytes(&bytes, Kind::Application).is_err());
    let mut bytes = fixture(Kind::Application);
    put(&mut bytes, 16, 3);
    put(&mut bytes, 20, 200);
    put(&mut bytes, 208, 0x1b);
    put(&mut bytes, 212, 24);
    bytes[216..232].fill(3);
    assert!(parse_bytes(&bytes, Kind::Application).is_err());
    assert!(parse_bytes(&fixture(Kind::Helper), Kind::Application).is_err());
}
#[test]
fn unsupported_or_ambiguous_stamp_never_claims_compatibility() {
    for (at, value) in [
        (16, 2),
        (17, 1),
        (18, 5),
        (19, 1),
        (32, 0),
        (40, 33),
        (41, b'v'),
        (73, 1),
        (127, 1),
    ] {
        let mut bytes = fixture(Kind::Application);
        bytes[256 + at] = value;
        assert!(
            parse_bytes(&bytes, Kind::Application).is_err(),
            "stamp {at}"
        );
    }
}
#[test]
fn resource_must_match_both_actual_uuids_versions_and_capabilities() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    let helper = dir.path().join("helper");
    fs::write(&app, fixture(Kind::Application)).unwrap();
    fs::write(&helper, fixture(Kind::Helper)).unwrap();
    let app = File::open(app).unwrap();
    let helper = File::open(helper).unwrap();
    let value = BundleCompatibilityObservation {
        format: 4,
        platform: "macos_aarch64".into(),
        application: binary(&app, Kind::Application).unwrap(),
        helper: binary(&helper, Kind::Helper).unwrap(),
    };
    let expected = ReleaseVersion {
        major: 0,
        minor: 1,
        patch: 0,
    };
    assert_eq!(
        match_resource(
            &serde_json::to_vec(&value).unwrap(),
            &app,
            &helper,
            expected
        )
        .unwrap(),
        value
    );
    for mode in 0..8 {
        let mut changed = value.clone();
        match mode {
            0 => changed.application.build_uuid = "03".repeat(16),
            1 => changed.helper.build_uuid = "04".repeat(16),
            2 => changed.application.schema_max += 1,
            3 => changed.application.ordinary_activation_supported = true,
            4 => changed.helper.version.patch += 1,
            5 => {
                changed
                    .application
                    .recognized_canonical_chat_evidence_formats = Some(vec![1])
            }
            6 => {
                changed
                    .application
                    .recognized_conversation_admission_formats = Some(vec![1])
            }
            _ => changed.format = 3,
        };
        assert!(match_resource(
            &serde_json::to_vec(&changed).unwrap(),
            &app,
            &helper,
            expected
        )
        .is_err());
    }
    let mut extra = serde_json::to_value(&value).unwrap();
    extra["authority"] = true.into();
    assert!(match_resource(
        &serde_json::to_vec(&extra).unwrap(),
        &app,
        &helper,
        expected
    )
    .is_err());
    assert!(match_resource(
        &vec![b' '; MAX_RESOURCE as usize + 1],
        &app,
        &helper,
        expected
    )
    .is_err());
    assert!(match_resource(
        br#"{"format":0,"status":"not-built"}"#,
        &app,
        &helper,
        expected
    )
    .is_err());
}

#[test]
fn canonical_evidence_support_is_explicit_and_legacy_stamps_remain_passive() {
    for (magic, version, reserved_at) in [(LEGACY_MAGIC, 1, 345), (REQUEST_CLAIM_MAGIC, 2, 353)] {
        for kind in [Kind::Application, Kind::Helper] {
            let mut bytes = fixture(kind);
            bytes[256..272].copy_from_slice(magic);
            bytes[274] = version;
            bytes[reserved_at..384].fill(0);
            let old = parse_bytes(&bytes, kind).unwrap();
            assert_eq!(old.recognized_canonical_chat_evidence_formats, None);
            assert!(!serde_json::to_value(&old)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("recognizedCanonicalChatEvidenceFormats"));
            if version == 2 {
                assert!(old.recognized_request_claim_archive_formats.is_some());
            }
            // New claims in a historically reserved field are invalid, not an
            // implicit upgrade of the older format's interpretation.
            wide(&mut bytes, 353, 2);
            assert!(parse_bytes(&bytes, kind).is_err());
        }
    }
    let mut app = fixture(Kind::Application);
    wide(&mut app, 353, 2);
    assert_eq!(
        parse_bytes(&app, Kind::Application)
            .unwrap()
            .recognized_canonical_chat_evidence_formats,
        Some(vec![1])
    );
    for mask in [0, 1, 4, 8, u64::MAX] {
        wide(&mut app, 353, mask);
        assert!(parse_bytes(&app, Kind::Application).is_err());
    }
    let mut helper = fixture(Kind::Helper);
    assert_eq!(
        parse_bytes(&helper, Kind::Helper)
            .unwrap()
            .recognized_canonical_chat_evidence_formats,
        Some(vec![])
    );
    wide(&mut helper, 353, 2);
    assert!(parse_bytes(&helper, Kind::Helper).is_err());
}

#[test]
fn memory_admission_requires_v4_and_never_infers_support_from_canonical_evidence() {
    for (magic, version, reserved_at) in [
        (LEGACY_MAGIC, 1, 345),
        (REQUEST_CLAIM_MAGIC, 2, 353),
        (CANONICAL_EVIDENCE_MAGIC, 3, 361),
    ] {
        for kind in [Kind::Application, Kind::Helper] {
            let mut bytes = fixture(kind);
            bytes[256..272].copy_from_slice(magic);
            bytes[274] = version;
            bytes[reserved_at..384].fill(0);
            let old = parse_bytes(&bytes, kind).unwrap();
            assert_eq!(old.recognized_conversation_admission_formats, None);
            let encoded = serde_json::to_vec(&old).unwrap();
            assert!(serde_json::from_slice::<serde_json::Value>(&encoded)
                .unwrap()
                .get("recognizedConversationAdmissionFormats")
                .is_none());
            let roundtrip: BinaryCompatibilityObservation =
                serde_json::from_slice(&encoded).unwrap();
            assert_eq!(serde_json::to_vec(&roundtrip).unwrap(), encoded);
            wide(&mut bytes, 361, 2);
            assert!(parse_bytes(&bytes, kind).is_err());
        }
    }
    let mut app = fixture(Kind::Application);
    wide(&mut app, 361, 2);
    assert_eq!(
        parse_bytes(&app, Kind::Application)
            .unwrap()
            .recognized_conversation_admission_formats,
        Some(vec![1])
    );
    for mask in [0, 1, 4, 8, u64::MAX] {
        wide(&mut app, 361, mask);
        assert!(parse_bytes(&app, Kind::Application).is_err());
    }
    let mut helper = fixture(Kind::Helper);
    assert_eq!(
        parse_bytes(&helper, Kind::Helper)
            .unwrap()
            .recognized_conversation_admission_formats,
        Some(vec![])
    );
    wide(&mut helper, 361, 2);
    assert!(parse_bytes(&helper, Kind::Helper).is_err());
}

#[test]
fn provider_current_admission_combinations_require_explicit_v4_reader_bits() {
    for (mask, expected) in [
        (6, vec![1, 2]),
        (10, vec![1, 3]),
        (18, vec![1, 4]),
        (30, vec![1, 2, 3, 4]),
    ] {
        let mut app = fixture(Kind::Application);
        wide(&mut app, 361, mask);
        let actual = parse_bytes(&app, Kind::Application).unwrap();
        assert_eq!(
            actual.recognized_conversation_admission_formats,
            Some(expected)
        );
        assert!(!actual.ordinary_activation_supported);
        assert!(app[369..384].iter().all(|byte| *byte == 0));
    }
    for mask in [32, 34, 62] {
        let mut app = fixture(Kind::Application);
        wide(&mut app, 361, mask);
        assert!(parse_bytes(&app, Kind::Application).is_err());
    }
    for mask in [10, 18, 30] {
        let mut helper = fixture(Kind::Helper);
        wide(&mut helper, 361, mask);
        assert!(parse_bytes(&helper, Kind::Helper).is_err());
    }
}
