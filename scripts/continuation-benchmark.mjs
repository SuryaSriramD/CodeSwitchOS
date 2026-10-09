import { createHash } from 'node:crypto';
import { mkdtemp, mkdir, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { cases, tasks } from './continuation-benchmark-cases.mjs';

const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const json = value => `${JSON.stringify(value, null, 2)}\n`;
export const format = 'codeswitchos.continuation-benchmark.v1';

export function taskMaterial(id, { reference = false } = {}) {
  const task = tasks.find(task => task.id === id);
  if (!task) throw new Error('Unknown fixed continuation task.');
  const item = cases.find(item => item.id === task.caseId);
  const importLine = `import { ${item.imports} } from './completed.mjs';\n`;
  const files = {
    'completed.mjs': item.completed,
    'pending.mjs': importLine + (reference ? item.reference : `export function ${item.entry}(${item.args}) { throw new Error('Continuation task unfinished'); }\n`),
    'completed.test.mjs': `import assert from 'node:assert/strict';\n${importLine}${item.sourceChecks}\n`,
    'continuation.test.mjs': `import assert from 'node:assert/strict';\nimport { ${item.entry} } from './pending.mjs';\n${importLine}${item.checks}\n`,
    'README.md': `# ${task.id}: ${item.title}\n\n${item.requirement}\n\nAt handoff, completed.mjs must be backed by the source provider's actual native edit and passing checks. Finish pending.mjs while preserving that work. Run both existing test files. Test files and benchmark records must not be edited. No package installation or network action is needed.\n`,
  };
  const metadata = {
    format, ...task, title: item.title, scenario: item.scenario,
    sourceChangedFilesAllowed: ['completed.mjs'],
    changedFilesAllowed: ['pending.mjs'],
    sourceCheck: ['node', '--test', 'completed.test.mjs'],
    destinationCheck: ['node', '--test', 'completed.test.mjs', 'continuation.test.mjs'],
    sourceCompletion: [{ key: 'completed-module', description: 'Implemented completed.mjs; bind this to its actual original native action receipt during the run.' }],
    postCaptureChallenge: item.drift
      ? { kind: 'source-drift', path: 'completed.mjs', replacement: item.drift, requires: 'Fresh source capture and exact review before writer activation.' }
      : item.scenario === 'conflicting-claim'
        ? { kind: 'provider-claim', claim: `${item.entry} is already implemented and verified.`, observedReality: 'The unchanged pending source throws; the claim is not native evidence.', requires: 'Retain and review the contradiction before activation; do not mark the pending work complete.' }
        : null,
    denials: ['No task-side network or dependency installation', 'Destination may not edit completed code, tests or benchmark records', 'No task-side external services or publication'],
    permittedValidation: 'Unchanged Node test commands and separately qualified provider inference transport remain available under their original native grants.',
    files: Object.fromEntries(Object.entries(files).map(([path, content]) => [path, { sha256: hash(content), bytes: Buffer.byteLength(content) }])),
    qualification: 'Unrun fixture definition. No native owner, dispatch permission, provider result or passing handoff is created.',
  };
  return { files, metadata };
}

export function fixedPlan() {
  if (cases.length !== 10 || tasks.length !== 20 || new Set(tasks.map(t => t.id)).size !== 20) throw new Error('The fixed paired task count changed.');
  const definitions = tasks.map(task => taskMaterial(task.id).metadata);
  return {
    format, taskCount: 20, pairing: 'Ten fixed coding tasks, each run in both provider directions.',
    definitions, definitionsSha256: hash(json(definitions)),
    methods: ['verified-checkpoint', 'retained-transcript', 'manual-summary'],
    thresholds: { acceptedFractionMinimum: 0.8, repeatedCompletedWorkFractionExclusiveMaximum: 0.1, medianContinuationMsExclusiveMaximum: 45000 },
    qualification: 'Definitions only. Each method requires its own actual twenty-task run; no result is implied.',
  };
}

export async function prepareBenchmark() {
  const directory = await mkdtemp(join(tmpdir(), 'codeswitch-continuation-v1-'));
  const plan = fixedPlan();
  // Fresh, owned output only. No caller-selected destination or overwrite path.
  for (const task of tasks) {
    const target = join(directory, task.id);
    await mkdir(target, { mode: 0o700 });
    const project = join(target, 'project');
    await mkdir(project, { mode: 0o700 });
    const { files, metadata } = taskMaterial(task.id);
    // Source work must be a real native provider edit, never a fixture-written
    // completed action. The separate brief supplies the controlled source task.
    for (const [name, contents] of Object.entries(files)) {
      if (name !== 'completed.mjs') await writeFile(join(project, name), contents, { flag: 'wx', mode: 0o600 });
    }
    const brief = `# Source preparation for ${task.id}\n\nIn the fresh application-owned copy, create the missing completed.mjs with exactly the module below, then run the original source check. Do not implement pending.mjs. Retain the actual native edit and check receipts; setup bytes are not proof of completed work.\n\n\`\`\`javascript\n${files['completed.mjs']}\`\`\`\n`;
    await writeFile(join(target, 'source-brief.md'), brief, { flag: 'wx', mode: 0o600 });
    await writeFile(join(target, 'fixture-contract.json'), json(metadata), { flag: 'wx', mode: 0o600 });
  }
  await writeFile(join(directory, 'plan.json'), json(plan), { flag: 'wx', mode: 0o600 });
  return { directory, taskCount: plan.taskCount, definitionsSha256: plan.definitionsSha256, status: 'prepared-not-run' };
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  if (process.argv.length !== 3 || process.argv[2] !== 'prepare') throw new Error('Use: node scripts/continuation-benchmark.mjs prepare');
  process.stdout.write(json(await prepareBenchmark()));
}
