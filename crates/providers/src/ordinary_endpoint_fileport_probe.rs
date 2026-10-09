//! Disposable SDK probes only. These do not create a production endpoint owner,
//! qualifier, helper purpose, inherited provider capability or settlement proof.
#[cfg(test)]
mod tests {
    use std::ffi::CString;

    extern "C" {
        fn codeswitch_fileport_probe_parent(executable: *const std::ffi::c_char, mode: i32) -> i32;
    }

    fn probe(mode: i32) {
        // Build-owned standalone C fixture, not the Rust test binary. Normal
        // bootstrap remains intact and no app/Rust registered table changes.
        let executable = CString::new(env!("CODESWITCH_FILEPORT_PROBE_FIXTURE")).unwrap();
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
            46 => "registered-port snapshot unavailable",
            47 => "standalone fixture is threaded or service slot is occupied",
            48 => "temporary fixture registration failed",
            49 => "child inherited registration unavailable",
            50 => "child registration restoration failed",
            51 => "fork or parent registration restoration failed",
            52 => "standalone mode is invalid",
            60..=63 => "standalone SDK launch failed",
            64 => "standalone outer deadline exceeded",
            65 => "standalone original wait ownership failed",
            66 => "standalone original reap failed",
            67 => "standalone exited unexpectedly",
            68 => "standalone original group cleanup failed",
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
