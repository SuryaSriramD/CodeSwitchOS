# Release transport dependency decision

Source/dependency checkpoint only; no compilation or native transport test has
run in this worktree. Dependency-only Cargo metadata/fetch was authorized and
completed on 2026-10-07 for `aarch64-apple-darwin`. It added 19 lockfile packages
without changing previously locked versions. The resolved HTTP closure and
declared Rust requirements are retained in
[`release-transport-dependencies.json`](verification/release-transport-dependencies.json).

The exact direct versions are `reqwest = 0.13.5`, `rustls = 0.23.45`,
`webpki-roots = 1.0.9` and already locked `tokio = 1.53.1`. Reqwest defaults are
disabled; only `rustls-no-provider` is enabled. Rustls uses `ring`, `std` and
`tls12` with defaults disabled; its provider and compiled Mozilla root store
are configured on this client's own TLS configuration. The initial release
transport enabled Tokio's `rt`, `net` and `time` features directly. The runtime has one native owner/current thread,
with no default DNS resolver, ambient proxy, cookie store, client certificate
or TLS key-log callback.

Primary evidence:

- [Reqwest 0.13.5 manifest](https://github.com/seanmonstar/reqwest/blob/v0.13.5/Cargo.toml)
  declares Rust 1.85.0 and the selected feature graph.
- [Rustls 0.23.45 manifest](https://github.com/rustls/rustls/blob/v/0.23.45/rustls/Cargo.toml)
  declares Rust 1.71 and the explicit ring provider feature.
- [Webpki roots 1.0.9 manifest](https://github.com/rustls/webpki-roots/blob/v/1.0.9/Cargo.toml)
  declares the workspace Rust 1.70 baseline.
- [Tokio 1.53.1 manifest](https://github.com/tokio-rs/tokio/blob/tokio-1.53.1/tokio/Cargo.toml)
  declares Rust 1.71. This existing lock version is retained, not presented as a
  claim about the newest Tokio release.
- [Reqwest client configuration](https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html)
  provides explicit HTTPS, HTTP/1, proxy/redirect/decompression, pool, header,
  timeout and resolver controls. Its defaults are not the updater policy.
- [Reqwest retry policy](https://docs.rs/reqwest/0.13.5/reqwest/retry/fn.never.html)
  disables protocol retry. Each hop additionally creates a new client with an
  idle-pool limit of zero. The locked
  [hyper-util resend branch](https://github.com/hyperium/hyper-util/blob/v0.1.20/src/client/legacy/client.rs)
  does not retry a fresh connection. No attempt is made to interpret a lost
  reply as permission to resubmit.
- [Rustls platform verifier's Apple source](https://docs.rs/crate/rustls-platform-verifier/0.7.0/source/src/verification/apple.rs)
  documents that platform verification may perform online revocation lookups.
  The updater instead supplies its own Rustls configuration with compiled roots;
  the platform-verifier crate remains a reqwest transitive dependency but its
  verifier is not used by this client.
- [GitHub release-asset API](https://docs.github.com/en/rest/releases/assets#get-a-release-asset)
  supports public unauthenticated asset reads and binary responses via status
  200 or 302. The updater supports those statuses with its own strict redirect
  allowlist; hosting changes fail closed pending an updated native policy.

## Rust baseline gate

The newly added TLS packages declare a maximum Rust requirement of 1.85, but
the existing URL/IDNA dependency closure already includes `idna_adapter 1.2.2`
(Rust 1.86) and ICU 2.3.x (Rust 1.88). Therefore **this resolved graph is not
compatible with the repository's former Rust 1.85 declaration**. Metadata is
evidence of declared requirements, not an executed compiler qualification.

The root integrator selected Rust 1.88 as the truthful workspace minimum,
consistent with the authoritative `CONNECT-02` tracker decision for
`rmcp 3.5.0`. The original release transport work did not install that SDK;
the later MCP integration is recorded below.
Root owns the shared workspace/toolchain/CI/docs alignment and actual Rust 1.88
supported-host builds. This dependency checkpoint does not downgrade the shared
lock or claim those builds passed.

Public release publisher keys, actual downloads, install replacement and launch
health remain separate gates. No release asset was fetched during research or
dependency preparation.

## MCP source integration, 12 October 2026

The shared lock now includes exactly `rmcp 3.5.0`, with defaults disabled and
`client` plus `transport-streamable-http-client` selected. The native broker uses
a closed SDK transport and its own bounded HTTP driver; it does not construct
the SDK's automatic reconnecting HTTP worker. Tokio retains version `1.53.1`
and adds `sync` and `macros`. The direct `tracing 0.1.44` dependency disables
defaults and selects `std`; the SDK's transitive feature union is recorded
separately. The retained broker suppresses ambient tracing on its worker.

Offline resolution added six packages and changed no previously locked package
version. The [resolution record](verification/product-completion-20261008/development-integration-20261012/mcp-dependency-resolution.json)
retains the exact added packages, declared Rust requirements, resolved features
and lock digest. Workspace compilation, actual Rust 1.88 checking and protocol
regressions still need to qualify this combined source. This dependency addition
does not grant a connection, qualify remote transport or enable Connections
before the local-beta gate.
