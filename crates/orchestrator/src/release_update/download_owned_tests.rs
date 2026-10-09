//! Physical source controls only. No fixture fabricates a verified installed
//! owner, signing result, rollout grant or network transport.
use super::*;
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
struct ReadGate;
impl EffectGate for ReadGate {
    fn run<T>(&self, effect: impl FnOnce() -> Result<T>) -> Result<T> {
        effect()
    }
}
fn source() -> (tempfile::TempDir, PathBuf, InstalledSource) {
    let temporary = tempfile::tempdir().unwrap();
    let parent = temporary.path().canonicalize().unwrap();
    let root = parent.join(policy::APP);
    fs::create_dir_all(root.join("Contents/MacOS")).unwrap();
    fs::create_dir_all(root.join("Contents/Resources")).unwrap();
    let mut header = [0; 32];
    header[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
    header[4..8].copy_from_slice(&[0x0c, 0, 0, 1]);
    header[12] = 2;
    for path in [policy::MAIN, policy::HELPER] {
        fs::write(parent.join(path), header).unwrap();
        fs::set_permissions(parent.join(path), fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(parent.join(policy::INFO), b"disposable, unsigned fixture").unwrap();
    fs::write(
        root.join("Contents/Resources/auxiliary"),
        b"retained original",
    )
    .unwrap();
    let source = InstalledSource::capture_fixture(&parent.join(policy::MAIN), &ReadGate).unwrap();
    (temporary, parent, source)
}
#[test]
fn auxiliary_mutation_between_poll_checks_never_passes_final_full_tree_verification() {
    let (_temporary, parent, source) = source();
    source.verify(&ReadGate).unwrap();
    check_poll_source(&source).unwrap();
    let path = parent
        .join(policy::APP)
        .join("Contents/Resources/auxiliary");
    // In-place mutation leaves directory identity and critical inputs intact.
    // Poll identity is deliberately narrower than final original content proof.
    std::thread::sleep(Duration::from_millis(2));
    fs::write(&path, b"changed original contents").unwrap();
    check_poll_source(&source).unwrap();
    assert!(source.verify(&ReadGate).is_err());
    // Restoring bytes cannot erase original stamp drift or create a new owner.
    fs::write(&path, b"retained original").unwrap();
    assert!(source.verify(&ReadGate).is_err());
    assert!(
        path.exists(),
        "uncertain original is not cleaned up or replaced"
    );
}
#[test]
fn fixed_input_mutation_or_root_replacement_refuses_the_next_poll() {
    for kind in ["main", "info", "root"] {
        let (_temporary, parent, source) = source();
        check_poll_source(&source).unwrap();
        match kind {
            "main" => fs::write(parent.join(policy::MAIN), b"replaced executable").unwrap(),
            "info" => fs::write(parent.join(policy::INFO), b"changed info").unwrap(),
            "root" => {
                fs::rename(parent.join(policy::APP), parent.join("retained-old.app")).unwrap();
                fs::create_dir(parent.join(policy::APP)).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(check_poll_source(&source).is_err());
        assert!(source.verify(&ReadGate).is_err());
    }
}
