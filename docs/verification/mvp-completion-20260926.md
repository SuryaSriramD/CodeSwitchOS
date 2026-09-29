# MVP completion evidence — 26 September 2026

## Scope

Continuation of the approved completion plan. Source implementation, native runtime tests and installed UI acceptance are recorded separately. This is not a public release certificate.

## Wave 1 artifact

- Signed app: `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app`.
- Binary SHA-256: `135e42cbc56e7e9c67458fb27c4b15f4988abaf29850c959473e2a00d46d4ca5`.
- Apple Development signature; strict verification passed after relocation. Developer ID/notarization remain pending distribution credentials.
- Source snapshot: `/tmp/codeswitch-mvp-wave1-inputs.json`; attestation: `/tmp/codeswitch-mvp-wave1-artifact.json`; install receipt: `/tmp/codeswitch-mvp-install.json`.
- The evidence script rejects changed, new or removed source inputs between capture and attestation. Later Wave 2 edits are not attributed to this artifact.

## Observed installed editor behavior

Profile `mvp-completion-20260926` has a separate catalogue/store. Disposable repository receipt: `/tmp/codeswitch-mvp-fixture.json`. Normal user projects were not removed or changed.

1. An unsaved README draft reached “Recovery copy saved”. Git remained clean.
2. After normal quit, signed-app replacement and reopening, the original project and recovered draft reappeared.
3. An external disk append produced the change banner without replacing the draft.
4. Save refused with the expected changed-on-disk error; the draft remained available.
5. Explicit discard/reload in this disposable file displayed the newer disk content.
6. A combined buffer preserving both markers saved successfully.

The Mac locked while preparing the first installed Codex message. No Send action was performed. Remaining UI/provider/Git/keyboard/debug checks await unlock. Do not infer them from the native tests below.

## Automated/runtime evidence

- Editor recovery 7, lifecycle 2, workspace 35 tests passed; readiness guards preserve the owner and exact retry identity.
- Git frontend 42, workspace-native 16, orchestrator-native 16, desktop-native 2 tests passed.
- Same CodeAgentTool repository: first native history including open 365.2 ms; warm 247.8/263.5/251.6 ms. Catalogue first 225.4 ms; warm 230.6/226.1/245.4 ms. Ten commits/one copy; HEAD/index unchanged. No OS cache eviction; these are native timings, not GUI timings.
- Direct provider suite: 36 passed, 4 opt-in ignored. Real Codex test: two edit/check turns, successful compiler/temp-file use, same-session encrypted broker reopen and Stop (71.29 seconds). Log `/tmp/codeswitch-m1-live-codex.log`.
- Application integration regressions: 24 passed. Packaging/evidence tests: 14 passed.
- Build log `/tmp/codeswitch-mvp-wave1-build.log`.

## External gates

Claude reported signed out at the latest official status check; the user's intention to sign in is not treated as completed authentication. Secure recovery tests need a disposable macOS account because verification profiles intentionally disallow those operations. Public distribution needs Developer ID/notarization credentials.

## Subsequent completion evidence

- Four final native developer-tool regressions passed after a live learning check exposed Apple shim discovery denial. Checks resolve and revalidate the system-selected executable/toolchain before sandbox entry, record the launch identity, and retain private temporary files and original-project/network denial. The existing paired native evaluation regression also passed with the final uncertainty propagation. See [parallel integration and learning qualification](parallel-integration-learning-20260926.md).
- Final live Codex helper integration: 1/1 passed in 120.06 seconds (`/tmp/codeswitch-dg-live-helpers-final.log`). Two dependent helpers used separate copies; required result acknowledgement passed; actual checks, drift/conflict refusal, reviewed apply after broker reopen, preservation of staged/untracked/later user edits, and duplicate-apply protection passed. Approved Skill delivery was acknowledged and revoked Skill execution was refused. A reviewed cross-provider checkpoint did not launch a provider. This is a native runtime harness, not installed UI acceptance.
- The first helper run found a test assertion that incorrectly required the newest update to be acknowledged after the turn had already ended. Only that assertion was corrected; required dependency-result acknowledgement remains enforced.
- Recovery UI: 24/24 tests passed; new native inspection admission: 7/7 passed. Backup v3: 76/76 passed. Full storage had one timing-sensitive inventory deadline failure; that unchanged fixture passed in isolation (62.49 seconds). See the dedicated backup evidence.
- Frontend service bundle builds; filesystem 9/9 and formatter/lifecycle boundary tests pass. Packaged Prettier/YAML and new worker/CSP acceptance remain open.
- Combined frontend suite: 144 files, 1,838 passed and 1 skipped (`/tmp/codeswitch-completion-frontend-all.log`). Subsequent asset-byte and backup-summary validation checks: 15/15 passed. Packaging and worker-boundary checks: 30/30 passed.
- Actual IDE subprocess checks: 5/5 passed (`/tmp/codeswitch-completion-ide-services.log`): TypeScript aliases/unsaved rename, local-crate Rust modules/unsaved rename, task output/exit, real Node debugger breakpoint/variables/continue, and TypeScript source-map breakpoint. These exercise the service processes, not the installed controls.
- Final live paired learning: 1/1 passed in 59.45 seconds (`/tmp/codeswitch-dg-live-learning-final.log`). Separate frozen baseline/candidate copies used the same official Codex model/runtime. Official completed tool events confirm the candidate instruction appeared only in its assigned arm and later project decisions appeared in neither frozen arm. Stale promotion was rejected; explicit promotion and rollback preserved original files/index. This bounded result does not establish general model improvement.

## Combined completion regression

- Final assembled frontend source: 149 test files, **1,883 passed and 1 skipped**, 256.36 seconds (`/tmp/codeswitch-completion-frontend-qualified.log`).
- Packaging/source-evidence/worker-boundary suite: **31/31 passed** (`/tmp/codeswitch-completion-packaging-qualified.log`).
- First-party YAML schema adapter: 19/19 source-executing tests passed. It uses the released extension's public schema-contributor API; package bytes are unchanged.
- Actual Chromium and WebKit extension journeys under application and iframe CSP passed: Prettier formatting, YAML local schema plus sibling reference, changed-schema diagnostics, and complete host stop/restart. The fixture reads only the two verified archives and bounded in-memory project files.
- WebKit initially exposed a first-bind shutdown sender-identity defect. Calling `postMessage` from the parent realm fixed it without weakening exact source/origin/nonce receipt checks. Both engines subsequently passed the functional journey; final portable harness evidence is recorded in [browser qualification](editor-browser-20260926.md). Installed Wry acceptance remains separate.
- Final sender/lifecycle regression: 17/17 passed (`/tmp/codeswitch-webkit-boundary-regression.log`).
- A bounded read-only review found no new release-blocking editor/extension issue; production assets, lifecycle serialization, stale-result fences and native immutable-asset admission were checked.

## Packaging corrections before the completion candidate

- Final TypeScript checking caught immutable upstream-manifest mutations, the no-inline asset-query declaration and a test typed-array generic. Manifest projection now constructs a new object, the adapter uses Vite’s declared `?url&no-inline` query, and the fixture uses its exact byte type. TypeScript passed; runtime/adapter tests passed 27/27 (`/tmp/codeswitch-extension-build-tail.log`).
- Release review found that the debug IDE service path selected the source checkout even inside an installed app bundle. Bundled-resource selection now takes precedence for installed apps, including debug builds; missing packaged resources reject without source fallback. Four focused native regressions passed (`/tmp/codeswitch-packaged-service-resources-final.log`). One fixture-only `/var` versus `/private/var` comparison was corrected; production behavior did not change for that rerun. The installed subprocess-path check remains open.

- Production asset inspection verified that `yaml-schema-adapter-Dsl0Ezne.cjs` remains a separate, unchanged 3,272-byte file (SHA-256 `405de566a05d0f8b8ebbd40075fd52b76e209c49d794503d60e9ed08e16c99ef`), referenced by the built runtime as a same-origin asset rather than an inlined data URI.

- Scoped final native review found no further concrete blocker in provider/check-runner changes, authenticated backup v3 mappings or recovery inspection authority. The signed bundle contains TypeScript 5.9.3 and js-debug 1.140.0; all four first-party tool files match their packaged receipt hashes.

## Completion candidate artifact

- Candidate: `/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/releases/0.1.0-20260926-cfb0d31c7fbe/CodeSwitchOS.app`.
- Version: `0.1.0`; source digest `cfb0d31c7fbe35c72b655761dde24f06f3254aae915f7b734ce5ce36f1cc8696`.
- Binary SHA-256: `513efc959d7f6a1f7e8ae15f272c4bc419192827b6c0e38f30ff3addca0a82e2`.
- Apple Development signing and relocated `codesign --verify --deep --strict` passed. No notarization or public-distribution qualification is claimed.
- Full frontend/native build passed. After the focused native resource-resolution fix, final native packaging reused the unchanged successful frontend output; the override and both build logs are retained with the candidate.
- The production bundle emits a 7.19 MB minified service chunk (1.84 MB gzip); Vite reports its normal large-chunk warning. Installed loading/responsiveness still needs measurement.
- [Exact check scopes](mvp-completion-checks-20260926.json) and [dependency versions](mvp-completion-dependencies-20260926.json) accompany the candidate. [Source-to-artifact attestation](mvp-completion-artifact-20260926.json) passed unchanged-source checks before and after hashing the signed bundle.
- The candidate is prepared for the next normal installation. The running stable Wave 1 app was retained while the Mac remained locked. Final installed acceptance is not complete.
