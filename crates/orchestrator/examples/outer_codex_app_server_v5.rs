//! Opt-in local research only. Cargo tests never run the native experiment.
#[cfg(target_os = "macos")]
#[path = "support/outer_codex_app_server_v5.rs"]
mod harness;

fn main() {
    if std::env::args_os().skip(1).collect::<Vec<_>>() != ["--run"] {
        eprintln!("Explicit opt-in required: outer_codex_app_server_v5 --run");
        std::process::exit(2);
    }
    #[cfg(target_os = "macos")]
    match harness::run() {
        Ok((path, accepted)) => {
            println!("Research evidence retained: {}", path.display());
            println!("Observed App Server fixed matrix: {accepted}; execution available: false");
            if !accepted {
                std::process::exit(1);
            }
        }
        Err(_) => {
            eprintln!("Research setup/report failure; retained evidence may be incomplete");
            std::process::exit(1);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("This fixed research experiment requires macOS.");
        std::process::exit(2);
    }
}
