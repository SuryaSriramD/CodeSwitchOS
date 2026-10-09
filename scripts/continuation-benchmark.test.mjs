import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, lstat } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import test from 'node:test';
import { cases, tasks } from './continuation-benchmark-cases.mjs';
import { fixedPlan, prepareBenchmark, taskMaterial } from './continuation-benchmark.mjs';

test('fixed suite is counterbalanced with explicit partial work and four conflict runs', () => {
  const plan = fixedPlan();
  assert.equal(plan.taskCount, 20);
  for (const source of ['claude', 'codex']) assert.equal(tasks.filter(t => t.source === source && t.destination !== source).length, 10);
  assert.equal(plan.definitions.filter(t => t.postCaptureChallenge).length, 4);
  assert.equal(plan.definitionsSha256, fixedPlan().definitionsSha256);
  assert.throws(() => taskMaterial('C21'), /Unknown/);
});

test('every trusted fixture starts with passing completed work and failing unfinished work; its reference satisfies unchanged checks', async () => {
  for (const item of cases) {
    const task = tasks.find(task => task.caseId === item.id);
    const directory = await mkdtemp(join(tmpdir(), 'codeswitch-benchmark-definition-test-'));
    const material = taskMaterial(task.id);
    for (const [name, content] of Object.entries(material.files)) await writeFile(join(directory, name), content, {flag:'wx'});
    // A fresh test runner must not inherit the parent node:test child marker.
    const childEnvironment = { ...process.env };
    delete childEnvironment.NODE_TEST_CONTEXT;
    const run = (...names) => spawnSync(process.execPath, ['--test', ...names], { cwd: directory, env: childEnvironment, encoding: 'utf8', timeout: 10000, maxBuffer: 128 * 1024 });
    let result = run('completed.test.mjs');
    assert.equal(result.status, 0, `${task.id} completed: ${result.stdout}\n${result.stderr}`);
    result = run('continuation.test.mjs');
    assert.equal(result.status, 1, `${task.id} unfinished must fail`);
    assert.match(result.stdout + result.stderr, /Continuation task unfinished/);
    const reference = taskMaterial(task.id, {reference:true});
    await writeFile(join(directory,'pending.mjs'), reference.files['pending.mjs']);
    if (item.drift) await writeFile(join(directory,'completed.mjs'), item.drift);
    result = run('completed.test.mjs','continuation.test.mjs');
    assert.equal(result.status,0,`${task.id} reference: ${result.stdout}\n${result.stderr}`);
    for (const name of ['completed.test.mjs','continuation.test.mjs']) assert.equal(await readFile(join(directory,name),'utf8'),material.files[name]);
  }
});

test('prepared outputs are distinct, private, unfinished and contain no reference implementation', async () => {
  const first = await prepareBenchmark();
  const second = await prepareBenchmark();
  assert.notEqual(first.directory,second.directory);
  assert.equal(first.definitionsSha256,second.definitionsSha256);
  assert.equal(first.status,'prepared-not-run');
  for (const task of tasks) {
    const path=join(first.directory,task.id,'project','pending.mjs');
    assert.match(await readFile(path,'utf8'), /Continuation task unfinished/);
    assert.equal((await lstat(path)).mode & 0o777,0o600);
    await assert.rejects(lstat(join(first.directory,task.id,'project','completed.mjs')),{code:'ENOENT'});
    assert.match(await readFile(join(first.directory,task.id,'source-brief.md'),'utf8'), /Retain the actual native edit and check receipts/);
    const contract=JSON.parse(await readFile(join(first.directory,task.id,'fixture-contract.json'),'utf8'));
    assert.deepEqual(contract.changedFilesAllowed,['pending.mjs']);
    assert.equal(contract.source,task.source);
  }
});
