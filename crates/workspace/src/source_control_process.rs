//! Fixed-argv Git child, bounded pipes and process-group cleanup. Not a sandbox.
use super::*;
use std::{
    io::{Read, Write},
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::{Child, Command, Stdio},
    thread,
    time::Instant,
};

pub(super) struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub uncertain: bool,
}

struct OwnedChild(Child, bool);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if self.1 {
            return;
        }
        // Only the original unreaped child/group. Escaped descendants are not
        // contained by process groups; do not claim hostile quiescence here.
        unsafe {
            libc::kill(-(self.0.id() as i32), libc::SIGKILL);
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn nonblocking(fd: i32) -> ScmResult<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(ScmError::Io(std::io::Error::last_os_error()));
    }
    Ok(())
}

fn drain(
    pipe: &mut impl Read,
    destination: &mut Vec<u8>,
    remaining: &mut usize,
) -> ScmResult<bool> {
    let mut buffer = [0u8; 8192];
    for _ in 0..32 {
        match pipe.read(&mut buffer) {
            Ok(0) => return Ok(true),
            Ok(count) => {
                if count > *remaining {
                    return Err(ScmError::OutputLimit);
                }
                destination.extend_from_slice(&buffer[..count]);
                *remaining -= count;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(ScmError::Io(error)),
        }
    }
    Ok(false)
}

impl GitEngine {
    pub(super) fn command(
        &self,
        cwd: &Path,
        args: &[OsString],
        input: &[u8],
        mutation: bool,
    ) -> ScmResult<Output> {
        self.command_guarded(cwd, args, input, mutation, || Ok(()))
    }

    pub(super) fn command_guarded<G>(
        &self,
        cwd: &Path,
        args: &[OsString],
        input: &[u8],
        mutation: bool,
        before_spawn: impl FnOnce() -> ScmResult<G>,
    ) -> ScmResult<Output> {
        if file_stamp(&self.executable)? != self.executable_stamp {
            return Err(ScmError::Changed);
        }
        let mut command = Command::new(&self.executable);
        command
            .current_dir(cwd)
            .env_clear()
            .args([
                "--no-pager",
                "--literal-pathspecs",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.untrackedCache=false",
            ])
            .args(args)
            .stdin(if input.is_empty() {
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        // User-requested Git operations use the user's existing Git/SSH/GPG
        // identity and credential helpers. No credential is copied or returned.
        for name in [
            "HOME",
            "PATH",
            "USER",
            "LOGNAME",
            "TMPDIR",
            "LANG",
            "LC_ALL",
            "XDG_CONFIG_HOME",
            "SSH_AUTH_SOCK",
            "SSH_AGENT_PID",
            "GPG_TTY",
            "GNUPGHOME",
            "GIT_SSH",
            "GIT_SSH_COMMAND",
            "GIT_ASKPASS",
            "SSH_ASKPASS",
            "SSH_ASKPASS_REQUIRE",
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .env("GIT_PAGER", "cat")
            .env("PAGER", "cat")
            .env("LC_ALL", "C");
        if !mutation {
            command.env("GIT_OPTIONAL_LOCKS", "0");
        }
        let guard = before_spawn()?;
        super::launch_observation::note_attempt();
        let child = command.spawn();
        drop(guard); // Preserve caller's admission gate through the actual spawn.
        let mut child = OwnedChild(child.map_err(ScmError::Io)?, false);
        // Every error after successful spawn is uncertain: Git could already
        // have changed the index, refs or a remote.
        let mut result = Output {
            code: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
            uncertain: false,
        };
        let (Some(mut stdout), Some(mut stderr)) = (child.0.stdout.take(), child.0.stderr.take())
        else {
            result.uncertain = true;
            return Ok(result);
        };
        if nonblocking(stdout.as_raw_fd()).is_err() || nonblocking(stderr.as_raw_fd()).is_err() {
            result.uncertain = true;
            return Ok(result);
        }
        let mut stdin = child.0.stdin.take();
        if let Some(pipe) = &stdin {
            if nonblocking(pipe.as_raw_fd()).is_err() {
                result.uncertain = true;
                return Ok(result);
            }
        }
        let deadline = Instant::now() + self.timeout;
        let mut remaining = self.max_output;
        let mut sent = 0;
        let mut out_closed = false;
        let mut err_closed = false;
        loop {
            if Instant::now() >= deadline {
                result.uncertain = true;
                break;
            }
            if let Some(pipe) = stdin.as_mut() {
                match pipe.write(&input[sent..]) {
                    Ok(count) => {
                        sent += count;
                        if sent == input.len() {
                            stdin.take();
                        }
                    }
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            || error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => {
                        result.uncertain = true;
                        break;
                    }
                }
            }
            match drain(&mut stdout, &mut result.stdout, &mut remaining) {
                Ok(closed) => out_closed |= closed,
                Err(_) => {
                    result.uncertain = true;
                    break;
                }
            }
            match drain(&mut stderr, &mut result.stderr, &mut remaining) {
                Ok(closed) => err_closed |= closed,
                Err(_) => {
                    result.uncertain = true;
                    break;
                }
            }
            // Peek without reaping so group cleanup cannot target a reused PID.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let observed = unsafe {
                libc::waitid(
                    libc::P_PID,
                    child.0.id(),
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if observed < 0 {
                result.uncertain = true;
                break;
            }
            if info.si_signo != 0 {
                unsafe {
                    libc::kill(-(child.0.id() as i32), libc::SIGKILL);
                }
                let drain_deadline = Instant::now() + Duration::from_millis(300);
                while !(out_closed && err_closed) && Instant::now() < drain_deadline {
                    match drain(&mut stdout, &mut result.stdout, &mut remaining) {
                        Ok(closed) => out_closed |= closed,
                        Err(_) => {
                            result.uncertain = true;
                            break;
                        }
                    }
                    match drain(&mut stderr, &mut result.stderr, &mut remaining) {
                        Ok(closed) => err_closed |= closed,
                        Err(_) => {
                            result.uncertain = true;
                            break;
                        }
                    }
                    if !(out_closed && err_closed) {
                        thread::sleep(Duration::from_millis(2));
                    }
                }
                result.uncertain |= !out_closed || !err_closed || sent != input.len();
                match child.0.wait() {
                    Ok(status) => {
                        result.code = status.code();
                        child.1 = true;
                    }
                    Err(_) => {
                        result.uncertain = true;
                    }
                }
                // wait() reaped the PID: never signal it again in Drop.
                return Ok(result);
            }
            thread::sleep(Duration::from_millis(3));
        }
        // Original child is still unreaped. Drop performs bounded-group cleanup.
        drop(child);
        Ok(result)
    }

    pub(super) fn read(&self, cwd: &Path, args: &[&str]) -> ScmResult<Vec<u8>> {
        let result = self.command(
            cwd,
            &args.iter().map(OsString::from).collect::<Vec<_>>(),
            &[],
            false,
        )?;
        if result.uncertain {
            return Err(ScmError::OutputLimit);
        }
        if result.code != Some(0) {
            return Err(ScmError::GitFailed(bounded_text(&result.stderr, 2048)));
        }
        Ok(result.stdout)
    }
}
