//! Separate read-only coordinator policy candidate, still unqualified. Proxy environment alone does not
//! deny direct TCP, IPv6, UDP, UNIX sockets, DNS, PAC or alternate HTTP clients.
//! Every route and self-exec epoch needs genuine native qualification before
//! an accepting startup owner can construct its activation seal.
pub const TEMPLATE: &str = "codex-0.153.4-ordinary-coordinator-readonly-v2";
pub const OUTER_GUARD: &str = include_str!("ordinary_coordinator_guard.sb");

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
    guard_parameters_for_repository(
        executable,
        &fixture.join("repository"),
        configuration,
        original_listener_port,
    )
}

pub fn guard_parameters_for_repository(
    executable: &std::path::Path,
    repository: &std::path::Path,
    configuration: &std::path::Path,
    original_listener_port: u16,
) -> Option<Vec<String>> {
    if original_listener_port == 0 {
        return None;
    }
    let fixture = repository.parent()?;
    let mut arguments = super::recipe::guard_parameters(executable, fixture, configuration)?;
    let replacement = [
        ("REPOSITORY", repository.to_path_buf()),
        ("GIT", repository.join(".git")),
    ];
    for (name, path) in replacement {
        let text = path.to_str()?;
        if !path.is_absolute()
            || text.len() > 4096
            || text.chars().any(char::is_control)
            || text.split('/').any(|part| matches!(part, "." | ".."))
        {
            return None;
        }
        let entry = arguments
            .iter_mut()
            .find(|arg| arg.starts_with(&format!("{name}=")))?;
        *entry = format!("{name}={text}");
    }
    if arguments.pop().as_deref() != Some(super::recipe::OUTER_GUARD)
        || arguments.pop().as_deref() != Some("-p")
    {
        return None;
    }
    arguments.extend([
        "-D".into(),
        format!("PROXY_ADDRESS=localhost:{original_listener_port}"),
        "-p".into(),
        OUTER_GUARD.into(),
    ]);
    Some(arguments)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn family_restricted_candidate_does_not_fall_back_to_any_host_or_family() {
        let p = std::path::Path::new;
        let args = guard_parameters(
            p("/bin/runtime"),
            p("/owned/fixture"),
            p("/owned/configuration"),
            4321,
        )
        .unwrap();
        assert!(args.contains(&"PROXY_ADDRESS=localhost:4321".into()));
        assert!(OUTER_GUARD.contains("(remote tcp4 (param \"PROXY_ADDRESS\"))"));
        assert!(!OUTER_GUARD.contains("(remote tcp (param"));
        assert!(!OUTER_GUARD.contains("*:*"));
        assert!(guard_parameters(
            p("/bin/runtime"),
            p("/owned/fixture"),
            p("/owned/configuration"),
            0
        )
        .is_none());
        assert!(super::super::egress_recipe::OUTER_GUARD.contains("(remote tcp (param"));
    }
}
