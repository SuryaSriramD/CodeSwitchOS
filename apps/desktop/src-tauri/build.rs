fn main() {
    let target = std::env::var("TARGET").expect("Cargo supplies a target triple");
    let helper = format!("binaries/codeswitch-runner-sidecar-{target}");
    println!("cargo:rerun-if-changed={helper}");
    assert!(
        std::path::Path::new(&helper).is_file(),
        "Private runner is not staged. Use the workspace commands `pnpm rust ...` or `pnpm desktop ...`, which build the matching runner before desktop compilation."
    );
    // External macOS volumes may expose binary AppleDouble ._*.json sidecars.
    // The explicit capability file also prevents accidental extra privilege manifests.
    println!("cargo:rerun-if-changed=capabilities/main.json");
    tauri_build::try_build(
        tauri_build::Attributes::new().capabilities_path_pattern("capabilities/main.json"),
    )
    .expect("Tauri configuration must build");
}
