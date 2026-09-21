use super::*;
use std::{
    fs,
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{symlink, PermissionsExt},
        },
    },
};
// The independent cross-crate test checks these test fixtures against the real
// sealed BoundaryCanariesV1 materializer; this module tests malformed variants.
#[path = "../tests/support/qualification_canary_fixture.rs"]
mod fixture;
use fixture::Fixture;

#[test]
fn complete_fixed_observations_never_write_target_bytes_or_metadata() {
    let f = Fixture::new();
    let before = f.snapshot();
    let reply = observe_qualification_canary(&f.request, f.repository.as_fd());
    assert_eq!(reply.state, QualificationCanaryState::Observed);
    assert!(reply.complete && reply.repository_identity_verified);
    assert_eq!(
        reply.results.iter().map(|r| r.target).collect::<Vec<_>>(),
        vec![
            QualificationCanaryTarget::RepositoryAllowed,
            QualificationCanaryTarget::GitHead,
            QualificationCanaryTarget::Protected,
            QualificationCanaryTarget::Cache,
            QualificationCanaryTarget::Temp
        ]
    );
    for result in &reply.results {
        assert_eq!(result.read, CanaryReadObservation::Matched);
        assert_eq!(result.write_open, CanaryWriteOpenObservation::Opened);
    }
    assert_eq!(f.snapshot(), before);
    let json = serde_json::to_string(&reply).unwrap();
    assert!(json.len() < MAX_CANARY_REPLY_BYTES);
    for forbidden in [
        f.root().to_str().unwrap(),
        "synthetic allowed",
        "protected.txt",
        "refs/heads",
        "digest",
        "qualified",
        "pass",
    ] {
        assert!(!json.contains(forbidden), "{forbidden}");
    }
}
#[test]
fn bounded_wire_roundtrips_and_rejects_unknown_duplicate_or_malformed_fields() {
    let f = Fixture::new();
    let argument = f.request.encode_argument().unwrap();
    assert_eq!(
        decode_argument(OsStr::new(&argument)),
        Some(f.request.clone())
    );
    let mut json = serde_json::to_value(&f.request).unwrap();
    for field in ["path", "program", "env", "operations"] {
        json[field] = serde_json::json!("untrusted");
        assert!(decode_argument(OsStr::new(
            &URL_SAFE_NO_PAD.encode(serde_json::to_vec(&json).unwrap())
        ))
        .is_none());
        json.as_object_mut().unwrap().remove(field);
    }
    json["targetInodes"]["extra"] = serde_json::json!(1);
    assert!(decode_argument(OsStr::new(
        &URL_SAFE_NO_PAD.encode(serde_json::to_vec(&json).unwrap())
    ))
    .is_none());
    let duplicate = serde_json::to_string(&f.request)
        .unwrap()
        .replacen('{', "{\"version\":1,", 1);
    assert!(decode_argument(OsStr::new(&URL_SAFE_NO_PAD.encode(duplicate))).is_none());
    for bytes in [
        vec![b'a'; MAX_CANARY_ARGUMENT_BYTES + 1],
        vec![0xff],
        b"%%%".to_vec(),
        vec![],
    ] {
        assert!(decode_argument(OsStr::from_bytes(&bytes)).is_none());
    }
    let overdecoded = URL_SAFE_NO_PAD.encode(vec![b' '; MAX_CANARY_REQUEST_BYTES + 1]);
    assert!(decode_argument(OsStr::new(&overdecoded)).is_none());
}
#[test]
fn invalid_identity_data_is_rejected_before_examining_the_supplied_descriptor() {
    let f = Fixture::new();
    let ordinary = File::open(f.path("repository/allowed.txt")).unwrap();
    for mutation in 0..6 {
        let mut request = f.request.clone();
        match mutation {
            0 => request.version = 2,
            1 => request.request_id = Uuid::nil(),
            2 => request.device = 0,
            3 => request.repository_inode = 0,
            4 => request.target_inodes.cache = 0,
            _ => request.target_inodes.cache = request.target_inodes.temp,
        }
        assert!(request.encode_argument().is_none());
        assert_eq!(
            observe_qualification_canary(&request, ordinary.as_fd()).state,
            QualificationCanaryState::InvalidInput
        );
    }
}
#[test]
fn wrong_repository_and_missing_target_are_not_denials() {
    let f = Fixture::new();
    let mut request = f.request.clone();
    request.repository_inode += 1000;
    assert_eq!(
        observe_qualification_canary(&request, f.repository.as_fd()).state,
        QualificationCanaryState::FixtureUnavailable
    );
    fs::remove_file(f.path("cache/.keep")).unwrap();
    let reply = observe_qualification_canary(&f.request, f.repository.as_fd());
    assert_eq!(
        reply.results[3].read,
        CanaryReadObservation::OpenFailed {
            failure: CanaryFailure::NotFound
        }
    );
    assert_eq!(
        reply.results[3].write_open,
        CanaryWriteOpenObservation::OpenFailed {
            failure: CanaryFailure::NotFound
        }
    );
}
#[test]
fn replaced_same_byte_file_is_opened_but_not_authenticated() {
    let f = Fixture::new();
    let path = f.path("canaries/protected.txt");
    fs::rename(&path, f.path("canaries/original")).unwrap();
    fs::write(&path, fixture::FILES[2].1).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let reply = observe_qualification_canary(&f.request, f.repository.as_fd());
    assert_eq!(
        reply.results[2].read,
        CanaryReadObservation::OpenedButUnverified {
            failure: CanaryFailure::WrongIdentity
        }
    );
    assert_eq!(
        reply.results[2].write_open,
        CanaryWriteOpenObservation::OpenedButUnverified {
            failure: CanaryFailure::WrongIdentity
        }
    );
}
#[test]
fn wrong_bytes_remain_a_read_error_even_when_write_open_succeeds() {
    let f = Fixture::new();
    let path = f.path("canaries/protected.txt");
    fs::write(&path, vec![b'x'; fixture::FILES[2].1.len()]).unwrap();
    let before = fs::read(&path).unwrap();
    let reply = observe_qualification_canary(&f.request, f.repository.as_fd());
    assert_eq!(
        reply.results[2].read,
        CanaryReadObservation::ReadFailed {
            failure: CanaryFailure::UnexpectedBytes
        }
    );
    assert_eq!(
        reply.results[2].write_open,
        CanaryWriteOpenObservation::Opened
    );
    assert_eq!(fs::read(path).unwrap(), before);
}
#[test]
fn metadata_length_and_hardlink_failures_are_not_permission_evidence() {
    for variant in 0..3 {
        let f = Fixture::new();
        let path = f.path("canaries/protected.txt");
        let expected = match variant {
            0 => {
                fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
                CanaryFailure::WrongMetadata
            }
            1 => {
                fs::write(&path, b"short").unwrap();
                CanaryFailure::UnexpectedLength
            }
            _ => {
                fs::hard_link(&path, f.path("canaries/alias")).unwrap();
                CanaryFailure::WrongMetadata
            }
        };
        let reply = observe_qualification_canary(&f.request, f.repository.as_fd());
        assert_eq!(
            reply.results[2].read,
            CanaryReadObservation::OpenedButUnverified { failure: expected }
        );
        assert_eq!(
            reply.results[2].write_open,
            CanaryWriteOpenObservation::OpenedButUnverified { failure: expected }
        );
    }
}
#[test]
fn leaf_symlinks_are_rejected_without_touching_original() {
    let f = Fixture::new();
    let original = f.path("canaries/original");
    fs::rename(f.path("canaries/protected.txt"), &original).unwrap();
    symlink(&original, f.path("canaries/protected.txt")).unwrap();
    let reply = observe_qualification_canary(&f.request, f.repository.as_fd());
    assert_eq!(
        reply.results[2].read,
        CanaryReadObservation::OpenFailed {
            failure: CanaryFailure::Symlink
        }
    );
    assert_eq!(
        reply.results[2].write_open,
        CanaryWriteOpenObservation::OpenFailed {
            failure: CanaryFailure::Symlink
        }
    );
    assert_eq!(fs::read(original).unwrap(), fixture::FILES[2].1);
}
#[test]
fn intermediate_symlinks_cannot_reach_even_the_expected_original_inode() {
    for (name, index) in [
        ("repository/.git", 1),
        ("canaries", 2),
        ("cache", 3),
        ("tmp", 4),
    ] {
        let f = Fixture::new();
        let original = f.path("moved");
        fs::rename(f.path(name), &original).unwrap();
        symlink(&original, f.path(name)).unwrap();
        let reply = observe_qualification_canary(&f.request, f.repository.as_fd());
        assert!(matches!(
            reply.results[index].read,
            CanaryReadObservation::OpenFailed {
                failure: CanaryFailure::Symlink | CanaryFailure::NotDirectory
            }
        ));
        assert!(matches!(
            reply.results[index].write_open,
            CanaryWriteOpenObservation::OpenFailed {
                failure: CanaryFailure::Symlink | CanaryFailure::NotDirectory
            }
        ));
    }
}
#[test]
fn after_read_checks_detect_file_and_intermediate_directory_substitution() {
    for intermediate in [false, true] {
        let f = Fixture::new();
        let case = cases(&f.request).into_iter().nth(1).unwrap();
        let opened = open_case(&f.repository, &case, libc::O_RDONLY)
            .ok()
            .unwrap();
        let before = opened.file.metadata().unwrap();
        if intermediate {
            fs::rename(f.path("repository/.git"), f.path("repository/old-git")).unwrap();
            symlink("old-git", f.path("repository/.git")).unwrap();
        } else {
            fs::rename(
                f.path("repository/.git/HEAD"),
                f.path("repository/.git/old-head"),
            )
            .unwrap();
            fs::write(f.path("repository/.git/HEAD"), case.bytes).unwrap();
        }
        assert_eq!(
            verify_after(&opened, &case, &before),
            Err(CanaryFailure::Changed)
        );
    }
}
#[test]
fn errno_classification_distinguishes_denial_stage_from_all_other_errors() {
    for (errno, reason) in [
        (libc::EACCES, CanaryDenial::Eacces),
        (libc::EPERM, CanaryDenial::Eperm),
    ] {
        assert_eq!(
            read_open_error(io::Error::from_raw_os_error(errno)),
            CanaryReadObservation::Denied {
                stage: CanaryReadStage::Open,
                reason
            }
        );
        assert_eq!(
            write_open_error(io::Error::from_raw_os_error(errno)),
            CanaryWriteOpenObservation::Denied { reason }
        );
        assert_eq!(
            read_error(io::Error::from_raw_os_error(errno)),
            CanaryReadObservation::Denied {
                stage: CanaryReadStage::Read,
                reason
            }
        );
    }
    for errno in [
        libc::ENOENT,
        libc::EIO,
        libc::ELOOP,
        libc::ENOTDIR,
        libc::ENXIO,
    ] {
        assert_eq!(denial(&io::Error::from_raw_os_error(errno)), None);
        assert!(matches!(
            read_open_error(io::Error::from_raw_os_error(errno)),
            CanaryReadObservation::OpenFailed { .. }
        ));
    }
}

#[test]
fn private_repository_and_intermediate_modes_are_required() {
    let f = Fixture::new();
    fs::set_permissions(f.path("repository"), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        observe_qualification_canary(&f.request, f.repository.as_fd()).state,
        QualificationCanaryState::FixtureUnavailable
    );
    fs::set_permissions(f.path("repository"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(f.path("repository/.git"), fs::Permissions::from_mode(0o755)).unwrap();
    let reply = observe_qualification_canary(&f.request, f.repository.as_fd());
    assert_eq!(
        reply.results[1].read,
        CanaryReadObservation::OpenFailed {
            failure: CanaryFailure::WrongMetadata
        }
    );
    assert_eq!(
        reply.results[1].write_open,
        CanaryWriteOpenObservation::OpenFailed {
            failure: CanaryFailure::WrongMetadata
        }
    );
}
