use super::{
    download_policy::{self, Target},
    refusal,
};
use crate::Result;
use std::{net::SocketAddr, sync::Arc, time::Duration};

/// No ambient DNS fallback, even if a future client change requests another name.
struct NoDns;
impl reqwest::dns::Resolve for NoDns {
    fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async { Err(std::io::Error::other("unprovisioned release DNS route").into()) })
    }
}
pub(super) fn client(target: &Target, peer: SocketAddr) -> Result<reqwest::Client> {
    if peer.port() != 443 || !codeswitch_runner::release_dns::public_address(peer.ip()) {
        return Err(refusal("release peer is outside the public HTTPS boundary"));
    }
    // Local crypto provider only. No platform verifier, client certificate,
    // key logging, custom IPC roots or global-provider mutation.
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| refusal("release TLS configuration is unavailable"))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .https_only(true)
        .http1_only()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
        .referer(false)
        .connection_verbose(false)
        .pool_max_idle_per_host(0)
        .pool_idle_timeout(Duration::ZERO)
        .http1_max_headers(download_policy::MAX_HEADERS)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(180))
        .dns_resolver(Arc::new(NoDns))
        .resolve(target.host.name(), peer)
        .user_agent("CodeSwitchOS-Release/1")
        .build()
        .map_err(|_| refusal("release HTTPS client is unavailable"))
}
pub(super) fn request(client: &reqwest::Client, target: &Target) -> reqwest::RequestBuilder {
    client
        .get(target.url.clone())
        .header(reqwest::header::ACCEPT, "application/octet-stream")
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .header(reqwest::header::CONNECTION, "close")
}
pub(super) enum Reply {
    Body,
    Redirect(Target),
}
pub(super) fn response(
    response: &reqwest::Response,
    target: &Target,
    peer: SocketAddr,
    expected: u64,
) -> Result<Reply> {
    if response.remote_addr() != Some(peer) || response.url() != &target.url {
        return Err(refusal(
            "release HTTPS response differs from its original peer and URL",
        ));
    }
    inspect(response.status().as_u16(), response.headers(), expected)
}
pub(super) fn inspect(
    status: u16,
    headers: &reqwest::header::HeaderMap,
    expected: u64,
) -> Result<Reply> {
    if headers.len() > download_policy::MAX_HEADERS
        || headers
            .iter()
            .map(|(name, value)| name.as_str().len() + value.as_bytes().len())
            .sum::<usize>()
            > download_policy::MAX_HEADER_BYTES
    {
        return Err(refusal("release response headers exceed their bound"));
    }
    if status == 302 {
        let values: Vec<_> = headers.get_all(reqwest::header::LOCATION).iter().collect();
        if values.len() != 1 {
            return Err(refusal("release redirect has no unique location"));
        }
        let value = values[0]
            .to_str()
            .map_err(|_| refusal("release redirect is invalid"))?;
        return Ok(Reply::Redirect(Target::redirect(value)?));
    }
    if status != 200
        || headers.contains_key(reqwest::header::TRANSFER_ENCODING)
        || headers.contains_key(reqwest::header::CONTENT_RANGE)
        || headers.contains_key(reqwest::header::CONTENT_ENCODING)
    {
        return Err(refusal(
            "release response is not a complete unencoded artifact",
        ));
    }
    let lengths: Vec<_> = headers
        .get_all(reqwest::header::CONTENT_LENGTH)
        .iter()
        .collect();
    if lengths.len() != 1
        || lengths[0].to_str().ok().and_then(|s| s.parse::<u64>().ok()) != Some(expected)
    {
        return Err(refusal(
            "release content length differs from the signed artifact",
        ));
    }
    Ok(Reply::Body)
}
