# Signing setup inspection

Connections offers an explicit **Inspect signing setup** button beside the experiment reservation and workspace history panels. Opening or returning to Connections does not invoke this inspection. It describes this running app's own signed entitlement metadata; it does not inspect provider accounts or credentials.

`CoordinatorApi.inspectExperimentSigning()` calls the no-argument Tauri `inspect_experiment_signing` command. The command runs `codeswitch_storage::experiment_key::experiment_signing_preflight` on a background task. It takes no desktop state, database, project, account, path or configurable access-group input. Database unlock is not required by the endpoint. The UI remains subject to the app's existing navigation availability.

The response contains only `state`, the seven bounded reason enum values, `readOnly: true`, `keychainAcceptanceObserved: false`, and `executionAvailable: false`. No raw entitlements or OS errors are returned. The renderer rejects extra fields, unknown or duplicated reasons, inconsistent booleans, an unavailable state without reasons, and compatible metadata with any failure reason. Known reasons have fixed readable explanations.

**Metadata compatible; Keychain access unverified** is a metadata observation, never readiness, qualification, an enrollment acknowledgment or a permit. The inspection performs no SecItem/LAContext call, reservation, enrollment, provider invocation, model call, configuration change or command execution. The enrollment path still independently validates signing at its own native boundary; cached metadata cannot authorize it.

One last verified result and inspection time are retained per API instance. A failed or malformed read retains that result with a visible fixed error. API changes, browser-mode changes and unmount invalidate pending replies before they can update the display or cache. Returning to the panel may show its prior result without a fresh read; the inspection time remains visible. Browser preview rejects this API and shows no simulated facts.

Tests inject synthetic metadata at the background-read seam, exercise one-call/background behavior and fixed errors, and test the no-argument IPC, explicit UI request, invalid responses, retained results and stale replies. They do not invoke SecTask, Keychain, provider or model APIs. Actual packaged signing metadata and native Keychain acceptance remain separate verification work.
