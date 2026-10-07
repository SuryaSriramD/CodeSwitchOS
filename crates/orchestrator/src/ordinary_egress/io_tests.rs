use super::*;

struct PartialWriter {
    accepted: Vec<u8>,
    limit: usize,
    blocked: bool,
}
impl Write for PartialWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.blocked {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        let count = bytes.len().min(self.limit);
        self.accepted.extend_from_slice(&bytes[..count]);
        Ok(count)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
#[test]
fn bounded_partial_writes_advance_before_lost_reply_and_preserve_backpressure() {
    let original: Vec<_> = (0..40_000).map(|i| (i % 251) as u8).collect();
    let mut pending = Pending::default();
    pending.set(original.clone()).unwrap();
    let mut writer = PartialWriter {
        accepted: vec![],
        limit: 7,
        blocked: false,
    };
    // Ignore the returned count, simulating a lost caller reply. Only the
    // original private offset determines the next slice.
    pending.write(&mut writer).unwrap();
    assert_eq!(pending.offset, 7);
    assert!(pending.set(vec![99]).is_err());
    writer.blocked = true;
    assert_eq!(pending.write(&mut writer).unwrap(), 0);
    assert_eq!(pending.offset, 7);
    writer.blocked = false;
    writer.limit = usize::MAX;
    while !pending.empty() {
        assert!(pending.write(&mut writer).unwrap() <= CHUNK);
    }
    assert_eq!(writer.accepted, original);
    assert_eq!(pending.write(&mut writer).unwrap(), 0);
    pending.set(vec![1]).unwrap();
}

struct InvalidWriter;
impl Write for InvalidWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        Ok(bytes.len() + 1)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
#[test]
fn invalid_counts_never_advance_the_private_cursor() {
    let mut pending = Pending::default();
    pending.set(vec![1, 2, 3]).unwrap();
    assert!(pending.write(&mut InvalidWriter).is_err());
    assert_eq!(pending.offset, 0);
    assert!(pending.set(vec![4]).is_err());
}

#[test]
fn prepared_listener_revocation_never_refreshes_the_original_resource() {
    let mut gate = NativeEgressGate::prepare().unwrap();
    let port = gate.port().unwrap();
    assert!(gate.poll_cleanup().is_err());
    gate.revoke();
    assert!(gate.fenced());
    assert_eq!(gate.port().unwrap(), port);
    assert!(gate.take_launch_proxy_url().is_err());
    assert!(gate.poll_cleanup().unwrap());
}
