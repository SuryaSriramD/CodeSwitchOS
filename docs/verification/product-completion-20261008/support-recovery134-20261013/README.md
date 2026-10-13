# OPS-02 retained support save recovery

Source base: cfbb0bdcb620c56dbf5819e82ed45a13e32fe126. This patch preserves the existing typed operational report, exact inclusion/omission manifest, 32 KiB bound, ten-minute preview, native destination chooser and create-only file write. No database/private content/credentials/uploads or expanded inclusion.

The broker retains each original save allocation before its actual native worker and tauri join observer are released. The worker owns the chosen output descriptor before writing; unknown outcomes retain that owner and report capacity. Status only polls the retained observer and records Saved/Cancelled after the actual native thread joins. No second chooser/write on original retry. Native chooser cancellation is the existing negative action. A dropped IPC future is no longer the result owner.

The renderer retains its preview and frozen original ports across remount/replacement, keeps status usable while save replies are pending, validates exact bounded preview bytes/digest/report ID and typed status, and prevents late original success/error from changing a newer explicitly reviewed preview. Unknown originals remain recovery-visible. Completed status can safely allow a new explicit preview even when the old IPC reply is lost.

Validation: full isolated desktop TypeScript passed; 11 focused SupportPanel tests passed. Initial 10-test pass is retained separately. Git specialist source-reviewed native worker/descriptor/actual-join custody, including the same-deadline sticky-result fixture correction and Unix test cfg. Parent reviewed renderer, requested the included old-rejection identity guard and regression. Rustfmt and patch apply-check run separately below. No Cargo, native execution, installed chooser or accessibility qualification has run for this patch.

Native selectors for central validation: `support_bundle::` (existing seven report cases plus one uncertain-capacity case and three actual retained-worker/file/TLS/contention cases). All support report state remains app-session only; old handles after restart cannot recreate a save. Unknown outcomes are not marked settled or evicted.
