fn main() -> std::process::ExitCode {
    let mut arguments = std::env::args_os();
    let _executable = arguments.next();
    if let Some(mode) = arguments.next() {
        #[cfg(not(unix))]
        let _ = mode;
        #[cfg(unix)]
        if mode == codeswitch_runner::qualification_canary::QUALIFICATION_CANARY_ARGUMENT {
            if let Some(request) = arguments.next() {
                if arguments.next().is_none() {
                    return std::process::ExitCode::from(
                        codeswitch_runner::qualification_canary::serve_qualification_canary(
                            &request,
                        ),
                    );
                }
            }
        }
        // Every other command-line surface remains rejected. The fixed canary
        // branch never accepts runner control or arbitrary launch arguments.
        return std::process::ExitCode::from(2);
    }
    #[cfg(unix)]
    {
        std::process::ExitCode::from(codeswitch_runner::serve_stdio())
    }
    #[cfg(not(unix))]
    {
        std::process::ExitCode::from(2)
    }
}
