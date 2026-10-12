//! Independent publication credential profile. A read configuration or its
//! credential digest cannot satisfy this versioned native profile.
use super::{persistence, unavailable, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const ADAPTER: &str = "github.publish.v1";
pub const ENDPOINT: &str = "https://api.github.com";
pub const GIT_ENDPOINT: &str = "https://github.com";
const CODEC: &str = "CodeSwitchOS/github-publication-profile/v1/2026-10-12";
const POLICY: &[&str] = &[
    ENDPOINT,
    GIT_ENDPOINT,
    "new-branch-only",
    "draft-pull-request-only",
    "no-force-push",
    "exact-publication-approval",
    "retained-intent-before-write",
    "reconcile-original-before-retry",
];
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GithubPublicationConfiguration {
    profile: String,
    owner: String,
    repository: String,
    digest: String,
}
pub fn adapter_digest() -> String {
    format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(CODEC, ADAPTER, POLICY)).expect("fixed native policy serializes")
        )
    )
}
impl GithubPublicationConfiguration {
    pub fn for_repository(owner: &str, repository: &str) -> Result<Self> {
        // Repository spelling validation is shared; read configuration bytes,
        // digest and credential ownership are deliberately not reused.
        let spelling = super::github::GithubReadConfiguration::for_repository(owner, repository)?;
        let owner = spelling.owner().to_owned();
        let repository = spelling.repository().to_owned();
        let digest = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(CODEC, ADAPTER, POLICY, &owner, &repository))
                    .map_err(persistence)?
            )
        );
        Ok(Self {
            profile: ADAPTER.into(),
            owner,
            repository,
            digest,
        })
    }
    pub fn owner(&self) -> &str {
        &self.owner
    }
    pub fn repository(&self) -> &str {
        &self.repository
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub(super) fn validate(&self) -> Result<()> {
        if Self::for_repository(&self.owner, &self.repository)? != *self {
            return Err(unavailable());
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publication_profile_is_canonical_and_cannot_accept_read_bytes_or_digest() {
        let read =
            super::super::github::GithubReadConfiguration::for_repository("Org", "Repo").unwrap();
        let write = GithubPublicationConfiguration::for_repository("ORG", "REPO").unwrap();
        assert_eq!(write.owner(), "org");
        assert_ne!(write.digest(), read.digest());
        assert_ne!(adapter_digest(), super::super::github::adapter_digest());
        assert!(serde_json::from_value::<GithubPublicationConfiguration>(
            serde_json::to_value(&read).unwrap()
        )
        .is_err());
        let mut value = serde_json::to_value(&write).unwrap();
        value["digest"] = read.digest().into();
        assert!(
            serde_json::from_value::<GithubPublicationConfiguration>(value)
                .unwrap()
                .validate()
                .is_err()
        );
        let mut value = serde_json::to_value(&write).unwrap();
        value["profile"] = "github.read.v1".into();
        assert!(
            serde_json::from_value::<GithubPublicationConfiguration>(value)
                .unwrap()
                .validate()
                .is_err()
        );
        let mut value = serde_json::to_value(&write).unwrap();
        value["endpoint"] = "https://other.invalid".into();
        assert!(serde_json::from_value::<GithubPublicationConfiguration>(value).is_err());
    }
}
