//! Explicit read-only directory capture. This is data, never filesystem or run authority.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::path::Path;

#[path = "skills_directory_fs.rs"]
mod fs;

/// A User-reviewed class for exactly one captured regular-file path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillDirectoryClass {
    pub path: String,
    pub class: SkillFileClass,
}

/// Retained original bytes; no deserialization, source path or replacement API.
/// Traversal is always non-atomic, even when every observed identity is unchanged.
pub struct CapturedSkillDirectory {
    files: Vec<SkillFileView>,
    bytes: Vec<Vec<u8>>,
    raw_bytes: usize,
    capture_digest: String,
}

impl CapturedSkillDirectory {
    pub fn files(&self) -> &[SkillFileView] {
        &self.files
    }
    pub fn raw_bytes(&self) -> usize {
        self.raw_bytes
    }
    pub fn capture_digest(&self) -> &str {
        &self.capture_digest
    }
    /// Derive the existing portable format from captured bytes, never reread a path.
    /// Exact class coverage and the existing strict decoder are both required.
    pub fn portable_bytes(
        &self,
        sidecar: SkillSidecar,
        classes: Vec<SkillDirectoryClass>,
    ) -> Result<Vec<u8>> {
        bundle::validate_sidecar(&sidecar)?;
        if classes.len() != self.files.len() {
            return Err(invalid());
        }
        let mut by_path = BTreeMap::new();
        for c in classes {
            bundle::valid_path(&c.path)?;
            if by_path.insert(c.path, c.class).is_some() {
                return Err(invalid());
            }
        }
        let mut files = Vec::with_capacity(self.files.len());
        for (f, raw) in self.files.iter().zip(&self.bytes) {
            files.push(SkillBundleFile {
                path: f.path.clone(),
                class: by_path.remove(&f.path).ok_or_else(invalid)?,
                mode: f.mode,
                data_base64: STANDARD.encode(raw),
            });
        }
        if !by_path.is_empty() {
            return Err(invalid());
        }
        let portable = serde_json::to_vec(&PortableSkillBundle {
            format: bundle::FORMAT.into(),
            sidecar,
            files,
        })
        .map_err(persist)?;
        Ok(bundle::decode(&portable)?.canonical)
    }
}

/// Capture all accepted regular files, including hidden and provider metadata files.
/// Reject the whole tree on unsafe paths, unsupported content metadata or limits.
pub fn capture_skill_directory(path: &Path) -> Result<CapturedSkillDirectory> {
    fs::capture(path)
}

fn captured(mut rows: Vec<(String, u32, Vec<u8>)>) -> CapturedSkillDirectory {
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/skill-directory-capture/v1\0");
    hash.update((rows.len() as u64).to_be_bytes());
    let mut files = Vec::with_capacity(rows.len());
    let mut bytes = Vec::with_capacity(rows.len());
    let mut raw_bytes = 0;
    for (path, mode, raw) in rows {
        let content_hash = Sha256::digest(&raw);
        hash.update((path.len() as u64).to_be_bytes());
        hash.update(path.as_bytes());
        hash.update(mode.to_be_bytes());
        hash.update((raw.len() as u64).to_be_bytes());
        hash.update(content_hash);
        raw_bytes += raw.len();
        let class = if path == "SKILL.md" {
            SkillFileClass::Instruction
        } else {
            match path.split('/').next() {
                Some("scripts") if path.contains('/') => SkillFileClass::Script,
                Some("references") if path.contains('/') => SkillFileClass::Reference,
                Some("assets") if path.contains('/') => SkillFileClass::Asset,
                Some("agents") if path.contains('/') => SkillFileClass::ProviderMetadata,
                _ => SkillFileClass::Other,
            }
        };
        files.push(SkillFileView {
            path,
            class,
            mode,
            bytes: raw.len(),
            sha256: format!("{content_hash:x}"),
        });
        bytes.push(raw);
    }
    CapturedSkillDirectory {
        files,
        bytes,
        raw_bytes,
        capture_digest: format!("{:x}", hash.finalize()),
    }
}

#[cfg(test)]
#[path = "skills_directory_tests.rs"]
mod tests;
