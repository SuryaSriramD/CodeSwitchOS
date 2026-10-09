fn main() {
    println!("cargo:rerun-if-changed=src/ordinary_isolation_host.m");
    println!("cargo:rerun-if-changed=src/ordinary_local_peer.c");
    println!("cargo:rerun-if-changed=src/ordinary_endpoint_fileport_probe.c");
    println!("cargo:rerun-if-changed=src/ordinary_endpoint_fileport_fixture.c");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/ordinary_isolation_host.m")
            .flag("-fobjc-exceptions")
            .warnings(true)
            .compile("codeswitch_continuity_isolation_host");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=Security");
        println!("cargo:rustc-link-lib=framework=Virtualization");
        cc::Build::new()
            .file("src/ordinary_local_peer.c")
            .file("src/ordinary_endpoint_fileport_probe.c")
            .flag_if_supported("-std=c11")
            .warnings(true)
            .compile("codeswitch_original_local_peer");
        // Disposable test executable only: never a shipped resource/helper
        // purpose. Use the already-locked SDK compiler tool, not a download.
        let fixture = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"))
            .join("codeswitch-fileport-fixture");
        let mut compile = cc::Build::new().get_compiler().to_command();
        let status = compile
            .arg("-std=c11")
            .arg("src/ordinary_endpoint_fileport_fixture.c")
            .arg("-lproc")
            .arg("-lbsm")
            .arg("-o")
            .arg(&fixture)
            .status()
            .expect("compile standalone fileport fixture");
        assert!(
            status.success(),
            "standalone fileport fixture compilation failed"
        );
        println!(
            "cargo:rustc-env=CODESWITCH_FILEPORT_PROBE_FIXTURE={}",
            fixture.display()
        );
        println!("cargo:rustc-link-lib=proc");
        println!("cargo:rustc-link-lib=bsm");
    }
}
