use super::{refusal, GitHubReleaseAsset};
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    Result,
};
use codeswitch_providers::connection::inspection::MeasuredExecutable;
use codeswitch_storage::Store;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Original native observations, not a deserializable transfer capability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseDownloadProvenance {
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub helper: MeasuredExecutable,
    pub source: GitHubReleaseAsset,
}
impl ReleaseDownloadProvenance {
    pub(super) fn validate(&self) -> Result<()> {
        self.source.validate()?;
        if self.core_instance.is_nil()
            || self.core_generation == 0
            || !self.helper.path.is_absolute()
            || self.helper.path.as_os_str().len() > 4096
            || self.helper.size_bytes == 0
            || self.helper.sha256.len() != 64
            || !self
                .helper
                .sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(refusal("original release download provenance is invalid"));
        }
        Ok(())
    }
    pub(super) fn current_core(&self, store: &Store) -> Result<()> {
        let current = ExecutionAuthority::new(store).snapshot()?;
        if current.core_instance != Some(self.core_instance)
            || current.core_generation != self.core_generation
        {
            return Err(refusal(
                "original release download belongs to a fenced core",
            ));
        }
        Ok(())
    }
    pub(super) fn new(
        session: &CoreSession,
        helper: MeasuredExecutable,
        source: GitHubReleaseAsset,
    ) -> Result<Self> {
        let value = Self {
            core_instance: session.instance(),
            core_generation: session.generation(),
            helper,
            source,
        };
        value.validate()?;
        Ok(value)
    }
}
