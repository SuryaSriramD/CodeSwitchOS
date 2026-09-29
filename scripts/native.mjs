import { spawn } from 'node:child_process';
import { homedir } from 'node:os';
import { delimiter, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { prepareRunner } from './runner-packaging.mjs';

const [command, ...args] = process.argv.slice(2);
if (!['cargo', 'tauri'].includes(command)) {
  throw new Error('Usage: native.mjs cargo|tauri [arguments]');
}

// Native dependency builds require Unix filesystem behavior. The source project
// can live on an external volume; keep macOS build artifacts on the internal disk.
const environment = {
  ...process.env,
  PATH: [join(homedir(), '.cargo', 'bin'), process.env.PATH ?? ''].join(delimiter),
};
if (process.platform === 'darwin' && !environment.CARGO_TARGET_DIR) {
  environment.CARGO_TARGET_DIR = join(homedir(), 'Library', 'Caches', 'CodeSwitchOS', 'cargo-target');
}
if (process.platform === 'darwin' && !environment.MACOSX_DEPLOYMENT_TARGET) {
  environment.MACOSX_DEPLOYMENT_TARGET = '14.0';
}

// Resolve once so staging and Tauri's nested Cargo invocation share one target directory.
if (environment.CARGO_TARGET_DIR) environment.CARGO_TARGET_DIR = resolve(environment.CARGO_TARGET_DIR);
try {
  if (command === 'tauri' && ['dev', 'build'].some(action => args.includes(action))) {
    await import('./prepare-ide-services.mjs');
  }
  await prepareRunner({ command, args, root: fileURLToPath(new URL('../', import.meta.url)), cwd: process.cwd(), environment });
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
