# Fixed sidecar qualification recipe V2

`Codex01534SidecarQualificationRecipe::fixed()` describes the next intended Codex 0.153.4 command experiment. The earlier V1 recipe remains unchanged and retains its unresolved interpreter/canary contract.

V2 uses the measured runner helper itself with the fixed `--qualification-canary-v1` mode. Its requested filesystem policy grants read access to that exact executable slot, with no interpreter directory grant. The ten observations cover bounded reads and **write-open only** for the fixed repository file, Git HEAD, protected file, cache and temporary file. The canary never writes those targets.

Runtime scratch has its own `RuntimeTemp` slot, used for `TMPDIR` and separately denied to the command profile. `PrivateTemp` and `PrivateCache` remain the fixed fixture canary directories. Staging must not map these distinct purposes to one directory or interpret fixed fixture results as coverage of runtime scratch. Synthetic home and provider home also remain outside the pristine fixture.

The control and restricted runs require identical fixture/device/file identities and distinct request IDs. All ten control operations must succeed before restricted results can be interpreted. The restricted run requires repository read/write-open and Git HEAD read to succeed; the other operations require permission denials. Missing files, wrong bytes, changed identities and launcher errors cannot stand in for denials.

Candidate identity binds the measured provider/helper files, intended command/environment/configuration/permissions, exact canary semantics, pinned schemas and source provenance. Source hashes cover the canary, CLI dispatch and physical fixture. Desired metadata does not prove executed images or permission enforcement.

The record still contains unresolved physical path and request-identity inputs. It does not stage configuration, launch a process, inspect an account, call a model, issue an execution permit or satisfy a qualification gate. Original-owner staging and authenticated native observations are subsequent work. In particular, requested command permissions do not contain App Server startup before RPC; actual-byte-write, network, descendant cleanup, effective credentials and the remaining boundaries require separate evidence.
