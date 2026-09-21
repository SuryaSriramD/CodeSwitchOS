use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use std::{
    cell::{Cell, RefCell},
    fmt,
    rc::Rc,
};

pub(super) const RAW_MAX: usize = 16 * 1024 * 1024;
pub(super) const FILE_MAX: usize = 8 * 1024 * 1024;
pub(super) const PORTABLE_MAX: usize = 24 * 1024 * 1024;
pub(super) const FILES_MAX: usize = 1024;
pub(super) const SIDECAR_MAX: usize = 16 * 1024;
pub(super) const FORMAT: &str = "codeswitchos.skill.v1";

pub(super) struct DecodedBundle {
    pub bundle: PortableSkillBundle,
    pub canonical: Vec<u8>,
    pub reference: SkillVersionRef,
    pub files: Vec<SkillFileView>,
    pub raw_bytes: usize,
}

// Streaming syntax/duplicate-key preflight occurs before typed package allocation
// and all binary decoding. No generic Value can silently discard duplicate keys.
struct Scan {
    depth: usize,
    nodes: Rc<Cell<usize>>,
    paths: Rc<RefCell<BTreeSet<String>>>,
}
impl<'de> DeserializeSeed<'de> for Scan {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        let n = self.nodes.get() + 1;
        if self.depth > 16 || n > 32768 {
            return Err(de::Error::custom("Skill JSON structural bound"));
        }
        self.nodes.set(n);
        d.deserialize_any(self)
    }
}
impl Scan {
    fn child(&self) -> Self {
        Self {
            depth: self.depth + 1,
            nodes: self.nodes.clone(),
            paths: self.paths.clone(),
        }
    }
}
impl<'de> Visitor<'de> for Scan {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("bounded portable skill JSON")
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<(), E> {
        Err(E::custom("Skill integers only"))
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<(), E> {
        if v.len() > FILE_MAX.div_ceil(3) * 4 {
            Err(E::custom("Skill string bound"))
        } else {
            Ok(())
        }
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(), A::Error> {
        let mut n = 0;
        while seq.next_element_seed(self.child())?.is_some() {
            n += 1;
            if n > FILES_MAX {
                return Err(de::Error::custom("Skill array bound"));
            }
        }
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<(), A::Error> {
        let mut keys = BTreeSet::new();
        while let Some(k) = map.next_key::<String>()? {
            if k.len() > 256 || keys.len() >= 32 || !keys.insert(k.clone()) {
                return Err(de::Error::custom("Duplicate or excessive skill keys"));
            }
            if self.depth == 2 && k == "path" {
                let path = map.next_value_seed(PathString)?;
                if !self.paths.borrow_mut().insert(path.to_ascii_lowercase()) {
                    return Err(de::Error::custom("Exact or known ASCII path alias"));
                }
            } else {
                map.next_value_seed(self.child())?;
            }
        }
        Ok(())
    }
}
// The scan only owns bounded names, never base64 payload strings. Valid file
// maps are at depth 2; unsupported schemas are rejected by typed parsing later.
struct PathString;
impl<'de> DeserializeSeed<'de> for PathString {
    type Value = String;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<String, D::Error> {
        d.deserialize_str(self)
    }
}
impl Visitor<'_> for PathString {
    type Value = String;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("bounded relative skill path")
    }
    fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<String, E> {
        valid_path(v).map_err(|_| E::custom("Invalid skill path"))?;
        Ok(v.to_owned())
    }
}
pub(super) fn decode(bytes: &[u8]) -> Result<DecodedBundle> {
    if bytes.is_empty() || bytes.len() > PORTABLE_MAX {
        return Err(limit());
    }
    let mut d = serde_json::Deserializer::from_slice(bytes);
    let scanned_paths = Rc::new(RefCell::new(BTreeSet::new()));
    Scan {
        depth: 0,
        nodes: Rc::new(Cell::new(0)),
        paths: scanned_paths.clone(),
    }
    .deserialize(&mut d)
    .map_err(|_| invalid())?;
    d.end().map_err(|_| invalid())?;
    for path in scanned_paths.borrow().iter() {
        for (i, _) in path.match_indices('/') {
            if scanned_paths.borrow().contains(&path[..i]) {
                return Err(invalid());
            }
        }
    }
    let mut bundle: PortableSkillBundle = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if bundle.format != FORMAT || bundle.files.is_empty() || bundle.files.len() > FILES_MAX {
        return Err(invalid());
    }
    validate_sidecar(&bundle.sidecar)?;
    let mut paths = BTreeSet::new();
    let mut total = 0usize;
    for f in &bundle.files {
        valid_path(&f.path)?;
        let folded = f.path.to_ascii_lowercase();
        if !paths.insert(folded) || f.mode > 0o777 || f.data_base64.len() > FILE_MAX.div_ceil(3) * 4
        {
            return Err(invalid());
        }
        // Upper-bound allocation before decoding; canonical padding is checked below.
        let padded = f.data_base64.len().checked_add(3).ok_or_else(limit)? / 4 * 3;
        total = total.checked_add(padded).ok_or_else(limit)?;
        if total > RAW_MAX + 2 * FILES_MAX {
            return Err(limit());
        }
    }
    for path in &paths {
        for (i, _) in path.match_indices('/') {
            if paths.contains(&path[..i]) {
                return Err(invalid());
            }
        }
    }
    if !bundle
        .files
        .iter()
        .any(|f| f.class == SkillFileClass::Instruction)
    {
        return Err(invalid());
    }
    for e in &bundle.sidecar.entrypoints {
        let f = bundle
            .files
            .iter()
            .find(|f| &f.path == e)
            .ok_or_else(invalid)?;
        if !matches!(
            f.class,
            SkillFileClass::Instruction | SkillFileClass::Script
        ) {
            return Err(invalid());
        }
    }
    let mut files = Vec::with_capacity(bundle.files.len());
    total = 0;
    for f in &bundle.files {
        let raw = STANDARD.decode(&f.data_base64).map_err(|_| invalid())?;
        if raw.len() > FILE_MAX || STANDARD.encode(&raw) != f.data_base64 {
            return Err(invalid());
        }
        total = total.checked_add(raw.len()).ok_or_else(limit)?;
        if total > RAW_MAX {
            return Err(limit());
        }
        codeswitch_storage::screen_bytes(&raw).map_err(persist)?;
        codeswitch_storage::screen_bytes(f.path.as_bytes()).map_err(persist)?;
        if f.class == SkillFileClass::Instruction && std::str::from_utf8(&raw).is_err() {
            return Err(invalid());
        }
        files.push(SkillFileView {
            path: f.path.clone(),
            class: f.class,
            mode: f.mode,
            bytes: raw.len(),
            sha256: sha(&raw),
        });
    }
    bundle.files.sort_by(|a, b| a.path.cmp(&b.path));
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let canonical = serde_json::to_vec(&bundle).map_err(persist)?;
    if canonical.len() > PORTABLE_MAX {
        return Err(limit());
    }
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/complete-skill-bundle/v1\0");
    hash.update(&canonical);
    let reference = SkillVersionRef {
        namespace: bundle.sidecar.namespace.clone(),
        name: bundle.sidecar.name.clone(),
        version: bundle.sidecar.version.clone(),
        bundle_hash: format!("{:x}", hash.finalize()),
    };
    Ok(DecodedBundle {
        bundle,
        canonical,
        reference,
        files,
        raw_bytes: total,
    })
}
pub(super) fn valid_path(path: &str) -> Result<()> {
    // Preserve exact Unicode spelling. Only lexical and known ASCII aliases are
    // rejected here; target-filesystem normalization/case equivalence is unverified.
    if path.is_empty()
        || path.len() > 512
        || path.contains('\\')
        || path.chars().any(char::is_control)
        || path.split('/').count() > 32
    {
        return Err(invalid());
    }
    if path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && path.as_bytes().get(1) == Some(&b':')
        && path.as_bytes().get(2) == Some(&b'/')
    {
        return Err(invalid());
    }
    for c in path.split('/') {
        if c.is_empty() || c == "." || c == ".." {
            return Err(invalid());
        }
    }
    Ok(())
}
pub(super) fn path_portability_unverified(path: &str) -> bool {
    !path.is_ascii() || path.split('/').any(|c| c.trim() != c || c.contains(':'))
}
fn label(s: &str, max: usize, empty: bool) -> bool {
    (empty || !s.is_empty()) && s.len() <= max && s.trim() == s && !s.chars().any(char::is_control)
}
pub(super) fn validate_ref(r: &SkillVersionRef) -> Result<()> {
    if !label(&r.namespace, 128, false)
        || !label(&r.name, 128, false)
        || !label(&r.version, 128, false)
        || !digest(&r.bundle_hash)
    {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn validate_sidecar(s: &SkillSidecar) -> Result<()> {
    let bytes = serde_json::to_vec(s).map_err(persist)?;
    if bytes.len() > SIDECAR_MAX
        || !label(&s.namespace, 128, false)
        || !label(&s.name, 128, false)
        || !label(&s.version, 128, false)
        || !label(&s.origin, 1024, true)
        || !label(&s.license, 1024, true)
        || s.entrypoints.is_empty()
        || s.entrypoints.len() > 16
        || s.dependencies.len() > 32
        || s.declared_permissions.len() > 32
    {
        return Err(invalid());
    }
    codeswitch_storage::screen_bytes(&bytes).map_err(persist)?;
    let mut seen = BTreeSet::new();
    for e in &s.entrypoints {
        valid_path(e)?;
        if !seen.insert(e) {
            return Err(invalid());
        }
    }
    let mut deps = BTreeSet::new();
    for d in &s.dependencies {
        if !deps.insert(serde_json::to_string(d).map_err(persist)?) {
            return Err(invalid());
        }
        match d {
            SkillDependency::Skill { reference } => validate_ref(reference)?,
            SkillDependency::Tool { name, constraint } => {
                if !label(name, 128, false) || !label(constraint, 256, false) {
                    return Err(invalid());
                }
            }
            SkillDependency::Runtime { constraint, .. } => {
                if !label(constraint, 256, false) {
                    return Err(invalid());
                }
            }
            SkillDependency::AuthenticatedMcp {
                server,
                capabilities,
            } => {
                if !label(server, 256, false)
                    || capabilities.len() > 32
                    || capabilities.is_empty()
                    || capabilities.iter().any(|v| !label(v, 128, false))
                    || capabilities.iter().collect::<BTreeSet<_>>().len() != capabilities.len()
                {
                    return Err(invalid());
                }
            }
        }
    }
    if s.declared_permissions.iter().any(|p| !label(p, 512, false)) {
        return Err(invalid());
    }
    if let Some(r) = &s.overlay_base {
        validate_ref(r)?;
    }
    Ok(())
}
