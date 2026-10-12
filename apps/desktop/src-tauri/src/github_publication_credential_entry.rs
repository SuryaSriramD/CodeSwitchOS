//! Secure native token entry. No token is returned through IPC or written to logs.
use codeswitch_orchestrator::external_connections::{
    publication_profile::GithubPublicationConfiguration,
    publication_setup::{EnteredCredential, EntryPermit},
};
#[cfg(target_os = "macos")]
pub(crate) fn enter(
    configuration: &GithubPublicationConfiguration,
    permit: EntryPermit,
) -> Result<EnteredCredential, String> {
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSAlert, NSSecureTextField};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, NSUTF8StringEncoding};
    use zeroize::Zeroizing;
    let mtm = MainThreadMarker::new().ok_or("Native token entry requires the main thread.")?;
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(
        "Save GitHub publication token on this Mac",
    ));
    alert.setInformativeText(&NSString::from_str(&format!("Repository: {}/{}\nPermission profile: publication\nThis token is separate from read access. Saving it does not authorize a project, publish changes, or contact GitHub.", configuration.owner(), configuration.repository())));
    alert.addButtonWithTitle(&NSString::from_str("Save publication token"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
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
    _: &GithubPublicationConfiguration,
    _: EntryPermit,
) -> Result<EnteredCredential, String> {
    Err("Native GitHub token entry is available on macOS only.".into())
}
