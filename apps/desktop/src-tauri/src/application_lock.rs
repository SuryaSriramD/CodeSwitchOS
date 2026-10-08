//! Desktop-only custody carriers. Production aliases are sealed leases with no
//! raw file or unlock API. Legacy files below exist only in test fixtures and
//! cannot be promoted into original backup ownership.
use codeswitch_storage::{RetainedApplicationLock, RetainedApplicationLockLease};
use std::{io, path::PathBuf};

pub(crate) struct ApplicationOwnership {
    // Release selected-store ownership before base selection ownership.
    pub(crate) selected: Option<RetainedApplicationLock>,
    pub(crate) base: RetainedApplicationLock,
}
impl ApplicationOwnership {
    pub(crate) fn lease(&self) -> io::Result<ApplicationLockLease> {
        Ok(ApplicationLockLease::Retained {
            selected: self
                .selected
                .as_ref()
                .map(RetainedApplicationLock::lease)
                .transpose()?,
            base: self.base.lease()?,
        })
    }
}

pub(crate) enum ApplicationLockLease {
    Retained {
        selected: Option<RetainedApplicationLockLease>,
        base: RetainedApplicationLockLease,
    },
    #[cfg(test)]
    LegacyFixture(std::fs::File),
}
impl ApplicationLockLease {
    pub(crate) fn try_clone(&self) -> io::Result<Self> {
        match self {
            Self::Retained { base, selected } => Ok(Self::Retained {
                selected: selected
                    .as_ref()
                    .map(RetainedApplicationLockLease::try_clone)
                    .transpose()?,
                base: base.try_clone()?,
            }),
            #[cfg(test)]
            Self::LegacyFixture(file) => file.try_clone().map(Self::LegacyFixture),
        }
    }
    pub(crate) fn into_experiment_resources(
        self,
        directory: PathBuf,
    ) -> codeswitch_orchestrator::experiment_workspace::NativeExperimentResources {
        use codeswitch_orchestrator::experiment_workspace::NativeExperimentResources;
        match self {
            Self::Retained { base, selected } => {
                NativeExperimentResources::from_retained_application_owner(
                    directory, base, selected,
                )
            }
            #[cfg(test)]
            Self::LegacyFixture(file) => {
                NativeExperimentResources::from_application_owner(directory, file)
            }
        }
    }
}
// Compatibility for existing private decision fixtures only. This retains the
// old File's meaning; it does not acquire a typed lease or backup capability.
#[cfg(test)]
impl From<std::fs::File> for ApplicationLockLease {
    fn from(file: std::fs::File) -> Self {
        Self::LegacyFixture(file)
    }
}
#[cfg(test)]
impl std::os::fd::AsRawFd for ApplicationLockLease {
    fn as_raw_fd(&self) -> std::os::fd::RawFd {
        match self {
            Self::LegacyFixture(file) => std::os::fd::AsRawFd::as_raw_fd(file),
            Self::Retained { .. } => {
                panic!("typed production custody never exposes a raw descriptor")
            }
        }
    }
}

#[cfg(test)]
#[path = "application_lock_tests.rs"]
mod tests;
