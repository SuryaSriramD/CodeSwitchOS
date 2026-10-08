#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[used]
#[cfg_attr(target_os = "macos", link_section = "__DATA_CONST,__csapp")]
static APPLICATION_CAPABILITIES: [u8; 128] =
    codeswitch_orchestrator::release_update::compiled_application_capabilities(env!(
        "CARGO_PKG_VERSION"
    ));

fn main() {
    std::hint::black_box(&APPLICATION_CAPABILITIES);
    codeswitch_desktop::run();
}
