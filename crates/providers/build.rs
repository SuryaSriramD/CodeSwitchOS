fn main() {
    println!("cargo:rerun-if-changed=src/ordinary_local_peer.c");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/ordinary_local_peer.c")
            .flag_if_supported("-std=c11")
            .warnings(true)
            .compile("codeswitch_original_local_peer");
        println!("cargo:rustc-link-lib=proc");
    }
}
