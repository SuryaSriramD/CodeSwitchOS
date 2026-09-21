# Offline database and blob backup in the desktop

The native cold-start screen offers **Open workspace** and **Offline backup / recovery** before normal storage opening. Workspace opening is explicit. Provider version discovery waits for Ready. Once normal startup has begun, including a failed attempt, entering offline maintenance requires a fresh app process; a failed startup is not proof that background owners have released storage.

Offline operations cover the encrypted application database and physical encrypted blobs only. They do not include managed workspace contents, key recovery, restored-store activation or execution authority. The browser demo explicitly refuses these operations. No actual Keychain, chooser or native qualification is claimed by frontend source authoring or synthetic tests.

## Explicit operations

- **Backup:** choose a new private container name, review it, then explicitly create the backup. Native creation is exclusive with mode 0700; no existing directory is replaced or chmodded. The engine publishes the package in the fixed child `backup`.
- **Inspect:** choose the inner backup package, then explicitly inspect it. Choosing a path reads no package contents. Inspection authenticates current package bytes and retains a sealed original package identity.
- **Restore:** review that original inspection, choose a new container, select the confirmation checkbox and explicitly restore. The exact inspected package is checked before container creation and revalidated during restoration. The fixed child is `restored-data`; it is not opened or installed as the active workspace.
- **Recover:** refresh the exact original operation status after a lost reply. Inspect an original backup/restore attempt using its retained original destination, kind and request ID. After restart, explicitly choose its original hidden `.codeswitch-backup-… .attempt` directory inside the container. An incomplete authenticated attempt cannot be resumed here. Missing/corrupt proof is unavailable, not permission to recapture.

Chooser cancellation preserves existing selections and inspection. Changing the package retires the previous inspection; a changed inspection or destination requires a new restore confirmation. A destination assigned to a write is not reused, even after failure. Separate new work requires a new destination and original request.

## Ownership and status

Native code retrieves only the existing application key under the real storage lock; key bytes and paths are never renderer inputs. The existing application root must be present; this workflow does not silently create it or a key. If projects.db is missing but the application root and original key remain available, package inspection and restore can still operate.

One actual native worker owns chooser/key/IO work and the cold maintenance guard. Status and sticky Stop are independent. A blocked OS dialog or key callback is not synchronously cancellable. Stop is intent, not rollback, completion or proof of released ownership. A successful published result can coexist with a Stop request.

The renderer retains at most one physical operation/entry/leave IPC Promise across remount and API replacement. Recovering an authenticated outcome does not free that physical slot. Status and Stop each have a separate bounded slot; periodic status reads schedule only after the prior read ends. Session identity, full original request, monotone native revision and typed result bindings fence late replies. Errors cannot become successful receipts or verified absence.

A requested-ID status may describe a completed historical operation while global inFlight remains true for another native worker. The UI preserves that historical result and keeps new work and leaving maintenance disabled. Returning to startup choices requires fresh idle status and native confirmation after real ownership drops. If native could not retain an original request, an independent fresh startup read can confirm the same maintenance session is idle and permit explicit exit only. The unresolved physical Promise still blocks exit until it settles. The original unknown request remains recorded and visible; leaving never proves absence, retries a write or erases the need to inspect its original destination/attempt. Startup refresh remains available inside maintenance, including after a lost leave reply. Delayed entry/leave replies cannot replace a newer observed session.

**Inspect active operation** explicitly reads the session's current native worker without a request ID and retains that observation separately. **Stop observed active operation** targets only the exact request shown by a current running observation. These actions share the bounded status and Stop slots; they do not replace the original request, its recovery record or selected inputs. Newer native revisions make older observations stale, terminal observations cannot authorize Stop, and an observed completion alone does not enable another write. Refresh the original operation status to reconcile its outcome and the global idle state.

## Validation and verification scope

The decoder enforces exact object keys, nonnil UUIDs, safe integers, request/result identity, distinct restore and backup IDs, original inspection/summary equality, fixed false scope flags, control-free bounded names/errors, 64 selections/inspections, revision <=768 and the 256-KiB status cap. Errors are screened native messages, not source paths. No renderer field can supply a filesystem path, key, permission mode or execution claim.

Focused behavior fixtures are synthetic. Tests cover explicit startup, restore confirmation, original recovery, independent Stop, held physical requests, late sessions/revisions, malformed data and browser refusal. The native wire consumer reads exact output from the encrypted native producer; no source-authoring step synthesizes that fixture. Verification results are recorded separately from these behavior and wire contracts.
