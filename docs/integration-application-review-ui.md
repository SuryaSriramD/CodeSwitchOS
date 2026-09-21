# Saved application review controls

The candidate panel now connects the [native review controller](integration-application-review-desktop.md) and [authenticated restart history](integration-application-review-history.md) to explicit desktop actions. A user chooses an exact saved clean candidate, prepares its review, inspects saved data, opens metadata and requests a fresh checkout comparison. Preparation saves review evidence; applying working-tree changes remains a separate unfinished product path.

## Selection and retained requests

No candidate is selected automatically. A preparation uses one new request identity and the exact candidate, project and source revisions. The original request card survives navigation and component remounting through the API instance's retained cache. It continues to identify its originating project. Stop and receipt recovery use that same identity; Retry is offered only for the native owner's pending save.

An unresolved IPC response does not disable the independent recovery lane. A newer native operation revision can establish that the original preparation has reached an idle or terminal state. An absent request cannot settle a preparation that might still be queued. Action epochs prevent a late response, rejection or cleanup handler from altering a newer action. Local Stop intent stays sticky, while an unconfirmed Stop can be sent again to the original owner.

## History, inspection and comparison

Explicit history refresh reads up to 16 committed keys per page using native opaque cursors. Navigation discards an outdated history response. Missing, malformed or unverifiable records remain visible; incomplete receipts support saved-data inspection without becoming Ready reviews.

Ready metadata and frozen comparison pages contain at most 128 paths. The UI validates request, manifest, read identity, page position, ordering, totals and inert capability flags. Filesystem identities remain canonical decimal strings so 64-bit values retain their exact digits. Completion times outside JavaScript's Date range display their exact Unix milliseconds.

A checkout comparison requires an explicit new read identity. Its result states when the observation completed and that files may have changed since sampling. Reading another page of that result retrieves the same frozen observation. Matching file states do not prove that an application effect occurred; unknown creation evidence remains Unknown.

## Lost page responses

An outstanding page retains its exact kind, request, manifest, position and prior path. The user can retry that same cached page through one separate recovery lane. This repeats a data read and never repeats preparation, opening or checkout classification.

Only a valid response for that page settles the retained page attempt. Either the original call or its recovery call can finish first; late replies from the other cannot replace a later page or clear its busy state. A failed or substituted recovery response leaves an unresolved original request retained. A terminal status for the original review read does not establish that a later page response arrived. A permanently unavailable IPC bridge still requires application recovery.

## Verification and remaining scope

The [frontend component report](verification/application-review-ui-component-20260917.json) records **113 distinct passing tests** and successful TypeScript checking. Affected suites were rerun after runtime corrections; the report distinguishes 208 recorded passing assertions from 95 repeats and preserves the original type-check failure. The final controller and actual-wire renderer suites passed 42 cases. Before/after source hashes matched within every run.

The raw 17,079-byte fixture came from the native controller's real encrypted-service test using a synthetic filesystem backend. Consumer tests validate those unchanged Rust response bytes and render them through mocked transport. The separately verified native controller passed 39 tests. These results do not constitute a packaged GUI journey, live IPC test, provider qualification or a new full-application test run.

Complete approved checks, exact final User consent, a durable application-effect journal and actual Apply remain required. No review control grants those permissions or restores a filesystem execution owner from history.
