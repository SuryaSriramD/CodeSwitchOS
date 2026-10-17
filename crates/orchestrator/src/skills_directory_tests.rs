use super::*;
use crate::service::projects::{OpenProjectRequest, ProjectOpenOperation};
use std::{
    cell::{Cell, RefCell},
    ffi::{CString, OsString},
    fs::{self as disk, OpenOptions},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStringExt,
            fs::{symlink, PermissionsExt},
            net::UnixListener,
        },
    },
    path::PathBuf,
    rc::Rc,
};

type Mutation = Box<dyn FnMut(&str, &str)>;
thread_local! { static MUTATION: RefCell<Option<Mutation>> = const { RefCell::new(None) }; }
pub(super) fn mutate(phase: &str, path: &str) {
    MUTATION.with_borrow_mut(|hook| {
        if let Some(hook) = hook {
            hook(phase, path);
        }
    });
}
struct MutationGuard;
impl Drop for MutationGuard {
    fn drop(&mut self) {
        MUTATION.with_borrow_mut(|hook| *hook = None);
    }
}
fn hook(f: impl FnMut(&str, &str) + 'static) -> MutationGuard {
    MUTATION.with_borrow_mut(|hook| *hook = Some(Box::new(f)));
    MutationGuard
}
fn tree() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    (dir, path)
}
fn write(root: &Path, path: &str, bytes: &[u8], mode: u32) {
    let file = root.join(path);
    disk::create_dir_all(file.parent().unwrap()).unwrap();
    disk::write(&file, bytes).unwrap();
    disk::set_permissions(file, disk::Permissions::from_mode(mode)).unwrap();
}
fn sidecar() -> SkillSidecar {
    SkillSidecar {
        namespace: "local".into(),
        name: "captured".into(),
        version: "1".into(),
        origin: "explicit directory selection".into(),
        license: "reviewed".into(),
        entrypoints: vec!["SKILL.md".into()],
        dependencies: vec![],
        declared_permissions: vec![],
        native_only: None,
        overlay_base: None,
    }
}
fn classes(c: &CapturedSkillDirectory) -> Vec<SkillDirectoryClass> {
    c.files()
        .iter()
        .map(|f| SkillDirectoryClass {
            path: f.path.clone(),
            class: f.class,
        })
        .collect()
}
fn register(
    service: &CoordinatorService,
    session: &CoreSession,
    root: &Path,
    name: &str,
) -> SkillScope {
    let catalog = service.project_catalog(session).unwrap();
    let project = service
        .open_project_fixture(
            session,
            &OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: ProjectOpenOperation::Register {
                    name: name.into(),
                    root_path: root.to_str().unwrap().into(),
                },
            },
        )
        .unwrap();
    SkillScope {
        expected_project_id: project.project_id,
        expected_project_revision: service.project_catalog(session).unwrap().project_revision,
    }
}
fn import(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &SkillScope,
    blobs: &BlobStore,
    portable: &[u8],
) -> SkillVersionRef {
    let preview = service
        .skills()
        .preview_import(session, scope, portable)
        .unwrap();
    let view = preview.view();
    let request = SkillImportRequest {
        command_id: Uuid::new_v4(),
        scope: scope.clone(),
        expected_registry_revision: 0,
        preview_id: view.preview_id,
        input_hash: view.input_hash,
        reference: view.reference,
    };
    let receipt = service
        .skills()
        .commit_import(session, &request, Some(&preview), blobs)
        .unwrap();
    assert!(!receipt.effective_enabled && !receipt.execution_available);
    request.reference
}

#[test]
fn directory_complete_tree_encrypted_reopen_export_reimport_preserves_bytes_modes_classes() {
    let (_tree, root) = tree();
    let expected: Vec<(&str, SkillFileClass, u32, &[u8])> = vec![
        (
            "SKILL.md",
            SkillFileClass::Instruction,
            0o644,
            b"# Local skill\r\nExact instruction.\n",
        ),
        (
            "scripts/check.sh",
            SkillFileClass::Script,
            0o751,
            b"#!/bin/sh\nprintf inert\n",
        ),
        (
            "references/café.md",
            SkillFileClass::Reference,
            0o640,
            "雪\r\n".as_bytes(),
        ),
        (
            "assets/雪.bin",
            SkillFileClass::Asset,
            0o600,
            &[0, 255, 128, 1],
        ),
        (
            "agents/custom.toml",
            SkillFileClass::ProviderMetadata,
            0o444,
            b"unknown = 'preserved'\n",
        ),
        (".hidden", SkillFileClass::Other, 0o600, b"not skipped"),
        ("opaque", SkillFileClass::Other, 0o400, &[0xfe, 0, 0x81]),
    ];
    for (path, _, mode, bytes) in &expected {
        write(&root, path, bytes, *mode);
    }
    disk::create_dir(root.join("empty")).unwrap();
    let capture = capture_skill_directory(&root).unwrap();
    assert_eq!(capture.files().len(), expected.len());
    assert_eq!(
        capture.raw_bytes(),
        expected.iter().map(|v| v.3.len()).sum::<usize>()
    );
    let portable = capture
        .portable_bytes(sidecar(), classes(&capture))
        .unwrap();
    let decoded: PortableSkillBundle = serde_json::from_slice(&portable).unwrap();
    for (path, class, mode, bytes) in &expected {
        let actual = decoded.files.iter().find(|f| f.path == *path).unwrap();
        assert_eq!(
            (
                &actual.class,
                actual.mode,
                STANDARD.decode(&actual.data_base64).unwrap()
            ),
            (class, *mode, bytes.to_vec())
        );
    }
    let (_state, state) = tree();
    let key = [97; 32];
    let db = state.join("skills.db");
    let blob_path = state.join("blobs");
    let service = CoordinatorService::new(Store::open(&db, &key).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let blobs = BlobStore::open(&blob_path, &key).unwrap();
    let scope = register(&service, &session, &root, "captured source");
    let reference = import(&service, &session, &scope, &blobs, &portable);
    drop(service);
    drop(blobs);
    let service = CoordinatorService::new(Store::open(&db, &key).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let blobs = BlobStore::open(&blob_path, &key).unwrap();
    let out = service
        .skills()
        .export(&session, &scope, &reference, &blobs)
        .unwrap();
    assert_eq!(out.content.as_bytes(), portable);
    assert!(!out.effective_enabled && !out.execution_available);
    let (_second, second) = tree();
    let other_scope = register(&service, &session, &second, "reimport target");
    assert_eq!(
        import(
            &service,
            &session,
            &other_scope,
            &blobs,
            out.content.as_bytes()
        ),
        reference
    );
}

#[test]
fn directory_retained_capture_uses_original_bytes_after_edit_and_source_removal() {
    let (_dir, root) = tree();
    write(&root, "SKILL.md", b"original", 0o644);
    write(&root, "agents/opaque", &[0xff, 0], 0o640);
    let capture = capture_skill_directory(&root).unwrap();
    let first = capture
        .portable_bytes(sidecar(), classes(&capture))
        .unwrap();
    write(&root, "SKILL.md", b"later changed", 0o600);
    disk::remove_dir_all(root.join("agents")).unwrap();
    assert_eq!(
        capture
            .portable_bytes(sidecar(), classes(&capture))
            .unwrap(),
        first
    );
    disk::remove_dir_all(&root).unwrap();
    assert_eq!(
        capture
            .portable_bytes(sidecar(), classes(&capture))
            .unwrap(),
        first
    );
}

#[test]
fn directory_review_requires_exact_classes_and_existing_strict_portable_validation() {
    let (_dir, root) = tree();
    write(&root, "SKILL.md", b"instruction", 0o644);
    write(&root, "other", b"opaque", 0o600);
    let capture = capture_skill_directory(&root).unwrap();
    let valid = classes(&capture);
    let mut duplicate = valid.clone();
    duplicate[1] = duplicate[0].clone();
    let mut foreign = valid.clone();
    foreign[1].path = "not-captured".into();
    let mut no_instruction = valid.clone();
    no_instruction[0].class = SkillFileClass::Other;
    for invalid in [vec![], duplicate, foreign, no_instruction] {
        assert!(capture.portable_bytes(sidecar(), invalid).is_err());
    }
    let mut unknown_entry = sidecar();
    unknown_entry.entrypoints = vec!["absent".into()];
    assert!(capture
        .portable_bytes(unknown_entry, valid.clone())
        .is_err());
    assert!(serde_json::from_str::<SkillDirectoryClass>(
        r#"{"path":"SKILL.md","class":"instruction","authority":true}"#
    )
    .is_err());
    let mut changed = valid;
    changed[1].class = SkillFileClass::Asset;
    let bytes = capture.portable_bytes(sidecar(), changed).unwrap();
    let decoded = bundle::decode(&bytes).unwrap();
    assert_eq!(
        decoded
            .files
            .iter()
            .find(|f| f.path == "other")
            .unwrap()
            .class,
        SkillFileClass::Asset
    );
}

#[test]
fn directory_digest_binds_exact_paths_modes_bytes_but_not_advisory_classes() {
    let (_dir, root) = tree();
    write(&root, "SKILL.md", b"instruction", 0o644);
    let original = capture_skill_directory(&root).unwrap();
    assert_eq!(
        original.capture_digest(),
        capture_skill_directory(&root).unwrap().capture_digest()
    );
    write(&root, "SKILL.md", b"instruction", 0o600);
    let mode = capture_skill_directory(&root).unwrap();
    assert_ne!(original.capture_digest(), mode.capture_digest());
    write(&root, "SKILL.md", b"Instruction", 0o600);
    let bytes = capture_skill_directory(&root).unwrap();
    assert_ne!(mode.capture_digest(), bytes.capture_digest());
    disk::rename(root.join("SKILL.md"), root.join("renamed.md")).unwrap();
    assert_ne!(
        bytes.capture_digest(),
        capture_skill_directory(&root).unwrap().capture_digest()
    );
    let mut reviewed = classes(&original);
    reviewed[0].class = SkillFileClass::Script;
    // Pure review cannot mutate the original captured identity, even if invalid as a bundle.
    let digest = original.capture_digest().to_owned();
    assert!(original.portable_bytes(sidecar(), reviewed).is_err());
    assert_eq!(original.capture_digest(), digest);
}

#[test]
fn directory_rejects_root_and_ancestor_symlinks_and_noncanonical_roots() {
    let (_dir, root) = tree();
    let actual = root.join("actual");
    disk::create_dir(&actual).unwrap();
    write(&actual, "SKILL.md", b"safe", 0o644);
    symlink(&actual, root.join("link")).unwrap();
    assert!(capture_skill_directory(&root.join("link")).is_err());
    disk::create_dir(actual.join("nested")).unwrap();
    write(&actual, "nested/SKILL.md", b"safe", 0o644);
    assert!(capture_skill_directory(&root.join("link/nested")).is_err());
    assert!(capture_skill_directory(Path::new("relative")).is_err());
    assert!(capture_skill_directory(&actual.join("../actual")).is_err());
    assert!(capture_skill_directory(&actual.join("SKILL.md")).is_err());
}

#[test]
fn directory_rejects_symlinks_hardlinks_fifo_socket_and_special_modes() {
    for kind in 0..6 {
        let (_dir, root) = tree();
        write(&root, "SKILL.md", b"safe", 0o644);
        let bad = root.join("bad");
        let _socket = match kind {
            0 => {
                symlink(root.join("SKILL.md"), &bad).unwrap();
                None
            }
            1 => {
                disk::hard_link(root.join("SKILL.md"), &bad).unwrap();
                None
            }
            2 => {
                let p = CString::new(bad.to_str().unwrap()).unwrap();
                assert_eq!(unsafe { libc::mkfifo(p.as_ptr(), 0o600) }, 0);
                None
            }
            3 => Some(UnixListener::bind(&bad).unwrap()),
            4 => {
                write(&root, "bad", b"safe", 0o4644);
                None
            }
            _ => {
                disk::create_dir(&bad).unwrap();
                disk::set_permissions(&bad, disk::Permissions::from_mode(0o2755)).unwrap();
                None
            }
        };
        assert!(
            capture_skill_directory(&root).is_err(),
            "unsafe entry kind {kind}"
        );
    }
}

#[test]
fn directory_rejects_invalid_names_and_screens_complete_raw_files_and_paths() {
    // Some filesystems (including APFS) refuse creation of malformed UTF-8 names.
    // Always exercise the actual entry decoder, even when physical setup is unavailable.
    assert!(fs::entry_name(&[0xff]).is_err());
    for kind in 0..5 {
        let (_dir, root) = tree();
        write(&root, "SKILL.md", b"safe", 0o644);
        match kind {
            0 => {
                if let Err(error) =
                    disk::write(root.join(OsString::from_vec(vec![0xff])), b"bad name")
                {
                    assert_eq!(
                        error.raw_os_error(),
                        Some(libc::EILSEQ),
                        "unexpected fixture failure"
                    );
                    eprintln!("Malformed-UTF8 physical filename fixture unavailable: filesystem refused EILSEQ; direct production entry decoder refusal verified");
                    continue;
                }
            }
            1 => write(&root, "bad\nname", b"bad name", 0o600),
            2 => write(&root, "back\\slash", b"bad name", 0o600),
            3 => write(
                &root,
                ".hidden",
                b"-----BEGIN PRIVATE KEY-----\nsynthetic test material\n-----END PRIVATE KEY-----",
                0o600,
            ),
            _ => write(
                &root,
                "-----BEGIN PRIVATE KEY-----synthetic-----END PRIVATE KEY-----",
                b"safe",
                0o600,
            ),
        }
        assert!(
            capture_skill_directory(&root).is_err(),
            "invalid input {kind}"
        );
    }
}

#[test]
fn directory_checks_component_aliases_without_normalizing_physical_names() {
    let (_dir, root) = tree();
    write(&root, "SKILL.md", b"safe", 0o644);
    write(&root, "A/x", b"x", 0o600);
    write(&root, "a/y", b"y", 0o600);
    let actual_names: Vec<_> = disk::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    if actual_names.contains(&OsString::from("A")) && actual_names.contains(&OsString::from("a")) {
        assert!(capture_skill_directory(&root).is_err());
    } else {
        // Case-insensitive filesystems have one real directory, not two source entries.
        let capture = capture_skill_directory(&root).unwrap();
        assert_eq!(capture.files().len(), 3);
        assert_eq!(
            capture
                .files()
                .iter()
                .filter(|f| f.path.ends_with("/x") || f.path.ends_with("/y"))
                .count(),
            2
        );
    }
}

#[test]
fn directory_rejects_empty_fileless_depth_and_path_limit_trees() {
    let (_empty, root) = tree();
    assert!(capture_skill_directory(&root).is_err());
    disk::create_dir(root.join("empty")).unwrap();
    assert!(capture_skill_directory(&root).is_err());
    let (_deep, root) = tree();
    let valid = format!(
        "{}/file",
        std::iter::repeat_n("a", 31).collect::<Vec<_>>().join("/")
    );
    write(&root, &valid, b"deepest supported path", 0o600);
    let deepest = capture_skill_directory(&root).unwrap();
    assert_eq!(deepest.files().len(), 1);
    assert_eq!(deepest.files()[0].path, valid);
    assert_eq!(deepest.files()[0].path.split('/').count(), 32);
    assert_eq!(deepest.files()[0].sha256, sha(b"deepest supported path"));
    let deep = std::iter::repeat_n("a", 32).collect::<Vec<_>>().join("/");
    write(&root, &format!("{deep}/file"), b"too deep", 0o600);
    assert!(capture_skill_directory(&root).is_err());
    let (_long, root) = tree();
    let long = format!("{}/{}/{}", "a".repeat(230), "b".repeat(230), "c".repeat(60));
    write(&root, &long, b"long path", 0o600);
    assert!(capture_skill_directory(&root).is_err());
}

#[test]
fn directory_enforces_file_total_and_entry_count_bounds_without_omission() {
    let (_single, root) = tree();
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(root.join("large"))
        .unwrap()
        .set_len(bundle::FILE_MAX as u64 + 1)
        .unwrap();
    assert!(capture_skill_directory(&root).is_err());
    let (_total, root) = tree();
    for name in ["a", "b"] {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(name))
            .unwrap()
            .set_len(bundle::FILE_MAX as u64)
            .unwrap();
    }
    write(&root, "c", b"x", 0o600);
    assert!(capture_skill_directory(&root).is_err());
    let (_files, root) = tree();
    for i in 0..=bundle::FILES_MAX {
        write(&root, &format!("f{i:04}"), b"", 0o600);
    }
    assert!(capture_skill_directory(&root).is_err());
    let (_directories, root) = tree();
    write(&root, "SKILL.md", b"safe", 0o644);
    for i in 0..1024 {
        disk::create_dir(root.join(format!("d{i:04}"))).unwrap();
    }
    assert!(capture_skill_directory(&root).is_err());
}

#[test]
fn directory_detects_before_open_fifo_substitution_without_reading_it() {
    let (_dir, root) = tree();
    write(&root, "SKILL.md", b"safe", 0o644);
    let file = root.join("SKILL.md");
    let hits = Rc::new(Cell::new(0));
    let witnessed = hits.clone();
    let _hook = hook(move |phase, path| {
        if phase == "before_open" && path == "SKILL.md" {
            witnessed.set(witnessed.get() + 1);
            disk::remove_file(&file).unwrap();
            let p = CString::new(file.to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(p.as_ptr(), 0o600) }, 0);
        }
    });
    assert!(capture_skill_directory(&root).is_err());
    assert_eq!(
        hits.get(),
        1,
        "refusal must follow the actual FIFO substitution"
    );
}

#[test]
fn directory_detects_same_file_change_during_read_and_earlier_file_late_drift() {
    for phase in ["after_read", "before_final"] {
        let (_dir, root) = tree();
        write(&root, "SKILL.md", b"before", 0o644);
        write(&root, "z", b"later file", 0o600);
        let file = root.join("SKILL.md");
        let hits = Rc::new(Cell::new(0));
        let witnessed = hits.clone();
        let _hook = hook(move |actual, path| {
            if actual == phase && (path == "SKILL.md" || phase == "before_final") {
                witnessed.set(witnessed.get() + 1);
                disk::write(&file, b"AFTER!").unwrap();
                disk::set_permissions(&file, disk::Permissions::from_mode(0o600)).unwrap();
            }
        });
        assert!(capture_skill_directory(&root).is_err(), "phase {phase}");
        assert_eq!(hits.get(), 1, "refusal must reach mutation phase {phase}");
    }
}

#[test]
fn directory_detects_final_namespace_empty_directory_and_root_replacement() {
    for kind in 0..3 {
        let (_dir, parent) = tree();
        let root = parent.join("selected");
        disk::create_dir(&root).unwrap();
        write(&root, "SKILL.md", b"safe", 0o644);
        disk::create_dir(root.join("empty")).unwrap();
        let selected = root.clone();
        let hits = Rc::new(Cell::new(0));
        let witnessed = hits.clone();
        let _hook = hook(move |phase, _| {
            if phase == "before_final" {
                witnessed.set(witnessed.get() + 1);
                match kind {
                    0 => disk::rename(selected.join("empty"), selected.join("renamed")).unwrap(),
                    1 => {
                        disk::rename(selected.join("SKILL.md"), selected.join("old")).unwrap();
                        write(&selected, "SKILL.md", b"safe", 0o644);
                    }
                    _ => {
                        disk::rename(&selected, selected.with_file_name("previous")).unwrap();
                        disk::create_dir(&selected).unwrap();
                        write(&selected, "SKILL.md", b"safe", 0o644);
                    }
                }
            }
        });
        assert!(
            capture_skill_directory(&root).is_err(),
            "namespace mutation {kind}"
        );
        assert_eq!(
            hits.get(),
            1,
            "refusal must follow namespace mutation {kind}"
        );
    }
}

#[test]
fn directory_mount_identity_ignores_only_padding_after_required_nul() {
    assert_eq!(
        fs::mount_name(b"/data\0first padding").unwrap(),
        fs::mount_name(b"/data\0other padding").unwrap()
    );
    assert_ne!(
        fs::mount_name(b"/data\0").unwrap(),
        fs::mount_name(b"/different\0").unwrap()
    );
    assert!(fs::mount_name(b"unterminated").is_err());
    assert!(fs::mount_name(b"\0empty").is_err());
}

#[test]
fn directory_xattr_names_allow_only_exact_os_provenance_and_reject_malformed_lists() {
    assert!(fs::validate_xattr_names(b"").is_ok());
    assert_eq!(
        fs::validate_xattr_names(b"com.apple.provenance\0").is_ok(),
        cfg!(target_os = "macos")
    );
    for names in [
        b"com.apple.ResourceFork\0".as_slice(),
        b"com.apple.provenance",
        b"\0",
        b"com.apple.provenance\0\0",
        b"com.apple.provenance\0com.apple.provenance\0",
        b"com.apple.provenance.extra\0",
        b"com.apple.provenance\0com.apple.ResourceFork\0",
        b"user.other\0",
        b"\xff\0",
    ] {
        assert!(fs::validate_xattr_names(names).is_err());
    }
    assert!(fs::validate_xattr_names(&[0; 4097]).is_err());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn directory_rejects_visible_extended_attributes_including_resource_fork() {
    for directory in [false, true] {
        let (_dir, root) = tree();
        write(&root, "SKILL.md", b"safe", 0o644);
        let file = std::fs::File::open(if directory {
            root.clone()
        } else {
            root.join("SKILL.md")
        })
        .unwrap();
        #[cfg(target_os = "macos")]
        let result = unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                c"com.apple.ResourceFork".as_ptr(),
                b"extra".as_ptr().cast(),
                5,
                0,
                0,
            )
        };
        #[cfg(target_os = "linux")]
        let result = unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                c"user.skill-extra".as_ptr(),
                b"extra".as_ptr().cast(),
                5,
                0,
            )
        };
        // Resource forks are file content; a directory uses another visible xattr.
        #[cfg(target_os = "macos")]
        let result = if directory && result != 0 {
            unsafe {
                libc::fsetxattr(
                    file.as_raw_fd(),
                    c"com.codeswitch.test".as_ptr(),
                    b"extra".as_ptr().cast(),
                    5,
                    0,
                    0,
                )
            }
        } else {
            result
        };
        assert_eq!(
            result, 0,
            "fixture must establish actual unsupported metadata"
        );
        assert!(capture_skill_directory(&root).is_err());
    }
}

#[test]
fn directory_scope_validation_fences_original_session_and_selected_project() {
    let (_dir, root) = tree();
    let (_state, state) = tree();
    let service = CoordinatorService::new(Store::open(state.join("state.db"), &[101; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let original = register(&service, &session, &root, "original");
    service
        .skills()
        .validate_scope(&session, &original)
        .unwrap();
    let (_other, other) = tree();
    let current = register(&service, &session, &other, "other");
    assert!(service
        .skills()
        .validate_scope(&session, &original)
        .is_err());
    service.skills().validate_scope(&session, &current).unwrap();
    let restarted = service.begin_execution_lifecycle().unwrap();
    assert!(service.skills().validate_scope(&session, &current).is_err());
    service
        .skills()
        .validate_scope(&restarted, &current)
        .unwrap();
}
