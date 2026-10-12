use super::*;
use std::os::unix::{ffi::OsStrExt, fs::symlink};
const KEY: [u8; 32] = [236; 32];
fn collect(blobs: &BlobStore) -> Vec<Entry> {
    let mut inventory = blobs.open_inventory(&KEY).unwrap();
    let binding = inventory.binding().unwrap();
    let mut result = vec![];
    for _ in 0..32 {
        let Some(entry) = inventory.next(&KEY, &mut |_| Ok(())).unwrap() else {
            assert_eq!(inventory.binding().unwrap(), binding);
            assert!(inventory.next(&KEY, &mut |_| Ok(())).is_err());
            return result;
        };
        entry.validate().unwrap();
        result.push(entry);
    }
    panic!("bounded fixture did not reach directory end")
}
#[test]
fn authenticated_damaged_oversize_and_unknown_entries_are_separate_protected_observations() {
    let dir = tempfile::tempdir().unwrap();
    let blobs = BlobStore::open(dir.path(), &KEY).unwrap();
    let good = blobs.put(b"an actual unreferenced blob").unwrap();
    let damaged = blobs.put(b"a damaged physical envelope").unwrap();
    let damaged_path = blobs.path(&damaged).unwrap();
    let mut bytes = fs::read(&damaged_path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&damaged_path, &bytes).unwrap();
    fs::write(dir.path().join(format!("{}.blob", "a".repeat(64))), b"bad").unwrap();
    let large = dir.path().join(format!("{}.blob", "b".repeat(64)));
    File::create(&large)
        .unwrap()
        .set_len(INSPECT_BYTES + 37)
        .unwrap();
    fs::write(dir.path().join("not-a-canonical-blob"), b"opaque file").unwrap();
    let entries = collect(&blobs);
    assert_eq!(entries.len(), 5);
    for outcome in [
        Outcome::Authenticated,
        Outcome::AuthenticationFailed,
        Outcome::MalformedEnvelope,
        Outcome::Oversize,
        Outcome::UnrecognizedName,
    ] {
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.outcome == outcome)
                .count(),
            1
        );
    }
    assert_eq!(
        entries
            .iter()
            .find(|entry| entry.outcome == Outcome::Authenticated)
            .unwrap()
            .reference
            .as_ref(),
        Some(&good)
    );
    assert_eq!(fs::read(damaged_path).unwrap(), bytes);
    assert_eq!(fs::metadata(large).unwrap().len(), INSPECT_BYTES + 37);
    assert_eq!(blobs.get(&good).unwrap(), b"an actual unreferenced blob");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 5);
}
#[test]
fn links_directories_and_pipes_never_become_authenticated_content_reads() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("blobs");
    let blobs = BlobStore::open(&root, &KEY).unwrap();
    let good = blobs.put(b"shared hard link remains protected").unwrap();
    fs::hard_link(
        blobs.path(&good).unwrap(),
        root.join(format!("{}.blob", "a".repeat(64))),
    )
    .unwrap();
    let target = dir.path().join("outside");
    fs::write(&target, b"must never follow this target").unwrap();
    symlink(&target, root.join(format!("{}.blob", "b".repeat(64)))).unwrap();
    fs::create_dir(root.join(format!("{}.blob", "c".repeat(64)))).unwrap();
    let pipe = root.join(format!("{}.blob", "d".repeat(64)));
    let name = CString::new(pipe.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let entries = collect(&blobs);
    assert_eq!(entries.len(), 5);
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.outcome == Outcome::LinkedOrForeign)
            .count(),
        2
    );
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.outcome == Outcome::UnsupportedEntry)
            .count(),
        3
    );
    assert_eq!(fs::read(target).unwrap(), b"must never follow this target");
    assert_eq!(fs::metadata(blobs.path(&good).unwrap()).unwrap().nlink(), 2);
}
#[test]
fn wrong_key_directory_replacement_and_intervening_entry_creation_refuse() {
    for replacement in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("blobs");
        let blobs = BlobStore::open(&root, &KEY).unwrap();
        blobs.put(b"frozen directory").unwrap();
        assert!(blobs.open_inventory(&[237; 32]).is_err());
        let mut inventory = blobs.open_inventory(&KEY).unwrap();
        if replacement {
            fs::rename(&root, dir.path().join("retained-original")).unwrap();
            fs::create_dir(&root).unwrap();
        } else {
            fs::write(root.join("new-entry"), b"intervening file").unwrap();
        }
        assert!(inventory.binding().is_err());
        assert!(inventory.next(&KEY, &mut |_| Ok(())).is_err());
    }
}
#[test]
fn precharge_and_in_place_drift_refuse_before_publication() {
    for drift in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let blobs = BlobStore::open(dir.path(), &KEY).unwrap();
        let reference = blobs.put(&vec![b'x'; 4096]).unwrap();
        let path = blobs.path(&reference).unwrap();
        let original = fs::read(&path).unwrap();
        let mut inventory = blobs.open_inventory(&KEY).unwrap();
        let mut charged = 0;
        assert!(inventory
            .next(&KEY, &mut |n| {
                charged += n;
                if n > 1024 {
                    if !drift {
                        return Err(Error::InvalidInput);
                    }
                    let mut altered = original.clone();
                    altered[20] ^= 1;
                    fs::write(&path, altered)?;
                }
                Ok(())
            })
            .is_err());
        assert!(charged >= 3 * original.len());
        if !drift {
            assert_eq!(fs::read(path).unwrap(), original);
        }
    }
}
