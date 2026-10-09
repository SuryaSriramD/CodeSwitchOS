# Original current-open Store creation

Storage now distinguishes the actual open that exclusively created a database file and completed its original schema-zero bootstrap from the historical `FreshStore` anchor retained in that database. The schema remains 9. This is native provenance only; it does not enroll a release cohort, authorize inference, permit backup, or activate an update.

The dispatch owner first attempts descriptor-relative `O_EXCL` creation. An existing leaf is opened without a create flag. After retaining the original database/parent identities, only the same Store open that completes the locked schema-zero bootstrap can retain a creation binding. A competing open that performs bootstrap first leaves the original creator without a witness; a missed opportunity is not reconstructed.

`Store::take_fresh_creation` takes that in-memory binding once under the exact Store dispatch guard. The resulting non-cloneable borrowed owner authenticates the original protected anchor and checks the physical Store/guard again on each use. Losing the owner or failing anchor authentication after the take does not restore the opportunity. The token cannot be recreated from a serialized anchor, a copied/restored database, a path, an existing zero-byte file, or a normal reopen/upgrade.

A future enrollment consumer must also retain the original application locks, authenticate the current base/selected-store choice, enforce restored-source quarantine, and persist one original attempt before its durable effect. None of those obligations is supplied by creation provenance. The witness does not establish that this application/profile/key has never existed elsewhere.

Seven authored disposable-fixture cases cover successful one-shot creation, existing empty and legacy stores, copied FreshStore history, exact Store/guard identity, changed anchor and failed-take stickiness, physical replacement, and competing first opens. Source review and exact-candidate runtime results are recorded separately in the product tracker.
