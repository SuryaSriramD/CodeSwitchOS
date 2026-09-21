fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "{}",
        serde_json::to_string_pretty(&codeswitch_providers::discover_runtimes())?
    );
    Ok(())
}
