use crate::{ensure_parent, private_file, Error, Result};
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use hkdf::Hkdf;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const HEADER: &[u8; 8] = b"CSBLB001";
const MAX_BLOB_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BlobRef {
    pub hash: String,
    pub size: u64,
}

/// AES-256-GCM blobs with a domain-separated key and random nonce per newly stored object.
pub struct BlobStore {
    root: PathBuf,
    key: Zeroizing<[u8; 32]>,
}

impl BlobStore {
    /// Ensure a native publication cannot mix a database with another
    /// application's blob encryption domain, including a body-free update.
    pub(super) fn validate_application_key(&self, app_key: &[u8; 32]) -> Result<()> {
        use hmac::{Hmac, Mac};
        let mut expected = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(None, app_key)
            .expand(b"CodeSwitchOS/blob/aes256gcm/v1", expected.as_mut())
            .map_err(|_| Error::InvalidKey)?;
        let mut actual_mac = <Hmac<Sha256> as Mac>::new_from_slice(self.key.as_ref())
            .map_err(|_| Error::InvalidKey)?;
        actual_mac.update(b"CodeSwitchOS/archive/blob-key-binding/v1");
        let mut expected_mac = <Hmac<Sha256> as Mac>::new_from_slice(expected.as_ref())
            .map_err(|_| Error::InvalidKey)?;
        expected_mac.update(b"CodeSwitchOS/archive/blob-key-binding/v1");
        expected_mac
            .verify_slice(&actual_mac.finalize().into_bytes())
            .map_err(|_| Error::BlobAuthenticationFailed)
    }

    pub fn open(root: impl AsRef<Path>, app_key: &[u8; 32]) -> Result<Self> {
        let root = root.as_ref();
        if fs::symlink_metadata(root).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return Err(Error::InvalidInput);
        }
        fs::create_dir_all(root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
        }
        let mut key = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(None, app_key)
            .expand(b"CodeSwitchOS/blob/aes256gcm/v1", key.as_mut())
            .map_err(|_| Error::InvalidKey)?;
        Ok(Self {
            root: root.to_path_buf(),
            key,
        })
    }

    /// The caller must screen content before calling this API. Known textual secrets are rejected.
    pub fn put(&self, plaintext: &[u8]) -> Result<BlobRef> {
        if plaintext.len() > MAX_BLOB_BYTES {
            return Err(Error::InvalidInput);
        }
        crate::screen_bytes(plaintext)?;
        let reference = BlobRef {
            hash: hex::encode(Sha256::digest(plaintext)),
            size: plaintext.len() as u64,
        };
        let destination = self.path(&reference)?;
        if destination.exists() {
            self.get(&reference)?;
            return Ok(reference);
        }
        let mut nonce = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref()).map_err(|_| Error::InvalidKey)?;
        let aad = format!("CodeSwitchOS/blob/v1/{}/{}", reference.hash, reference.size);
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| Error::BlobAuthenticationFailed)?;
        ensure_parent(&destination)?;
        let mut temporary = tempfile::NamedTempFile::new_in(&self.root)?;
        temporary.write_all(HEADER)?;
        temporary.write_all(&nonce)?;
        temporary.write_all(&ciphertext)?;
        temporary.as_file().sync_all()?;
        match temporary.persist_noclobber(&destination) {
            Ok(_) => {
                private_file(&destination)?;
                fs::File::open(&self.root)?.sync_all()?;
            }
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                self.get(&reference)?;
            }
            Err(error) => return Err(Error::Io(error.error)),
        }
        Ok(reference)
    }

    pub fn get(&self, reference: &BlobRef) -> Result<Vec<u8>> {
        let path = self.path(reference)?;
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.len() != reference.size + 36 {
            return Err(Error::InvalidInput);
        }
        let mut data = Vec::with_capacity(metadata.len() as usize);
        file.take(reference.size + 37).read_to_end(&mut data)?;
        if data.len() as u64 != reference.size + 36 {
            return Err(Error::BlobAuthenticationFailed);
        }
        if data.len() < 36 || &data[..8] != HEADER {
            return Err(Error::BlobAuthenticationFailed);
        }
        let aad = format!("CodeSwitchOS/blob/v1/{}/{}", reference.hash, reference.size);
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref()).map_err(|_| Error::InvalidKey)?;
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&data[8..20]),
                Payload {
                    msg: &data[20..],
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| Error::BlobAuthenticationFailed)?;
        if plaintext.len() as u64 != reference.size
            || hex::encode(Sha256::digest(&plaintext)) != reference.hash
        {
            return Err(Error::BlobAuthenticationFailed);
        }
        Ok(plaintext)
    }

    fn path(&self, reference: &BlobRef) -> Result<PathBuf> {
        if reference.hash.len() != 64
            || !reference
                .hash
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || reference.size > MAX_BLOB_BYTES as u64
        {
            return Err(Error::InvalidInput);
        }
        Ok(self.root.join(format!("{}.blob", reference.hash)))
    }
}

// Authenticate a complete bounded physical object without creating/chmodding a
// source directory or emitting plaintext. The backup owner holds the source FD.
pub(crate) fn authenticate_backup_ciphertext(
    app_key: &[u8; 32],
    hash: &str,
    data: &[u8],
) -> Result<BlobRef> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || data.len() < 36
        || data.len() > MAX_BLOB_BYTES + 36
        || &data[..8] != HEADER
    {
        return Err(Error::BlobAuthenticationFailed);
    }
    let reference = BlobRef {
        hash: hash.to_owned(),
        size: (data.len() - 36) as u64,
    };
    let mut key = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, app_key)
        .expand(b"CodeSwitchOS/blob/aes256gcm/v1", key.as_mut())
        .map_err(|_| Error::InvalidKey)?;
    let cipher = Aes256Gcm::new_from_slice(key.as_ref()).map_err(|_| Error::InvalidKey)?;
    let aad = format!("CodeSwitchOS/blob/v1/{}/{}", reference.hash, reference.size);
    let plaintext = Zeroizing::new(
        cipher
            .decrypt(
                Nonce::from_slice(&data[8..20]),
                Payload {
                    msg: &data[20..],
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| Error::BlobAuthenticationFailed)?,
    );
    if plaintext.len() as u64 != reference.size || hex::encode(Sha256::digest(&*plaintext)) != hash
    {
        return Err(Error::BlobAuthenticationFailed);
    }
    Ok(reference)
}

#[cfg(unix)]
#[path = "blobs_inventory.rs"]
pub(crate) mod inventory;
