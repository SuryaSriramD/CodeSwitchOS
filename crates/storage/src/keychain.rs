use crate::{Error, Result};

/// Retrieve an app-owned key. Never creates a replacement key for an existing database.
/// Uses Security.framework directly; no `security` subprocess, arguments, or stdout secrets.
#[cfg(target_os = "macos")]
pub fn app_key(service: &str, account: &str, create_if_missing: bool) -> Result<[u8; 32]> {
    use rand::RngCore;
    use security_framework::passwords::{get_generic_password, set_generic_password};
    use std::sync::Mutex;
    use zeroize::Zeroizing;
    // Serialize initialization inside this process. The host must also enforce its application lock.
    static KEY_ACCESS: Mutex<()> = Mutex::new(());
    let _guard = KEY_ACCESS.lock().map_err(|_| Error::LockPoisoned)?;
    match get_generic_password(service, account) {
        Ok(value) => {
            let value = Zeroizing::new(value);
            value.as_slice().try_into().map_err(|_| Error::InvalidKey)
        }
        Err(error) if error.code() == -25300 && create_if_missing => {
            let mut key = Zeroizing::new([0u8; 32]);
            rand::rngs::OsRng.fill_bytes(key.as_mut());
            set_generic_password(service, account, key.as_ref())
                .map_err(|error| Error::Keychain(error.code()))?;
            Ok(*key)
        }
        Err(error) if error.code() == -25300 => Err(Error::KeyMissing),
        Err(error) => Err(Error::Keychain(error.code())),
    }
}

#[cfg(not(target_os = "macos"))]
pub fn app_key(_service: &str, _account: &str, _create_if_missing: bool) -> Result<[u8; 32]> {
    Err(Error::KeychainUnavailable)
}
