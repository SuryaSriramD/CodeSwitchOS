import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtemp, mkdir, writeFile, rm, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { sourceSnapshot, unchanged } from './release-evidence.mjs';

test('evidence detects modified, deleted and untracked source while excluding generated and documentation changes', async t => {
  const root = await mkdtemp(join(tmpdir(), 'codeswitch-evidence-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  execFileSync('git', ['init', '-q'], { cwd: root });
  await mkdir(join(root, 'apps'));
  await writeFile(join(root, '.gitignore'), 'apps/generated/\n');
  await writeFile(join(root, 'apps/main.ts'), 'original');
  execFileSync('git', ['add', '.'], { cwd: root });
  const original = await sourceSnapshot(root);
  await mkdir(join(root, 'apps/generated'));
  await writeFile(join(root, 'apps/generated/output.js'), 'generated');
  await writeFile(join(root, 'PRODUCT_TRACKER.md'), 'new evidence');
  unchanged(original, await sourceSnapshot(root));
  await writeFile(join(root, 'apps/main.ts'), 'changed');
  const modified = await sourceSnapshot(root);
  assert.throws(() => unchanged(original, modified), /Source changed.*apps\/main.ts/);
  await writeFile(join(root, 'apps/main.ts'), 'original');
  await writeFile(join(root, 'apps/new.ts'), 'untracked');
  const added = await sourceSnapshot(root);
  assert.throws(() => unchanged(original, added), /Source changed.*apps\/new.ts/);
  await rm(join(root, 'apps/new.ts'));
  await rm(join(root, 'apps/main.ts'));
  const deleted = await sourceSnapshot(root);
  assert.throws(() => unchanged(original, deleted), /Source changed.*apps\/main.ts/);
  assert.throws(() => unchanged({ ...original, inputs: [] }, original), /Invalid source snapshot/);
});

test('evidence records symbolic link identity without reading its target', async t => {
  const root = await mkdtemp(join(tmpdir(), 'codeswitch-evidence-link-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  execFileSync('git', ['init', '-q'], { cwd: root });
  await mkdir(join(root, 'crates'));
  await symlink('../not-present', join(root, 'crates/link'));
  const snapshot = await sourceSnapshot(root);
  assert.equal(snapshot.inputs[0].kind, 'symlink');
  await rm(join(root, 'crates/link'));
  await symlink('../different-target', join(root, 'crates/link'));
  const replaced = await sourceSnapshot(root);
  assert.throws(() => unchanged(snapshot, replaced), /Source changed/);
});
