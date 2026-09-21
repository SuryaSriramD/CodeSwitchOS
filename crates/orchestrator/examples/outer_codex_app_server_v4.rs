//! Opt-in local research only. Cargo tests never run the native experiment.
#[cfg(target_os = "macos")]
#[path = "support/outer_codex_app_server_v4.rs"]
mod harness;

fn main() {
    if std::env::args_os().skip(1).collect::<Vec<_>>() != ["--run"] {
        eprintln!("Explicit opt-in required: outer_codex_app_server_v4 --run");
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
        Err(error) => {
            eprintln!("Research setup/report failure: {error}");
            std::process::exit(1);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("This fixed research experiment requires macOS.");
        std::process::exit(2);
    }
}
