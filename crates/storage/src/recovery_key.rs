//! Portable wrapping of the application encryption key. Credentials belonging to
//! providers are not accessed. Passwords/keys never appear in errors or metadata.
use crate::{BackupError, BackupResult};
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::RngCore;
use zeroize::Zeroizing;
const HEADER: &[u8; 8] = b"CSKEY001";
const SIZE: usize = 8 + 16 + 12 + 32 + 16;
fn derive(passphrase: &[u8], salt: &[u8]) -> BackupResult<Zeroizing<[u8; 32]>> {
    if !(12..=1024).contains(&passphrase.len()) {
        return Err(BackupError::InvalidPackage);
    }
    let params = Params::new(65536, 3, 1, Some(32)).map_err(|_| BackupError::InvalidPackage)?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase, salt, key.as_mut())
        .map_err(|_| BackupError::InvalidPackage)?;
    Ok(key)
}
pub fn wrap_recovery_key(application_key: &[u8; 32], passphrase: &[u8]) -> BackupResult<Vec<u8>> {
    let mut salt = [0; 16];
    let mut nonce = [0; 12];
    rand::rngs::OsRng
        .try_fill_bytes(&mut salt)
        .map_err(|_| BackupError::InvalidPackage)?;
    rand::rngs::OsRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| BackupError::InvalidPackage)?;
    let key = derive(passphrase, &salt)?;
    let cipher =
        Aes256Gcm::new_from_slice(key.as_ref()).map_err(|_| BackupError::InvalidPackage)?;
    let mut bytes = Vec::with_capacity(SIZE);
    bytes.extend(HEADER);
    bytes.extend(salt);
    bytes.extend(nonce);
    let encrypted = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: application_key,
                aad: &bytes[..24],
            },
        )
        .map_err(|_| BackupError::InvalidPackage)?;
    bytes.extend(encrypted);
    Ok(bytes)
}
pub fn unwrap_recovery_key(bytes: &[u8], passphrase: &[u8]) -> BackupResult<Zeroizing<[u8; 32]>> {
    if bytes.len() != SIZE || &bytes[..8] != HEADER {
        return Err(BackupError::InvalidPackage);
    }
    let key = derive(passphrase, &bytes[8..24])?;
    let cipher =
        Aes256Gcm::new_from_slice(key.as_ref()).map_err(|_| BackupError::InvalidPackage)?;
    let decrypted = Zeroizing::new(
        cipher
            .decrypt(
                Nonce::from_slice(&bytes[24..36]),
                Payload {
                    msg: &bytes[36..],
                    aad: &bytes[..24],
                },
            )
            .map_err(|_| BackupError::InvalidPackage)?,
    );
    let key: [u8; 32] = decrypted
        .as_slice()
        .try_into()
        .map_err(|_| BackupError::InvalidPackage)?;
    Ok(Zeroizing::new(key))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_rejects_wrong_password_tampering_and_plaintext_export() {
        let key = [91; 32];
        let secret = b"a long fixture passphrase";
        let bytes = wrap_recovery_key(&key, secret).unwrap();
        assert!(!bytes.windows(32).any(|v| v == key));
        assert_eq!(*unwrap_recovery_key(&bytes, secret).unwrap(), key);
        assert!(unwrap_recovery_key(&bytes, b"wrong fixture passphrase").is_err());
        let mut damaged = bytes;
        damaged[60] ^= 1;
        assert!(unwrap_recovery_key(&damaged, secret).is_err());
    }
    #[test]
    fn fixed_resource_parameters_and_minimum_password_are_enforced() {
        assert!(wrap_recovery_key(&[0; 32], b"short").is_err());
        assert!(unwrap_recovery_key(&vec![0; 4096], b"long fixture passphrase").is_err());
    }
}
