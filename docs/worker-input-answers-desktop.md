# Original worker input answers

The **Tool requests** screen includes **Worker input requests**. The child panel reads input observations and original worker Stop status independently of tool decisions. It does not start a worker or provide qualification. Browser preview reports this capability as unavailable.

## User workflow

An eligible original live worker can expose its complete nonsecret question set. Every answer begins empty. The User must choose or type one answer for every question, then explicitly select **Send answers**. Fixed choices preserve the original labels; another answer is available only when the native question permits it or has no choices. Secret, incomplete, size-unavailable and ambiguous duplicate-label questions cannot be answered.

Question text is untrusted native-provider content. Generic native input can approve provider, app or MCP actions; the panel does not classify it as harmless clarification. Existing permissions and the original deadline remain in force. Local validation retains valid text exactly, including surrounding spaces, and refuses whitespace-only answers. Core validation remains authoritative and may reject sensitive content or changed authority.

The panel distinguishes queue status, saved intent and an exact write to the original worker. A provider reporting a request resolved does not prove an answer was written. A written answer does not prove provider acceptance, continued work, successful actions or quiescence.

## Identity and recovery

The input command contains only the generated command ID, original dispatch/input IDs, current input **turn ledger** revision, original request digest and exact answer map. A request row's last-change revision can differ from this ledger head. Original native numeric RPC IDs are displayed as tagged decimal strings, preserving values outside JavaScript's safe integer range.

The API-scoped UI owner retains the complete original answer and source display through navigation. **Recover same answer** explicitly resubmits that exact input to the core's historical-first lookup and same-command queue deduplication. It does not reconstruct an execution owner or generate a changed answer. A missing live view or failed IPC is not a saved receipt, cancellation or permission to start another answer. A returned historical receipt remains usable without a current input row.

Input status, worker status, answer recovery and Stop each have separate bounded local lanes. Each supports one primary await and one explicit recovery await. Valid exact evidence retires local waits; late success, failure and completion handlers cannot regress it. One stalled endpoint does not prevent refreshing the healthy endpoint. No status poll resubmits an answer.

**Stop original task** uses the independently read `WorkerTurnView.revision`, not the input or tool-approval revision. The UI keeps Stop intent sticky. A lost Stop response permits one independent retry of the same Stop identity; status can confirm that same receipt. Stop never claims that an already-entered action was rolled back or that all activity has ended.

Explicit submission moves keyboard focus to the persistent panel heading when the focused form is retired. Explicit recovery restores focus only when that call's successful terminal result removes its focused button. Background results, failed recovery, navigation and subsequent focus or user interaction suppress that restoration. Project and task identities remain visible on retained historical answers after navigation.

## Wire and verification evidence

New IPC commands are `get_worker_input_requests()` and `answer_worker_input({ request })`. Runtime decoders require exact new DTO shapes, safe integer revisions, original identity agreement, bounded questions/answer maps and the core collection limits: 16 input turns, 8 requests per turn, 16 command receipts per turn and 8 MiB serialized collection. Local queue/error receipts carry revision zero; authenticated persistence/delivery carries a revision later than the original request. Original Stop views use the existing worker-turn bounds and their cancellation flag must agree with the Stop state.

The first frontend run passed all 83 runtime cases. Its verification script stopped because the authored manifest omitted two existing parameterized ToolApprovals cases; TypeScript was therefore not run. The manifest now lists all 83 exact names. No runtime or assertion change was needed for that correction.

After the core terminal-lifecycle correction, all 15 owner cases passed, including the actual encrypted managed-worker producer. Its final five-case Rust output was copied byte-for-byte to `apps/desktop/src/__fixtures__/worker-input-wire.json`, SHA-256 `3b01216263afff1381cce2db983fd0760d29512f5607d6969e9876a74caa8be9`. The final three wire-consumer cases and TypeScript subsequently passed. [Combined verification](verification/worker-input-answers-component-20260918.json) records 83 distinct frontend cases and 162 distinct Rust cases, strict checks and formatting. The exact source is integrated; the assembled debug bundle now includes this component. Original first-producer evidence (13 passes and one timeout failure) is preserved separately; the final owner-group result does not claim the entire native phase passed. The fixture retains its synthetic transport provenance and contains no production qualification or restored owner. No test artifact can qualify a production profile or create live execution authority.
