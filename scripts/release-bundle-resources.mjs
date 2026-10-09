// Tauri's pre-sign bundle hook. Explicit release descriptor is optional only for
// development builds, whose identity remains format0 and cannot enter updater.
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { produceCompatibilityResource } from './release-compatibility.mjs';
import { produceReleaseIdentityResource, readReleaseIdentityDescriptor } from './release-identity.mjs';
try {
  const root = fileURLToPath(new URL('../', import.meta.url));
  const application = process.env.CODESWITCH_RELEASE_APPLICATION_ARTIFACT, helper = process.env.CODESWITCH_RELEASE_HELPER_ARTIFACT;
  if (!application || !helper || process.env.CARGO_BUILD_TARGET !== 'aarch64-apple-darwin') throw Error('native packaging wrapper required');
  const config = JSON.parse(await readFile(join(root, 'apps/desktop/src-tauri/tauri.conf.json'), 'utf8'));
  if (!/^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/.test(config.version)) throw Error('invalid version');
  const [major, minor, patch] = config.version.split('.').map(Number);
  const descriptor = process.env.CODESWITCH_RELEASE_IDENTITY_DESCRIPTOR
    ? await readReleaseIdentityDescriptor(process.env.CODESWITCH_RELEASE_IDENTITY_DESCRIPTOR) : undefined;
  await produceCompatibilityResource({ root, application, helper, version: { major, minor, patch } });
  await produceReleaseIdentityResource({ root, application, helper, descriptor });
  process.stdout.write(descriptor ? 'Passive release identity and compatibility resources prepared before signing.\n' : 'Development bundle resources prepared; installed release identity remains unprovisioned.\n');
} catch {
  process.stderr.write('Bundle resource preparation refused; no bundle should be signed or published.\n');
  process.exitCode = 1;
}
