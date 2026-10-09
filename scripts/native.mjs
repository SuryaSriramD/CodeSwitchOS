import { spawn } from 'node:child_process';
import { homedir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { needsRunner, prepareRunner } from './runner-packaging.mjs';
import { nativeEnvironment } from './native-environment.mjs';
import { initializeCompatibilityResource } from './release-compatibility.mjs';
import { initializeReleaseIdentityResource } from './release-identity.mjs';

const [command, ...args] = process.argv.slice(2);
if (!['cargo', 'tauri'].includes(command)) {
  throw new Error('Usage: native.mjs cargo|tauri [arguments]');
}

// Native dependency builds require Unix filesystem behavior. The source project
// can live on an external volume; keep macOS build artifacts on the internal disk.
const root = fileURLToPath(new URL('../', import.meta.url));
const environment = await nativeEnvironment({ root, cwd: process.cwd(), home: homedir(), platform: process.platform, environment: process.env });
try {
  if (command === 'tauri' && ['dev', 'build'].some(action => args.includes(action))) {
    await import('./prepare-ide-services.mjs');
  }
  const plan = await prepareRunner({ command, args, root, cwd: process.cwd(), environment });
  if (plan && needsRunner(command, args)) {
    const bundle = command === 'tauri' && args.includes('build');
    await initializeCompatibilityResource(root, bundle);
    await initializeReleaseIdentityResource(root, bundle);
    if (bundle) {
      // Match the actual app/helper output directories, even with implicit Cargo
      // configuration. The bundling hook never searches alternate/stale paths.
      environment.CARGO_BUILD_TARGET = plan.target;
      environment.CODESWITCH_RELEASE_APPLICATION_ARTIFACT = plan.applicationArtifact;
      environment.CODESWITCH_RELEASE_HELPER_ARTIFACT = plan.staging;
    }
  }
} catch (error) {
  process.stderr.write(`Private runner preparation failed: ${error.message}\n`);
  process.exit(1);
}

const child = spawn(command, args, { env: environment, stdio: 'inherit', shell: false });
child.on('error', (error) => {
  process.stderr.write(`Could not start ${command}: ${error.message}\n`);
  process.exitCode = 1;
});
for (const signal of ['SIGINT', 'SIGTERM']) {
  process.on(signal, () => child.kill(signal));
}
child.on('exit', (code, signal) => {
  process.exitCode = code ?? (signal === 'SIGINT' ? 130 : 1);
});
