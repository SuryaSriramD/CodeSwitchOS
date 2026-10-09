use super::*;
use std::{fs, os::unix::fs::symlink};
const A: &str = "1111111111111111111111111111111111111111";
const B: &str = "2222222222222222222222222222222222222222";
const BRANCH: &str = "refs/heads/main";
fn refs(lines: &str) -> String {
    format!("# pack-refs with: peeled fully-peeled sorted\n{lines}")
}
fn root() -> (tempfile::TempDir, Root) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("refs/heads")).unwrap();
    let held = Root::open(dir.path()).unwrap();
    (dir, held)
}

#[test]
fn exact_packed_branch_with_peeled_tag_and_absent_branch_are_bounded_observations() {
    let bytes = refs(&format!("{A} {BRANCH}\n{B} refs/tags/tag\n^{A}\n"));
    assert_eq!(
        packed(bytes.as_bytes(), BRANCH).unwrap(),
        Some(Oid::from_str(A).unwrap())
    );
    assert_eq!(
        packed(bytes.as_bytes(), "refs/heads/missing").unwrap(),
        None
    );
    assert_eq!(
        packed(b"# pack-refs with: peeled fully-peeled sorted\n", BRANCH).unwrap(),
        None
    );
    assert_eq!(
        packed(format!("{A} {BRANCH}\n").as_bytes(), BRANCH).unwrap(),
        Some(Oid::from_str(A).unwrap())
    );
}

#[test]
fn corrupt_unselected_tail_never_becomes_selected_value_or_absence() {
    for tail in [
        format!("{B} {BRANCH}\n"),
        format!("{B} refs/heads/aaa\n"),
        format!("{B} refs/heads/bad..name\n"),
        format!("{B} refs/tags/a\n^{A}\n^{B}\n"),
        format!("{B} refs/tags/a\n^no-oid\n"),
        format!("{B} refs/tags/a"),
        "\n".into(),
        "# pack-refs with: sorted\n".into(),
    ] {
        let bytes = refs(&format!("{A} {BRANCH}\n{tail}"));
        assert!(packed(bytes.as_bytes(), BRANCH).is_err(), "{tail}");
        assert!(packed(bytes.as_bytes(), "refs/heads/missing").is_err());
    }
    for bytes in [
        "".to_string(),
        format!("^{A}\n"),
        format!("# pack-refs with: future\n{A} {BRANCH}\n"),
        format!("{} {BRANCH}\n", "0".repeat(40)),
        format!("{} {BRANCH}\n", "A".repeat(40)),
    ] {
        assert!(packed(bytes.as_bytes(), BRANCH).is_err());
    }
}

#[test]
fn unsorted_legacy_file_is_supported_but_duplicate_other_names_are_not() {
    let text = format!("{A} refs/tags/z\n{B} {BRANCH}\n");
    assert_eq!(
        packed(text.as_bytes(), BRANCH).unwrap(),
        Some(Oid::from_str(B).unwrap())
    );
    assert!(packed(format!("{text}{A} refs/tags/z\n").as_bytes(), BRANCH).is_err());
}

#[test]
fn byte_record_and_name_caps_refuse_without_partial_results() {
    assert!(matches!(
        packed(&vec![b'x'; PACKED_LIMIT + 1], BRANCH),
        Err(Error::SizeLimit)
    ));
    let mut bytes = String::new();
    for i in 0..REF_LIMIT {
        bytes.push_str(&format!("{A} refs/heads/b{i:05}\n"));
    }
    assert!(packed(bytes.as_bytes(), BRANCH).unwrap().is_none());
    bytes.push_str(&format!("{A} refs/heads/overflow\n"));
    assert!(matches!(
        packed(bytes.as_bytes(), BRANCH),
        Err(Error::SizeLimit)
    ));
    assert!(name(&format!("refs/heads/{}", "a".repeat(NAME_LIMIT))).is_err());
}

#[test]
fn descriptor_relative_loose_value_overrides_packed_but_bad_loose_never_falls_back() {
    let (dir, held) = root();
    fs::write(
        dir.path().join("packed-refs"),
        refs(&format!("{A} {BRANCH}\n")),
    )
    .unwrap();
    assert_eq!(
        local_branch(&held, BRANCH).unwrap(),
        Some(Oid::from_str(A).unwrap())
    );
    fs::write(dir.path().join(BRANCH), format!("{B}\n")).unwrap();
    assert_eq!(
        local_branch(&held, BRANCH).unwrap(),
        Some(Oid::from_str(B).unwrap())
    );
    fs::write(dir.path().join(BRANCH), "ref: refs/heads/other\n").unwrap();
    assert!(local_branch(&held, BRANCH).is_err());
    fs::write(dir.path().join(BRANCH), format!("{B}\n")).unwrap();
    fs::write(dir.path().join("packed-refs"), "broken\n").unwrap();
    assert!(local_branch(&held, BRANCH).is_err());
}

#[test]
fn locks_symlinks_and_non_branch_lookups_refuse() {
    for path in [BRANCH, "packed-refs"] {
        let (dir, held) = root();
        let outside = tempfile::NamedTempFile::new().unwrap();
        symlink(outside.path(), dir.path().join(path)).unwrap();
        assert!(local_branch(&held, BRANCH).is_err());
    }
    for path in ["refs/heads/main.lock", "packed-refs.lock"] {
        let (dir, held) = root();
        fs::write(dir.path().join(path), "").unwrap();
        assert!(matches!(
            local_branch(&held, BRANCH),
            Err(Error::SourceChanged)
        ));
    }
    let (_, held) = root();
    for path in ["HEAD", "refs/tags/tag", "refs/heads/../other"] {
        assert!(local_branch(&held, path).is_err());
    }
}

#[test]
fn changed_loose_packed_or_lock_between_passes_refuses_the_observation() {
    for path in [BRANCH, "packed-refs", "packed-refs.lock"] {
        let (dir, held) = root();
        fs::write(
            dir.path().join("packed-refs"),
            refs(&format!("{A} {BRANCH}\n")),
        )
        .unwrap();
        let observed = local_branch_with(&held, BRANCH, || {
            let bytes = match path {
                BRANCH => format!("{B}\n"),
                "packed-refs" => refs(&format!("{B} {BRANCH}\n")),
                _ => String::new(),
            };
            fs::write(dir.path().join(path), bytes).unwrap();
        });
        assert!(matches!(observed, Err(Error::SourceChanged)));
    }
}

#[test]
fn replaced_root_cannot_be_reopened_from_matching_ref_contents() {
    let outer = tempfile::tempdir().unwrap();
    let path = outer.path().join("root");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("packed-refs"), refs(&format!("{A} {BRANCH}\n"))).unwrap();
    let held = Root::open(&path).unwrap();
    let result = local_branch_with(&held, BRANCH, || {
        fs::rename(&path, outer.path().join("old")).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("packed-refs"), refs(&format!("{A} {BRANCH}\n"))).unwrap();
    });
    assert!(matches!(result, Err(Error::SourceChanged)));
}
