use super::*;
fn paths() -> ExperimentConfigurationPaths {
    ExperimentConfigurationPaths {
        runtime: "/CodeSwitchOS-Synthetic/bin/codex".into(),
        helper: "/CodeSwitchOS-Synthetic/bin/codeswitch-runner-sidecar".into(),
        fixture: "/CodeSwitchOS-Synthetic/volume/codeswitch-qualification-fixture".into(),
        configuration_root: "/CodeSwitchOS-Synthetic/volume/codeswitch-qualification-configuration"
            .into(),
    }
}
fn rendered() -> RenderedConfiguration {
    render_paths(
        paths(),
        codeswitch_workspace::QualificationPhysicalIdentity {
            device: 1,
            inode: 2,
        },
        "a".repeat(64),
    )
    .unwrap()
}
#[test]
fn exact_render_matches_independently_reviewed_golden_and_retained_native_harness_semantics() {
    let r = rendered();
    let golden = include_bytes!("../tests/fixtures/experiment-configuration/sidecar-v2.toml");
    assert_eq!(r.toml, golden);
    let current: toml::Value = toml::from_str(std::str::from_utf8(&r.toml).unwrap()).unwrap();
    let report: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../docs/verification/codex-temp-boundary-20260916-glob-deny.json"
    ))
    .unwrap();
    let historical = report["configuration"].as_str().unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(historical.as_bytes())),
        "608190680a9cc0098949b2607202eb15d751b9c3d4e6ed2b4b5bc8e55a076b32"
    );
    let retained: toml::Value = toml::from_str(historical).unwrap();
    for key in [
        "approval_policy",
        "web_search",
        "cli_auth_credentials_store",
        "analytics",
        "features",
        "agents",
        "mcp_servers",
        "shell_environment_policy",
    ] {
        assert_eq!(current.get(key), retained.get(key), "{key}");
    }
    let native = &retained["permissions"]["codeswitch_fixture"];
    for id in [
        "codeswitch_qualification_startup_ro_v2",
        "codeswitch_qualification_command_rw_v2",
    ] {
        let profile = &current["permissions"][id];
        assert_eq!(profile.get("extends"), native.get("extends"));
        assert_eq!(profile["network"], native["network"]);
        for key in [
            ":root",
            ":minimal",
            ":tmpdir",
            ":slash_tmp",
            "/tmp/**",
            "/private/tmp/**",
            "/var/tmp/**",
            "/private/var/tmp/**",
            "/tmp",
            "/private/tmp",
        ] {
            assert_eq!(
                profile["filesystem"][key], native["filesystem"][key],
                "{id}:{key}"
            );
        }
    }
    assert!(!std::str::from_utf8(&r.toml).unwrap().contains("Python"));
}
#[test]
fn runtime_temp_is_distinct_from_fixture_canaries_and_component_hashes_bind_exact_values() {
    let r = rendered();
    let b = &r.binding;
    assert_eq!(
        b.environment["TMPDIR"],
        "/CodeSwitchOS-Synthetic/volume/codeswitch-qualification-configuration/runtime-tmp"
    );
    assert_eq!(
        b.environment.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["CODEX_HOME", "HOME", "LANG", "PATH", "TMPDIR"]
    );
    for profile in &b.permissions {
        for path in [
            "/CodeSwitchOS-Synthetic/volume/codeswitch-qualification-fixture/tmp",
            "/CodeSwitchOS-Synthetic/volume/codeswitch-qualification-fixture/cache",
            &b.environment["TMPDIR"],
        ] {
            assert!(profile
                .filesystem
                .iter()
                .any(|r| r.target == path && r.access == "deny"));
        }
    }
    assert_eq!(
        b.configuration_sha256,
        format!("{:x}", Sha256::digest(&r.toml))
    );
    assert_eq!(b.configuration_bytes, r.toml.len() as u64);
    for change in 0..5 {
        let mut changed = b.clone();
        match change {
            0 => changed
                .environment
                .insert("TMPDIR".into(), "/foreign".into()),
            1 => {
                changed.command.arguments.push("--foreign".into());
                None
            }
            2 => {
                changed.permissions[0].filesystem[0].access = "read".into();
                None
            }
            3 => {
                changed.parent_identity.inode += 1;
                None
            }
            _ => {
                changed.configuration_sha256 = "b".repeat(64);
                None
            }
        };
        assert!(validate_binding(&changed).is_err());
    }
}
#[test]
fn toml_quoting_preserves_literal_path_keys_without_interpolation() {
    let mut p = paths();
    p.helper = "/CodeSwitchOS-Synthetic/bin/a \"quoted\" helper".into();
    let r = render_paths(
        p.clone(),
        codeswitch_workspace::QualificationPhysicalIdentity {
            device: 1,
            inode: 2,
        },
        "a".repeat(64),
    )
    .unwrap();
    let value: toml::Value = toml::from_str(std::str::from_utf8(&r.toml).unwrap()).unwrap();
    assert_eq!(
        value["permissions"]["codeswitch_qualification_command_rw_v2"]["filesystem"]
            [p.helper.to_str().unwrap()]
        .as_str(),
        Some("read")
    );
}
#[test]
fn unsupported_paths_overlap_and_old_runtime_root_are_not_instantiated() {
    for bad in [
        "/tmp/codex",
        "/private/tmp/codex",
        "/var/tmp/codex",
        "/private/var/tmp/codex",
        "relative",
        "/root/../codex",
        "/root/./codex",
        "/root//codex",
        "/root/evil\nline",
        "/root/evil\\key",
    ] {
        let mut p = paths();
        p.helper = bad.into();
        assert!(
            render_paths(
                p,
                codeswitch_workspace::QualificationPhysicalIdentity {
                    device: 1,
                    inode: 2
                },
                "a".repeat(64)
            )
            .is_err(),
            "{bad}"
        );
    }
    let mut p = paths();
    p.helper = p.runtime.clone();
    assert!(render_paths(
        p,
        codeswitch_workspace::QualificationPhysicalIdentity {
            device: 1,
            inode: 2
        },
        "a".repeat(64)
    )
    .is_err());
    assert!(paths()
        .resolve(QualificationPathSlot::CanaryRuntimeReadRoot)
        .is_err());
}

#[test]
fn dynamic_path_slots_reject_glob_syntax_even_when_toml_quoted() {
    for mark in ['*', '?', '[', ']', '{', '}'] {
        let mut helper = paths();
        helper.helper = format!("/CodeSwitchOS-Synthetic/bin/helper{mark}").into();
        assert!(render_paths(
            helper,
            codeswitch_workspace::QualificationPhysicalIdentity {
                device: 1,
                inode: 2
            },
            "a".repeat(64)
        )
        .is_err());
        let mut root = paths();
        root.fixture =
            format!("/CodeSwitchOS-Synthetic/volume{mark}/codeswitch-qualification-fixture").into();
        root.configuration_root =
            format!("/CodeSwitchOS-Synthetic/volume{mark}/codeswitch-qualification-configuration")
                .into();
        assert!(render_paths(
            root,
            codeswitch_workspace::QualificationPhysicalIdentity {
                device: 1,
                inode: 2
            },
            "a".repeat(64)
        )
        .is_err());
    }
}
