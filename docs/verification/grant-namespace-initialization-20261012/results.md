# Grant namespace initialization — 2026-10-12

Both consent consumers use the shared sealed namespace producer in storage commit 6f939c7. Their existing retained preview threads perform bounded advances with independent Stop, and retain the completed source cut through exact approval. First approval cannot fall back to generic public-head initialization. Current consent source checks and original native runtime/resource/Store boundaries remain in place.

Added native source regressions for both domains: cold exact original metadata; wrong original refusal; complete first-read rights; missing bootstrap companion refusing legacy downgrade; unrelated writer invalidating the frozen cut; deleted public original/head/inventory locators over protected originals refusing generation reset; intact legacy recipe remaining inspectable; later consent using its next generation. Publication corruption includes a retained original revocation. Existing concurrent-preview, Stop, dropped approval, lifecycle and protected-witness regressions remain.

Rustfmt and diff whitespace checks passed. No Cargo/native tests were run in this isolated checkout; the integration lead owns compilation and execution. The lower API is not copied into this branch and must be integrated centrally first. Frontend code is unchanged by this increment.

Open qualification: protected-current positive-head freshness is separate from namespace absence, and the lower census currently requires the qualified fresh-store source anchor. These changes do not issue a local-beta/transport activation, restore a native credential/consent owner, or perform network requests.

## Protected-current consumer follow-up

Both grant latest readers now require the native completed protected-current proof from storage 8557dc5. Existing grant preview workers perform cold bounded refresh before capture; broker dispatch/revocation only read a completed proof while holding their actual Store guard. Known native transactions advance that cache through their verified private successor; an unsupported mutation makes the next positive read unavailable.

Added actual consumer corruption regressions for both domains: retain first original head and locator, append a later grant or revocation, delete that later public command/head/locators while protected Q/private survive, and restore the intact first public bytes. Historical original inspection remains readable; current reads and a fresh preview must refuse, with zero new records. These cases and the prior namespace tests remain source-only pending central Cargo. Rustfmt and diff checks passed.
