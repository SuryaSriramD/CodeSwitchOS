//! A completed synchronous write/resize is subordinate to the original PTY.
//! It never proves shell/descendant/output/metadata settlement, and never
//! removes the parent terminal activity or releases its native writer.
use super::*;
use crate::native_activity::resources::Resources;

pub(crate) struct NativeTerminalControlCompletion {
    _no_git_launches: codeswitch_workspace::source_control::NoGitLaunches,
    original: Uuid,
    resources: Arc<Resources>,
    terminal: Arc<Terminal>,
}
impl NativeTerminalControlCompletion {
    pub(crate) fn matches(&self, original: Uuid, resources: &Arc<Resources>) -> bool {
        self.original == original && Arc::ptr_eq(&self.resources, resources)
    }
    pub(crate) fn retained(&self) -> Result<Arc<workbench::Retained>, String> {
        self.terminal
            .activity
            .as_ref()
            .cloned()
            .ok_or_else(|| "Original terminal activity is unavailable".into())
    }
}

pub(super) fn write(
    mut activity: workbench::Original,
    terminal: Arc<Terminal>,
    request: TerminalWrite,
) -> Result<(), String> {
    match observe_write(&mut activity, terminal, request) {
        Ok(Some(completion)) => activity.settle_terminal_control(completion),
        Ok(None) => activity.returned(),
        Err(error) => {
            activity.returned()?;
            Err(error)
        }
    }
}
pub(super) fn resize(
    mut activity: workbench::Original,
    terminal: Arc<Terminal>,
    request: TerminalResize,
) -> Result<(), String> {
    match observe_resize(&mut activity, terminal, request) {
        Ok(Some(completion)) => activity.settle_terminal_control(completion),
        Ok(None) => activity.returned(),
        Err(error) => {
            activity.returned()?;
            Err(error)
        }
    }
}

fn validate_original(
    activity: &workbench::Original,
    terminal: &Terminal,
    request: &TerminalRequest,
) -> Result<(), String> {
    let retained = terminal
        .activity
        .as_ref()
        .ok_or("Original terminal activity is unavailable")?;
    activity.validate_terminal_parent(retained)?;
    let parent = retained.resources()?;
    let resources = activity.resources();
    if terminal.project_id != request.project_id
        || terminal.id != request.session_id
        || terminal.core_instance != resources.session().instance()
        || terminal.core_generation != resources.session().generation()
        || !Arc::ptr_eq(parent.service(), resources.service())
        || !Arc::ptr_eq(parent.session(), resources.session())
        || terminal.binding.project_id != request.project_id
        || !terminal.active()
        || terminal.stop.load(Ordering::SeqCst)
    {
        return Err("Original terminal has stopped or changed; inspection is required".into());
    }
    Ok(())
}

fn observe_write(
    activity: &mut workbench::Original,
    terminal: Arc<Terminal>,
    request: TerminalWrite,
) -> Result<Option<NativeTerminalControlCompletion>, String> {
    if request.data.len() > 65536 {
        return Err("Terminal input exceeds 64 KiB".into());
    }
    activity.claim_synchronous(
        Family::TerminalInput,
        request.session.project_id,
        &("write", &request),
    )?;
    let launches = codeswitch_workspace::source_control::GitLaunchObservation::begin();
    validate_original(activity, &terminal, &request.session)?;
    let resources = activity.resources();
    resources
        .service()
        .with_working_copy_file_write(resources.session(), &terminal.binding, |root| {
            if root != terminal.root {
                return Err(codeswitch_orchestrator::Error::Permission(
                    "Original terminal folder changed".into(),
                ));
            }
            // No output/control task is started here. Accepted input may make
            // the existing shell do work; its original parent stays held.
            write_sync(&terminal, &request.data)
                .map_err(codeswitch_orchestrator::Error::InvalidState)
        })
        .map_err(err)?;
    Ok(launches
        .finish()
        .map(|no_git_launches| NativeTerminalControlCompletion {
            _no_git_launches: no_git_launches,
            original: activity.id(),
            resources: Arc::clone(resources),
            terminal,
        }))
}

fn write_sync(terminal: &Terminal, data: &str) -> Result<(), String> {
    if !terminal.active() || terminal.stop.load(Ordering::SeqCst) {
        return Err("Terminal has stopped".into());
    }
    let mut input = terminal
        .input
        .lock()
        .map_err(|_| "Terminal input is unavailable")?;
    let bytes = data.as_bytes();
    let mut written = 0;
    let started = Instant::now();
    while written < bytes.len() {
        if started.elapsed() > Duration::from_secs(2) || terminal.stop.load(Ordering::SeqCst) {
            return Err("Terminal input was interrupted and may be partially delivered. Inspect the terminal before sending it again.".into());
        }
        match input.write(&bytes[written..]) {
            Ok(0) => return Err("Terminal input closed".into()),
            Ok(n) => written += n,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) =>
            {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(error) => return Err(err(error)),
        }
    }
    input.flush().map_err(err)
}

fn observe_resize(
    activity: &mut workbench::Original,
    terminal: Arc<Terminal>,
    request: TerminalResize,
) -> Result<Option<NativeTerminalControlCompletion>, String> {
    activity.claim_synchronous(
        Family::TerminalInput,
        request.session.project_id,
        &("resize", &request),
    )?;
    let launches = codeswitch_workspace::source_control::GitLaunchObservation::begin();
    validate_original(activity, &terminal, &request.session)?;
    let resources = activity.resources();
    resources
        .service()
        .with_working_copy_file_write(resources.session(), &terminal.binding, |root| {
            if root != terminal.root {
                return Err(codeswitch_orchestrator::Error::Permission(
                    "Original terminal folder changed".into(),
                ));
            }
            let result = (|| {
                if !terminal.active() || terminal.stop.load(Ordering::SeqCst) {
                    return Err("Terminal has stopped".into());
                }
                terminal
                    .pty
                    .lock()
                    .map_err(|_| "Terminal handle is unavailable")?
                    .resize(size(request.rows, request.cols)?)
                    .map_err(err)
            })();
            result.map_err(codeswitch_orchestrator::Error::InvalidState)
        })
        .map_err(err)?;
    Ok(launches
        .finish()
        .map(|no_git_launches| NativeTerminalControlCompletion {
            _no_git_launches: no_git_launches,
            original: activity.id(),
            resources: Arc::clone(resources),
            terminal,
        }))
}

#[cfg(test)]
#[path = "ide_terminal_control_completion_tests.rs"]
mod tests;
