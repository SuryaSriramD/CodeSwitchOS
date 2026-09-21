# Saved local projects

The native desktop app can register an existing directory and switch between up to 64 saved projects. A project retains its identity, plan and team state, delivery history, and evidence when another project is selected. Registration does not create or edit repository files. Running work retains its original project binding; navigation does not grant, transfer, or revoke execution authority.

## Persistence and selection

`CoordinatorService::project_catalog` reads bounded project metadata. Existing single-project stores remain readable without migration writes. The first explicit catalog command imports the current project's metadata. Registration canonicalizes an existing directory and reuses its saved identity if already registered. Opening a saved project does not require its directory to still exist, so its history remains accessible.

Each selection carries a unique command ID, the expected active project ID, active projection revision, and catalog revision. One SQLCipher transaction updates the catalog and active project, archives the previous project, and records the selection receipt. The current core revision guards the commit. Concurrent commands based on one revision cannot both select a project.

Archives store the unhydrated project snapshot and that project's event watermark; evidence stays in the event log. Their authenticated digest includes the archive projection revision. Restoring requires the original committed receipt, matching project metadata and archive revision. Altered state and replacement with an intact older archive fail closed. Active projection revisions remain globally increasing across switches.

## Interrupted requests

An exact command retry or receipt lookup returns its original saved result. It never reselects an old project or repeats directory inspection. After receiving a receipt, the UI reads the current snapshot instead of displaying the receipt's historical selection.

The Projects view retains one pending request per API owner across navigation. Shared-owner notifications update remounted views when the request finishes. If its outcome is uncertain, the user checks the saved outcome before explicitly retrying the same request. Discarding an absent saved retry only removes the local retry; it does not undo selection or establish a final native outcome.

## Evidence search

`get_project_evidence` takes an expected project ID and active revision. The broker checks the selected project and core before and after the bounded search and returns that exact scope. The UI also binds results to project, revision and query, hiding previous results and rejecting late responses after any of them change. A search returns at most 100 evidence records and accepts at most 1,000 query bytes.

## Desktop boundary and limits

The four catalog/search IPC commands use one background lane. They retain application ownership and acquire the runtime mutex only long enough to copy service/session handles. The renderer supplies no execution actor or authority token.

The catalog does not implement renaming, deletion, moving roots, importing provider history, or changing execution authority. Project switching alone does not stop running work. The browser preview remains an isolated simulation and cannot register local directories. A missing or unsupported repository layout remains visible through the existing inspection controls.
