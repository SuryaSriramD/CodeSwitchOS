//! Disposable SDK probes only. These do not create a production endpoint owner,
//! qualifier, helper purpose, inherited provider capability or settlement proof.
#[cfg(test)]
mod tests {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    extern "C" {
        fn codeswitch_fileport_probe_child(malformed: i32) -> i32;
        fn codeswitch_fileport_probe_parent(executable: *const std::ffi::c_char, mode: i32) -> i32;
    }

    #[test]
    fn child_entry() {
        if std::env::var_os("CODESWITCH_ENDPOINT_FILEPORT_FIXTURE").as_deref()
            != Some(std::ffi::OsStr::new("child"))
        {
            return;
        }
        let malformed = std::env::var_os("CODESWITCH_ENDPOINT_FILEPORT_MALFORMED").as_deref()
            == Some(std::ffi::OsStr::new("1"));
        assert_eq!(
            unsafe { codeswitch_fileport_probe_child(i32::from(malformed)) },
            0
        );
    }

    fn probe(mode: i32) {
        let executable = std::env::current_exe().unwrap();
        let executable = CString::new(executable.as_os_str().as_bytes()).unwrap();
        let result = unsafe { codeswitch_fileport_probe_parent(executable.as_ptr(), mode) };
        let stage = match result {
            31 => "receive timed out",
            32 => "receive message exceeds fixed bound",
            33 => "receive failed",
            34 => "message size differs",
            35 => "message kind differs",
            36 => "message lacks complex descriptor form",
            37 => "descriptor count differs",
            38 => "descriptor type differs",
            39 => "received right disposition differs",
            40 => "claimed listener port is invalid",
            41 => "audit trailer type differs",
            42 => "audit trailer is incomplete",
            43 => "audit sender is not the original child",
            44 => "receive exceeds bound despite exact declared inline size",
            45 => "receive exceeds bound with a different declared inline size",
            _ => "other fixed probe stage",
        };
        assert_eq!(
            result, 0,
            "fixed fileport probe failed at {stage}; no containment qualification"
        );
    }

    #[test]
    fn helper_exit_keeps_original_port_reserved_without_desktop_descriptor() {
        probe(0);
    }

    #[test]
    fn ordinary_fileport_is_socket_capability_not_inert_provider_custody() {
        probe(1);
    }

    #[test]
    fn malformed_original_transfer_cannot_supply_custody() {
        probe(2);
    }
}
