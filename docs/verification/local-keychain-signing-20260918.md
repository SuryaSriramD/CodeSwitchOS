# Local Keychain prompt investigation — 18 September 2026

## Observations

The user reported repeated Keychain prompts despite selecting Always Allow. One CodeSwitchOS process was running from the debug bundle in `/private/tmp/codeswitchos-target/`. Its signature was valid and unchanged from the conversation UI build, but used an ad-hoc, code-hash-based identity.

An exact metadata-only query inspected the application's `dev.codeswitchos.desktop` / `database-v1` item in the login Keychain. Its access rule retained several historical application approvals and build hashes, including the current build hash. The user's approvals therefore were being stored. This does not establish why the unchanged current build would ask again; no repeated-launch reproduction was performed by the agent.

The diagnostic requested only an item reference and its access metadata, with interaction disabled within that diagnostic process. It never requested secret data or changed an access rule. Source inspection confirms that normal startup reads the application key once per initialization attempt and does not impose an explicit authenticate-every-launch policy.

## Change

The Mac already had one valid Apple Development signing identity. An ignored `apps/desktop/src-tauri/tauri.macos.conf.json` now selects that exact certificate fingerprint for subsequent local builds. The tracked base configuration retains its portable default. [Packaging guidance](../runner-packaging.md#stable-signing-for-local-keychain-access) explains the override.

The existing built app was copied to `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app`. Its runner and app were signed with the existing development identity, preserving identifiers, flags and entitlements. The running debug copy was not replaced. This was signing of the current app, not a source rebuild.

## Verification and limits

- Strict deep signature verification passed, including an exact certificate and application-identifier requirement.
- The installed app now has a certificate-backed designated requirement instead of a requirement tied to one code hash.
- No app entitlements were introduced. No experiment was launched, no Keychain authorization rule was edited, and no stored key or encrypted data was changed.
- The local configuration is valid JSON and is ignored by Git. Tauri's documented macOS configuration merge supplies it to future builds; a complete rebuild was not needed or performed in this investigation.
- The user reported that the second launch opened without the prompt. A process-path observation immediately afterward still showed the original `/private/tmp/codeswitchos-target/` executable, so the successful relaunch cannot be attributed to the certificate-signed copy. The user was directed to the installed signed copy for future launches. Signature verification passes; the repeat prompt stopped in the user's test, while confirmation of the new copy's two-launch behavior remains open.

This is a locally development-signed app, not a notarized distribution or a native-execution qualification result.
