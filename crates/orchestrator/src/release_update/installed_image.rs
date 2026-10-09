//! Native main-image/OS observations, independent of resource/path contents.
use super::{refusal, ReleaseVersion};
use crate::Result;

#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
const MAX_COMMAND_BYTES: usize = 1024 * 1024;
#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
const MAX_COMMANDS: usize = 1024;
#[derive(PartialEq, Eq)]
pub(super) struct LoadedImage {
    pub build_uuid: String,
    pub macos_version: ReleaseVersion,
}
fn invalid() -> crate::Error {
    refusal("the actual loaded main image or native macOS version is unsupported")
}
#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(
        bytes[at..at + 4]
            .try_into()
            .expect("bounded native image word"),
    )
}
#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
fn dimensions(header: &[u8]) -> Result<(usize, usize)> {
    if header.len() != 32
        || word(header, 0) != 0xfeedfacf
        || word(header, 4) != 0x0100000c
        || word(header, 12) != 2
    {
        return Err(invalid());
    }
    let count = word(header, 16) as usize;
    let bytes = word(header, 20) as usize;
    if !(1..=MAX_COMMANDS).contains(&count)
        || !(8..=MAX_COMMAND_BYTES).contains(&bytes)
        || bytes < count * 8
    {
        return Err(invalid());
    }
    Ok((count, bytes))
}
#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
fn image_uuid(header: &[u8], commands: &[u8]) -> Result<String> {
    let (count, bytes) = dimensions(header)?;
    if commands.len() != bytes {
        return Err(invalid());
    }
    let mut at = 0usize;
    let mut uuid = None;
    for _ in 0..count {
        if at + 8 > bytes {
            return Err(invalid());
        }
        let width = word(commands, at + 4) as usize;
        if width < 8 || !width.is_multiple_of(8) || at + width > bytes {
            return Err(invalid());
        }
        if word(commands, at) == 0x1b {
            if width != 24 || uuid.is_some() || commands[at + 8..at + 24].iter().all(|v| *v == 0) {
                return Err(invalid());
            }
            uuid = Some(
                commands[at + 8..at + 24]
                    .iter()
                    .map(|v| format!("{v:02x}"))
                    .collect(),
            );
        }
        at += width;
    }
    if at != bytes {
        return Err(invalid());
    }
    uuid.ok_or_else(invalid)
}
#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
fn os_version(bytes: &[u8]) -> Result<ReleaseVersion> {
    if bytes.is_empty() || bytes.len() > 64 || bytes.last() != Some(&0) {
        return Err(invalid());
    }
    let text = std::str::from_utf8(&bytes[..bytes.len() - 1]).map_err(|_| invalid())?;
    let parts = text.split('.').collect::<Vec<_>>();
    if !(2..=3).contains(&parts.len())
        || parts.iter().any(|v| {
            v.is_empty()
                || v.len() > 10
                || (v.len() > 1 && v.starts_with('0'))
                || !v.bytes().all(|b| b.is_ascii_digit())
        })
    {
        return Err(invalid());
    }
    let parse = |v: &str| v.parse::<u32>().map_err(|_| invalid());
    Ok(ReleaseVersion {
        major: parse(parts[0])?,
        minor: parse(parts[1])?,
        patch: parts.get(2).map_or(Ok(0), |v| parse(v))?,
    })
}
impl LoadedImage {
    pub(super) fn capture() -> Result<Self> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            // Apple SDK mach-o/ldsyms.h explicitly defines this link-editor
            // symbol as the main MH_EXECUTE header for walking its load commands.
            // Unlike a pathname lookup or loaded-library enumeration it denotes
            // this process's permanent, already mapped main executable image.
            unsafe extern "C" {
                static _mh_execute_header: [u8; 32];
            }
            let header = unsafe { &_mh_execute_header as *const [u8; 32] as *const u8 };
            // SAFETY: the OS/linker supplied permanent main image maps its Mach
            // header plus load-command region. Bounds are validated before the
            // second borrow. No caller/path/resource supplies either pointer.
            let fixed = unsafe { std::slice::from_raw_parts(header, 32) };
            let (_, bytes) = dimensions(fixed)?;
            let commands = unsafe { std::slice::from_raw_parts(header.add(32), bytes) };
            let build_uuid = image_uuid(fixed, commands)?;
            let mut buffer = [0u8; 64];
            let mut length = buffer.len();
            let result = unsafe {
                libc::sysctlbyname(
                    c"kern.osproductversion".as_ptr(),
                    buffer.as_mut_ptr().cast(),
                    &mut length,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if result != 0 || length > buffer.len() {
                return Err(invalid());
            }
            Ok(Self {
                build_uuid,
                macos_version: os_version(&buffer[..length])?,
            })
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        Err(invalid())
    }
    pub(super) fn revalidate(&self) -> Result<()> {
        if *self != Self::capture()? {
            return Err(invalid());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn input() -> (Vec<u8>, Vec<u8>) {
        let mut h = vec![0; 32];
        for (at, value) in [
            (0, 0xfeedfacfu32),
            (4, 0x0100000c),
            (12, 2),
            (16, 1),
            (20, 24),
        ] {
            h[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut c = vec![1; 24];
        c[..4].copy_from_slice(&0x1bu32.to_le_bytes());
        c[4..8].copy_from_slice(&24u32.to_le_bytes());
        (h, c)
    }
    #[test]
    fn actual_image_parser_extracts_only_bounded_unique_uuid() {
        let (h, c) = input();
        assert_eq!(image_uuid(&h, &c).unwrap(), "01".repeat(16));
        for (at, value) in [
            (0, 0xcafebabeu32),
            (4, 0x01000007),
            (12, 6),
            (16, 1025),
            (20, 1024 * 1024 + 1),
        ] {
            let mut changed = h.clone();
            changed[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(image_uuid(&changed, &c).is_err());
        }
        let mut changed = c.clone();
        changed[8..].fill(0);
        assert!(image_uuid(&h, &changed).is_err());
        changed = c.clone();
        changed[4..8].copy_from_slice(&16u32.to_le_bytes());
        assert!(image_uuid(&h, &changed).is_err());
        let mut duplicate = h.clone();
        duplicate[16..20].copy_from_slice(&2u32.to_le_bytes());
        duplicate[20..24].copy_from_slice(&48u32.to_le_bytes());
        assert!(image_uuid(&duplicate, &[c.clone(), c].concat()).is_err());
    }
    #[test]
    fn fixed_os_result_is_canonical_bounded_and_not_an_environment_value() {
        assert_eq!(
            os_version(b"14.0\0").unwrap(),
            ReleaseVersion {
                major: 14,
                minor: 0,
                patch: 0
            }
        );
        assert_eq!(
            os_version(b"26.1.2\0").unwrap(),
            ReleaseVersion {
                major: 26,
                minor: 1,
                patch: 2
            }
        );
        for input in [
            b"14.0".as_slice(),
            b"014.0\0",
            b"14.0\0hidden\0",
            b"14\0",
            b"14.0.0.1\0",
            b"14.-1\0",
            b"4294967296.0\0",
        ] {
            assert!(os_version(input).is_err());
        }
    }
}
