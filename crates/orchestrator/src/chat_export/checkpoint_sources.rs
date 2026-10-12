//! Caller-supplied exact source observations constrain a new preview. They do
//! not create content permission or alter an original preview/Save retry.
use crate::Result;
use codeswitch_storage::ordinary_archive::{ArchiveConversationView, ArchiveDomainView};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportCheckpointSource {
    pub epoch: Uuid,
    pub revision: String,
    pub lifecycle_revision: String,
    pub canonical_body_sha256: String,
    pub canonical_body_bytes: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportCheckpointSources {
    pub header: ArchiveExportCheckpointSource,
    pub handoff: Option<ArchiveExportCheckpointSource>,
}
fn counter(value: &str) -> bool {
    value.parse::<u64>().is_ok_and(|n| n.to_string() == value)
}
impl ArchiveExportCheckpointSource {
    fn valid(&self) -> bool {
        !self.epoch.is_nil()
            && counter(&self.revision)
            && self.revision != "0"
            && counter(&self.lifecycle_revision)
            && counter(&self.canonical_body_bytes)
            && self.canonical_body_sha256.len() == 64
            && self
                .canonical_body_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
    fn matches(&self, epoch: Uuid, revision: u64, lifecycle: u64, body: &[u8]) -> bool {
        self.epoch == epoch
            && self.revision == revision.to_string()
            && self.lifecycle_revision == lifecycle.to_string()
            && self.canonical_body_bytes == body.len().to_string()
            && self.canonical_body_sha256 == format!("{:x}", Sha256::digest(body))
    }
}
impl ArchiveExportCheckpointSources {
    pub(crate) fn valid(&self) -> bool {
        self.header.valid()
            && self.handoff.as_ref().is_none_or(|v| {
                v.valid()
                    && v.epoch == self.header.epoch
                    && v.lifecycle_revision == self.header.lifecycle_revision
            })
    }
    pub(crate) fn require_matches(
        &self,
        header: &ArchiveConversationView,
        handoff: Option<&ArchiveDomainView>,
    ) -> Result<()> {
        let same = self.valid()
            && self.header.matches(
                header.epoch,
                header.revision,
                header.lifecycle_revision,
                &header.body,
            )
            && match (&self.handoff, handoff) {
                (None, None) => true,
                (Some(expected), Some(actual)) => expected.matches(
                    actual.epoch,
                    actual.revision,
                    actual.lifecycle_revision,
                    &actual.body,
                ),
                _ => false,
            };
        if !same {
            return Err(super::state::invalid("The searched checkpoint sources changed before export preview. Read the original checkpoint again."));
        }
        Ok(())
    }
}
