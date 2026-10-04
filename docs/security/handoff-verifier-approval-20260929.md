# Proposed authenticated handoff verifier boundary

## Selected implementation update · 4 October 2026

On 4 October the user explicitly approved the new app-controlled continuity architecture in the remaining-product implementation plan. That authorizes implementation of the newly selected boundary; it does not qualify or revive either rejected draft below. The new profile must restrict provider endpoint egress, native resource paths and all effect surfaces, and must pass exact fixture/native acceptance before becoming available. Unrestricted outbound TCP 443 and broad authentication/filesystem profiles remain unacceptable.

## Original decision record

Status: design only; native verifier launch remains unavailable. Two automatic approval reviews rejected the executable sandbox proposal. No rejected profile was written or executed, and no inference was started.

## Proposed action requiring a decision

Permit the official installed Codex or Claude Code runtime to use its own existing subscription authentication and send one bounded handoff-verification request, inside a separately qualified macOS sandbox. No credential copying, API-key fallback, account changes, or broad filesystem access is proposed. The native application retains immutable repository evidence and exposes only bounded snapshot reads and a structured verification-result tool. The provider may not invoke shell, command, write, helper, browser, connector, or arbitrary MCP tools.

This authorization would permit implementation and fixture qualification of the exact sandbox. Real account-backed acceptance should be separately identified, retain the original project unchanged, and use one explicitly authorized verification request. An unusable runtime profile stays unavailable; it must not silently run without the outer sandbox.

## Runtime-owned resources to qualify

Read candidates, limited to the selected provider: installed executable and required system libraries; Codex's existing `~/.codex/auth.json` and configuration metadata; Claude's own macOS Keychain operations and `~/.claude.json` metadata (a non-macOS `~/.claude/.credentials.json` must not be included on this macOS profile unless actually required). These are runtime reads, not native model tools. Existing session archives, unrelated projects, the application encrypted store, recovery keys, Skills content, browser data and general home-directory reads are excluded.

Required runtime writes must be discovered and narrowed through no-inference startup diagnostics before admission. The initial proposed set is a private 0700 scratch directory only. Any additional provider-owned cache, log, session, token-refresh or account-metadata writes require exact paths and evidence, never all of `~/.codex` or `~/.claude`. Credentials remain under official-runtime custody; logs must never record their bytes. Ephemeral/no-session-persistence modes are requested where supported.

The proposal requires TLS inference traffic. A native rule permitting outbound TCP port 443 is **not** equivalent to a provider-only endpoint restriction: it permits arbitrary TLS destinations. Domain filtering, certificate verification and model-tool network denial are different controls. The exact transport boundary and accepted residual scope need a decision before implementation; do not label `*:443` as provider-only.

## Model-facing controls

Codex: fresh ephemeral read-only thread/turn, approval policy never, disabled shell/unified execution, shell snapshots, code mode, helpers, applications, plugins, skill discovery and web tools; only native immutable handoff tools are registered. Claude: safe mode, restricted mode, an empty built-in tool catalogue, strict app-owned MCP, no permission prompts, no custom hooks/skills/agents and no persistent verifier session. Both reject unknown tools and approval requests at the native broker.

The two native tools are `read_handoff_file(path, offset)` and `submit_handoff_verification(digest, agrees, summary)`. The former reads captured encrypted snapshot bytes, never a caller-supplied live filesystem path. Page count, byte count, path, snapshot identity and cancellation are enforced. The latter records a report; it grants no writer authority. Native code independently revalidates repository state, source settlement, runtime/account identity, denial policy and the reviewed digest before activation.

These tool controls do not prove that the official runtime itself cannot access an authentication secret that it must use. The credential-isolation claim is limited: no model-callable native tool returns credentials or live filesystem data, and no shell/native file tool is exposed. Runtime defects, undocumented built-in behavior and sandbox gaps remain qualification concerns. Never claim a malicious runtime with its own authentication access cannot disclose that access.

## Spending and lifecycle

Verification is an explicit user action. Project failover defaults off and permits at most one alternate attempt for an eligible, settled source; it never enables API billing. One verification can still consume subscription allowance. Unknown usage remains unknown. Cancellation and replay protection bind to durable native command identities. Restarted verification never repeats inference automatically.

Source process-group cleanup and complete output pipes do not prove global descendant quiescence. Existing historical/writable runs with only that evidence remain ineligible for automatic failover and guarded handoff activation. Unknown owners are not released. A future qualified containment or reconciliation producer is required to attest stronger source settlement.

## Automatic review rejections

1. The original draft allowed unrestricted filesystem reads and outbound networking. Review rejected that persistent boundary as overly broad for immutable handoff.
2. The narrowed draft proposed specific provider authentication paths, private scratch-only writes, no repository filesystem reads, and outbound TCP 443. Review still rejected direct authentication-file reads plus TLS egress as enabling sensitive credential/session exposure beyond the authorized immutable scope.

The rejected drafts were not written. The present implementation refuses verifier launch until a reviewed native boundary is authorized and qualified. Continuing through an unsandboxed existing adapter would bypass the rejection and is prohibited.

## Acceptance before availability

Prove original/shared Git/app-store/credential-path reads through model tools are impossible; shell/write/helper/network tools are absent; direct, symlink, rename/delete and detached-child repository writes fail in the kernel; bounded immutable reads work; prompt injection in captured files cannot grant authority; denied tool requests cannot be approved; stale account/runtime/repository/denial changes invalidate activation; cancellation, crashes and lost replies never replay work; and exact official-runtime authenticated operation works only within its admitted resource set. Record every profile expansion explicitly.

## Source coding containment is a separate prerequisite

A failed turn that never submitted a user message may still have spawned a runtime with startup hooks or other effects. `NoSubmission` is safe only when the native receipt proves no runtime was launched at all, or a separately qualified startup profile proves there were no possible workspace effects. Existing launched runs retain `ProcessGroupOnly` or `Unknown` evidence. Neither UI Stop nor two matching snapshots upgrades that evidence. A future contained coding profile may also require official runtime-owned authentication and inference traffic; it needs the same explicit resource review, plus genuine descendant accounting or an immutable isolated-copy design with effects that cannot reach the destination. macOS process groups, incomplete ancestry polling and EOF cannot produce that receipt. No `ContainedEffects` producer exists in this increment.

## Independent spending-admission gate

The current direct-chat transports do not accept the production `DispatchPermit`. A verifier click, a saved policy, and a read-only tool list are not spending admission. This increment therefore has a second unconditional native gate before provider/account startup and again inside the executor. Enabling an authenticated profile cannot remove that gate. Future integration must create an exact prepared verification subject and outbound frame, reuse `AdmissionService::admit` for policy/spending/context checks, and consume its non-clone `DispatchPermit` through `submit_once` immediately before the first user frame. A duplicate durable receipt has no new permit. Unknown charge/usage must reconcile without resubmission. A context containing a credential is refused before persistence/exposure. Complete retained source turns (including requests, events, selected Skills and inherited checkpoints) now replace the six-turn excerpt; exceeding the bound refuses the entire checkpoint, while unavailable provider-internal/imported transcript content is labeled explicitly.

## Reopen and restore authority

Opening the journal downgrades retained source settlement receipts to unknown and turns running or verified handoffs into recovery-required history. Neither an encrypted backup nor a successful old model report recreates current native process ownership, writer permission or a spending permit. Exact command replies remain historical lookups. There is currently no reconciliation producer for reauthorizing recovered handoffs, so this conservative fence also applies to ordinary app reopen. A future restore-aware generation and qualified containment proof is required before that restriction can be relaxed.

## Retention coverage and remaining deletion-inventory gap

Generic encrypted backup enumerates and authenticates the entire blob directory (`crates/storage/src/backup.rs`, `blob_catalog` and backup-copy loop), so new immutable snapshot blobs and the journal database are included without a special filename allowlist. Handoff records are bounded to 32 and preserve original command receipts; no automatic eviction or shared-blob deletion is introduced.

Project deletion attribution is still incomplete: `CoordinatorService::save_direct_chat_journal` uses `commit_guarded_with_dispatch` without an `InventoryMutation`. The shared journal, its retained command rows, and handoff snapshot BlobRef edges therefore have no authenticated project inventory attribution. The storage inventory reports unmapped records and blocks complete deletion coverage; it does not infer ownership from JSON or erase these blobs. Before claiming complete data lifecycle support, add domain-generated shared project ownership and blob-resource edges for each journal commit, with shared-blob and historical-command coverage tests. Backup inclusion is not deletion attribution or permission to erase.


Inherited effect denials also remain unavailable for target execution. Removing Edit/Write while allowing Bash does not prevent file writes, and removing one command tool does not prove absence of equivalent tools. Denial-bearing continuation profiles therefore refuse launch until provider-specific native enforcement is qualified. Normal direct-chat profiles are unchanged. First handoff submission checks availability before provider metadata/account startup as well as before writer activation.
