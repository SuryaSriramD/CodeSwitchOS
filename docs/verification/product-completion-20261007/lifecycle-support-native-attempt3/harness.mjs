import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { sourceSnapshot, unchanged } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/release-evidence.mjs';
import { runCommand } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/qualification-run.mjs';
const root = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const output = process.argv[2];
if (!output) throw new Error('Fresh output directory required');
await mkdir(output, { mode: 0o700 });
const save = (name, value) => writeFile(join(output, name), JSON.stringify(value, null, 2) + '\n', { flag: 'wx', mode: 0o600 });
const before = await sourceSnapshot(root);
await save('source-before.json', before);
await writeFile(join(output, 'harness.mjs'), await readFile(process.argv[1]), { flag: 'wx', mode: 0o600 });
const checks = [
  ['latest-primary', 'codeswitch-storage', 'inventory::latest_tests'],
  ['lifecycle', 'codeswitch-orchestrator', 'project_lifecycle::tests'],
  ['chat-evidence', 'codeswitch-orchestrator', 'chat_evidence'],
  ['process-evidence', 'codeswitch-orchestrator', 'native_process_evidence'],
  ['conversation-admission', 'codeswitch-orchestrator', 'admission::conversation::tests'],
  ['learning-publication', 'codeswitch-orchestrator', 'learning_evaluation::tests::output_publication'],
  ['chat-export', 'codeswitch-orchestrator', 'chat_export::tests'],
  ['historical-questions', 'codeswitch-desktop', 'async_questions'],
  ['file-recovery', 'codeswitch-orchestrator', 'file_operations::tests'],
];
const outcomes = [];
await save('plan.json', { startedAt: new Date().toISOString(), checks, note: 'Focused source verification only. No installed, authenticated provider or production qualification. First failure stops this attempt; no automatic retry.' });
for (const [name, crate, filter] of checks) {
  const command = ['node', 'scripts/native.mjs', 'cargo', 'test', '-p', crate, '--lib', filter, '--', '--test-threads=1'];
  const startedAt = new Date().toISOString();
  await save(name + '.started.json', { command, startedAt });
  process.stdout.write(`Running ${name}\n`);
  const started = process.hrtime.bigint();
  const logPath = join(output, name + '.log');
  const result = await runCommand(command, { root, logPath });
  let sourceStable = true;
  try { unchanged(before, await sourceSnapshot(root)); } catch { sourceStable = false; }
  const logText = await readFile(logPath, 'utf8');
  const passedTests = [...logText.matchAll(/^test result: ok\. (\d+) passed;/gm)].reduce((total, match) => total + Number(match[1]), 0);
  const outcome = { name, passedTests, command, startedAt, finishedAt: new Date().toISOString(), durationMs: Number((process.hrtime.bigint() - started) / 1000000n), ...result, sourceStable, status: result.exitCode === 0 && !result.signal && !result.interrupted && sourceStable && passedTests > 0 ? 'passed' : 'failed', logSha256: createHash('sha256').update(await readFile(logPath)).digest('hex') };
  await save(name + '.result.json', outcome);
  outcomes.push(outcome);
  process.stdout.write(`${name}: ${outcome.status}\n`);
  if (outcome.status !== 'passed') break;
}
await save('source-after.json', await sourceSnapshot(root));
const passed = outcomes.length === checks.length && outcomes.every(result => result.status === 'passed');
await save('result.json', { status: passed ? 'passed' : 'failed', outcomes, notRun: checks.slice(outcomes.length).map(([name]) => name) });
process.exitCode = passed ? 0 : 1;
