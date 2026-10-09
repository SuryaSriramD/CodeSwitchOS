//! Exact add-only original Keychain item; no defaults, update/delete, shell,
//! ambient credential search, synchronizing or raw OS errors leave this module.
use super::*;
use core_foundation::{
    base::{CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    data::CFData,
    dictionary::CFDictionary,
    string::{CFString, CFStringRef},
};
use security_framework_sys::{
    access_control::kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
    item::{
        kSecAttrAccessGroup, kSecAttrAccount, kSecAttrService, kSecAttrSynchronizable, kSecClass,
        kSecClassGenericPassword, kSecMatchLimit, kSecReturnData, kSecReturnPersistentRef,
        kSecUseAuthenticationUI, kSecUseDataProtectionKeychain, kSecValueData,
    },
    keychain_item::{SecItemAdd, SecItemCopyMatching},
};
use std::ptr;

// SDK-declared keys missing from the currently locked sys crate.
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecAttrAccessible: CFStringRef;
    static kSecMatchLimitOne: CFStringRef;
    static kSecUseAuthenticationUIFail: CFStringRef;
    static kSecValuePersistentRef: CFStringRef;
}
const MAX_PERSISTENT_REFERENCE_BYTES: usize = 4096;
#[derive(Default)]
pub(super) struct Keychain {
    group: Option<String>,
    // Native-only original OS identity. Never persisted/exported or used to
    // reconstruct a credential after restart. A replaced identical token at
    // the same service/account is insufficient without this original reference.
    persistent: Option<Vec<u8>>,
}
unsafe fn constant(value: CFStringRef) -> CFString {
    unsafe { CFString::wrap_under_get_rule(value) }
}
fn attributes(binding: &ExternalCredentialBinding, group: &str) -> Vec<(CFString, CFType)> {
    unsafe {
        vec![
            (
                constant(kSecClass),
                constant(kSecClassGenericPassword).into_CFType(),
            ),
            (
                constant(kSecAttrService),
                CFString::new(EXTERNAL_CREDENTIAL_SERVICE).into_CFType(),
            ),
            (
                constant(kSecAttrAccount),
                CFString::new(&binding.account()).into_CFType(),
            ),
            (
                constant(kSecAttrAccessGroup),
                CFString::new(group).into_CFType(),
            ),
            (
                constant(kSecUseDataProtectionKeychain),
                CFBoolean::true_value().into_CFType(),
            ),
            (
                constant(kSecAttrSynchronizable),
                CFBoolean::false_value().into_CFType(),
            ),
            (
                constant(kSecAttrAccessible),
                constant(kSecAttrAccessibleWhenUnlockedThisDeviceOnly).into_CFType(),
            ),
            (
                constant(kSecUseAuthenticationUI),
                constant(kSecUseAuthenticationUIFail).into_CFType(),
            ),
        ]
    }
}
fn add_attributes(
    binding: &ExternalCredentialBinding,
    group: &str,
    data: CFData,
) -> CFDictionary<CFString, CFType> {
    let mut pairs = attributes(binding, group);
    unsafe {
        pairs.push((constant(kSecValueData), data.into_CFType()));
        pairs.push((
            constant(kSecReturnPersistentRef),
            CFBoolean::true_value().into_CFType(),
        ));
    }
    CFDictionary::from_CFType_pairs(&pairs)
}
fn read_attributes(
    binding: &ExternalCredentialBinding,
    group: &str,
    persistent: &[u8],
) -> CFDictionary<CFString, CFType> {
    let mut pairs = attributes(binding, group);
    unsafe {
        pairs.push((
            constant(kSecValuePersistentRef),
            CFData::from_buffer(persistent).into_CFType(),
        ));
        pairs.push((
            constant(kSecMatchLimit),
            constant(kSecMatchLimitOne).into_CFType(),
        ));
        pairs.push((
            constant(kSecReturnData),
            CFBoolean::true_value().into_CFType(),
        ));
    }
    CFDictionary::from_CFType_pairs(&pairs)
}
fn own_result(value: CFTypeRef) -> Option<CFType> {
    (!value.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(value) })
}
fn classify(status: i32) -> ExternalCredentialCompletion {
    match status {
        -25299 => ExternalCredentialCompletion::Collision,
        -25308 => ExternalCredentialCompletion::InteractionUnavailable,
        -34018 => ExternalCredentialCompletion::SigningUnavailable,
        // Including success: until a valid original persistent reference is
        // retained, an OS success does not yield a live usable credential.
        _ => ExternalCredentialCompletion::Unknown,
    }
}
impl Boundary for Keychain {
    fn add(
        &mut self,
        binding: &ExternalCredentialBinding,
        secret: Secret,
        stop: &ExternalCredentialStop,
        native_call_started: &mut bool,
    ) -> ExternalCredentialCompletion {
        let Some(group) = crate::experiment_key::native_credential_access_group() else {
            return ExternalCredentialCompletion::SigningUnavailable;
        };
        self.group = Some(group.clone());
        // CFData shares the original zeroizing Rust allocation. Framework/OS
        // internal copies are outside our lifetime/heap guarantees.
        let query = add_attributes(binding, &group, CFData::from_arc(secret));
        if stop.is_stopped() {
            return ExternalCredentialCompletion::StoppedBeforeCall;
        }
        *native_call_started = true;
        let mut value = ptr::null();
        let status = unsafe { SecItemAdd(query.as_concrete_TypeRef(), &mut value) };
        let value = own_result(value); // release even on an error with a result
        if status != 0 {
            return classify(status);
        }
        let Some(data) = value.and_then(|value| value.downcast::<CFData>()) else {
            return ExternalCredentialCompletion::Unknown;
        };
        if data.len() <= 0 || data.len() as usize > MAX_PERSISTENT_REFERENCE_BYTES {
            return ExternalCredentialCompletion::Unknown;
        }
        self.persistent = Some(data.bytes().to_vec());
        ExternalCredentialCompletion::Added
    }
    fn matches(
        &mut self,
        binding: &ExternalCredentialBinding,
        secret: &[u8],
        stop: &ExternalCredentialStop,
    ) -> bool {
        let Some(group) = &self.group else {
            return false;
        };
        let Some(persistent) = &self.persistent else {
            return false;
        };
        if stop.is_stopped()
            || crate::experiment_key::native_credential_access_group().as_ref() != Some(group)
        {
            return false;
        }
        let query = read_attributes(binding, group, persistent);
        if stop.is_stopped() {
            return false;
        }
        let mut value = ptr::null();
        let status = unsafe { SecItemCopyMatching(query.as_concrete_TypeRef(), &mut value) };
        let value = own_result(value);
        if status != 0 || stop.is_stopped() {
            return false;
        }
        let Some(data) = value.and_then(|value| value.downcast::<CFData>()) else {
            return false;
        };
        // Security may allocate its result before this check. We never copy an
        // unbounded returned value into Rust, and do not claim an OS heap cap.
        !data.is_empty()
            && data.len() as usize == secret.len()
            && data.len() as usize <= MAX_EXTERNAL_TOKEN_BYTES
            && data.bytes() == secret
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn get(dictionary: &CFDictionary<CFString, CFType>, key: CFStringRef) -> CFType {
        dictionary.find(unsafe { constant(key) }).unwrap().clone()
    }
    #[test]
    fn exact_add_and_original_reference_read_queries_exclude_ambient_credentials() {
        // Dictionary construction only. No SecTask/SecItem or user Keychain.
        let binding = super::super::tests::binding();
        let group = "ABCDEFGHIJ.dev.codeswitchos.desktop";
        let add = add_attributes(&binding, group, CFData::from_buffer(b"synthetic_token"));
        let read = read_attributes(&binding, group, b"original-fixture-reference");
        unsafe {
            for query in [&add, &read] {
                assert_eq!(
                    get(query, kSecAttrService)
                        .downcast::<CFString>()
                        .unwrap()
                        .to_string(),
                    EXTERNAL_CREDENTIAL_SERVICE
                );
                assert_eq!(
                    get(query, kSecAttrAccount)
                        .downcast::<CFString>()
                        .unwrap()
                        .to_string(),
                    binding.account()
                );
                assert_eq!(
                    get(query, kSecAttrAccessGroup)
                        .downcast::<CFString>()
                        .unwrap()
                        .to_string(),
                    group
                );
                assert_eq!(
                    get(query, kSecUseDataProtectionKeychain),
                    CFBoolean::true_value().into_CFType()
                );
                assert_eq!(
                    get(query, kSecAttrSynchronizable),
                    CFBoolean::false_value().into_CFType()
                );
                assert_eq!(
                    get(query, kSecAttrAccessible),
                    constant(kSecAttrAccessibleWhenUnlockedThisDeviceOnly).into_CFType()
                );
                assert_eq!(
                    get(query, kSecUseAuthenticationUI),
                    constant(kSecUseAuthenticationUIFail).into_CFType()
                );
            }
            assert_eq!(
                get(&add, kSecReturnPersistentRef),
                CFBoolean::true_value().into_CFType()
            );
            assert!(add.find(constant(kSecValuePersistentRef)).is_none());
            assert!(read.find(constant(kSecValueData)).is_none());
            assert_eq!(
                get(&read, kSecReturnData),
                CFBoolean::true_value().into_CFType()
            );
            assert_eq!(
                get(&read, kSecMatchLimit),
                constant(kSecMatchLimitOne).into_CFType()
            );
            assert_eq!(
                get(&read, kSecValuePersistentRef)
                    .downcast::<CFData>()
                    .unwrap()
                    .bytes(),
                b"original-fixture-reference"
            );
        }
        assert_eq!(classify(0), ExternalCredentialCompletion::Unknown);
        assert_eq!(classify(-25299), ExternalCredentialCompletion::Collision);
        assert_eq!(classify(-1), ExternalCredentialCompletion::Unknown);
    }
}
