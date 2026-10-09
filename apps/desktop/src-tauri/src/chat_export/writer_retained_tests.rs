//! Exact disposable output descriptors retained across post-create failures.
use super::*;
fn plain(effect: &mut dyn FnMut() -> Result<()>) -> Result<()> {
    effect()
}
fn directory() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}
fn path(dir: &tempfile::TempDir, name: &str) -> PathBuf {
    dir.path().canonicalize().unwrap().join(name)
}
fn held(slot: &RetainedOutput) -> (&Destination, &File) {
    match slot {
        RetainedOutput::Creating {
            destination,
            file: Some(file),
            ..
        } => (destination, file),
        RetainedOutput::Ready(writer) => (&writer.destination, &writer.file),
        _ => panic!("lost original created descriptor"),
    }
}
#[test]
fn failed_and_panicked_postcreate_steps_retain_original_fd_and_ancestor() {
    for panic in [false, true] {
        let dir = directory();
        let chosen = path(&dir, "original.tar");
        let mut slot = RetainedOutput::default();
        let mut original = None;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            slot.create_with_hook(Destination::open(&chosen).unwrap(), &mut plain, |file| {
                let meta = file.metadata().unwrap();
                original = Some((meta.dev(), meta.ino()));
                assert!(!panic, "lost original after exclusive creation");
                Err("synthetic post-create failure".into())
            })
        }));
        if panic {
            assert!(result.is_err());
        } else {
            assert!(result.unwrap().is_err());
        }
        let (destination, file) = held(&slot);
        let meta = file.metadata().unwrap();
        assert_eq!(original, Some((meta.dev(), meta.ino())));
        assert_eq!(destination.parent_path, dir.path().canonicalize().unwrap());
        assert_eq!(destination.name(), "original.tar");
        assert_eq!(std::fs::metadata(&chosen).unwrap().ino(), meta.ino());
        assert_eq!(slot.observation(), (true, true, 0));
        assert!(slot
            .create(
                Destination::open(&path(&dir, "new.tar")).unwrap(),
                &mut plain
            )
            .is_err());
        assert!(!path(&dir, "new.tar").exists());
        assert_eq!(held(&slot).1.metadata().unwrap().ino(), meta.ino());
    }
}
#[test]
fn final_identity_failure_keeps_original_fd_after_visible_path_replacement() {
    let dir = directory();
    let chosen = path(&dir, "original.tar");
    let moved = path(&dir, "retained.tar");
    let mut slot = RetainedOutput::default();
    assert!(slot
        .create_with_hook(Destination::open(&chosen).unwrap(), &mut plain, |file| {
            let inode = file.metadata().unwrap().ino();
            std::fs::rename(&chosen, &moved).unwrap();
            std::fs::write(&chosen, b"foreign").unwrap();
            assert_eq!(std::fs::metadata(&moved).unwrap().ino(), inode);
            Ok(())
        })
        .is_err());
    let (destination, file) = held(&slot);
    assert_eq!(destination.name(), "original.tar");
    assert_eq!(
        file.metadata().unwrap().ino(),
        std::fs::metadata(&moved).unwrap().ino()
    );
    assert_ne!(
        file.metadata().unwrap().ino(),
        std::fs::metadata(&chosen).unwrap().ino()
    );
    assert_eq!(std::fs::read(&chosen).unwrap(), b"foreign");
    assert!(slot
        .writer()
        .unwrap()
        .write_member("part.jsonl", "events", b"{}\n", &mut plain)
        .is_err());
    assert_eq!(std::fs::metadata(&moved).unwrap().len(), 0);
}
#[test]
fn refused_or_reentered_fence_cannot_create_a_second_original() {
    let dir = directory();
    let chosen = path(&dir, "original.tar");
    let mut slot = RetainedOutput::default();
    assert!(slot
        .create(Destination::open(&chosen).unwrap(), &mut |_effect| Err(
            "closed".into()
        ))
        .is_err());
    assert_eq!(slot.observation(), (true, false, 0));
    assert!(!chosen.exists());
    assert!(slot
        .create(Destination::open(&chosen).unwrap(), &mut plain)
        .is_err());
    let mut original = RetainedOutput::default();
    let mut repeats = |effect: &mut dyn FnMut() -> Result<()>| {
        effect()?;
        effect()
    };
    assert!(original
        .create(Destination::open(&chosen).unwrap(), &mut repeats)
        .is_err());
    assert_eq!(original.observation(), (true, true, 0));
    let inode = held(&original).1.metadata().unwrap().ino();
    assert!(original
        .create(Destination::open(&chosen).unwrap(), &mut plain)
        .is_err());
    assert_eq!(held(&original).1.metadata().unwrap().ino(), inode);
}
#[test]
fn failed_bounded_write_retains_exact_descriptor_partial_progress_and_no_new_file() {
    let dir = directory();
    let chosen = path(&dir, "partial.tar");
    let mut slot = RetainedOutput::default();
    slot.create(Destination::open(&chosen).unwrap(), &mut plain)
        .unwrap();
    let inode = held(&slot).1.metadata().unwrap().ino();
    let mut calls = 0;
    let mut fence = |effect: &mut dyn FnMut() -> Result<()>| {
        calls += 1;
        if calls == 2 {
            return Err("original lifecycle closed".into());
        }
        effect()
    };
    assert!(slot
        .writer()
        .unwrap()
        .write_member("part.jsonl", "events", b"{}\n", &mut fence)
        .is_err());
    assert_eq!(slot.progress().written_bytes, TAR_BLOCK as u64);
    assert_eq!(std::fs::metadata(&chosen).unwrap().len(), TAR_BLOCK as u64);
    assert_eq!(held(&slot).1.metadata().unwrap().ino(), inode);
    assert!(slot
        .create(
            Destination::open(&path(&dir, "again.tar")).unwrap(),
            &mut plain
        )
        .is_err());
    assert!(!path(&dir, "again.tar").exists());
}
