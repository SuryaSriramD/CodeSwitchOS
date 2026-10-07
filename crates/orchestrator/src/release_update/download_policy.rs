//! Exact signed public GitHub locator and private bounded redirect validation.
//! CDN query capabilities never enter receipt, Debug, IPC or error text.
use super::refusal;
use crate::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GitHubReleaseAsset {
    pub api_url: String,
}
impl GitHubReleaseAsset {
    pub(super) fn validate(&self) -> Result<()> {
        let tail = self
            .api_url
            .strip_prefix("https://api.github.com/repos/")
            .ok_or_else(|| refusal("release download requires an exact public GitHub asset URL"))?;
        let parts: Vec<_> = tail.split('/').collect();
        if self.api_url.len() > 512
            || parts.len() != 5
            || !name(parts[0], 39, false)
            || !name(parts[1], 100, true)
            || parts[2] != "releases"
            || parts[3] != "assets"
            || parts[4].is_empty()
            || parts[4].starts_with('0')
            || !parts[4].bytes().all(|b| b.is_ascii_digit())
            || parts[4].parse::<u64>().is_err()
        {
            return Err(refusal("release download locator is unsupported"));
        }
        Ok(())
    }
}
fn name(value: &str, maximum: usize, repository: bool) -> bool {
    !value.is_empty()
        && value.len() <= maximum
        && value != "."
        && value != ".."
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric() || b == b'-' || (repository && (b == b'_' || b == b'.'))
        })
}
pub(super) const MAX_REQUESTS: u8 = 3;
pub(super) const MAX_LOCATION: usize = 8192;
pub(super) const MAX_HEADERS: usize = 64;
pub(super) const MAX_HEADER_BYTES: usize = 32 * 1024;

/// No Debug/Serialize; the URL may carry a short-lived GitHub CDN capability.
pub(super) struct Target {
    pub url: reqwest::Url,
    pub host: codeswitch_runner::release_dns::Host,
}
impl Target {
    pub fn initial(locator: &GitHubReleaseAsset) -> Result<Self> {
        locator.validate()?;
        Ok(Self {
            url: reqwest::Url::parse(&locator.api_url)
                .map_err(|_| refusal("invalid release locator"))?,
            host: codeswitch_runner::release_dns::Host::Api,
        })
    }
    pub fn redirect(location: &str) -> Result<Self> {
        if location.is_empty()
            || location.len() > MAX_LOCATION
            || !location.is_ascii()
            || location
                .bytes()
                .any(|b| b.is_ascii_control() || b == b' ' || b == b'\\')
        {
            return Err(refusal("release redirect is outside the fixed policy"));
        }
        let url =
            reqwest::Url::parse(location).map_err(|_| refusal("release redirect is invalid"))?;
        // Exact serialization rejects normalization tricks and explicit ports,
        // credentials, fragments, non-HTTPS schemes and alternate authorities.
        let host = match url.host_str() {
            Some("release-assets.githubusercontent.com") => {
                codeswitch_runner::release_dns::Host::Assets
            }
            Some("objects.githubusercontent.com") => codeswitch_runner::release_dns::Host::Objects,
            _ => return Err(refusal("release redirect host is outside the fixed policy")),
        };
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || url.fragment().is_some()
            || url.as_str() != location
            || !location.starts_with(&format!("https://{}/", host.name()))
        {
            return Err(refusal("release redirect is outside the fixed policy"));
        }
        Ok(Self { url, host })
    }
}
