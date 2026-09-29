use super::*;
use zip::write::SimpleFileOptions;
fn package(manifest: Value, extra: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("extension/package.json", options).unwrap();
    zip.write_all(&serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    for (path, bytes) in extra {
        zip.start_file(*path, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}
fn manifest(version: &str) -> Value {
    serde_json::json!({"name":"theme","publisher":"fixture","version":version,"engines":{"vscode":"^1.85.0"},"contributes":{"themes":[{"label":"Fixture","uiTheme":"vs","path":"./theme.json"}]}})
}
fn theme(version: &str) -> Vec<u8> {
    package(
        manifest(version),
        &[(
            "extension/theme.json",
            b"{\"colors\":{\"editor.background\":\"#ffffff\"}}",
        )],
    )
}
#[test]
fn install_activation_rollback_and_uninstall_keep_exact_immutable_packages() {
    let dir = tempfile::tempdir().unwrap();
    let one = theme("1.0.0");
    let two = theme("2.0.0");
    let first = inspect(&one).unwrap().view;
    assert!(first.compatible);
    assert!(install(dir.path(), &one, "wrong").is_err());
    let installed = install(dir.path(), &one, &first.hash).unwrap();
    assert!(!installed.enabled);
    assert!(runtimes(dir.path()).unwrap().is_empty());
    change(
        dir.path(),
        ChangeRequest {
            id: first.id.clone(),
            action: Change::Enable,
        },
    )
    .unwrap();
    assert_eq!(runtimes(dir.path()).unwrap().len(), 1);
    let second = inspect(&two).unwrap().view;
    install(dir.path(), &two, &second.hash).unwrap();
    assert!(runtimes(dir.path()).unwrap().is_empty());
    change(
        dir.path(),
        ChangeRequest {
            id: first.id.clone(),
            action: Change::SelectVersion {
                hash: first.hash.clone(),
            },
        },
    )
    .unwrap();
    change(
        dir.path(),
        ChangeRequest {
            id: first.id.clone(),
            action: Change::Enable,
        },
    )
    .unwrap();
    assert_eq!(runtimes(dir.path()).unwrap()[0].version, "1.0.0");
    change(
        dir.path(),
        ChangeRequest {
            id: first.id,
            action: Change::Uninstall,
        },
    )
    .unwrap();
    assert!(runtimes(dir.path()).unwrap().is_empty());
    assert!(package_path(dir.path(), &first.hash).unwrap().is_file());
}
#[test]
fn unsupported_node_browser_dependencies_and_traversal_are_rejected() {
    let mut m = manifest("1.0.0");
    m["main"] = Value::String("index.js".into());
    assert!(
        !inspect(&package(m, &[("extension/theme.json", b"{}")]))
            .unwrap()
            .view
            .compatible
    );
    let mut m = manifest("1.0.0");
    m["extensionDependencies"] = serde_json::json!(["publisher.other"]);
    assert!(
        !inspect(&package(m, &[("extension/theme.json", b"{}")]))
            .unwrap()
            .view
            .compatible
    );
    let mut m = manifest("1.0.0");
    m["browser"] = Value::String("index.js".into());
    assert!(
        !inspect(&package(
            m,
            &[
                ("extension/theme.json", b"{}"),
                ("extension/index.js", b"exports.activate=()=>{}")
            ]
        ))
        .unwrap()
        .view
        .compatible
    );
    assert!(inspect(&package(
        manifest("1.0.0"),
        &[
            ("extension/theme.json", b"{}"),
            ("extension/../../escape", b"x")
        ]
    ))
    .is_err());
    assert!(inspect(&package(
        manifest("1.0.0"),
        &[
            ("extension/theme.json", b"{}"),
            ("extension/Theme.json", b"{}")
        ]
    ))
    .is_err());
    let bomb = vec![0u8; 1024 * 1024];
    assert!(inspect(&package(
        manifest("1.0.0"),
        &[("extension/theme.json", b"{}"), ("extension/bomb", &bomb)]
    ))
    .is_err());
}
#[test]
fn maintained_dracula_release_and_pinned_browser_fixture_match_named_profiles() {
    let theme = include_bytes!("../../../../extension-fixtures/upstream/dracula-2.24.3.vsix");
    let inspected = inspect(theme).unwrap();
    assert_eq!(inspected.view.id, "dracula-theme.theme-dracula");
    assert_eq!(inspected.view.version, "2.24.3");
    assert!(inspected.view.compatible, "{:?}", inspected.view.reasons);
    let fixture = include_bytes!("../../../../extension-fixtures/codeswitch-language-0.1.0.vsix");
    let inspected = inspect(fixture).unwrap();
    assert!(inspected.view.compatible, "{:?}", inspected.view.reasons);
    assert!(inspected
        .view
        .capabilities
        .iter()
        .any(|s| s.contains("pinned")));
    let dir = tempfile::tempdir().unwrap();
    let view = inspected.view;
    install(dir.path(), fixture, &view.hash).unwrap();
    change(
        dir.path(),
        ChangeRequest {
            id: view.id,
            action: Change::Enable,
        },
    )
    .unwrap();
    let runtime = runtimes(dir.path()).unwrap().remove(0);
    assert_eq!(runtime.profile, "codeswitch-demo-v1");
    assert_eq!(
        read_asset(
            dir.path(),
            asset_request(&runtime, runtime.browser_entry.as_ref().unwrap())
        )
        .unwrap(),
        include_bytes!("../../../../extension-fixtures/codeswitch-language/extension.js")
    );
    let json = serde_json::to_value(&runtime).unwrap();
    assert!(json.get("browserSource").is_none());
    assert!(json["activationGeneration"].is_string());
}

const PRETTIER: &[u8] =
    include_bytes!("../../../../extension-fixtures/upstream/prettier-vscode-12.4.0.vsix");
const YAML: &[u8] =
    include_bytes!("../../../../extension-fixtures/upstream/vscode-yaml-1.24.0-298.vsix");
fn asset_request(runtime: &ExtensionRuntime, path: &str) -> AssetRequest {
    AssetRequest {
        id: runtime.id.clone(),
        hash: runtime.hash.clone(),
        activation_generation: runtime.activation_generation.clone(),
        path: path.into(),
    }
}
fn enable(root: &Path, bytes: &[u8]) -> ExtensionRuntime {
    let view = inspect(bytes).unwrap().view;
    let installed = install(root, bytes, &view.hash).unwrap();
    assert!(!installed.enabled);
    assert!(installed.activation_generation.is_none());
    change(
        root,
        ChangeRequest {
            id: view.id,
            action: Change::Enable,
        },
    )
    .unwrap();
    runtimes(root).unwrap().remove(0)
}

#[test]
fn released_prettier_and_yaml_archives_expose_verified_browser_and_worker_assets() {
    for (bytes, profile, browser, expected_hash) in [
        (
            PRETTIER,
            "prettier-web-12.4.0",
            "dist/web-extension.cjs",
            BROWSER_PROFILES[1].hash,
        ),
        (
            YAML,
            "yaml-web-1.24.0",
            "dist/extension-web.js",
            BROWSER_PROFILES[2].hash,
        ),
    ] {
        let package = inspect(bytes).unwrap();
        assert_eq!(package.view.hash, expected_hash);
        assert!(package.view.compatible, "{:?}", package.view.reasons);
        assert_eq!(package.profile, profile);
        assert_eq!(package.browser_entry.as_deref(), Some(browser));
        let dir = tempfile::tempdir().unwrap();
        let runtime = enable(dir.path(), bytes);
        assert_eq!(runtime.profile, profile);
        assert_eq!(runtime.browser_entry.as_deref(), Some(browser));
        let descriptor = runtime
            .files
            .iter()
            .find(|file| file.path == browser)
            .unwrap();
        let source = read_asset(dir.path(), asset_request(&runtime, browser)).unwrap();
        assert_eq!(source, package.files[&format!("extension/{browser}")]);
        assert_eq!(hash(&source), descriptor.sha256);
        assert_eq!(source.len() as u64, descriptor.size);
        assert_eq!(descriptor.mime_type, "application/javascript");
        if profile.starts_with("prettier") {
            assert!(descriptor.size > FILE_MAX);
            assert!(descriptor.size <= EXECUTABLE_MAX);
        } else {
            let worker = "dist/languageserver-web.js";
            let descriptor = runtime
                .files
                .iter()
                .find(|file| file.path == worker)
                .unwrap();
            let source = read_asset(dir.path(), asset_request(&runtime, worker)).unwrap();
            assert_eq!(hash(&source), descriptor.sha256);
            assert!(source.len() > 100_000);
            assert!(runtime
                .assets
                .contains_key("./syntaxes/yaml.tmLanguage.json"));
            assert!(runtime
                .files
                .iter()
                .any(|file| file.path == "language-configuration.json"));
        }
    }
}

#[test]
fn repackaged_or_impersonating_archives_do_not_inherit_executable_profiles() {
    for bytes in [
        YAML,
        include_bytes!("../../../../extension-fixtures/codeswitch-language-0.1.0.vsix").as_slice(),
    ] {
        let original = inspect(bytes).unwrap();
        let members: Vec<_> = original
            .files
            .iter()
            .filter(|(path, _)| path.as_str() != "extension/package.json")
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
            .collect();
        let changed = package(original.manifest.clone(), &members);
        assert_ne!(hash(bytes), hash(&changed));
        let inspected = inspect(&changed).unwrap();
        assert!(!inspected.view.compatible);
        assert!(inspected
            .view
            .reasons
            .iter()
            .any(|reason| reason.contains("allowlist")));
    }
    let original = inspect(PRETTIER).unwrap();
    let members: Vec<_> = original
        .files
        .iter()
        .filter(|(path, _)| path.as_str() != "extension/package.json")
        .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
        .collect();
    let changed = package(original.manifest.clone(), &members);
    assert!(
        inspect(&changed).err().unwrap().contains("size"),
        "Repacked Prettier must lose the larger executable-member allowance."
    );
    let profile = Some(&BROWSER_PROFILES[1]);
    assert_eq!(
        member_limit(profile, "extension/dist/web-extension.cjs"),
        8 * 1024 * 1024
    );
    assert_eq!(
        member_limit(None, "extension/dist/web-extension.cjs"),
        4 * 1024 * 1024
    );
    assert_eq!(
        member_limit(profile, "extension/assets/payload.bin"),
        4 * 1024 * 1024
    );
    assert_eq!(
        member_limit(profile, "extension/package.json"),
        4 * 1024 * 1024
    );
}

#[test]
fn assets_require_exact_live_activation_and_are_revoked_on_every_lifecycle_change() {
    let dir = tempfile::tempdir().unwrap();
    let first = enable(dir.path(), &theme("1.0.0"));
    assert!(read_asset(dir.path(), asset_request(&first, "theme.json")).is_ok());
    for path in [
        "../catalog.json",
        "/tmp/secret",
        "./theme.json",
        "theme.json/",
        "a/../../theme.json",
        "a\\theme.json",
        "extension/theme.json",
        "missing.js",
    ] {
        assert!(
            read_asset(dir.path(), asset_request(&first, path)).is_err(),
            "{path}"
        );
    }
    let mut wrong = asset_request(&first, "theme.json");
    wrong.id = "another.extension".into();
    assert!(read_asset(dir.path(), wrong).is_err());
    let mut wrong = asset_request(&first, "theme.json");
    wrong.hash = "0".repeat(64);
    assert!(read_asset(dir.path(), wrong).is_err());
    change(
        dir.path(),
        ChangeRequest {
            id: first.id.clone(),
            action: Change::Disable,
        },
    )
    .unwrap();
    assert!(read_asset(dir.path(), asset_request(&first, "theme.json")).is_err());
    change(
        dir.path(),
        ChangeRequest {
            id: first.id.clone(),
            action: Change::Enable,
        },
    )
    .unwrap();
    let second = runtimes(dir.path()).unwrap().remove(0);
    assert_ne!(first.activation_generation, second.activation_generation);
    assert!(read_asset(dir.path(), asset_request(&first, "theme.json")).is_err());
    let two = theme("2.0.0");
    install(dir.path(), &two, &hash(&two)).unwrap();
    assert!(read_asset(dir.path(), asset_request(&second, "theme.json")).is_err());
    change(
        dir.path(),
        ChangeRequest {
            id: first.id.clone(),
            action: Change::SelectVersion {
                hash: first.hash.clone(),
            },
        },
    )
    .unwrap();
    change(
        dir.path(),
        ChangeRequest {
            id: first.id.clone(),
            action: Change::Enable,
        },
    )
    .unwrap();
    let restored = runtimes(dir.path()).unwrap().remove(0);
    assert_ne!(restored.activation_generation, first.activation_generation);
    assert!(read_asset(dir.path(), asset_request(&first, "theme.json")).is_err());
    change(
        dir.path(),
        ChangeRequest {
            id: first.id.clone(),
            action: Change::Uninstall,
        },
    )
    .unwrap();
    assert!(read_asset(dir.path(), asset_request(&restored, "theme.json")).is_err());
}

#[test]
fn legacy_enabled_catalogues_gain_one_stable_generation_without_disabling_themes() {
    let dir = tempfile::tempdir().unwrap();
    let first = enable(dir.path(), &theme("1.0.0"));
    let path = dir.path().join("catalog.json");
    let mut old: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    old["entries"][0]
        .as_object_mut()
        .unwrap()
        .remove("activationGeneration");
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let migrated = runtimes(dir.path()).unwrap().remove(0);
    let reread = runtimes(dir.path()).unwrap().remove(0);
    assert_eq!(migrated.activation_generation, reread.activation_generation);
    assert_ne!(migrated.activation_generation, first.activation_generation);
    assert_eq!(migrated.profile, "declarative-v1");
    assert!(catalog(dir.path()).unwrap().entries[0].enabled);
    assert!(read_asset(dir.path(), asset_request(&migrated, "theme.json")).is_ok());
}

#[test]
fn binary_assets_keep_exact_bytes_and_tampering_is_rejected_before_enable_and_each_read() {
    let binary = &[0u8, 255, 128, 1, 0, 254];
    let bytes = package(
        manifest("1.0.0"),
        &[
            ("extension/theme.json", b"{}"),
            ("extension/image.bin", binary),
        ],
    );
    let dir = tempfile::tempdir().unwrap();
    let runtime = enable(dir.path(), &bytes);
    let descriptor = runtime
        .files
        .iter()
        .find(|file| file.path == "image.bin")
        .unwrap();
    assert_eq!(descriptor.mime_type, "application/octet-stream");
    assert_eq!(
        read_asset(dir.path(), asset_request(&runtime, "image.bin")).unwrap(),
        binary
    );
    assert_eq!(descriptor.sha256, hash(binary));
    let path = package_path(dir.path(), &runtime.hash).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(path, theme("2.0.0")).unwrap();
    assert!(
        read_asset(dir.path(), asset_request(&runtime, "theme.json"))
            .unwrap_err()
            .contains("changed")
    );
    assert!(runtimes(dir.path()).is_err());
    assert!(change(
        dir.path(),
        ChangeRequest {
            id: runtime.id,
            action: Change::Enable
        }
    )
    .is_err());
}
