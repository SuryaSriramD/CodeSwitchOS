# Native ownership capsule source review

Reviewed `9a703ea` after `cbe2783`, source-only. No files were changed in the
storage worktree and no native builds/tests were run.

The original candidate union omitted retained native command inventory/commit
anchors. If writer command/projection/reservation bodies and projection inventory
were missing, an original `direct-chat-writer:<UUID>:...` command inventory or
commit proof could survive without producing a candidate. A rolled-back raw
execution aggregate could not prove that this hidden owner never existed.

Registration-only survivors need the same treatment: an original registration
command, command inventory, commit proof or association event may outlive writer
records and the current activity registry. Complete frozen chat-source coverage
cannot exclude a native owner whose request association was never saved. The
execution specialist confirmed that this blocks complete native absence.

The data specialist's subsequent source repair adds fixed indexed discovery of
writer and registration command/inventory/commit families and association-event
streams. A follow-up review found the range boundaries preserve distinct UUIDs
and malformed neighboring IDs. Grouped UUID discovery alone could skip a
malformed interior suffix; the added bounded `family()` check addresses this by
requiring authenticated canonical, contiguous revisions through the latest head.
Missing, malformed, orphaned later or excessive family members downgrade the
latest proof to `Unproven`. This repair was uncommitted when reviewed; central
compilation and corruption fixtures remain separate evidence. It was subsequently
checkpointed as `fc6476b`.

For discovered candidates, the original capsule correctly captures proof values
and exact event rows in one transaction, preserves unproven originals, seals the
values and raw retention state, and refuses bounded-read overflow. Its recheck
is read-only. A future publisher must repeat the opaque observation checks in
the publication transaction. These observations grant no execution, settlement
or globally latest shared-companion authority. Whole-backup rollback freshness
also remains separate.

A separate follow-up read review of the six historical audit modules at
`1cb08c2` found no blocking false-settled, exclusion or exact-association issue.
The join retains execution, reservation, association-event, writer and current
registry candidates; requires the complete authenticated writer family and exact
original reservation; and retains missing, conflicting or unmapped owners as
unknown. Other-project/human/file exclusions depend on native original ownership.
Target request settlement additionally requires exact original registration,
current association equality and complete frozen-source request identity. This
review did not run the 24 authored fixtures or cover subsequent atomic classifier
and publication changes.
