use crate::{CapabilityEvidence, EvidenceStatus, ProviderKind};
use serde::{Deserialize, Serialize};
use std::{
    env,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeProbe {
    pub provider: ProviderKind,
    pub executable: Option<PathBuf>,
    pub version: Option<String>,
    pub installed: bool,
    pub connection_status: String,
    pub native_execution_enabled: bool,
    pub capabilities: Vec<CapabilityEvidence>,
    pub diagnostic: Option<String>,
}

/// Read-only command metadata. No auth, account, config, history or inference calls.
pub fn discover_runtimes() -> Vec<RuntimeProbe> {
    [ProviderKind::Claude, ProviderKind::Codex]
        .into_iter()
        .map(probe_runtime)
        .collect()
}

pub fn probe_runtime(provider: ProviderKind) -> RuntimeProbe {
    let executable = find_executable(provider.executable_name(), env::var_os("PATH").as_deref());
    let mut probe = RuntimeProbe {
        provider, installed: executable.is_some(), executable: executable.clone(), version: None,
        connection_status: "notChecked".into(), native_execution_enabled: false,
        capabilities: vec![
            capability("nativeExecution", EvidenceStatus::Unavailable, "Authentication, billing precedence, native containment and topology qualification are pending."),
            capability("structuredEvents", EvidenceStatus::Documented, "Structured events are documented; installed-version matching and live streams are unqualified."),
            capability("sameProviderResume", EvidenceStatus::Documented, "Native resume is documented; exact session compatibility needs live qualification."),
            capability("nativeSubagents", EvidenceStatus::Unavailable, "Descendant scope, inference admission, observability and cancellation are unqualified."),
        ], diagnostic: None,
    };
    let Some(executable) = executable else {
        probe.diagnostic = Some("Executable not found on absolute PATH entries.".into());
        return probe;
    };
    #[cfg(unix)]
    {
        use crate::runner::{CommandSpec, NativeRunner};
        use std::{collections::BTreeMap, time::Duration};
        let mut environment = BTreeMap::new();
        if let Some(path) = env::var_os("PATH") {
            environment.insert("PATH".into(), path);
        }
        let spec = CommandSpec {
            program: executable,
            args: vec!["--version".into()],
            cwd: PathBuf::from("/"),
            environment,
            max_output_bytes: 4096,
        };
        match NativeRunner::spawn(&spec).and_then(|runner| runner.wait(Duration::from_secs(4))) {
            Ok(outcome)
                if outcome.status.success()
                    && !outcome.timed_out
                    && outcome.output.discarded_bytes == 0
                    && outcome.output.capture_complete =>
            {
                let version = String::from_utf8_lossy(&outcome.output.stdout)
                    .trim()
                    .to_string();
                if !version.is_empty() && version.len() <= 256 {
                    let fixture_version = match provider {
                        ProviderKind::Claude => "2.1.232 (Claude Code)",
                        ProviderKind::Codex => "codex-cli 0.153.4",
                    };
                    if version == fixture_version {
                        if let Some(capability) = probe
                            .capabilities
                            .iter_mut()
                            .find(|item| item.capability == "structuredEvents")
                        {
                            capability.status = EvidenceStatus::FixtureTested;
                            capability.detail = format!("Synthetic fixtures target {fixture_version}; live streams remain unqualified.");
                        }
                    }
                    probe.version = Some(version);
                    probe.capabilities.push(capability("versionProbe", EvidenceStatus::LocallyObserved,
                        "Only --version was executed; installation does not imply account connection."));
                } else {
                    probe.diagnostic =
                        Some("Version output was empty or exceeded its display bound.".into());
                }
            }
            Ok(_) => {
                probe.diagnostic =
                    Some("Version probe failed, timed out, or exceeded its output bound.".into())
            }
            Err(error) => {
                probe.diagnostic = Some(format!("Version probe could not complete: {error}"))
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = executable;
        probe.diagnostic = Some("Native runner currently requires Unix.".into());
    }
    probe
}

fn capability(name: &str, status: EvidenceStatus, detail: &str) -> CapabilityEvidence {
    CapabilityEvidence {
        capability: name.into(),
        status,
        detail: detail.into(),
    }
}

/// Filesystem-only lookup of the fixed Codex executable name. No subprocess,
/// account/configuration read or qualification observation is performed.
pub fn locate_codex_executable() -> Option<PathBuf> {
    find_executable("codex", env::var_os("PATH").as_deref())
}

pub(crate) fn find_executable(name: &str, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let path = path?;
    env::split_paths(path)
        .filter(|directory| directory.is_absolute())
        .find_map(|directory| {
            let candidate = directory.join(name);
            if !is_executable(&candidate) {
                return None;
            }
            candidate.canonicalize().ok()
        })
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn does_not_search_relative_path_entries_or_nonexecutables() {
        assert!(find_executable("anything", Some(std::ffi::OsStr::new(".:relative"))).is_none());
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("codex"), b"never execute me").unwrap();
        assert!(find_executable("codex", Some(temp.path().as_os_str())).is_none());
    }

    #[test]
    fn all_six_topologies_include_same_provider_triples() {
        let topologies = crate::required_topologies();
        assert_eq!(topologies.len(), 6);
        assert!(topologies.contains(&(ProviderKind::Claude, [ProviderKind::Claude; 2])));
        assert!(topologies.contains(&(ProviderKind::Codex, [ProviderKind::Codex; 2])));
    }
}
