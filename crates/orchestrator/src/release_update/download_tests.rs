use super::*;
use reqwest::header::{HeaderMap, HeaderValue, CONTENT_LENGTH, LOCATION};
use uuid::Uuid;

#[test]
fn manifest_v1_bytes_stay_exact_while_v2_requires_its_signed_locator() {
    let mut v1 = tests::payload(1);
    // Freeze this historical v1 schema observation independently of future
    // application schema bumps and of this struct's current serialization.
    v1.artifact.data_schema = SchemaCompatibility {
        reads_min: 7,
        reads_max: 8,
        writes: 8,
    };
    let bytes = signature::signing_bytes(&v1).unwrap();
    use sha2::{Digest, Sha256};
    assert_eq!(bytes.len(), 669);
    assert_eq!(
        format!("{:x}", Sha256::digest(&bytes)),
        "d0d7e3b354d6039198434877cb1ec17a4797c45ee5318c979285f707d94ddb89"
    );
    assert!(bytes.starts_with(signature::DOMAIN));
    assert!(!String::from_utf8_lossy(&bytes).contains("download"));
    let document = tests::sign(v1.clone());
    assert!(signature::verify(&document, tests::trust()).is_ok());
    let mut extra: serde_json::Value = serde_json::from_slice(&document).unwrap();
    extra["payload"]["download"] = serde_json::Value::Null;
    assert!(signature::verify(&serde_json::to_vec(&extra).unwrap(), tests::trust()).is_err());
    let mut v2 = v1;
    v2.schema = 2;
    assert!(signature::signing_bytes(&v2).is_err());
    v2.download = Some(GitHubReleaseAsset {
        api_url: "https://api.github.com/repos/fixture/release/releases/assets/42".into(),
    });
    assert!(signature::signing_bytes(&v2)
        .unwrap()
        .starts_with(b"CodeSwitchOS\0publisher-release-manifest\0v2\0"));
    let mut signed: SignedReleaseManifest = serde_json::from_slice(&tests::sign(v2)).unwrap();
    signed.payload.download.as_mut().unwrap().api_url.push('3');
    assert!(signature::verify(&serde_json::to_vec(&signed).unwrap(), tests::trust()).is_err());
    signed.payload.schema = 1;
    assert!(signature::signing_bytes(&signed.payload).is_err());
}

#[test]
fn signed_locator_rejects_credentials_normalization_and_nonasset_paths() {
    for url in [
        "http://api.github.com/repos/a/b/releases/assets/1",
        "https://user:secret@api.github.com/repos/a/b/releases/assets/1",
        "https://api.github.com:443/repos/a/b/releases/assets/1",
        "https://api.github.com/repos/a/b/releases/assets/01",
        "https://api.github.com/repos/a/b/releases/assets/1?token=secret",
        "https://api.github.com/repos/a/b/releases/assets/1#fragment",
        "https://api.github.com/repos/a/%2e%2e/releases/assets/1",
        "https://github.com/a/b/releases/latest",
        "https://api.github.com.evil.invalid/repos/a/b/releases/assets/1",
    ] {
        let error = GitHubReleaseAsset {
            api_url: url.into(),
        }
        .validate()
        .unwrap_err()
        .to_string();
        assert!(!error.contains("secret"));
        assert!(!error.contains(url));
    }
}

#[test]
fn redirects_are_https_exact_cdn_hosts_and_capabilities_never_enter_errors() {
    assert!(download_policy::Target::redirect(
        "https://release-assets.githubusercontent.com/path?sig=synthetic-capability"
    )
    .is_ok());
    assert!(download_policy::Target::redirect(
        "https://objects.githubusercontent.com/path?sig=synthetic-capability"
    )
    .is_ok());
    for url in [
        "http://release-assets.githubusercontent.com/path?sig=secret",
        "https://release-assets.githubusercontent.com.evil.invalid/path?sig=secret",
        "https://user:secret@objects.githubusercontent.com/path",
        "https://objects.githubusercontent.com:443/path?sig=secret",
        "https://objects.githubusercontent.com/path#secret",
        "https://127.0.0.1/path?sig=secret",
        "/relative?sig=secret",
        "https://api.github.com/repos/a/b/releases/assets/1?sig=secret",
    ] {
        let error = download_policy::Target::redirect(url)
            .err()
            .unwrap()
            .to_string();
        assert!(!error.contains("secret"));
        assert!(!error.contains(url));
    }
}

#[test]
fn response_status_length_encoding_and_redirect_headers_are_bounded() {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_LENGTH, HeaderValue::from_static("25"));
    assert!(matches!(
        download_http::inspect(200, &headers, 25).unwrap(),
        download_http::Reply::Body
    ));
    assert!(download_http::inspect(200, &headers, 24).is_err());
    assert!(download_http::inspect(206, &headers, 25).is_err());
    headers.append(CONTENT_LENGTH, HeaderValue::from_static("25"));
    assert!(download_http::inspect(200, &headers, 25).is_err());
    for key in [
        reqwest::header::CONTENT_ENCODING,
        reqwest::header::TRANSFER_ENCODING,
        reqwest::header::CONTENT_RANGE,
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_LENGTH, HeaderValue::from_static("25"));
        headers.insert(key, HeaderValue::from_static("unexpected"));
        assert!(download_http::inspect(200, &headers, 25).is_err());
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        LOCATION,
        HeaderValue::from_static("https://objects.githubusercontent.com/file?sig=synthetic"),
    );
    assert!(matches!(
        download_http::inspect(302, &headers, 25).unwrap(),
        download_http::Reply::Redirect(_)
    ));
    headers.append(
        LOCATION,
        HeaderValue::from_static("https://objects.githubusercontent.com/second"),
    );
    assert!(download_http::inspect(302, &headers, 25).is_err());
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-oversize",
        HeaderValue::from_str(&"a".repeat(download_policy::MAX_HEADER_BYTES + 1)).unwrap(),
    );
    assert!(download_http::inspect(200, &headers, 25).is_err());
}

#[test]
fn resolver_receipt_requires_original_challenge_host_and_public_unique_addresses() {
    use codeswitch_runner::release_dns::{Host, Reply};
    let challenge = Uuid::new_v4();
    let encode = |id, host, addresses| {
        let mut bytes = serde_json::to_vec(&Reply {
            version: 1,
            challenge: id,
            host,
            addresses,
        })
        .unwrap();
        bytes.push(b'\n');
        bytes
    };
    let public = "1.1.1.1".parse().unwrap();
    let bytes = encode(challenge, Host::Api, vec![public]);
    assert_eq!(
        download_dns::decode(&bytes, challenge, Host::Api)
            .unwrap()
            .ip(),
        public
    );
    assert!(download_dns::decode(&bytes, Uuid::new_v4(), Host::Api).is_err());
    assert!(download_dns::decode(&bytes, challenge, Host::Assets).is_err());
    for addresses in [
        vec![],
        vec![public, public],
        vec!["127.0.0.1".parse().unwrap()],
        vec![public, "::ffff:10.0.0.1".parse().unwrap()],
    ] {
        assert!(download_dns::decode(
            &encode(challenge, Host::Api, addresses),
            challenge,
            Host::Api
        )
        .is_err());
    }
    assert!(download_dns::decode(&bytes[..bytes.len() - 1], challenge, Host::Api).is_err());
}

#[test]
fn client_uses_local_tls_configuration_and_refuses_unpinned_private_peer() {
    let target = download_policy::Target::initial(&GitHubReleaseAsset {
        api_url: "https://api.github.com/repos/a/b/releases/assets/1".into(),
    })
    .unwrap();
    assert!(download_http::client(&target, "127.0.0.1:443".parse().unwrap()).is_err());
    assert!(download_http::client(&target, "1.1.1.1:80".parse().unwrap()).is_err());
    let client = download_http::client(&target, "1.1.1.1:443".parse().unwrap()).unwrap();
    let request = download_http::request(&client, &target).build().unwrap();
    assert!(request
        .headers()
        .get(reqwest::header::AUTHORIZATION)
        .is_none());
    assert!(request
        .headers()
        .get(reqwest::header::PROXY_AUTHORIZATION)
        .is_none());
    assert_eq!(
        request.headers()[reqwest::header::ACCEPT_ENCODING],
        "identity"
    );
    assert_eq!(request.headers()[reqwest::header::CONNECTION], "close");
}
