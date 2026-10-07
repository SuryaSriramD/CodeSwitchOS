//! Fixed signed-out metadata experiment. Requested settings are not effective
//! containment, a qualified account, or an ordinary inference grant.

pub const TEMPLATE: &str = "codex-0.153.4-ordinary-metadata-signedout-v1";
pub const SOURCE_COMMIT: &str = "3d2ee51ca2d5db578f328aa75e20aa22c0197c9a";
pub const MAX_RUNTIME_MS: u64 = 8_000;
pub const MAX_STREAM_BYTES: usize = 1024 * 1024;
pub const MAX_LINE_BYTES: usize = 256 * 1024;

// Only real feature keys at the exact source commit. Removed compatibility
// flags (apply_patch_freeform, plugin_hooks, remote_control) are not controls.
pub const DISABLED_FEATURES: &[&str] = &[
    "shell_tool",
    "unified_exec",
    "code_mode",
    "code_mode_host",
    "multi_agent",
    "hooks",
    "plugins",
    "remote_plugin",
    "apps",
    "tool_suggest",
    "remote_models",
    "skill_mcp_dependency_install",
    "skill_search",
    "in_app_browser",
    "browser_use",
    "browser_use_external",
    "computer_use",
    "view_image",
];

/// Written only into a newly owned, signed-out fixture by the native owner.
/// Empty tables alone do not erase merged configuration; the metadata parser
/// independently refuses residual provider/MCP/hook configuration.
pub fn configuration() -> String {
    let mut text = String::from(
        "model_provider = \"openai\"\nforced_login_method = \"chatgpt\"\n\
         cli_auth_credentials_store = \"file\"\nsandbox_mode = \"read-only\"\n\
         approval_policy = \"never\"\nweb_search = \"disabled\"\n\
         [analytics]\nenabled = false\n[model_providers]\n[mcp_servers]\n[hooks]\n\
         [features]\nskip_host_skill_discovery = true\n",
    );
    for feature in DISABLED_FEATURES {
        text.push_str(feature);
        text.push_str(" = false\n");
    }
    text
}

/// Requested environment configuration for a future separately qualified
/// variant. The metadata-only stager does not write this file and no current
/// observation proves that a lazy environment branch was exercised or denied.
/// This metadata protocol never creates a thread or a turn.
pub const ENVIRONMENTS: &str = "default = \"none\"\ninclude_local = false\nenvironments = []\n";

pub fn arguments() -> Vec<String> {
    vec![
        "app-server".into(),
        "--stdio".into(),
        "--strict-config".into(),
    ]
}

/// Unsupported OS research policy, not an accepted ordinary-runtime profile.
/// The original native owner must bind these exact bytes and all path objects,
/// and qualify positive/restricted controls before attempting metadata startup.
pub const OUTER_GUARD: &str = include_str!("ordinary_startup_guard.sb");
pub const OUTER_GUARD_WRAPPER: &str = "/usr/bin/sandbox-exec";

/// Fixed parameter encoding only; this function performs no IO and supplies no
/// native ownership, launch, path validation or process-containment evidence.
pub fn guard_parameters(
    executable: &std::path::Path,
    fixture: &std::path::Path,
    configuration: &std::path::Path,
) -> Option<Vec<String>> {
    let repository = fixture.join("repository");
    let git = repository.join(".git");
    let home = configuration.join("home");
    let provider_home = configuration.join("provider-home");
    let config_file = provider_home.join("config.toml");
    let runtime_tmp = configuration.join("runtime-tmp");
    let pairs = [
        ("EXECUTABLE", executable),
        ("FIXTURE", fixture),
        ("REPOSITORY", &repository),
        ("GIT", &git),
        ("CONFIGURATION", configuration),
        ("HOME", &home),
        ("PROVIDER_HOME", &provider_home),
        ("CONFIG_FILE", &config_file),
        ("RUNTIME_TMP", &runtime_tmp),
    ];
    let mut arguments = Vec::new();
    for (name, path) in pairs {
        let text = path.to_str()?;
        if !path.is_absolute()
            || text.len() > 4096
            || text.chars().any(char::is_control)
            || text.split('/').any(|part| matches!(part, "." | ".."))
            || path.components().any(|p| {
                matches!(
                    p,
                    std::path::Component::ParentDir | std::path::Component::CurDir
                )
            })
        {
            return None;
        }
        arguments.push("-D".into());
        arguments.push(format!("{name}={text}"));
    }
    arguments.push("-p".into());
    arguments.push(OUTER_GUARD.into());
    Some(arguments)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_recipe_has_no_thread_model_login_or_removed_flag_control() {
        assert_eq!(arguments(), ["app-server", "--stdio", "--strict-config"]);
        assert!(!DISABLED_FEATURES.contains(&"apply_patch_freeform"));
        assert!(!DISABLED_FEATURES.contains(&"plugin_hooks"));
        assert!(!DISABLED_FEATURES.contains(&"remote_control"));
        assert!(ENVIRONMENTS.contains("include_local = false"));
        for feature in DISABLED_FEATURES {
            assert!(configuration().contains(&format!("{feature} = false\n")));
        }
    }
}
