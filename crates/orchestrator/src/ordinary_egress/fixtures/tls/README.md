# Public disposable TLS fixtures

These are **public test-only keys and certificates**, copied from rustls/rustls
tag `v/0.23.45`, `test-ca/ecdsa-p256`, under the included MIT license.
They are not credentials, production trust anchors, or usable provider identity.
Only `cfg(test)` code includes them.

- `ca.der`: exact upstream ca.der, Git blob fee7afd2e455c0f62e416dd09f4bc5ccf331761a.
- `server.der` and `intermediate.der`: DER decoded from the first two certificates
  in end.fullchain, blob 5d259787cc968b98f7c6685fe95864eb4a6d03e8.
- `PUBLIC_TEST_ONLY-server.pkcs8`: DER decoded from the publicly published
  end.key, blob bc103bdfc7906e5314d13aaf920ebe5bf29b387d.
- MIT license: upstream blob ef480e6f0936ef5d006d6e3ce9ea8536232b3c88.

Sources:
https://github.com/rustls/rustls/tree/v/0.23.45/test-ca/ecdsa-p256
https://github.com/rustls/rustls/blob/v/0.23.45/LICENSE-MIT

PEM removal is the only transformation. The test chain has localhost and
testserver.com DNS names and the upstream 1975–4096 validity range. Tests use
the normal system clock and real rustls/WebPKI certificate verification,
not a replacement verifier. The production constructor continues to use
standard public roots and chatgpt.com at the separately pinned public peer.
