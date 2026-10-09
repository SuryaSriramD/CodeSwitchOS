# Project write and fresh-context lifecycle fences

This source increment captures the authenticated active project lifecycle under the existing Store dispatch guard at common workspace-writer reservation. Its revision participates in the same guarded reservation commit. Agent, human original/copy, and native-file admission use that boundary; a missing, invalid, deleting or deleted lifecycle cannot admit another writer. Existing original owners retain their negative recovery path and uncertain leases.

Managed-copy catalogue updates compare project records before and after mutation. Every affected project is checked under the same dispatch guard and its lifecycle revision joins the commit. Removal and transfer therefore check the old owner as well as the new owner. Unchanged records of a fenced project remain preserved and do not block another project's update.

Fresh active-learning and evaluation context reads check the original native Core and active lifecycle before reading and again before returning. A lifecycle generation or revision change invalidates the read. Historical inspection remains available. These checks do not replace immediate inference admission or a frozen actual context manifest.

Six new regressions cover deletion across five writer entry points plus the synchronous editor callback, retained uncertain writer recovery, copy catalogue add/change/remove/transfer and unrelated protected history, lifecycle changes during context reads, and Core replacement. They are authored and reviewed; exact candidate results are recorded separately in the product tracker.

This increment does not fence legacy physical copy creation, activate deletion, remove history limits, infer legacy ownership or restore execution authority. Materialization, final inference, archival cutover and installed acceptance remain separately qualified boundaries.
