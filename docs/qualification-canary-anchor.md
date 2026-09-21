# Held fixture canary anchor

`MaterializedQualificationFixture::hold_canary_anchor` derives a repository descriptor and the six fixed physical identities from an original materialized fixture. It performs complete bounded pristine checks, duplicates the held fixture/parent descriptors and opens the repository relative to the held fixture with no-follow directory flags. A second check verifies the actual descriptor and named repository still match.

`HeldQualificationCanaryAnchor` has no constructor from paths, history or JSON, and has no Clone or Deserialize implementation. Its serialized identity data cannot reconstruct it. `repository_fd` rechecks the whole pristine fixture before lending the retained descriptor; `verify_pristine` supplies the same check without lending it. Changes to bytes, modes, links, nodes, repository identity or ancestor relations fail. Stop is checked between bounded operations; it cannot interrupt an active syscall.

The anchor retains descriptor duplicates and closes only those on Drop. It performs no writes, process launch, mount/detach, ledger settlement or resource release. The trusted caller must retain and authenticate the original experiment reservation, mount, app lock, staged configuration and current core before using the descriptor. This object supplies physical correlation only, with no execution or qualification authority. Matching observations do not prove an atomic tree snapshot or process quiescence.

The immutable fixture covers the fixed read/write-open-only canary. Runtime home/configuration/scratch belongs outside it. Subsequent native collection must bind distinct per-stage nonces to these same identities and authenticate the streams and terminal outcome.
