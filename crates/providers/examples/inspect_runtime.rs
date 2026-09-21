//! Explicit zero-inference installation inspection. Prints only the allowlisted
//! public observation; never raw configuration, environment or provider errors.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let observation = codeswitch_providers::connection::inspection::inspect_codex_runtime()?;
    println!("{}", serde_json::to_string_pretty(&observation)?);
    Ok(())
}
