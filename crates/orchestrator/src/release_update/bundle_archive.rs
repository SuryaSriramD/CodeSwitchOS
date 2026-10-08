//! Raw bounded USTAR iteration. Never calls Archive::unpack or follows links.
use super::{
    bundle::Gate, bundle_fs::PreparedTree, bundle_policy as policy, refusal,
    staging::VerifiedArtifactSource,
};
use crate::Result;
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    io::{self, BufRead, BufReader, Read},
    rc::Rc,
};

struct Input<'a, 'g, 's, R> {
    inner: R,
    gate: &'a Gate<'g, 's>,
    count: u64,
    limit: u64,
    hash: Sha256,
}
impl<R: Read> Read for Input<'_, '_, '_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let n = self
            .gate
            .run(|| {
                self.inner
                    .read(bytes)
                    .map_err(|_| refusal("original archive read is uncertain"))
            })
            .map_err(|_| io::Error::other("original archive read is unavailable"))?;
        self.count = self
            .count
            .checked_add(n as u64)
            .ok_or_else(|| io::Error::other("archive byte count overflow"))?;
        if self.count > self.limit {
            return Err(io::Error::other("archive exceeds its original byte bound"));
        }
        self.hash.update(&bytes[..n]);
        Ok(n)
    }
}
struct Expanded<R> {
    inner: R,
    count: Rc<Cell<u64>>,
}
impl<R: Read> Read for Expanded<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(bytes)?;
        let count = self
            .count
            .get()
            .checked_add(n as u64)
            .ok_or_else(|| io::Error::other("expanded archive size overflow"))?;
        if count > policy::MAX_TAR_BYTES {
            return Err(io::Error::other("expanded archive exceeds its bound"));
        }
        self.count.set(count);
        Ok(n)
    }
}
pub(super) fn extract(
    source: &mut VerifiedArtifactSource<'_>,
    tree: &mut PreparedTree,
    gate: &Gate<'_, '_>,
) -> Result<()> {
    let expected = source
        .original
        .receipt
        .file
        .as_ref()
        .ok_or_else(|| refusal("original verified archive observation is absent"))?;
    let (file, before) = gate.run(|| source.file.verified_reader(source.directory, expected))?;
    let input = Input {
        inner: file,
        gate,
        count: 0,
        limit: source.original.intent.artifact.size_bytes,
        hash: Sha256::new(),
    };
    let gzip = flate2::bufread::GzDecoder::new(BufReader::with_capacity(64 * 1024, input));
    let count = Rc::new(Cell::new(0));
    let mut archive = tar::Archive::new(Expanded {
        inner: gzip,
        count: count.clone(),
    });
    let mut entry_bytes = 0u64;
    let mut entries = 0usize;
    for item in archive
        .entries()
        .map_err(|_| refusal("release archive is malformed"))?
        .raw(true)
    {
        gate.check()?;
        let mut item = item.map_err(|_| refusal("release archive header is malformed"))?;
        entries += 1;
        if entries > policy::MAX_ENTRIES {
            return Err(refusal("release archive has too many entries"));
        }
        let h = item.header();
        let kind = h.entry_type();
        if h.as_ustar().is_none()
            || !(kind.is_file() || kind.is_dir())
            || h.link_name_bytes().is_some()
        {
            return Err(refusal(
                "release archive requires plain USTAR files and directories",
            ));
        }
        let mode = h
            .mode()
            .map_err(|_| refusal("release archive mode is invalid"))?;
        let size = h
            .size()
            .map_err(|_| refusal("release archive size is invalid"))?;
        if mode & !0o777 != 0 || size > policy::MAX_FILE || (kind.is_dir() && size != 0) {
            return Err(refusal("release archive type/mode/size is unsupported"));
        }
        let path = policy::path(&h.path_bytes(), kind.is_dir())?;
        if entries == 1 && path != policy::APP {
            return Err(refusal(
                "release archive must begin with its application directory",
            ));
        }
        entry_bytes = entry_bytes
            .checked_add(512 + size.div_ceil(512) * 512)
            .ok_or_else(|| refusal("release archive byte count overflow"))?;
        tree.add(
            &path,
            kind.is_dir(),
            mode & 0o111 != 0,
            size,
            &mut item,
            gate,
        )?;
    }
    // One consumed zero header and a second zero block are mandatory. Bound
    // customary tar block padding, reject hidden concatenated/nonzero entries.
    if entries == 0 || count.get() != entry_bytes + 512 {
        return Err(refusal("release archive has no complete terminal marker"));
    }
    let mut expanded = archive.into_inner();
    let mut padding = 0usize;
    let mut bytes = [0; 512];
    loop {
        gate.check()?;
        let n = expanded
            .read(&mut bytes)
            .map_err(|_| refusal("release archive trailer is invalid"))?;
        if n == 0 {
            break;
        }
        padding += n;
        if padding > 10_240 || bytes[..n].iter().any(|b| *b != 0) {
            return Err(refusal(
                "release archive contains unsupported trailing data",
            ));
        }
    }
    if padding < 512 || !padding.is_multiple_of(512) {
        return Err(refusal("release archive terminal padding is incomplete"));
    }
    let mut compressed = expanded.inner.into_inner();
    if !compressed
        .fill_buf()
        .map_err(|_| refusal("release gzip trailer is invalid"))?
        .is_empty()
    {
        return Err(refusal(
            "release archive has another gzip member or trailing bytes",
        ));
    }
    let input = compressed.into_inner();
    if input.count != source.original.intent.artifact.size_bytes
        || format!("{:x}", input.hash.finalize()) != source.original.intent.artifact.sha256
    {
        return Err(refusal(
            "original release archive changed since verification",
        ));
    }
    source.file.unchanged(source.directory, &before)?;
    tree.verify_root(source.directory)?;
    tree.validate_layout()?;
    Ok(())
}
