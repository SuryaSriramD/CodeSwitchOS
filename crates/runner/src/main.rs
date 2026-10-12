fn main() -> std::process::ExitCode {
    codeswitch_runner::build_compatibility::retain();
    let mut arguments = std::env::args_os();
    let _executable = arguments.next();
    if let Some(mode) = arguments.next() {
        #[cfg(unix)]
        if mode == codeswitch_runner::egress_canary_v2::ARGUMENT {
            if let Some(request) = arguments.next() {
                let epoch = arguments.next();
                if arguments.next().is_none()
                    && epoch
                        .as_ref()
                        .is_none_or(|value| value == "after-self-exec")
                {
                    return std::process::ExitCode::from(
                        codeswitch_runner::egress_canary_v2::serve(&request, epoch.is_some()),
                    );
                }
            }
            return std::process::ExitCode::from(2);
        }
        #[cfg(unix)]
        if mode == codeswitch_runner::external_dns::ARGUMENT {
            if let (Some(endpoint), Some(challenge)) = (arguments.next(), arguments.next()) {
                if arguments.next().is_none() {
                    return std::process::ExitCode::from(codeswitch_runner::external_dns::serve(
                        &endpoint, &challenge,
                    ));
                }
            }
            return std::process::ExitCode::from(2);
        }
        #[cfg(unix)]
        if mode == codeswitch_runner::release_dns::ARGUMENT {
            if let (Some(host), Some(challenge)) = (arguments.next(), arguments.next()) {
                if arguments.next().is_none() {
                    return std::process::ExitCode::from(codeswitch_runner::release_dns::serve(
                        &host, &challenge,
                    ));
                }
            }
            return std::process::ExitCode::from(2);
        }
        #[cfg(unix)]
        if mode == codeswitch_runner::egress_canary::ARGUMENT {
            if let Some(request) = arguments.next() {
                let epoch = arguments.next();
                if arguments.next().is_none()
                    && epoch
                        .as_ref()
                        .is_none_or(|value| value == "after-self-exec")
                {
                    return std::process::ExitCode::from(codeswitch_runner::egress_canary::serve(
                        &request,
                        epoch.is_some(),
                    ));
                }
            }
            return std::process::ExitCode::from(2);
        }
        #[cfg(unix)]
        if mode == codeswitch_runner::ordinary_dns::ARGUMENT {
            if let Some(challenge) = arguments.next() {
                if arguments.next().is_none() {
                    return std::process::ExitCode::from(codeswitch_runner::ordinary_dns::serve(
                        &challenge,
                    ));
                }
            }
            return std::process::ExitCode::from(2);
        }
        #[cfg(not(unix))]
        let _ = mode;
        #[cfg(unix)]
        if mode == codeswitch_runner::startup_canary::STARTUP_CANARY_ARGUMENT {
            if let Some(request) = arguments.next() {
                let epoch = arguments.next();
                if arguments.next().is_none()
                    && epoch
                        .as_ref()
                        .is_none_or(|value| value == "after-self-exec")
                {
                    return std::process::ExitCode::from(
                        codeswitch_runner::startup_canary::serve_startup_canary(
                            &request,
                            epoch.is_some(),
                        ),
                    );
                }
            }
            return std::process::ExitCode::from(2);
        }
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
