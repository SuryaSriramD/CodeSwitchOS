//! Secure native token entry. No token is returned through IPC or written to logs.
use codeswitch_orchestrator::external_connections::{
    github::GithubReadConfiguration,
    setup::{EnteredCredential, EntryPermit},
};
#[cfg(target_os = "macos")]
pub(crate) fn enter(
    configuration: &GithubReadConfiguration,
    permit: EntryPermit,
) -> Result<EnteredCredential, String> {
    use objc2::{msg_send, rc::Retained, runtime::AnyObject, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSAlert, NSSecureTextField};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, NSUTF8StringEncoding};
    use zeroize::Zeroizing;
    let mtm = MainThreadMarker::new().ok_or("Native token entry requires the main thread.")?;
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Save GitHub token on this Mac"));
    alert.setInformativeText(&NSString::from_str(&format!("Repository: {}/{}\nThis saves a credential for later setup. It does not authorize any project or contact GitHub.", configuration.owner(), configuration.repository())));
    // NSAlert declares addButtonWithTitle but the bundled bindings do not enable
    // NSButton. Its documented result is an autoreleased object, retained here.
    unsafe {
        let _: Retained<AnyObject> =
            msg_send![&alert, addButtonWithTitle: &*NSString::from_str("Save token")];
        let _: Retained<AnyObject> =
            msg_send![&alert, addButtonWithTitle: &*NSString::from_str("Cancel")];
    }
    let field = NSSecureTextField::initWithFrame(
        NSSecureTextField::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(360.0, 24.0)),
    );
    alert.setAccessoryView(Some(&field));
    let response = alert.runModal();
    let value = field.stringValue();
    field.setStringValue(&NSString::from_str(""));
    if response != 1000
        || value.lengthOfBytesUsingEncoding(NSUTF8StringEncoding)
            > codeswitch_storage::external_credential::MAX_EXTERNAL_TOKEN_BYTES
    {
        return Err("Native token entry was cancelled or exceeded its bound.".into());
    }
    let token = Zeroizing::new(value.to_string());
    let bytes = Zeroizing::new(token.as_bytes().to_vec());
    // AppKit owns its internal text copies; Rust-owned copies are zeroized.
    permit
        .enter(bytes)
        .map_err(|_| "The original credential setup was stopped.".into())
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn enter(
    _: &GithubReadConfiguration,
    _: EntryPermit,
) -> Result<EnteredCredential, String> {
    Err("Native GitHub token entry is available on macOS only.".into())
}
