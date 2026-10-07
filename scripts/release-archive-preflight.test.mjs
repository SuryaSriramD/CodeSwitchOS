import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile, symlink, link, rm, realpath } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { archivePath, preflightArchive } from './release-archive-preflight.mjs';
async function fixture(t) {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'csc-release-preflight-')));
  t.after(() => rm(root, { recursive: true, force: true }));
  const app = join(root, 'CodeSwitchOS.app');
  await mkdir(join(app, 'Contents'), { recursive: true });
  await writeFile(join(app, 'Contents', 'file'), 'fixture');
  return app;
}
test('plain bundle compatibility is read-only and never publication authority', async t => {
  const app = await fixture(t), result = await preflightArchive(app);
  assert.equal(result.entries, 3); assert.equal(result.bytes, 7); assert.equal(result.publicationAvailable, false);
  assert.deepEqual(await preflightArchive(app), result);
});
test('links are rejected rather than silently copied or omitted', async t => {
  for (const hard of [false, true]) {
    const app = await fixture(t), source = join(app, 'Contents', 'file'), destination = join(app, 'Contents', 'link');
    if (hard) await link(source, destination); else await symlink('file', destination);
    await assert.rejects(preflightArchive(app), /link/);
  }
});
test('traversal, alternate roots, Unicode and unrepresentable USTAR names are rejected', () => {
  for (const path of ['/CodeSwitchOS.app/a', 'Other.app/a', 'CodeSwitchOS.app/../a', 'CodeSwitchOS.app/a\\b', 'CodeSwitchOS.app/ä', `CodeSwitchOS.app/${'a'.repeat(101)}`]) assert.throws(() => archivePath(path));
  archivePath(`CodeSwitchOS.app/${'a'.repeat(80)}/${'b'.repeat(60)}`);
});
