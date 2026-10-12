//! Per-reference physical observations. These are not a complete filesystem
//! inventory, durable presence guarantees, or authority to delete shared data.
use super::*;
use crate::{InventoryResource, InventoryResourceKind};
const BLOB_BYTES: u64 = 8 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Observation {
    resource: Option<InventoryResource>,
    outcome: Outcome,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Outcome {
    SourceUnproven,
    ExternalResource,
    BlobStoreUnavailable,
    BlobOversize,
    BlobMissing,
    BlobAuthenticated,
}
impl Observation {
    pub(super) fn validate(&self) -> Result<()> {
        if let Some(resource) = &self.resource {
            validate_id(&resource.identity)?;
            if !resource
                .identity
                .bytes()
                .all(|v| v.is_ascii_alphanumeric() || b"-_.:".contains(&v))
            {
                return Err(Error::IntegrityFailed);
            }
        }
        match (&self.resource, self.outcome) {
            (None, Outcome::SourceUnproven) => Ok(()),
            (Some(resource), Outcome::ExternalResource)
                if resource.kind != InventoryResourceKind::Blob =>
            {
                Ok(())
            }
            (Some(resource), outcome) if resource.kind == InventoryResourceKind::Blob => {
                let size = resource.bytes.ok_or(Error::IntegrityFailed)?;
                if !hash(&resource.identity)
                    || size > 64 * 1024 * 1024
                    || match outcome {
                        Outcome::BlobOversize => size <= BLOB_BYTES,
                        Outcome::BlobAuthenticated | Outcome::BlobMissing => size > BLOB_BYTES,
                        Outcome::BlobStoreUnavailable => false,
                        _ => true,
                    }
                {
                    return Err(Error::IntegrityFailed);
                }
                Ok(())
            }
            _ => Err(Error::IntegrityFailed),
        }
    }
    pub(super) fn authenticated(&self) -> bool {
        self.outcome == Outcome::BlobAuthenticated
    }
}
pub(super) fn observe(
    key: &[u8; 32],
    blobs: Option<&BlobStore>,
    resource: Option<InventoryResource>,
    b: &mut proof::Budget,
) -> Result<Observation> {
    let outcome = if let Some(resource) = &resource {
        if resource.kind != InventoryResourceKind::Blob {
            Outcome::ExternalResource
        } else if let Some(blobs) = blobs {
            blobs.validate_application_key(key)?;
            let size = resource.bytes.ok_or(Error::IntegrityFailed)?;
            if size > BLOB_BYTES {
                Outcome::BlobOversize
            } else {
                // get() may reserve a larger ciphertext vector for a racing
                // extra byte. Charge ciphertext capacity plus plaintext before
                // opening or allocating. Returned plaintext never enters pages.
                b.add(
                    usize::try_from(size)
                        .map_err(|_| Error::InvalidInput)?
                        .checked_mul(3)
                        .and_then(|n| n.checked_add(1024))
                        .ok_or(Error::InvalidInput)?,
                )?;
                let reference = BlobRef {
                    hash: resource.identity.clone(),
                    size,
                };
                match blobs.get(&reference) {
                    Ok(value) => {
                        let _value = zeroize::Zeroizing::new(value);
                        b.add(0)?;
                        Outcome::BlobAuthenticated
                    }
                    Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                        Outcome::BlobMissing
                    }
                    Err(error) => return Err(error),
                }
            }
        } else {
            Outcome::BlobStoreUnavailable
        }
    } else {
        Outcome::SourceUnproven
    };
    b.add(0)?;
    let observation = Observation { resource, outcome };
    observation.validate()?;
    Ok(observation)
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: [u8; 32] = [247; 32];
    fn run(blobs: Option<&BlobStore>, resource: Option<InventoryResource>) -> Result<Observation> {
        observe(&KEY, blobs, resource, &mut proof::Budget::new())
    }
    #[test]
    fn exact_ciphertext_authentication_and_missing_content_remain_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = BlobStore::open(dir.path(), &KEY).unwrap();
        let body = blobs.put(b"one shared physical object").unwrap();
        let resource = Some(InventoryResource::blob(&body));
        let before = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(
            run(Some(&blobs), resource.clone()).unwrap().outcome,
            Outcome::BlobAuthenticated
        );
        assert_eq!(
            run(None, resource.clone()).unwrap().outcome,
            Outcome::BlobStoreUnavailable
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), before);
        let path = dir.path().join(format!("{}.blob", body.hash));
        let bytes = std::fs::read(&path).unwrap();
        let mut damaged = bytes.clone();
        *damaged.last_mut().unwrap() ^= 1;
        std::fs::write(&path, damaged).unwrap();
        assert!(run(Some(&blobs), resource.clone()).is_err());
        std::fs::write(&path, &bytes).unwrap();
        let wrong = BlobStore::open(dir.path(), &[248; 32]).unwrap();
        assert!(run(Some(&wrong), resource.clone()).is_err());
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            run(Some(&blobs), resource).unwrap().outcome,
            Outcome::BlobMissing
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), before - 1);
    }
    #[test]
    fn unsupported_and_unproven_resources_are_explicit_blockers() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = BlobStore::open(dir.path(), &KEY).unwrap();
        assert_eq!(
            run(Some(&blobs), None).unwrap().outcome,
            Outcome::SourceUnproven
        );
        let large = InventoryResource::blob(&BlobRef {
            hash: "a".repeat(64),
            size: BLOB_BYTES + 1,
        });
        assert_eq!(
            run(Some(&blobs), Some(large)).unwrap().outcome,
            Outcome::BlobOversize
        );
        let external = InventoryResource {
            kind: InventoryResourceKind::OriginalRepository,
            identity: "repository".into(),
            bytes: None,
        };
        assert_eq!(
            run(Some(&blobs), Some(external)).unwrap().outcome,
            Outcome::ExternalResource
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
    #[test]
    fn maximum_ordinary_body_is_charged_before_each_physical_read() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = BlobStore::open(dir.path(), &KEY).unwrap();
        let body = blobs.put(&vec![b'x'; BLOB_BYTES as usize]).unwrap();
        let mut budget = proof::Budget::new();
        assert!(observe(
            &KEY,
            Some(&blobs),
            Some(InventoryResource::blob(&body)),
            &mut budget
        )
        .unwrap()
        .authenticated());
        assert!(budget.spent() >= 3 * BLOB_BYTES as usize);
        assert!(observe(
            &KEY,
            Some(&blobs),
            Some(InventoryResource::blob(&body)),
            &mut budget
        )
        .is_err());
        assert_eq!(blobs.get(&body).unwrap().len(), BLOB_BYTES as usize);
    }
    #[cfg(unix)]
    #[test]
    fn symlinked_blob_is_not_authenticated_or_followed() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = BlobStore::open(dir.path(), &KEY).unwrap();
        let body = blobs.put(b"do not follow blob links").unwrap();
        let path = dir.path().join(format!("{}.blob", body.hash));
        let moved = dir.path().join("retained-ciphertext");
        std::fs::rename(&path, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &path).unwrap();
        assert!(run(Some(&blobs), Some(InventoryResource::blob(&body))).is_err());
        assert!(moved.exists());
    }
}
