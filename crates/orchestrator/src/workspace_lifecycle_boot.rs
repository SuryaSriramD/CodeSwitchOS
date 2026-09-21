//! Kernel boot identity only. No wall clock/process ID fallback and no caller-supplied identity.
use super::{denied, Result};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Persisted metadata, not a quiescence or execution capability. Fields cannot be caller supplied
/// to the observer. Deserialized metadata is checked against the original immutable receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootSession {
    source: BootSource,
    id: Uuid,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum BootSource {
    DarwinKernel,
    LinuxKernel,
}
impl BootSession {
    pub(super) fn valid(&self) -> bool {
        !self.id.is_nil()
    }
    pub(super) fn same_source(&self, other: &Self) -> bool {
        self.source == other.source
    }
    pub(super) fn observe() -> Result<Self> {
        #[cfg(test)]
        if let Some(boot) = SYNTHETIC_BOOT.with(|slot| slot.borrow().clone()) {
            return Ok(boot);
        }
        #[cfg(target_os = "macos")]
        {
            let mut bytes = [0_u8; 128];
            let mut length = bytes.len();
            // Read-only bounded sysctl; no child process, helper, credentials or native mutation.
            let status = unsafe {
                libc::sysctlbyname(
                    c"kern.bootsessionuuid".as_ptr(),
                    bytes.as_mut_ptr().cast(),
                    &mut length,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if status != 0 || length == 0 || length > bytes.len() {
                return Err(denied("Kernel boot identity is unavailable"));
            }
            Self::parse(BootSource::DarwinKernel, &bytes[..length])
        }
        #[cfg(target_os = "linux")]
        {
            use std::io::Read;
            let file = std::fs::File::open("/proc/sys/kernel/random/boot_id")
                .map_err(|_| denied("Kernel boot identity is unavailable"))?;
            let mut bytes = Vec::new();
            file.take(129)
                .read_to_end(&mut bytes)
                .map_err(|_| denied("Kernel boot identity is unavailable"))?;
            if bytes.len() > 128 {
                return Err(denied("Kernel boot identity exceeds its bound"));
            }
            Self::parse(BootSource::LinuxKernel, &bytes)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        Err(denied("Kernel boot identity is unsupported"))
    }
    fn parse(source: BootSource, bytes: &[u8]) -> Result<Self> {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| denied("Invalid kernel boot identity"))?
            .trim_end_matches(['\0', '\n', '\r']);
        let id = Uuid::parse_str(text).map_err(|_| denied("Invalid kernel boot identity"))?;
        if id.is_nil() {
            return Err(denied("Invalid kernel boot identity"));
        }
        Ok(Self { source, id })
    }
}
#[cfg(test)]
thread_local! { static SYNTHETIC_BOOT: std::cell::RefCell<Option<BootSession>> = const { std::cell::RefCell::new(None) }; }
/// Unit tests only; never compiled into the production observer or exposed via fixture-dispatch.
#[cfg(test)]
pub(super) fn with_boot<T>(id: Uuid, work: impl FnOnce() -> T) -> T {
    struct Reset(Option<BootSession>);
    impl Drop for Reset {
        fn drop(&mut self) {
            SYNTHETIC_BOOT.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let previous = SYNTHETIC_BOOT.with(|slot| {
        slot.replace(Some(BootSession {
            source: BootSource::DarwinKernel,
            id,
        }))
    });
    let _reset = Reset(previous);
    work()
}
