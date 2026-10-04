import { spawn } from 'node:child_process';
import { homedir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { prepareRunner } from './runner-packaging.mjs';
import { nativeEnvironment } from './native-environment.mjs';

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
  await prepareRunner({ command, args, root, cwd: process.cwd(), environment });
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
