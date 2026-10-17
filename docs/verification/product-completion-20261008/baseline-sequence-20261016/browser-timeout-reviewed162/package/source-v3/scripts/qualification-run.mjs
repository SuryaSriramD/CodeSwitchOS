import { createHash } from 'node:crypto';
import { spawn } from 'node:child_process';
import { mkdir, open, readFile, realpath, writeFile } from 'node:fs/promises';
import { arch, freemem, loadavg, platform, release, totalmem } from 'node:os';
import { dirname, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { sourceSnapshot, unchanged, validateChecks } from './release-evidence.mjs';

const rootDefault = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const native = (...args) => ['node', 'scripts/native.mjs', 'cargo', ...args];
export const qualificationSuites = Object.freeze({
  packaging: { command: ['pnpm', 'test:packaging'], scope: 'Packaging and release evidence unit tests' },
  typecheck: { command: ['pnpm', 'typecheck'], scope: 'Desktop TypeScript type checking' },
  frontend: { command: ['pnpm', 'test'], scope: 'Desktop frontend tests; installed UI is not exercised' },
  'ide-services': { command: ['pnpm', 'test:ide-services'], scope: 'Packaged language, task and debugger service fixtures' },
  'editor-browser': { command: ['pnpm', 'test:editor-browser'], scope: 'Source browser extension fixtures; installed Tauri assets are separate' },
  build: { command: ['pnpm', 'build'], scope: 'Desktop frontend production build; no signed application is produced' },
  native: { command: native('test', '--workspace', '--no-fail-fast', '--locked', '--', '--test-threads=1'), scope: 'Serial Rust workspace tests, including desktop; ignored live tests remain unqualified' },
  clippy: { command: native('clippy', '--workspace', '--all-targets', '--locked', '--', '-D', 'warnings'), scope: 'Strict Rust workspace lint checks' },
  msrv: { command: native('+1.88.0', 'check', '--workspace', '--all-targets', '--locked'), scope: 'Actual declared minimum Rust 1.88.0 workspace/all-target compilation; no runtime test or installed qualification' },
  format: { command: native('fmt', '--all', '--', '--check'), scope: 'Read-only Rust formatting verification' },
  'baseline-canary': { command: native('test', '-p', 'codeswitch-orchestrator', 'restricted_canary', '--locked', '--', '--test-threads=1'), scope: 'Unchanged restricted-canary regression cohort; synthetic qualification only' },
  'baseline-integration': { command: native('test', '-p', 'codeswitch-orchestrator', 'integration_workspace::checks', '--locked', '--', '--test-threads=1'), scope: 'Unchanged integration check ownership and deadline regressions' },
});
const defaultSuites = ['packaging', 'typecheck', 'frontend', 'ide-services', 'editor-browser', 'build', 'format', 'clippy', 'native'];
const json = value => `${JSON.stringify(value, null, 2)}\n`;
const writeNew = (path, value) => writeFile(path, json(value), { flag: 'wx', mode: 0o600 });
const host = () => ({ platform: platform(), architecture: arch(), osRelease: release(), loadAverage: loadavg(), freeMemoryBytes: freemem(), totalMemoryBytes: totalmem() });
const evidencePath = (root, path) => relative(root, path).split('\\').join('/');

export function selectSuites(names = defaultSuites) {
  if (!Array.isArray(names) || !names.length || new Set(names).size !== names.length || names.some(name => !Object.hasOwn(qualificationSuites, name))) {
    throw new Error('Select distinct known qualification suites.');
  }
  return names.map(name => ({ name, ...qualificationSuites[name], command: [...qualificationSuites[name].command] }));
}

// A successful Cargo exit with an empty filter is not test acceptance. Keep
// ignored counts visible, including for mixed targets containing zero tests.
function nativeTestResults(command, bytes) {
  if (command[0] !== 'node' || command[1] !== 'scripts/native.mjs' || command[2] !== 'cargo' || command[3] !== 'test') return undefined;
  const totals = { summaries: 0, passed: 0, failed: 0, ignored: 0, failedSummaries: 0 };
  const pattern = /^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; \d+ measured; \d+ filtered out; finished in [^\r\n]+$/gm;
  for (const match of bytes.toString('utf8').matchAll(pattern)) {
    totals.summaries++;
    if (match[1] === 'FAILED') totals.failedSummaries++;
    for (const [at, key] of [[2, 'passed'], [3, 'failed'], [4, 'ignored']]) {
      const count = Number(match[at]);
      if (!Number.isSafeInteger(count) || !Number.isSafeInteger(totals[key] + count)) return { ...totals, valid: false };
      totals[key] += count;
    }
  }
  return { ...totals, valid: totals.summaries > 0 && totals.passed > 0 && totals.failed === 0 && totals.failedSummaries === 0 };
}

// No shell, automatic retries, provider login, installation or publication.
export async function runCommand(command, { root, logPath, signal }) {
  const log = await open(logPath, 'wx', 0o600);
  try {
    await log.write(`${json({ command, environment: { CARGO_BUILD_JOBS: '1' } })}\n`);
    if (signal?.aborted) return { exitCode: null, signal: null, interrupted: true };
    return await new Promise(resolveResult => {
      const child = spawn(command[0], command.slice(1), {
        cwd: root, shell: false, stdio: ['ignore', log.fd, log.fd],
        env: { ...process.env, CARGO_BUILD_JOBS: '1' },
      });
      let interrupted = false;
      let spawnError;
      const stop = () => { interrupted = true; child.kill('SIGTERM'); };
      signal?.addEventListener('abort', stop, { once: true });
      if (signal?.aborted) stop();
      child.once('error', error => { spawnError = error.code ?? 'SPAWN_ERROR'; });
      child.once('close', (exitCode, exitSignal) => {
        signal?.removeEventListener('abort', stop);
        resolveResult({ exitCode, signal: exitSignal, interrupted, ...(spawnError ? { spawnError } : {}) });
      });
    });
  } finally {
    await log.sync();
    await log.close();
  }
}

export async function runQualification({ root = rootDefault, output, suites, signal, execute = runCommand, snapshot = sourceSnapshot, report = () => {} }) {
  const selected = selectSuites(suites);
  root = await realpath(root);
  output = resolve(root, output ?? '');
  const relativeOutput = evidencePath(root, output);
  if (!relativeOutput || relativeOutput.startsWith('../') || relativeOutput === '..' || /^(\.[^/]*|apps|crates|packages|scripts|extension-fixtures|node_modules|target)(\/|$)/.test(relativeOutput)) {
    throw new Error('Evidence output must be a fresh directory inside the repository, outside source directories.');
  }
  // The parent must already exist. Resolve it to prevent a symlink escaping the
  // repository or redirecting evidence into a source tree.
  const parent = await realpath(dirname(output));
  if (resolve(parent, output.slice(dirname(output).length + 1)) !== output) throw new Error('Evidence parent must use its canonical path.');
  await mkdir(output, { mode: 0o700 });
  const before = await snapshot(root);
  await writeNew(resolve(output, 'source-before.json'), before);
  await writeNew(resolve(output, 'plan.json'), {
    schema: 1, startedAt: new Date().toISOString(), sourceSha256: before.sha256,
    sourceIdentitySha256: before.identitySha256, host: host(), suites: selected,
    qualification: 'Only completed result files establish an outcome. An interrupted run never implies a pass. Installed, authenticated-provider and public-distribution acceptance are separate.',
  });
  const checks = [];
  let sourceStable = true;
  let sourceError;
  let recoveryRequired = false;
  let interrupted = Boolean(signal?.aborted);
  for (const suite of selected) {
    const logPath = resolve(output, `${suite.name}.log`);
    const startedAt = new Date().toISOString();
    const started = process.hrtime.bigint();
    let check;
    if (signal?.aborted || interrupted || !sourceStable || recoveryRequired) {
      check = { ...suite, status: 'not-run', reason: recoveryRequired ? 'Browser fixture ownership is unresolved; reconcile retained owner evidence before another suite.' : !sourceStable ? 'Source identity changed during this run.' : 'Qualification was interrupted.' };
    } else {
      report(`Running ${suite.name}`);
      const startHost = host();
      await writeNew(resolve(output, `${suite.name}.started.json`), { ...suite, startedAt, host: startHost });
      const outcome = await execute(suite.command, { root, logPath, signal });
      interrupted = outcome.interrupted || Boolean(signal?.aborted);
      const browserOwnershipUnknown = suite.name === 'editor-browser' && (![0, 1].includes(outcome.exitCode) || outcome.signal || outcome.spawnError || outcome.processOutcomeUnknown);
      if (browserOwnershipUnknown) recoveryRequired = true;
      const bytes = await readFile(logPath);
      check = {
        ...suite, status: outcome.exitCode === 0 && !outcome.signal && !outcome.spawnError && !interrupted && !browserOwnershipUnknown ? 'passed' : 'failed',
        startedAt, finishedAt: new Date().toISOString(), recordedAt: new Date().toISOString(), durationMs: Number((process.hrtime.bigint() - started) / 1_000_000n),
        ...outcome, interrupted, hostBefore: startHost, hostAfter: host(),
        evidence: [{ path: evidencePath(root, logPath), sha256: createHash('sha256').update(bytes).digest('hex') }],
      };
      if (check.status === 'failed') check.reason = interrupted ? 'Interrupted; child descendants are not certified settled.' : outcome.spawnError ? `Process startup failed (${outcome.spawnError}).` : 'Command did not exit successfully; inspect the retained log.';
      const nativeResults = nativeTestResults(suite.command, bytes);
      if (nativeResults) {
        check.nativeResults = nativeResults;
        if (check.status === 'passed' && !nativeResults.valid) {
          check.status = 'failed';
          check.reason = 'Native output did not establish a completed nonempty passing test selection; inspect retained summaries and ignored cases.';
        }
      }

      try { unchanged(before, await snapshot(root)); }
      catch (error) { sourceStable = false; sourceError = error.message; }
    }
    await writeNew(resolve(output, `${suite.name}.result.json`), check);
    checks.push(check);
    report(`${suite.name}: ${check.status}`);
  }
  let after;
  try { after = await snapshot(root); unchanged(before, after); }
  catch (error) { sourceStable = false; sourceError = error.message; }
  if (after) await writeNew(resolve(output, 'source-after.json'), after);
  const integrity = {
    name: 'Source identity remained unchanged', scope: 'Source files, Git identity, dependency locks and observed toolchain across this run',
    status: sourceStable ? 'passed' : 'failed', method: 'Compare release-evidence schema-2 snapshots before, after each command and at completion',
    recordedAt: new Date().toISOString(),
    evidence: await Promise.all(['source-before.json', ...(after ? ['source-after.json'] : [])].map(async name => ({ path: evidencePath(root, resolve(output, name)), sha256: createHash('sha256').update(await readFile(resolve(output, name))).digest('hex') }))),
    ...(sourceError ? { reason: sourceError } : {}),
  };
  checks.push(integrity);
  validateChecks(checks);
  await writeNew(resolve(output, 'checks.json'), checks);
  const result = { schema: 1, finishedAt: new Date().toISOString(), status: checks.every(check => check.status === 'passed') ? 'passed' : 'failed', sourceStable, interrupted, ...(recoveryRequired ? { recoveryRequired: true } : {}), checksPath: evidencePath(root, resolve(output, 'checks.json')) };
  await writeNew(resolve(output, 'result.json'), result);
  return result;
}

const invoked = process.argv[1] && await realpath(resolve(process.argv[1])).catch(() => undefined);
if (invoked === await realpath(fileURLToPath(import.meta.url))) {
  const args = process.argv.slice(2), options = {};
  for (let i = 0; i < args.length; i += 2) {
    if (!['--output', '--suites'].includes(args[i]) || !args[i + 1] || options[args[i]]) throw new Error('Use --output fresh-directory [--suites comma-separated-suite-names].');
    options[args[i]] = args[i + 1];
  }
  if (!options['--output']) throw new Error('A fresh --output directory is required; existing evidence is never replaced.');
  const controller = new AbortController();
  const stop = () => controller.abort();
  process.on('SIGINT', stop);
  process.on('SIGTERM', stop);
  try {
    const result = await runQualification({ output: options['--output'], suites: options['--suites']?.split(','), signal: controller.signal, report: message => process.stdout.write(`${message}\n`) });
    process.exitCode = result.status === 'passed' ? 0 : 1;
  } finally {
    process.removeListener('SIGINT', stop);
    process.removeListener('SIGTERM', stop);
  }
}
