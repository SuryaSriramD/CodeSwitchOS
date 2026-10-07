//! Separate, unqualified OS policy candidate. Proxy environment alone does not
//! deny direct TCP, IPv6, UDP, UNIX sockets, DNS, PAC or alternate HTTP clients.
//! Every route and self-exec epoch needs genuine native qualification before
//! an accepting startup owner can construct its activation seal.
pub const TEMPLATE: &str = "codex-0.153.4-ordinary-loopback-tls-v1";
pub const OUTER_GUARD: &str = include_str!("ordinary_egress_guard.sb");

/// No IO and no execution authority. An original native-owned listener supplies
/// the port; neither a user-configured address nor wildcard is accepted.
pub fn guard_parameters(
    executable: &std::path::Path,
    fixture: &std::path::Path,
    configuration: &std::path::Path,
    original_listener_port: u16,
) -> Option<Vec<String>> {
    if original_listener_port == 0 {
        return None;
    }
    let mut arguments = super::recipe::guard_parameters(executable, fixture, configuration)?;
    if arguments.pop().as_deref() != Some(super::recipe::OUTER_GUARD)
        || arguments.pop().as_deref() != Some("-p")
    {
        return None;
    }
    arguments.extend([
        "-D".into(),
        format!("PROXY_ADDRESS=127.0.0.1:{original_listener_port}"),
        "-p".into(),
        OUTER_GUARD.into(),
    ]);
    Some(arguments)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinct_policy_never_mutates_signedout_guard_or_permits_arbitrary_addresses() {
        let p = std::path::Path::new;
        let args = guard_parameters(
            p("/bin/runtime"),
            p("/owned/fixture"),
            p("/owned/configuration"),
            12345,
        )
        .unwrap();
        assert!(args.contains(&"PROXY_ADDRESS=127.0.0.1:12345".into()));
        assert_eq!(args.last().unwrap(), OUTER_GUARD);
        assert!(!super::super::recipe::OUTER_GUARD.contains("allow network"));
        assert!(OUTER_GUARD.contains("(deny network*)"));
        assert!(OUTER_GUARD.contains("(deny process-fork)"));
        assert!(guard_parameters(
            p("/bin/runtime"),
            p("/owned/fixture"),
            p("/owned/configuration"),
            0
        )
        .is_none());
    }
}
