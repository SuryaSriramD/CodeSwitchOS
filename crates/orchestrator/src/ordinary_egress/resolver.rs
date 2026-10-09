//! One fixed owned lookup. No detached thread, configurable host or retry.
use super::*;
use base64::Engine;
use codeswitch_runner::{
    ordinary_dns, ClientPoll, RunnerBinding, RunnerClient, RunnerIoMode, RunnerScope, StopReason,
};
use std::os::fd::AsFd;

pub(super) struct OwnedResolver {
    challenge: Uuid,
    helper: MeasuredExecutable,
    launch: Option<RunnerLaunch>,
    directory: std::fs::File,
    client: Option<Box<RunnerClient>>,
    claimed: bool,
    cancelled: bool,
    terminal: bool,
}
impl OwnedResolver {
    pub(super) fn prepare(
        activation: &EgressActivation,
        guard: &mut ActiveGuard<'_>,
    ) -> Result<Self> {
        Self::prepare_measured(&activation.measurement, guard)
    }
    pub(super) fn prepare_measured(
        measurement: &LaunchFileMeasurement,
        guard: &mut ActiveGuard<'_>,
    ) -> Result<Self> {
        let (_, subject, _) =
            guard
                .service
                .conversation_owner(guard.session, guard.owners, guard.request)?;
        let helper = measurement.helper().clone();
        let challenge = Uuid::new_v4();
        let directory = std::fs::File::open("/").map_err(persistence)?;
        let launch = RunnerLaunch {
            protocol_version: codeswitch_runner::PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: guard.session.instance(),
                core_generation: guard.session.generation(),
                run_id: subject.run_id(),
                action_id: subject.action_id(),
                dispatch_id: guard.request.dispatch_id,
                runner_instance: challenge,
                scope: RunnerScope::ProjectWriter {
                    generation: subject.generation(),
                },
                authority_digest: hash(&guard.transmission.frame),
            },
            command: RunnerCommand {
                program: helper.path.clone(),
                arguments: vec![ordinary_dns::ARGUMENT.into(), challenge.to_string()],
                working_directory: "/".into(),
                environment: BTreeMap::new(),
            },
            policy: RunnerPolicy {
                heartbeat_timeout_ms: 500,
                max_runtime_ms: 3_000,
                stop_grace_ms: 0,
                max_output_bytes: ordinary_dns::MAX_REPLY_BYTES,
                io_mode: RunnerIoMode::TerminalCapture,
            },
        };
        Ok(Self {
            challenge,
            helper,
            launch: Some(launch),
            directory,
            client: None,
            claimed: false,
            cancelled: false,
            terminal: false,
        })
    }
    pub(super) fn launch(&mut self) -> Result<()> {
        if self.claimed || self.cancelled {
            return Err(denied("Resolver launch has already been claimed"));
        }
        self.claimed = true;
        let launch = self
            .launch
            .take()
            .ok_or_else(|| denied("Original resolver launch is missing"))?;
        codeswitch_providers::qualification::verify_file_identity(&self.helper)
            .map_err(persistence)?;
        match RunnerClient::launch_anchored_retained(
            &self.helper.path,
            launch,
            self.directory.as_fd(),
        ) {
            Ok(client) => self.client = Some(Box::new(client)),
            Err((error, owner)) => {
                self.client = owner;
                self.cancel();
                return Err(persistence(error));
            }
        }
        // Changed executable means an unknown outcome, never a usable result.
        if codeswitch_providers::qualification::verify_file_identity(&self.helper).is_err() {
            self.cancel();
            return Err(denied("Resolver helper identity changed"));
        }
        Ok(())
    }
    pub(super) fn poll(&mut self) -> Result<Option<SocketAddr>> {
        if self.cancelled || self.terminal || !self.claimed {
            return Err(denied("Original resolver is unavailable"));
        }
        let client = self
            .client
            .as_mut()
            .ok_or_else(|| denied("Original resolver child is missing"))?;
        match client.poll(Duration::ZERO).map_err(persistence)? {
            ClientPoll::Pending | ClientPoll::Started { .. } => Ok(None),
            ClientPoll::Terminal(observation) => {
                self.terminal = true;
                if observation.reason != StopReason::ProcessExited
                    || observation.exit_code != Some(0)
                    || observation.signal.is_some()
                    || !observation.output.capture_complete
                    || observation.output.discarded_bytes != 0
                    || !observation.output.stderr_base64.is_empty()
                {
                    return Err(denied("DNS completion is not confirmed"));
                }
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(&observation.output.stdout_base64)
                    .map_err(persistence)?;
                let peer = decode(&bytes, self.challenge)?;
                codeswitch_providers::qualification::verify_file_identity(&self.helper)
                    .map_err(persistence)?;
                Ok(Some(peer))
            }
            _ => Err(denied("Unexpected DNS helper protocol")),
        }
    }
    pub(super) fn cancel(&mut self) {
        if !self.cancelled {
            self.cancelled = true;
            self.launch.take();
            if let Some(client) = &mut self.client {
                let _ = client.cancel();
            }
        }
    }
    pub(super) fn poll_cancelled(&mut self) -> Result<bool> {
        if !self.cancelled {
            return Err(denied("Resolver cleanup is not fenced"));
        }
        if self.terminal {
            return Ok(true);
        }
        let Some(client) = &mut self.client else {
            return Ok(!self.claimed);
        };
        match client.poll(Duration::ZERO).map_err(persistence)? {
            ClientPoll::Terminal(_) => {
                self.terminal = true;
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}
impl Drop for OwnedResolver {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn decode(bytes: &[u8], challenge: Uuid) -> Result<SocketAddr> {
    if bytes.is_empty()
        || bytes.len() > ordinary_dns::MAX_REPLY_BYTES
        || bytes.last() != Some(&b'\n')
    {
        return Err(denied("DNS reply exceeds its fixed protocol"));
    }
    let reply: ordinary_dns::Reply = serde_json::from_slice(bytes).map_err(persistence)?;
    let unique: BTreeSet<_> = reply.addresses.iter().copied().collect();
    if reply.version != 1
        || reply.challenge != challenge
        || reply.host != protocol::HOST
        || reply.addresses.is_empty()
        || reply.addresses.len() > ordinary_dns::MAX_ADDRESSES
        || reply.addresses.len() != unique.len()
        || reply
            .addresses
            .iter()
            .any(|ip| !protocol::public_address(*ip))
    {
        return Err(denied(
            "DNS address set is outside its frozen public boundary",
        ));
    }
    // One attempt per connection. No DNS rebinding, retry address or second
    // resolution is permitted if this exact peer fails to connect.
    Ok(SocketAddr::new(reply.addresses[0], protocol::PORT))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dns_reply_requires_exact_challenge_host_public_unique_bounded_addresses() {
        let challenge = Uuid::new_v4();
        let encode = |id, host, addresses| {
            let mut bytes = serde_json::to_vec(&ordinary_dns::Reply {
                version: 1,
                challenge: id,
                host,
                addresses,
            })
            .unwrap();
            bytes.push(b'\n');
            bytes
        };
        let public = "1.1.1.1".parse().unwrap();
        let bytes = encode(challenge, protocol::HOST.into(), vec![public]);
        assert_eq!(
            decode(&bytes, challenge).unwrap(),
            SocketAddr::new(public, 443)
        );
        assert!(decode(&bytes, Uuid::new_v4()).is_err());
        for addresses in [
            vec![],
            vec![public, public],
            vec!["127.0.0.1".parse().unwrap()],
            vec![public, "::ffff:10.0.0.1".parse().unwrap()],
        ] {
            assert!(decode(
                &encode(challenge, protocol::HOST.into(), addresses),
                challenge
            )
            .is_err());
        }
        assert!(decode(
            &encode(challenge, "api.openai.com".into(), vec![public]),
            challenge
        )
        .is_err());
        assert!(decode(&bytes[..bytes.len() - 1], challenge).is_err());
        let duplicate = String::from_utf8(bytes)
            .unwrap()
            .replacen("{", "{\"version\":1,", 1);
        assert!(decode(duplicate.as_bytes(), challenge).is_err());
    }

    fn fixture(script: &str, challenge: Uuid) -> OwnedResolver {
        // The native test wrapper supplies the built helper. The action below
        // is a deterministic local Python fixture; it never invokes DNS mode.
        let helper = std::env::var_os("CODESWITCH_RUNNER_TEST_HELPER")
            .map(std::path::PathBuf::from)
            .expect("native wrapper must prepare CODESWITCH_RUNNER_TEST_HELPER")
            .canonicalize()
            .unwrap();
        let measured =
            codeswitch_providers::qualification::measure_launch_files(&helper, &helper).unwrap();
        let launch = RunnerLaunch {
            protocol_version: codeswitch_runner::PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: Uuid::new_v4(),
                core_generation: 1,
                run_id: Uuid::new_v4(),
                action_id: Uuid::new_v4(),
                dispatch_id: Uuid::new_v4(),
                runner_instance: challenge,
                scope: RunnerScope::ProjectWriter { generation: 1 },
                authority_digest: "e".repeat(64),
            },
            command: RunnerCommand {
                program: "/usr/bin/python3".into(),
                arguments: vec!["-c".into(), script.into()],
                working_directory: "/".into(),
                environment: BTreeMap::new(),
            },
            policy: RunnerPolicy {
                heartbeat_timeout_ms: 500,
                max_runtime_ms: 3_000,
                stop_grace_ms: 0,
                max_output_bytes: ordinary_dns::MAX_REPLY_BYTES,
                io_mode: RunnerIoMode::TerminalCapture,
            },
        };
        OwnedResolver {
            challenge,
            helper: measured.helper().clone(),
            launch: Some(launch),
            directory: std::fs::File::open("/").unwrap(),
            client: None,
            claimed: false,
            cancelled: false,
            terminal: false,
        }
    }
    fn reply_script(challenge: Uuid, tail: &str) -> String {
        let payload = serde_json::to_string(&ordinary_dns::Reply {
            version: 1,
            challenge,
            host: protocol::HOST.into(),
            addresses: vec!["1.1.1.1".parse().unwrap()],
        })
        .unwrap();
        // A JSON string literal is also a Python string literal for this fixed
        // ASCII payload; no shell, interpolation or environment is involved.
        format!(
            "import sys,time\nsys.stdout.write({}+chr(10))\nsys.stdout.flush()\n{tail}\n",
            serde_json::to_string(&payload).unwrap()
        )
    }
    fn finish(resolver: &mut OwnedResolver) -> Result<SocketAddr> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(peer) = resolver.poll()? {
                return Ok(peer);
            }
            assert!(
                Instant::now() < deadline,
                "original local resolver did not settle"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    #[test]
    fn owned_dns_fixture_requires_terminal_exit_and_has_no_second_launch_or_reply() {
        let challenge = Uuid::new_v4();
        let mut resolver = fixture(&reply_script(challenge, "sys.exit(0)"), challenge);
        resolver.launch().unwrap();
        assert!(resolver.launch().is_err());
        assert_eq!(
            finish(&mut resolver).unwrap(),
            "1.1.1.1:443".parse().unwrap()
        );
        assert!(resolver.poll().is_err());
        resolver.cancel();
        assert!(resolver.poll_cancelled().unwrap());
    }
    #[test]
    fn complete_dns_bytes_with_nonzero_exit_wrong_challenge_or_truncation_never_authorize() {
        for kind in 0..3 {
            let challenge = Uuid::new_v4();
            let script = match kind {
                0 => reply_script(challenge, "sys.exit(7)"),
                1 => reply_script(Uuid::new_v4(), "sys.exit(0)"),
                _ => {
                    "import sys\nsys.stdout.write('{\\\"version\\\":1')\nsys.stdout.flush()".into()
                }
            };
            let mut resolver = fixture(&script, challenge);
            resolver.launch().unwrap();
            assert!(finish(&mut resolver).is_err());
            assert!(resolver.launch().is_err());
            resolver.cancel();
            assert!(resolver.poll_cancelled().unwrap());
        }
    }
    #[test]
    fn cancelled_original_dns_child_cannot_turn_early_bytes_into_a_pin() {
        let challenge = Uuid::new_v4();
        let mut resolver = fixture(&reply_script(challenge, "time.sleep(30)"), challenge);
        resolver.launch().unwrap();
        resolver.cancel();
        assert!(resolver.poll().is_err());
        assert!(resolver.launch().is_err());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !resolver.poll_cancelled().unwrap() {
            assert!(
                Instant::now() < deadline,
                "cancelled original child did not settle"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(resolver.poll().is_err());
    }
}
