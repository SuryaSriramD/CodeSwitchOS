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

/// Installs only a missing recovered key. SecItemAdd deliberately never falls
/// back to SecItemUpdate; a concurrent or existing different key is preserved.
#[cfg(target_os = "macos")]
pub fn install_recovered_app_key(service: &str, account: &str, key: &[u8; 32]) -> Result<()> {
    use core_foundation::{
        base::TCFType, data::CFData, dictionary::CFDictionary, string::CFString,
    };
    use security_framework::passwords::get_generic_password;
    use security_framework_sys::{
        item::{
            kSecAttrAccount, kSecAttrService, kSecClass, kSecClassGenericPassword, kSecValueData,
        },
        keychain_item::SecItemAdd,
    };
    use zeroize::Zeroizing;
    let check = || -> Result<()> {
        let saved = Zeroizing::new(
            get_generic_password(service, account).map_err(|e| Error::Keychain(e.code()))?,
        );
        if saved.as_slice() != key {
            return Err(Error::InvalidKey);
        }
        Ok(())
    };
    match get_generic_password(service, account) {
        Ok(saved) => {
            let saved = Zeroizing::new(saved);
            return if saved.as_slice() == key {
                Ok(())
            } else {
                Err(Error::InvalidKey)
            };
        }
        Err(e) if e.code() == -25300 => {}
        Err(e) => return Err(Error::Keychain(e.code())),
    }
    let constant = |value| unsafe { CFString::wrap_under_get_rule(value) };
    let params = unsafe {
        CFDictionary::from_CFType_pairs(&[
            (
                constant(kSecClass).as_CFType(),
                constant(kSecClassGenericPassword).as_CFType(),
            ),
            (
                constant(kSecAttrService).as_CFType(),
                CFString::new(service).as_CFType(),
            ),
            (
                constant(kSecAttrAccount).as_CFType(),
                CFString::new(account).as_CFType(),
            ),
            (
                constant(kSecValueData).as_CFType(),
                CFData::from_buffer(key).as_CFType(),
            ),
        ])
    };
    let status = unsafe { SecItemAdd(params.as_concrete_TypeRef(), std::ptr::null_mut()) };
    if status != 0 && status != -25299 {
        return Err(Error::Keychain(status));
    }
    check()
}
#[cfg(not(target_os = "macos"))]
pub fn install_recovered_app_key(_service: &str, _account: &str, _key: &[u8; 32]) -> Result<()> {
    Err(Error::KeychainUnavailable)
}
