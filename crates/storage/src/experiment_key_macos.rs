//! Native boundary: only a fixed SecItemAdd is permitted. No key lookup, update,
//! delete, legacy-keychain fallback or provider credential access exists here.
use super::*;
use core_foundation::{
    array::CFArray,
    base::{CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    data::CFData,
    dictionary::CFDictionary,
    string::{CFString, CFStringRef},
};
use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Bool},
};
use security_framework_sys::{
    access_control::kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
    item::{
        kSecAttrAccessGroup, kSecAttrAccount, kSecAttrService, kSecAttrSynchronizable, kSecClass,
        kSecClassGenericPassword, kSecUseAuthenticationContext, kSecUseDataProtectionKeychain,
        kSecValueData,
    },
    keychain_item::SecItemAdd,
};
use std::{ffi::c_void, ptr};

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecTaskCreateFromSelf(allocator: *const c_void) -> CFTypeRef;
    fn SecTaskCopyValueForEntitlement(
        task: CFTypeRef,
        entitlement: CFStringRef,
        error: *mut CFTypeRef,
    ) -> CFTypeRef;
    // The installed sys crate exposes the accessibility values but omits this key.
    static kSecAttrAccessible: CFStringRef;
}
#[link(name = "LocalAuthentication", kind = "framework")]
unsafe extern "C" {}

pub(super) struct NativeKeychain;
pub(super) struct Prepared {
    binding: ExperimentKeyBinding,
    group: String,
    context: Retained<AnyObject>,
}
impl NativeBoundary for NativeKeychain {
    type Prepared = Prepared;
    fn prepare(self, binding: &ExperimentKeyBinding) -> Result<Prepared, ExperimentKeyCompletion> {
        let group = application_group()?;
        // LAContext remains on this one native worker; it is never shared across
        // threads or reused from earlier authentication.
        let class =
            AnyClass::get(c"LAContext").ok_or(ExperimentKeyCompletion::InteractionUnavailable)?;
        let context: Option<Retained<AnyObject>> = unsafe { msg_send![class, new] };
        let context = context.ok_or(ExperimentKeyCompletion::InteractionUnavailable)?;
        unsafe {
            let _: () = msg_send![&*context, setInteractionNotAllowed: Bool::YES];
            let actual: Bool = msg_send![&*context, interactionNotAllowed];
            if !actual.as_bool() {
                return Err(ExperimentKeyCompletion::InteractionUnavailable);
            }
        }
        Ok(Prepared {
            binding: binding.clone(),
            group,
            context,
        })
    }
}
impl PreparedAdd for Prepared {
    fn add(self, key: Secret) -> ExperimentKeyCompletion {
        // CFData retains the Arc and does not introduce a second application
        // buffer. Security.framework may make internal copies outside our control.
        let data = CFData::from_arc(key);
        let pairs = attributes(&self.binding, &self.group, data);
        let attributes = CFDictionary::from_CFType_pairs(&pairs);
        let Some(dictionary) = with_context(&attributes, &self.context) else {
            return ExperimentKeyCompletion::Rejected;
        };
        // Direct add only. In particular, errSecDuplicateItem must never cause
        // the update fallback used by security-framework's convenience setter.
        let status = unsafe { SecItemAdd(Retained::as_ptr(&dictionary).cast(), ptr::null_mut()) };
        completion(status)
    }
}

// CFDictionary/NSDictionary and CFString/NSString are documented toll-free
// bridges. An arbitrary LAContext is NOT wrapped as CFType. Foundation retains
// it via setObject:forKey:, and this dictionary plus Prepared's original
// Retained<LAContext> both remain alive through the synchronous SecItemAdd.
fn with_context(
    attributes: &CFDictionary<CFString, CFType>,
    context: &AnyObject,
) -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"NSMutableDictionary")?;
    let dictionary: Option<Retained<AnyObject>> = unsafe { msg_send![class, new] };
    let dictionary = dictionary?;
    // These two casts are only documented CFDictionary/NSDictionary and
    // CFString/NSString bridges; the references borrow original retained values.
    let source = unsafe { &*attributes.as_CFTypeRef().cast::<AnyObject>() };
    let key = unsafe { constant(kSecUseAuthenticationContext) };
    let key = unsafe { &*key.as_CFTypeRef().cast::<AnyObject>() };
    unsafe {
        let _: () = msg_send![&*dictionary, addEntriesFromDictionary: source];
        let _: () = msg_send![&*dictionary, setObject: context, forKey: key];
    }
    Some(dictionary)
}

fn attributes(
    binding: &ExperimentKeyBinding,
    group: &str,
    data: CFData,
) -> Vec<(CFString, CFType)> {
    unsafe {
        vec![
            (
                constant(kSecClass),
                constant(kSecClassGenericPassword).into_CFType(),
            ),
            (
                constant(kSecAttrService),
                CFString::new(EXPERIMENT_KEY_SERVICE).into_CFType(),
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
            (constant(kSecValueData), data.into_CFType()),
        ]
    }
}
unsafe fn constant(value: CFStringRef) -> CFString {
    unsafe { CFString::wrap_under_get_rule(value) }
}

pub(super) fn application_group() -> Result<String, ExperimentKeyCompletion> {
    let task = unsafe { SecTaskCreateFromSelf(ptr::null()) };
    if task.is_null() {
        return Err(ExperimentKeyCompletion::SigningUnavailable);
    }
    let task = unsafe { CFType::wrap_under_create_rule(task) };
    let name = CFString::new("com.apple.application-identifier");
    let value = unsafe {
        SecTaskCopyValueForEntitlement(
            task.as_CFTypeRef(),
            name.as_concrete_TypeRef(),
            ptr::null_mut(),
        )
    };
    if value.is_null() {
        return Err(ExperimentKeyCompletion::SigningUnavailable);
    }
    let value = unsafe { CFType::wrap_under_create_rule(value) };
    let Some(value) = value.downcast::<CFString>() else {
        return Err(ExperimentKeyCompletion::SigningUnavailable);
    };
    if value.char_len() > 128 {
        return Err(ExperimentKeyCompletion::SigningUnavailable);
    }
    let group = value.to_string();
    if !valid_application_group(&group) {
        return Err(ExperimentKeyCompletion::SigningUnavailable);
    }
    // Query the app's exact application group, never a possibly shared default
    // first keychain-access-groups entry. The OS still verifies entitlement access.
    Ok(group)
}

// Metadata-only preflight. Every native value is bounded/type-checked before
// conversion. This does not call application_group's enrollment path or SecItem.
pub(super) fn read_signing_metadata() -> Result<super::signing_preflight::SigningMetadata, ()> {
    let task = unsafe { SecTaskCreateFromSelf(ptr::null()) };
    if task.is_null() {
        return Err(());
    }
    let task = unsafe { CFType::wrap_under_create_rule(task) };
    let application_identifier = entitlement(&task, "com.apple.application-identifier")?;
    let access_groups = entitlement(&task, "keychain-access-groups")?;
    Ok(super::signing_preflight::SigningMetadata {
        application_identifier: bounded_identifier(application_identifier),
        access_groups: bounded_groups(access_groups),
    })
}
fn entitlement(task: &CFType, name: &str) -> Result<Option<CFType>, ()> {
    let name = CFString::new(name);
    let mut error = ptr::null();
    let value = unsafe {
        SecTaskCopyValueForEntitlement(task.as_CFTypeRef(), name.as_concrete_TypeRef(), &mut error)
    };
    let value = (!value.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(value) });
    if !error.is_null() {
        // Release even if Security returned both a value and an error. Neither
        // raw error text nor untrusted entitlement values reach presentation.
        let _error = unsafe { CFType::wrap_under_create_rule(error) };
        return Err(());
    }
    Ok(value)
}
fn bounded_identifier(value: Option<CFType>) -> super::signing_preflight::MetadataValue<String> {
    use super::signing_preflight::MetadataValue;
    let Some(value) = value else {
        return MetadataValue::Missing;
    };
    let Some(value) = value.downcast::<CFString>() else {
        return MetadataValue::Malformed;
    };
    if value.char_len() > 128 {
        return MetadataValue::Malformed;
    }
    let value = value.to_string();
    if value.len() > 128 {
        return MetadataValue::Malformed;
    }
    MetadataValue::Value(value)
}
fn bounded_groups(value: Option<CFType>) -> super::signing_preflight::MetadataValue<Vec<String>> {
    use super::signing_preflight::MetadataValue;
    let Some(value) = value else {
        return MetadataValue::Missing;
    };
    let Some(values) = value.downcast::<CFArray>() else {
        return MetadataValue::Malformed;
    };
    if values.len() > 32 {
        return MetadataValue::Malformed;
    }
    let mut groups = Vec::with_capacity(values.len() as usize);
    for value in values.iter() {
        if (*value).is_null() {
            return MetadataValue::Malformed;
        }
        // SecTask entitlement arrays contain CF property-list objects. The
        // checked array retains each borrowed element; get-rule wrapping owns
        // one bounded retain while bounded_identifier checks its actual type.
        let value = unsafe { CFType::wrap_under_get_rule(*value) };
        match bounded_identifier(Some(value)) {
            MetadataValue::Value(value) => groups.push(value),
            _ => return MetadataValue::Malformed,
        }
    }
    MetadataValue::Value(groups)
}

fn completion(status: i32) -> ExperimentKeyCompletion {
    match status {
        0 => ExperimentKeyCompletion::Added,
        -25299 => ExperimentKeyCompletion::Collision,
        -25308 => ExperimentKeyCompletion::InteractionUnavailable,
        -34018 => ExperimentKeyCompletion::SigningUnavailable,
        // IO/internal/XPC failures can lose the reply after a successful add.
        // Unclassified errors must not imply that no native effect occurred.
        _ => ExperimentKeyCompletion::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn query_is_exact_add_only_non_synchronized_private_namespace() {
        // Pure dictionary construction only: no LAContext, SecTask or Keychain calls.
        let binding =
            ExperimentKeyBinding::new(Uuid::new_v4(), Uuid::new_v4(), &"a".repeat(64)).unwrap();
        let key = Arc::new(Zeroizing::new([7; 32]));
        let pairs = attributes(
            &binding,
            "ABCDE12345.dev.codeswitchos.desktop",
            CFData::from_arc(key.clone()),
        );
        assert_eq!(pairs.len(), 8);
        let query = CFDictionary::from_CFType_pairs(&pairs);
        let get = |name| query.find(unsafe { constant(name) }).unwrap().clone();
        unsafe {
            assert_eq!(
                get(kSecAttrAccount)
                    .downcast::<CFString>()
                    .unwrap()
                    .to_string(),
                binding.account()
            );
            assert_eq!(
                get(kSecAttrService)
                    .downcast::<CFString>()
                    .unwrap()
                    .to_string(),
                EXPERIMENT_KEY_SERVICE
            );
            assert_eq!(
                get(kSecAttrAccessGroup)
                    .downcast::<CFString>()
                    .unwrap()
                    .to_string(),
                "ABCDE12345.dev.codeswitchos.desktop"
            );
            assert_eq!(
                get(kSecClass),
                constant(kSecClassGenericPassword).into_CFType()
            );
            assert_eq!(
                get(kSecUseDataProtectionKeychain),
                CFBoolean::true_value().into_CFType()
            );
            assert_eq!(
                get(kSecAttrSynchronizable),
                CFBoolean::false_value().into_CFType()
            );
            assert_eq!(
                get(kSecAttrAccessible),
                constant(kSecAttrAccessibleWhenUnlockedThisDeviceOnly).into_CFType()
            );
            let bytes = get(kSecValueData).downcast::<CFData>().unwrap();
            assert_eq!(bytes.bytes(), &[7; 32]);
            assert_eq!(bytes.bytes().as_ptr(), key.as_ref().as_ptr());
        }
    }
    #[test]
    fn native_errors_never_mean_added_or_trigger_fallback() {
        assert_eq!(completion(0), ExperimentKeyCompletion::Added);
        assert_eq!(completion(-25299), ExperimentKeyCompletion::Collision);
        assert_eq!(
            completion(-25308),
            ExperimentKeyCompletion::InteractionUnavailable
        );
        assert_eq!(
            completion(-34018),
            ExperimentKeyCompletion::SigningUnavailable
        );
        for ambiguous in [-1, -36, -2070, -25291] {
            assert_eq!(completion(ambiguous), ExperimentKeyCompletion::Unknown);
        }
    }

    #[test]
    fn foundation_dictionary_retains_object_context_without_cf_type_cast() {
        // NSObject only, not LAContext/SecTask/Keychain. This checks the actual
        // Foundation retain-and-bridge path used for the authentication context.
        let class = AnyClass::get(c"NSObject").unwrap();
        let context: Retained<AnyObject> = unsafe { msg_send![class, new] };
        let expected = Retained::as_ptr(&context);
        let pairs = vec![(
            CFString::new("fixture"),
            CFBoolean::true_value().into_CFType(),
        )];
        let attributes = CFDictionary::from_CFType_pairs(&pairs);
        let dictionary = with_context(&attributes, &context).unwrap();
        drop(context);
        let key = unsafe { constant(kSecUseAuthenticationContext) };
        let key = unsafe { &*key.as_CFTypeRef().cast::<AnyObject>() };
        let retained: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*dictionary, objectForKey: key] };
        let retained = retained.unwrap();
        assert_eq!(Retained::as_ptr(&retained), expected);
        drop(dictionary);
        let is_same: Bool = unsafe { msg_send![&*retained, isEqual: &*retained] };
        assert!(is_same.as_bool());
    }
}

#[cfg(test)]
#[path = "experiment_signing_macos_tests.rs"]
mod signing_tests;
