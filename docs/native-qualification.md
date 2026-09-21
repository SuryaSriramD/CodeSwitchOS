# Native qualification records and the desktop enrollment boundary

This increment implements exact launch-file measurement, authenticated durable records, readiness and revocation, and a sealed desktop registration boundary. **Native capability qualification and production enrollment remain unavailable.** Measuring runtime and runner-helper files supplies two gates. Workers still require all seventeen gates. A read-only supervisor requires sixteen, excluding only native-build capability; its other fourteen gates remain unproved.

## Concrete observation path

`codeswitch_providers::qualification::measure_launch_files` reads explicit canonical runtime and runner-helper files. It uses the existing bounded executable measurement: at most 512 MiB per file and a fifteen-second hashing deadline per pass. It checks identity before and after each measurement and rechecks both paths after the pair. It starts no subprocess, reads no provider configuration or credential store, and sends no account or model request.

The sealed result exposes measured paths, native identities, modes, lengths, timestamps and SHA-256 digests. It has no deserializer or constructor from saved JSON. A file measurement does not prove executable authenticity, loader/interpreter dependencies, launch-time byte identity or the permissions of an actual invocation. Those retain separate required gates.

`QualificationService::measure_launch` additionally binds the selected job/project, profile/role, current account generation, project-policy revision, explicit enabled surfaces, protocol digest, launch command/environment/watchdog digest, physical working directory, application version and setup timeout. Raw arguments, environment and credentials are not copied into the qualification record. Hashing occurs outside the dispatch gate.

`record_measurement` authenticates current core/account/policy and file/directory identities before committing one durable encrypted record and source event. Exact retries use the retained observation, preserve its original expiry, and cannot revive revocation. Changed inputs under the same identity are rejected. `inspect` reconstructs original source references from authenticated command receipts; reading records never repeats measurement or restores a live owner.

## Readiness and revocation

Readiness names missing gates and records changed account, policy, executable/helper identity, working-directory identity, expiry, revocation and synthetic provenance. File identity checks are cheap local metadata checks; they are not a new byte measurement. Qualification lifetime is bounded to twenty-four hours.

The remaining gates cover actual invocation identity, effective configuration, official account identity, credential precedence, subscription billing path, access before the profile RPC, command and file tools, protected paths/redirects, private caches/temp paths, networking, optional surfaces, descendant lifecycle, native build tools and prior user tool scope. Declaring a surface disabled does not prove it is disabled. This qualification ledger has no accepting producer for the remaining gates. Readiness omits only NativeBuildTools for an authenticated Supervisor binding without workspace write access. Command/file containment and every other execution boundary remain required regardless of declared surfaces. Native-build/Xcode qualification remains required for workers and the complete product. The full gate catalog still validates historical records, including old supervisor build observations; serialization and measurement digests are unchanged.

Native file records can claim only the two measured-file gates. Synthetic fixtures may exercise complete coverage in tests, but synthetic provenance always prevents production eligibility. There is no constructor that accepts arbitrary production pass booleans or evidence UUIDs to create a complete native qualification.

Revocation appends a second authenticated revision under the shared dispatch gate. Original records and source receipts remain available. Reads after restart retain incomplete or revoked status without constructing a registration, workspace, runner or inference permit.

## Enrollment and admission

`enroll_worker` resolves all required native evidence and current bindings before it can enroll an execution profile or construct `QualifiedWorkerRegistration`. With the implemented producers, it returns unavailable because native evidence is incomplete. It does not create missing evidence, authorize tools, expand the project policy or acknowledge charge exposure.

`QualifiedWorkerRegistration` has a mandatory private evidence reference, exact job identity and trusted launch configuration. It has no deserializer or public data constructor. Desktop `WorkerDispatch::register_qualified` accepts only this sealed type. Registry readiness rechecks qualification rather than relying on map membership. Preparation repeats the check before queueing and inside the retained workspace callback.

Profiles carrying a qualification reference reauthenticate it at existing preparation, control-write, admission, claim and subsequent-write checkpoints. Registration/admission transactions guard the exact evidence revision; claim and chunk checks use the existing dispatch gate, so a cooperating revocation cannot interleave with a permitted chunk.

**Explicit compatibility boundary:** the old trusted Rust `NativeProfileObservation::observed`/`observed_launch` constructors and profiles without a qualification reference remain available for existing default component/integration fixtures. Their low-level Rust admission behavior is unchanged; this increment does not claim that every trusted Rust caller is forced through the new ledger. They cannot construct a sealed desktop registration. There is no renderer-configurable or non-fixture desktop route accepting a legacy profile or raw launch configuration. Global removal of those legacy trusted APIs is separate migration work.

## Verification scope

The new tests use synthetic executable files and account/policy fixtures. They cover exact measurement, aliases and replacement, authenticated receipt replay, changed configuration/account/policy/scope, corruption, expiry, revocation, restart, concurrency, and refusal to promote native file measurements, legacy profiles or complete synthetic evidence to a production registration. They do not run providers or establish any native capability gate beyond measuring the fixture files.

Independent actual native gate producers, prior-user scope enrollment, effective launch enforcement, live provider acceptance and all six topology qualifications remain required. The existing passing fixed-command experiments and installation inspection remain separate evidence with their original limitations.

## Read-only desktop qualification history

Each workspace job in Prepare worker input has an explicit **View qualification** action. It reads saved records for that exact worker job and current approved assignment. The read does not measure files, run a provider, enroll a profile, restore a registration or prepare a turn. The panel always reports production execution as unavailable.

The IPC accepts only job identity/revision and bounded history pagination. The core authenticates the workspace job, current project/team/approved assignment and each qualification receipt. It scans at most 64 candidate keys per page and returns at most 16 matching worker records; up to two cursor-bound records are also authenticated. Cursor scope includes job, plan, team, assignment and core generation. All filesystem metadata observations occur outside the dispatch gate. Exact persisted account, policy, workspace, selection and record dependencies are rechecked before returning an as-of result.

The view omits raw paths, launch arguments/environment and account fingerprints. It shows historical gate coverage, required evidence gaps, expiry/revocation, changed bindings and authenticated source event references. Only the current page is retained with its own read time; bounded scalar totals retain the number of scanned and matching records. Refresh rereads current status. An empty partial scan says that more history remains, and an empty later page preserves the fact that earlier matches existed. Only completion of the selected history scan with no matches can report that no matching record was found. Missing records never imply that file measurement gates have been established for that job.

[Role-applicability verification](verification/supervisor-gates-component-20260918.json) covers the supervisor/worker requirement difference, unchanged historical receipts, synthetic refusal, declared surfaces and existing supervisor request/desktop rejection paths. No new native execution evidence is established.
