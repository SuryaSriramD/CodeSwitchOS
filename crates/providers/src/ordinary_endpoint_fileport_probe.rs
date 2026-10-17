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
        let stage = diagnostic(result);
        assert_eq!(
            result, 0,
            "fixed fileport probe failed at {stage}; no containment qualification"
        );
    }

    fn stage_name(result: i32) -> &'static str {
        match result {
            10 => "standalone initial mode/thread check failed",
            11 => "assigned IPv4 control unavailable",
            12 => "fixture receive-right allocation failed",
            13 => "fixture send-reference creation failed",
            14 => "normal bootstrap observation failed",
            15 => "private subset requestor allocation failed",
            16 => "private bootstrap subset creation failed",
            17 => "original transfer version validation failed",
            18 => "malformed transfer unexpectedly had the accepted version",
            19 => "original fileport socket validation failed",
            20 => "original inner child kill/reap failed",
            21 => "original socket identity after inner child exit differed",
            22 => "occupied-port competitor control failed",
            23 => "original fileport descriptor conversion failed",
            24 => "converted original socket identity differed",
            25 => "released-port competitor control failed",
            26 => "inner child cleanup failed",
            27 => "fixture receive/send reference cleanup failed",
            28 => "exact subset death notification registration failed",
            29 => "private service was not absent from the normal namespace",
            30 => "private subset service registration failed",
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
            57 => "private subset lookup did not return the original receiver",
            58 => "private child spawn attributes failed",
            59 => "private child spawn failed",
            60..=63 => "standalone SDK launch failed",
            64 => "standalone outer deadline exceeded",
            65 => "standalone original wait ownership failed",
            66 => "standalone original reap failed",
            67 => "standalone exited unexpectedly",
            68 => "standalone original group cleanup failed",
            69 => "private subset requestor cleanup failed",
            70 => "exact private subset death notification or rights check failed",
            71 => "private subset send/dead-name reference cleanup failed",
            72 => "private subset notification receiver cleanup failed",
            73 => "normal bootstrap observation reference cleanup failed",
            74 => "parent normal bootstrap changed across child spawn",
            77 => "private subset parent was not the exact normal namespace",
            80 => "receive timed out; original inner child had not exited",
            81 => "receive timed out; original inner child rejected inherited parent right",
            82 => "receive timed out; original inner socket creation failed",
            83 => "receive timed out; original inner socket configuration failed",
            84 => "receive timed out; original inner bind/listen/address observation failed",
            85 => "receive timed out; original inner fileport conversion failed",
            86 => "receive timed out; original inner Mach send failed",
            87 => "receive timed out; original inner registration lookup/thread check failed",
            88 => "receive timed out; original inner registration restoration failed",
            89 => "receive timed out; original inner exit observation was not an exact normal exit",
            90 => "receive timed out; original inner exit had an unexpected fixed status",
            91 => "receive timed out; original inner wait observation failed",
            92 => "receive timed out; inherited original service right was absent",
            93 => "receive timed out; child registration syscall failed",
            94 => "receive timed out; child registration readback failed",
            95 => "receive timed out; child registration names differed",
            96 => "receive timed out; private child input or bootstrap observation failed",
            97 => "receive timed out; private child service lookup failed",
            98 => "private subset RPC refused bootstrap privilege",
            99 => "private subset RPC failed with another fixed error class",
            100 => "private subset RPC returned no valid right",
            101 => "private subset RPC returned the normal namespace right",
            102 => "private subset RPC destination was invalid",
            103 => "private subset RPC method was unavailable",
            104 => "private subset RPC was unsupported",
            105 => "private subset RPC refused kernel access",
            106 => "private peer-token observation rejected its argument",
            107 => "private peer-token option is unavailable",
            108 => "private peer-token observation was denied",
            109 => "private peer-token observation failed",
            110 => "private peer-token length differs",
            111 => "private peer-token PID is not the original unreaped child",
            112 => "private peer-token effective user differs",
            113 => "private peer disconnected before audit observation",
            114 => "private peer-token operation is unsupported",
            115 => "private peer-token access was denied",
            116 => "private fixture directory creation failed",
            117 => "private fixture directory or Unix listener setup failed",
            118 => "private original socket entry cleanup failed",
            119 => "private original directory cleanup failed",
            120 => "occupied wildcard control with reuse disabled: bind unexpectedly succeeded",
            121 => "occupied wildcard control with reuse disabled: bind was denied with EPERM",
            122 => "occupied wildcard control with reuse disabled: bind/configuration failed with another result",
            123 => "occupied loopback control with reuse disabled: bind unexpectedly succeeded",
            124 => "occupied loopback control with reuse disabled: bind was denied with EPERM",
            125 => "occupied loopback control with reuse disabled: bind/configuration failed with another result",
            126 => "occupied assigned IPv4 control with reuse disabled: bind unexpectedly succeeded",
            127 => "occupied assigned IPv4 control with reuse disabled: bind was denied with EPERM",
            128 => "occupied assigned IPv4 control with reuse disabled: bind/configuration failed with another result",
            129 => "occupied wildcard control with reuse enabled: bind unexpectedly succeeded",
            130 => "occupied wildcard control with reuse enabled: bind was denied with EPERM",
            131 => "occupied wildcard control with reuse enabled: bind/configuration failed with another result",
            132 => "occupied loopback control with reuse enabled: bind unexpectedly succeeded",
            133 => "occupied loopback control with reuse enabled: bind was denied with EPERM",
            134 => "occupied loopback control with reuse enabled: bind/configuration failed with another result",
            135 => "occupied assigned IPv4 control with reuse enabled: bind unexpectedly succeeded",
            136 => "occupied assigned IPv4 control with reuse enabled: bind was denied with EPERM",
            137 => "occupied assigned IPv4 control with reuse enabled: bind/configuration failed with another result",
            138 => "private Unix connection deadline exceeded",
            139 => "private original accepted socket setup failed",
            140 => "private original descriptor frame shape or EOF differs",
            141 => "resource-set transfer lacks an exact descriptor",
            142 => "resource-set transfer has an extra descriptor",
            143 => "resource-set sockets have duplicate kernel identities",
            144 => "resource-set socket role or flags differ",
            145 => "resource-set assigned address differs from frozen parent",
            146 => "resource-set descriptor cleanup failed",
            147 => "resource-set declared count differs",
            148 => "resource-set fileport reference cleanup failed",
            149 => "resource-set socket identity read failed",
            150 => "resource-set negative control did not reach its exact rejection",
            _ => "other fixed probe stage",
        }
    }
    fn diagnostic(result: i32) -> String {
        if !(100000..251000).contains(&result) {
            return stage_name(result).into();
        }
        let encoded = result - 100000;
        let original = encoded / 1000;
        let cleanup = encoded % 1000;
        let observation = match cleanup / 100 {
            0 => "retained original observed",
            1 => "original observation lost or failed",
            2 => "original observation interrupted",
            _ => "invalid observation diagnostic",
        };
        let signal = match cleanup % 100 / 10 {
            0 => "group signal not attempted",
            1 => "group signal sent",
            2 => "group signal reported ESRCH",
            3 => "group signal failed",
            4 => "group signal denied (EPERM)",
            5 => "group signal rejected (EINVAL)",
            _ => "invalid signal diagnostic",
        };
        let reap = match cleanup % 10 {
            0 => "reap not attempted",
            1 => "original reaped",
            2 => "reap deadline exceeded",
            3 => "reap reported ECHILD",
            4 => "reap failed",
            5 => "reap clock unavailable",
            _ => "invalid reap diagnostic",
        };
        format!(
            "{}; cleanup: {observation}; {signal}; {reap}",
            stage_name(original)
        )
    }

    #[test]
    fn cleanup_diagnostic_preserves_the_original_failure_and_fixed_substages() {
        assert_eq!(diagnostic(131012), "receive timed out; cleanup: retained original observed; group signal sent; reap deadline exceeded");
        assert_eq!(diagnostic(145100), "receive exceeds bound with a different declared inline size; cleanup: original observation lost or failed; group signal not attempted; reap not attempted");
        assert_eq!(diagnostic(164033), "standalone outer deadline exceeded; cleanup: retained original observed; group signal failed; reap reported ECHILD");
        assert_eq!(diagnostic(187041), "receive timed out; original inner registration lookup/thread check failed; cleanup: retained original observed; group signal denied (EPERM); original reaped");
        assert_eq!(diagnostic(186051), "receive timed out; original inner Mach send failed; cleanup: retained original observed; group signal rejected (EINVAL); original reaped");
    }

    #[test]
    fn inherited_child_stage_diagnostics_do_not_turn_timeout_into_success() {
        for (code, expected) in [
            (192041, "inherited original service right was absent"),
            (193041, "child registration syscall failed"),
            (194041, "child registration readback failed"),
            (195041, "child registration names differed"),
        ] {
            let value = diagnostic(code);
            assert!(value.starts_with("receive timed out; "));
            assert!(value.contains(expected));
            assert!(value.ends_with("group signal denied (EPERM); original reaped"));
        }
        // Old source's combined result remains historical, not relabelled.
        assert!(diagnostic(188041).contains("original inner registration restoration failed"));
    }

    #[test]
    fn subset_failure_diagnostics_keep_isolation_cleanup_and_child_lookup_distinct() {
        assert_eq!(
            diagnostic(29),
            "private service was not absent from the normal namespace"
        );
        assert_eq!(
            diagnostic(70),
            "exact private subset death notification or rights check failed"
        );
        assert_eq!(
            diagnostic(77),
            "private subset parent was not the exact normal namespace"
        );
        assert_eq!(diagnostic(197041), "receive timed out; private child service lookup failed; cleanup: retained original observed; group signal denied (EPERM); original reaped");
        // Old registered-slot evidence retains its old interpretation.
        assert!(diagnostic(192041).contains("inherited original service right was absent"));
    }

    #[test]
    fn subset_rpc_and_returned_right_failures_remain_distinct_without_relabelling_history() {
        for (code, expected) in [
            (198041, "private subset RPC refused bootstrap privilege"),
            (
                199041,
                "private subset RPC failed with another fixed error class",
            ),
            (200041, "private subset RPC returned no valid right"),
            (
                201041,
                "private subset RPC returned the normal namespace right",
            ),
            (202041, "private subset RPC destination was invalid"),
            (203041, "private subset RPC method was unavailable"),
            (204041, "private subset RPC was unsupported"),
            (205041, "private subset RPC refused kernel access"),
        ] {
            let value = diagnostic(code);
            assert!(value.starts_with(expected));
            assert!(value.ends_with("group signal denied (EPERM); original reaped"));
        }
        assert!(diagnostic(116041).starts_with("private bootstrap subset creation failed;"));
    }

    #[test]
    fn private_transport_diagnostics_preserve_real_bind_failures_and_legacy_meanings() {
        assert_eq!(diagnostic(232041), "occupied loopback control with reuse enabled: bind unexpectedly succeeded; cleanup: retained original observed; group signal denied (EPERM); original reaped");
        assert_eq!(
            diagnostic(111),
            "private peer-token PID is not the original unreaped child"
        );
        assert_eq!(
            diagnostic(140),
            "private original descriptor frame shape or EOF differs"
        );
        assert!(diagnostic(193041).contains("child registration syscall failed"));
        assert!(diagnostic(204041).contains("private subset RPC was unsupported"));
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

    #[test]
    fn resource_set_diagnostics_preserve_rejection_and_cleanup_stages() {
        for (code, expected) in [
            (141, "resource-set transfer lacks an exact descriptor"),
            (142, "resource-set transfer has an extra descriptor"),
            (143, "resource-set sockets have duplicate kernel identities"),
            (144, "resource-set socket role or flags differ"),
            (
                145,
                "resource-set assigned address differs from frozen parent",
            ),
            (146, "resource-set descriptor cleanup failed"),
            (147, "resource-set declared count differs"),
            (148, "resource-set fileport reference cleanup failed"),
            (149, "resource-set socket identity read failed"),
            (
                150,
                "resource-set negative control did not reach its exact rejection",
            ),
        ] {
            assert_eq!(diagnostic(code), expected);
            let encoded = diagnostic(100000 + code * 1000 + 41);
            assert!(encoded.starts_with(expected));
            assert!(encoded.ends_with("group signal denied (EPERM); original reaped"));
        }
    }

    #[test]
    fn missing_resource_descriptor_cannot_supply_custody() {
        probe(3);
    }

    #[test]
    fn extra_resource_descriptor_cannot_supply_custody() {
        probe(4);
    }

    #[test]
    fn duplicate_resource_identity_cannot_supply_custody() {
        probe(5);
    }

    #[test]
    fn wrong_resource_role_cannot_supply_custody() {
        probe(6);
    }

    #[test]
    fn changed_assigned_resource_address_cannot_supply_custody() {
        probe(7);
    }
}
