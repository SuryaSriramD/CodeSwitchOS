use super::*;
use std::{fs, os::unix::fs::symlink};
struct Fixture {
    dir: tempfile::TempDir,
    repo: git2::Repository,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        Self { dir, repo }
    }
    fn write(&self, path: &str, bytes: &[u8]) {
        if let Some(parent) = Path::new(path).parent() {
            fs::create_dir_all(self.dir.path().join(parent)).unwrap();
        }
        fs::write(self.dir.path().join(path), bytes).unwrap();
    }
    fn stage(&self, path: &str) {
        let mut index = self.repo.index().unwrap();
        index.add_path(Path::new(path)).unwrap();
        index.write().unwrap();
    }
    fn commit(&self) {
        let mut index = self.repo.index().unwrap();
        let id = index.write_tree().unwrap();
        let tree = self.repo.find_tree(id).unwrap();
        let sig = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let parent = self.repo.head().ok().and_then(|h| h.peel_to_commit().ok());
        let parents: Vec<_> = parent.iter().collect();
        self.repo
            .commit(Some("HEAD"), &sig, &sig, "fixture", &tree, &parents)
            .unwrap();
    }
    fn inspect(&self) -> ProjectDiffInspection {
        inspect_project_diff(self.dir.path()).unwrap()
    }
    fn file(
        &self,
        view: &ProjectDiffInspection,
        path: &str,
        layer: ProjectDiffLayer,
    ) -> ProjectFileDiff {
        let entry = view
            .entries
            .iter()
            .find(|e| e.path == path && e.layer == layer)
            .unwrap();
        inspect_project_file_diff(self.dir.path(), &view.inspection_digest, &entry.id).unwrap()
    }
}
#[test]
fn staged_unstaged_untracked_deletion_and_literal_spaces_are_read_only() {
    let f = Fixture::new();
    for path in ["both.txt", "removed.txt"] {
        f.write(path, b"original\n");
        f.stage(path);
    }
    f.commit();
    f.write("both.txt", b"staged\n");
    f.stage("both.txt");
    f.write("both.txt", b"working\n");
    fs::remove_file(f.dir.path().join("removed.txt")).unwrap();
    f.write(" name with spaces .txt", b"new\n");
    let index = fs::read(f.dir.path().join(".git/index")).unwrap();
    let view = f.inspect();
    assert_eq!(view.total_changes, 4);
    let staged = f
        .file(&view, "both.txt", ProjectDiffLayer::Staged)
        .patch
        .unwrap();
    assert!(staged.contains("-original"));
    assert!(staged.contains("+staged"));
    assert!(!staged.contains("working"));
    let working = f
        .file(&view, "both.txt", ProjectDiffLayer::Working)
        .patch
        .unwrap();
    assert!(working.contains("-staged"));
    assert!(working.contains("+working"));
    assert!(f
        .file(&view, "removed.txt", ProjectDiffLayer::Working)
        .patch
        .unwrap()
        .contains("-original"));
    assert_eq!(
        f.file(&view, " name with spaces .txt", ProjectDiffLayer::Working)
            .entry
            .path,
        " name with spaces .txt"
    );
    assert_eq!(fs::read(f.dir.path().join(".git/index")).unwrap(), index);
    assert_eq!(
        fs::read(f.dir.path().join("both.txt")).unwrap(),
        b"working\n"
    );
    assert!(!f.dir.path().join(".git/index.lock").exists());
}
#[test]
fn exact_renames_pair_but_edited_and_ambiguous_pairs_do_not() {
    let f = Fixture::new();
    f.write("old.txt", b"same\n");
    f.stage("old.txt");
    f.commit();
    fs::rename(f.dir.path().join("old.txt"), f.dir.path().join("new.txt")).unwrap();
    let view = f.inspect();
    assert_eq!(view.entries.len(), 1);
    assert_eq!(view.entries[0].change, ProjectDiffChange::Renamed);
    assert_eq!(view.entries[0].old_path.as_deref(), Some("old.txt"));
    f.write("new.txt", b"edited\n");
    assert_eq!(f.inspect().entries.len(), 2);
    f.write("new.txt", b"same\n");
    f.write("duplicate.txt", b"same\n");
    assert_eq!(f.inspect().entries.len(), 3);
}
#[test]
fn local_ignore_rules_skip_untracked_trees_but_never_hide_tracked_changes() {
    let f = Fixture::new();
    f.write("kept/file.txt", b"old\n");
    f.stage("kept/file.txt");
    f.commit();
    f.write(".gitignore", b"ignored/\nkept/\n*.tmp\n");
    f.write("ignored/nested/a.txt", b"ignored");
    f.write("kept/file.txt", b"changed\n");
    f.write("kept/secret.txt", b"ignored private content");
    f.write("kept/.gitignore", b"!secret.txt\n");
    f.write("a.tmp", b"ignored");
    f.write("sub/.gitignore", b"!a.tmp\n");
    f.write("sub/a.tmp", b"visible\n");
    let view = f.inspect();
    assert!(view.entries.iter().any(|e| e.path == "kept/file.txt"));
    assert!(view.entries.iter().any(|e| e.path == "sub/a.tmp"));
    assert!(!view
        .entries
        .iter()
        .any(|e| e.path == "kept/secret.txt" || e.path == "kept/.gitignore"));
    assert!(!view
        .entries
        .iter()
        .any(|e| e.path.starts_with("ignored/") || e.path == "a.tmp"));
    f.write(".gitignore", b"nothing\n");
    assert!(matches!(
        inspect_project_file_diff(f.dir.path(), &view.inspection_digest, &view.entries[0].id),
        Err(Error::SourceChanged)
    ));
}
#[test]
fn binary_oversized_symlink_and_non_utf8_paths_are_not_text() {
    let f = Fixture::new();
    f.write("binary.bin", b"a\0b");
    f.write("large.txt", &vec![b'x'; 256 * 1024 + 1]);
    let outside = tempfile::NamedTempFile::new().unwrap();
    fs::write(outside.path(), b"outside-secret").unwrap();
    symlink(outside.path(), f.dir.path().join("link")).unwrap();
    let view = f.inspect();
    for (path, kind) in [
        ("binary.bin", ProjectDiffContent::Binary),
        ("large.txt", ProjectDiffContent::TooLarge),
        ("link", ProjectDiffContent::UnsafePath),
    ] {
        let entry = view.entries.iter().find(|e| e.path == path).unwrap();
        assert_eq!(entry.content, kind);
        assert_eq!(f.file(&view, path, ProjectDiffLayer::Working).patch, None);
    }
    // APFS rejects non-UTF8 filenames itself. A Git index can still contain
    // such bytes; validate that raw path evidence is rejected without lossy IDs.
    f.write("valid", b"ok");
    f.stage("valid");
    let mut index = fs::read(f.dir.path().join(".git/index")).unwrap();
    index[12 + 62] = 0xff;
    let end = index.len() - 20;
    let checksum = sha1::Sha1::digest(&index[..end]);
    index[end..].copy_from_slice(&checksum);
    fs::write(f.dir.path().join(".git/index"), index).unwrap();
    assert!(matches!(
        inspect_project_diff(f.dir.path()),
        Err(Error::Integrity)
    ));
}
#[test]
fn changed_head_index_worktree_and_root_invalidate_retained_inspection() {
    let f = Fixture::new();
    f.write("a", b"old\n");
    f.stage("a");
    f.commit();
    f.write("a", b"one\n");
    let view = f.inspect();
    f.write("a", b"two\n");
    assert!(matches!(
        inspect_project_file_diff(f.dir.path(), &view.inspection_digest, &view.entries[0].id),
        Err(Error::SourceChanged)
    ));
    assert!(matches!(
        inspect_with(f.dir.path(), ProjectDiffLimits::default(), || f.stage("a")),
        Err(Error::SourceChanged)
    ));
    assert!(matches!(
        inspect_with(f.dir.path(), ProjectDiffLimits::default(), || f.commit()),
        Err(Error::SourceChanged)
    ));
    f.write("a", b"three\n");
    assert!(matches!(
        inspect_with(f.dir.path(), ProjectDiffLimits::default(), || f
            .write("a", b"four\n")),
        Err(Error::SourceChanged)
    ));
}
#[test]
fn index_conflicts_remain_explicit_without_patch() {
    let f = Fixture::new();
    f.write("conflict", b"base\n");
    f.stage("conflict");
    f.commit();
    let mut index = f.repo.index().unwrap();
    let mut entry = index.get_path(Path::new("conflict"), 0).unwrap();
    index.remove_path(Path::new("conflict")).unwrap();
    entry.flags = (entry.flags & 0x0fff) | (2 << 12);
    index.add(&entry).unwrap();
    index.write().unwrap();
    let view = f.inspect();
    assert_eq!(view.entries[0].content, ProjectDiffContent::Conflicted);
    assert_eq!(
        f.file(&view, "conflict", ProjectDiffLayer::Staged).patch,
        None
    );
}
#[test]
fn unsupported_redirects_and_index_formats_fail_closed() {
    let f = Fixture::new();
    f.write("x", b"x");
    f.stage("x");
    let original = fs::read(f.dir.path().join(".git/index")).unwrap();
    let mut changed = original.clone();
    changed[4..8].copy_from_slice(&4u32.to_be_bytes());
    fs::write(f.dir.path().join(".git/index"), changed).unwrap();
    assert!(matches!(
        inspect_project_diff(f.dir.path()),
        Err(Error::Unsupported(_))
    ));
    fs::write(f.dir.path().join(".git/index"), original).unwrap();
    f.write(".git/objects/info/alternates", b"/outside\n");
    assert!(matches!(
        inspect_project_diff(f.dir.path()),
        Err(Error::Unsupported(_))
    ));
    fs::remove_file(f.dir.path().join(".git/objects/info/alternates")).unwrap();
    f.write(".git/index.lock", b"");
    assert!(matches!(
        inspect_project_diff(f.dir.path()),
        Err(Error::SourceChanged)
    ));
}
#[test]
fn byte_path_and_patch_bounds_are_enforced_and_partial_lists_are_marked() {
    let f = Fixture::new();
    for i in 0..4 {
        f.write(&format!("file-{i}"), b"content\n");
    }
    let limits = ProjectDiffLimits {
        max_changes: 2,
        ..Default::default()
    };
    let view = inspect_with(f.dir.path(), limits, || {}).unwrap();
    assert!(view.truncated);
    assert_eq!(view.total_changes, 4);
    assert_eq!(view.entries.len(), 2);
    assert!(matches!(
        inspect_with(
            f.dir.path(),
            ProjectDiffLimits {
                max_paths: 2,
                ..Default::default()
            },
            || {}
        ),
        Err(Error::SizeLimit)
    ));
    assert!(matches!(
        inspect_with(
            f.dir.path(),
            ProjectDiffLimits {
                max_total_bytes: 5,
                ..Default::default()
            },
            || {}
        ),
        Err(Error::SizeLimit)
    ));
    let entry = &view.entries[0];
    let (p, truncated) = patch(
        entry,
        b"",
        b"long line one\nlong line two\n",
        ProjectDiffLimits {
            max_patch_bytes: 12,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(truncated);
    assert!(p.unwrap().len() <= 12);
}
#[test]
fn external_diff_filters_hooks_and_global_configuration_are_not_consulted() {
    let f = Fixture::new();
    f.write("a.txt", b"old\n");
    f.stage("a.txt");
    f.commit();
    f.write("a.txt", b"new\n");
    f.write(".gitattributes", b"*.txt diff=evil filter=evil\n");
    let mut config = fs::read_to_string(f.dir.path().join(".git/config")).unwrap();
    config.push_str("\n[diff \"evil\"]\n command = /never/run/this\n textconv = /never/run/this\n[filter \"evil\"]\n clean = /never/run/this\n smudge = /never/run/this\n[core]\n excludesfile = /never/read/this\n hooksPath = /never/run/this\n");
    f.write(".git/config", config.as_bytes());
    let view = f.inspect();
    assert!(f
        .file(&view, "a.txt", ProjectDiffLayer::Working)
        .patch
        .unwrap()
        .contains("+new"));
}
#[test]
fn packed_head_refs_and_unborn_branches_are_supported() {
    let f = Fixture::new();
    f.write("a", b"new");
    assert_eq!(f.inspect().head, None);
    f.stage("a");
    f.commit();
    let head = f.repo.head().unwrap();
    let name = head.name().unwrap().to_owned();
    let id = head.target().unwrap();
    drop(head);
    f.write(
        ".git/packed-refs",
        format!("# pack-refs with: peeled fully-peeled sorted\n{id} {name}\n").as_bytes(),
    );
    fs::remove_file(f.dir.path().join(".git").join(&name)).unwrap();
    assert_eq!(f.inspect().head, Some(id.to_string()));
}
#[test]
fn replaced_root_and_symlinked_tracked_parent_fail_or_stay_unavailable() {
    let f = Fixture::new();
    f.write("dir/a", b"old\n");
    f.stage("dir/a");
    f.commit();
    let moved = f.dir.path().with_extension("held-project-diff");
    let observed = inspect_with(f.dir.path(), ProjectDiffLimits::default(), || {
        fs::rename(f.dir.path(), &moved).unwrap();
        fs::create_dir(f.dir.path()).unwrap();
    });
    assert!(matches!(observed, Err(Error::SourceChanged)));
    fs::remove_dir(f.dir.path()).unwrap();
    fs::rename(&moved, f.dir.path()).unwrap();
    fs::remove_dir_all(f.dir.path().join("dir")).unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("a"), b"not project content").unwrap();
    symlink(outside.path(), f.dir.path().join("dir")).unwrap();
    let view = f.inspect();
    let entry = view.entries.iter().find(|e| e.path == "dir/a").unwrap();
    assert_eq!(entry.content, ProjectDiffContent::UnsafePath);
    assert_eq!(entry.change, ProjectDiffChange::Unavailable);
}
#[test]
fn nested_repositories_are_not_walked_and_staged_renames_remain_distinct() {
    let f = Fixture::new();
    f.write("old", b"same\n");
    f.stage("old");
    f.commit();
    fs::rename(f.dir.path().join("old"), f.dir.path().join("new")).unwrap();
    let mut index = f.repo.index().unwrap();
    index.remove_path(Path::new("old")).unwrap();
    index.add_path(Path::new("new")).unwrap();
    index.write().unwrap();
    git2::Repository::init(f.dir.path().join("nested")).unwrap();
    f.write("nested/private.txt", b"do not traverse");
    let view = f.inspect();
    let staged = view.entries.iter().find(|e| e.path == "new").unwrap();
    assert_eq!(staged.layer, ProjectDiffLayer::Staged);
    assert_eq!(staged.change, ProjectDiffChange::Renamed);
    assert!(view
        .entries
        .iter()
        .any(|e| e.path == "nested" && e.content == ProjectDiffContent::UnsafePath));
    assert!(!view.entries.iter().any(|e| e.path.contains("private.txt")));
}
#[test]
fn packed_objects_and_oversized_compressed_metadata_fail_before_object_decoding() {
    let f = Fixture::new();
    f.write("a", b"small object\n");
    f.stage("a");
    f.commit();
    let mut pack = f.repo.packbuilder().unwrap();
    pack.insert_commit(f.repo.head().unwrap().target().unwrap())
        .unwrap();
    pack.write(&f.dir.path().join(".git/objects/pack"), 0)
        .unwrap();
    assert!(matches!(
        inspect_project_diff(f.dir.path()),
        Err(Error::Unsupported(_))
    ));
    let loose = Fixture::new();
    fs::create_dir_all(loose.dir.path().join(".git/objects/00")).unwrap();
    let object = fs::File::create(
        loose
            .dir
            .path()
            .join(".git/objects/00/0000000000000000000000000000000000000000"),
    )
    .unwrap();
    object.set_len(64 * 1024 * 1024 + 1).unwrap();
    assert!(matches!(
        inspect_project_diff(loose.dir.path()),
        Err(Error::SizeLimit)
    ));
}
#[test]
fn case_variant_redirect_and_pack_metadata_are_rejected_before_odb_open() {
    let f = Fixture::new();
    f.write(
        ".git/objects/info/Alternates",
        b"/outside-object-database\n",
    );
    assert!(matches!(
        inspect_project_diff(f.dir.path()),
        Err(Error::Unsupported(_))
    ));
    fs::remove_file(f.dir.path().join(".git/objects/info/Alternates")).unwrap();
    fs::rename(
        f.dir.path().join(".git/objects/pack"),
        f.dir.path().join(".git/objects/PaCk"),
    )
    .unwrap();
    f.write(".git/objects/PaCk/untrusted.PACK", b"not decoded");
    assert!(matches!(
        inspect_project_diff(f.dir.path()),
        Err(Error::Unsupported(_))
    ));
}
