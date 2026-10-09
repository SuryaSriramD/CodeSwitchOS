# Original capture crash campaign

This opt-in fixture campaign kills the same original native child with SIGKILL
after actual capture-intent persistence, manifest staging, the first or last of
two blob chunks, archive authentication, selection commit or a received
acknowledgment. All projects, repositories, keys and content are synthetic.
It adds no production API or execution authority.

The recorded seed fixes each seven-point cycle's order, original command UUIDs
and content. Each cycle visits all seven boundaries before repeating. Native
project and capture identities remain genuinely allocated and are retained in
the original fixture records. Trial count is bounded from 7 to 1,024, with 64 by
default. The complete schedule is saved before execution. Every child pauses at
the real ordered boundaries; only its original parent advances or kills it.
An acknowledgment is independently flushed and synced by the parent before the
acknowledgment crash point. Failed trials are never automatically retried.

After death and reap, the parent removes only the synthetic source repository.
Three independent cold opens must preserve the original bytes and exact
capture/selection receipt, with precisely one capture event, when a complete
archive exists. An incomplete original must remain refused, without a selection
or capture event. After the first recovery, changed source content is recreated
at the original synthetic path. Later retries must still use saved bytes or
refuse the incomplete original; they cannot recapture that replacement source.

Run only the explicit parent through the normal serial native wrapper:

```sh
CODESWITCH_CAPTURE_CAMPAIGN_SEED=20261009 CODESWITCH_CAPTURE_CAMPAIGN_TRIALS=64 node scripts/native.mjs cargo test -p codeswitch-orchestrator --features fixture-dispatch --test capture_archive crash_campaign::seeded_capture_crash_campaign --offline --locked -- --ignored --exact --nocapture --test-threads=1
```

The printed fresh temporary directory retains each database, encrypted blobs,
changed synthetic source, original request/payload digest, received ACK journal,
child output, visited boundaries and trial outcome. Two of every seven trials
use an original file slightly larger than 8 MiB to exercise real chunk
boundaries; larger runs require corresponding disk space. Evidence is not
silently deleted. Bind results to the exact source and command, and retain failed
and unrun outcomes separately.

This covers controlled capture publication and lost replies, not machine power
loss, accepting provider containment, handoff/writer activation, app-data
deletion, remote publication or automatic review. It contributes only its actual
completed trials to the cross-domain crash campaign. Authoring this source, or
running seven smoke trials, does not satisfy the 1,000-point release gate.
