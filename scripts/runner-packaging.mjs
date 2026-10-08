import { spawn } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { chmod, lstat, mkdir, readFile, rename, rm, writeFile } from 'node:fs/promises';
import { dirname, isAbsolute, join, resolve } from 'node:path';

const supportedTarget = 'aarch64-apple-darwin';
const alias = 'codeswitch-runner-sidecar';
const compiling = new Set(['build', 'b', 'check', 'c', 'clippy', 'test', 't', 'run', 'r', 'doc', 'd', 'bench', 'rustc']);
function options(args) { const stop = args.indexOf('--'); return stop < 0 ? args : args.slice(0, stop); }
function tauriCommand(args) { return args.find(arg => arg !== '--verbose' && !/^-v+$/.test(arg)); }
function values(args, long, short) {
  const found = [];
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (arg === long || short && arg === short) {
      if (!args[i + 1] || args[i + 1].startsWith('-')) throw new Error(`${arg} requires a value.`);
      found.push(args[++i]);
    } else if (arg.startsWith(`${long}=`)) found.push(arg.slice(long.length + 1));
    else if (short && arg.startsWith(short) && arg.length > short.length) found.push(arg.slice(short.length).replace(/^=/, ''));
  }
  return found;
}
function single(args, long, short) {
  const found = values(args, long, short);
  if (found.length > 1 || found.some(value => !value)) throw new Error(`Specify ${long} at most once with a value.`);
  return found[0];
}
export function needsRunner(command, rawArgs) {
  const args = options(rawArgs);
  if (args.some(arg => ['--help', '-h', '--version', '-V'].includes(arg))) return false;
  if (command === 'tauri') return ['build', 'dev'].includes(tauriCommand(args));
  if (command !== 'cargo' || !args.some(arg => compiling.has(arg))) return false;
  if (values(args, '--exclude').includes('codeswitch-desktop')) return false;
  const packages = values(args, '--package', '-p');
  // Cargo combines --workspace with package selectors. Globs may include desktop.
  if (packages.length && !args.includes('--workspace') && !args.includes('--all')) return packages.some(name => name.split('@')[0] === 'codeswitch-desktop' || /[*?\[]/.test(name));
  const manifest = single(args, '--manifest-path');
  if (manifest && /(?:^|[\\/])crates[\\/]/.test(manifest) && !args.includes('--workspace') && !args.includes('--all')) return false;
  return true;
}
// Scoped orchestrator tests spawn the watchdog even when desktop packaging is
// excluded. Pin their helper explicitly instead of relying on a previous build
// having left a binary beside the test executable.
export function needsTestRunner(command, rawArgs) {
  const args = options(rawArgs);
  if (command !== 'cargo' || !args.some(arg => ['test', 't'].includes(arg)) || args.some(arg => ['--help', '-h', '--version', '-V'].includes(arg))) return false;
  const packages = values(args, '--package', '-p');
  const consumers = name => ['codeswitch-orchestrator', 'codeswitch-desktop'].includes(name.split('@')[0]) || /[*?\[]/.test(name);
  if (packages.length && !args.includes('--workspace') && !args.includes('--all')) return packages.some(consumers);
  if (args.includes('--workspace') || args.includes('--all')) {
    const excluded = values(args, '--exclude');
    return !['codeswitch-orchestrator', 'codeswitch-desktop'].every(name => excluded.includes(name));
  }
  const manifest = single(args, '--manifest-path');
  if (manifest && /(?:^|[\\/])crates[\\/]/.test(manifest)) return /(?:^|[\\/])crates[\\/]orchestrator[\\/]Cargo\.toml$/.test(manifest);
  return true;
}
export function runnerBuildPlan({ command, args: rawArgs, host, root, cwd, environment }) {
  const args = options(rawArgs);
  if (command === 'tauri' && rawArgs.includes('--')) throw new Error('Runner packaging does not support Tauri pass-through arguments; use top-level target/profile options.');
  if (command === 'tauri' && values(args, '--runner', '-r').length) throw new Error('Runner packaging supports Tauri\'s default Cargo runner only.');
  const explicitTarget = single(args, '--target', command === 'tauri' ? '-t' : undefined) ?? environment.CARGO_BUILD_TARGET;
  const target = explicitTarget || host;
  if (target !== supportedTarget) throw new Error(`Native desktop packaging supports ${supportedTarget}; received ${target}. Universal/custom targets need a separately built helper.`);
  const customProfile = single(args, '--profile');
  if (customProfile && !['dev', 'release'].includes(customProfile)) throw new Error('Runner packaging supports the dev and release Cargo profiles only.');
  const debug = args.includes('--debug') || command === 'tauri' && args.includes('-d');
  const releaseFlag = args.includes('--release') || command === 'cargo' && args.includes('-r');
  const release = customProfile ? customProfile === 'release' : command === 'tauri' && tauriCommand(args) === 'build' ? !debug : releaseFlag || command === 'cargo' && args.includes('bench');
  if (customProfile && (releaseFlag || debug)) throw new Error('Use either --profile or the debug/release flag.');
  const requestedDirectory = command === 'cargo' ? single(args, '--target-dir') : undefined;
  const targetDirectory = resolve(cwd, requestedDirectory ?? environment.CARGO_TARGET_DIR ?? join(root, 'target'));
  const toolchain = command === 'cargo' && args[0]?.startsWith('+') ? args[0] : undefined;
  const cargoArgs = [...(toolchain ? [toolchain] : []), 'build', '--manifest-path', join(root, 'Cargo.toml'), '-p', 'codeswitch-runner', '--bin', 'codeswitch-runner', '--target-dir', targetDirectory];
  if (release) cargoArgs.push('--release');
  // Explicit target prevents an implicit Cargo build.target from selecting a stale
  // host-path artifact. Unsupported outer targets fail because no sidecar exists.
  cargoArgs.push('--target', target);
  for (const flag of ['--locked', '--offline', '--frozen']) if (args.includes(flag)) cargoArgs.push(flag);
  const profile = release ? 'release' : 'debug';
  const output = join(targetDirectory, target, profile);
  return { target, profile, cargoArgs, artifact: join(output, 'codeswitch-runner'), applicationArtifact: join(output, 'codeswitch-desktop'), staging: join(root, 'apps/desktop/src-tauri/binaries', `${alias}-${target}`) };
}
async function run(program, args, environment, cwd, capture = false) {
  return new Promise((accept, reject) => {
    const child = spawn(program, args, { cwd, env: environment, stdio: capture ? ['ignore', 'pipe', 'inherit'] : 'inherit', shell: false });
    let output = ''; let oversized = false; let interrupted = false;
    if (capture) child.stdout.on('data', chunk => { output += chunk.toString(); if (output.length > 65536) { oversized = true; child.kill(); } });
    const forward = signal => { interrupted = true; child.kill(signal); };
    const interrupt = () => forward('SIGINT'); const terminate = () => forward('SIGTERM');
    process.on('SIGINT', interrupt); process.on('SIGTERM', terminate);
    const cleanup = () => { process.off('SIGINT', interrupt); process.off('SIGTERM', terminate); };
    child.once('error', error => { cleanup(); reject(error); });
    child.once('close', (code, signal) => { cleanup(); if (code === 0 && !oversized && !interrupted) accept(output); else reject(new Error(`${program} did not finish successfully (${interrupted ? 'interrupted' : signal ?? code}).`)); });
  });
}
/** Atomic replacement preserves a previous staged binary if the new copy fails. */
export async function stageExecutable(artifact, destination) {
  if (!isAbsolute(artifact) || !isAbsolute(destination)) throw new Error('Runner staging paths must be absolute.');
  const source = await lstat(artifact);
  if (!source.isFile() || source.isSymbolicLink() || !(source.mode & 0o111)) throw new Error('The compiled runner must be a regular executable.');
  const directory = dirname(destination); await mkdir(directory, { recursive: true });
  const container = await lstat(directory);
  if (!container.isDirectory() || container.isSymbolicLink()) throw new Error('The runner staging directory must be a real directory.');
  const bytes = await readFile(artifact);
  try {
    const existing = await lstat(destination);
    if (existing.isFile() && !existing.isSymbolicLink() && (existing.mode & 0o111) && bytes.equals(await readFile(destination))) return { changed: false, sha256: createHash('sha256').update(bytes).digest('hex') };
  } catch (error) { if (error.code !== 'ENOENT') throw error; }
  const temporary = join(directory, `.runner-stage-${randomUUID()}`);
  try { await writeFile(temporary, bytes, { flag: 'wx', mode: 0o755 }); await chmod(temporary, 0o755); await rename(temporary, destination); }
  finally { await rm(temporary, { force: true }); }
  return { changed: true, sha256: createHash('sha256').update(bytes).digest('hex') };
}
export async function prepareRunner({ command, args, root, cwd, environment }) {
  const stageDesktop = needsRunner(command, args);
  const prepareTest = needsTestRunner(command, args) && !environment.CODESWITCH_RUNNER_TEST_HELPER;
  if (!stageDesktop && !prepareTest) return;
  if (process.platform !== 'darwin') throw new Error('Native desktop packaging currently requires macOS on Apple Silicon.');
  const toolchain = command === 'cargo' && args[0]?.startsWith('+') ? [args[0]] : [];
  const version = await run('rustc', [...toolchain, '-vV'], environment, root, true);
  const host = /^host:\s*(\S+)$/m.exec(version)?.[1];
  if (!host) throw new Error('The Rust target could not be identified.');
  const plan = runnerBuildPlan({ command, args, host, root, cwd, environment });
  process.stdout.write(`Preparing private runner (${plan.target}, ${plan.profile})…\n`);
  await run('cargo', plan.cargoArgs, environment, root);
  const architecture = (await run('/usr/bin/lipo', ['-archs', plan.artifact], environment, root, true)).trim();
  if (architecture !== 'arm64') throw new Error('The private runner must contain exactly the arm64 architecture.');
  if (prepareTest) environment.CODESWITCH_RUNNER_TEST_HELPER = plan.artifact;
  if (stageDesktop) {
    const staged = await stageExecutable(plan.artifact, plan.staging);
    process.stdout.write(`Private runner staged: ${staged.sha256}\n`);
  }
  return plan;
}
