# Selected-directory Skills import

The native Skills Hub can explicitly select a local skill directory, review its complete bounded regular-file manifest, declare its app metadata and dependencies, and preview the resulting portable bundle. The existing explicit import then saves the original bundle in the encrypted immutable registry. Saved inspection, desired scope selection, export and receipt recovery retain their existing behavior.

## Original capture and reviewed declarations

The native directory panel selects one directory. No renderer path is accepted and no provider directory is searched automatically. Capture runs off the UI thread. The Skills request owner holds the actual application-lock clone and serialized lane across the panel and file read, even if the IPC future is abandoned. It authenticates the original selected project and core before the chooser, after selection and after capture. Cancellation preserves the earlier capture and prepared preview.

Only an opaque capture ID, digest, manifest and selected-project binding reach the renderer. The retained native object owns the bytes. Preview authenticates that original object and core generation, checks the exact file/class mapping and explicit sidecar, and feeds the resulting complete portable bytes through the existing strict Skills decoder and secret-pattern screen. Editing or removing source files after capture cannot change a later preview. A new selection creates a different opaque handle. Restart cannot recreate it from a digest.

The manifest shows exact relative paths, suggested editable classes, permission modes, sizes and hashes. Suggested classes are only conveniences. Identity, entrypoints, dependencies, permissions and native-only declarations require explicit review; they do not establish installed prerequisites or runtime compatibility. Provider metadata remains file bytes. The capture digest identifies the captured regular files; the preview input hash identifies the derived portable JSON, and the bundle hash includes the declarations and exact file classes. These are distinct identities.

Capture rejects observed filesystem changes and unsupported entries. An ordinary traversal is not an atomic filesystem snapshot: every response explicitly says `nonAtomic: true`. The portable representation preserves regular-file bytes and ordinary permission bits. It does not represent ownership, ACLs, timestamps or empty directories. The macOS `com.apple.provenance` attribute is allowed as explicitly omitted OS metadata; its content is neither interpreted nor trusted. Every other visible extended attribute, including resource forks, is rejected. No filesystem-copy fidelity or native materialization claim follows from a captured manifest.

## Retention and failure

One bounded capture is retained separately from the existing prepared import. The existing unresolved original-import fence prevents replacement. Directory preview publishes nothing; explicit import retains the exact prepared bytes and original mutation identity. Receipt recovery can acknowledge a committed import without rereading the source directory. Saving a bundle does not include local scope approvals or credentials.

The UI keeps a physical request pending across navigation and ignores responses for a superseded project or API. A returned preview enters the same existing import controls as a portable JSON file. Cancellation, rejected declarations and failed reads never automatically import or approve a scope.

## Verification scope

Filesystem cases use temporary synthetic directories and real encrypted registry fixtures. Native adapter tests cover original captures, declaration changes, project/core changes, cancellation, unresolved imports and an actual serialized import/export fixture. Frontend cases consume that exact native output. These checks open no GUI panel, execute no skill or provider, and access no credential store. Packaged chooser acceptance remains unverified until observed in an unlocked GUI session. Native Skills invocation, effective enablement and skill-aware handoff remain separate unfinished requirements.
