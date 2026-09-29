import { createHash } from 'node:crypto';
import { readFile, readdir } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

// Inspect the production output, not Vite's development server: development
// serves files even when production would inline them into CSP-blocked data URLs.
const projectRoot = fileURLToPath(new URL('../', import.meta.url));
const desktopRoot = join(projectRoot, 'apps/desktop');
const require = createRequire(join(desktopRoot, 'package.json'));
const packageRoot = dirname(require.resolve('@codingame/monaco-vscode-theme-defaults-default-extension'));
const resources = join(packageRoot, 'resources');
const distRoot = resolve(process.argv[2] ?? join(desktopRoot, 'dist'));
const assetsRoot = join(distRoot, 'assets');
const names = await readdir(assetsRoot);
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const emitted = new Map();
const scripts = [];
for (const name of names) {
  if (name.endsWith('.js')) scripts.push(await readFile(join(assetsRoot, name), 'utf8'));
  if (name.endsWith('.json')) {
    const hash = digest(await readFile(join(assetsRoot, name)));
    emitted.set(hash, [...emitted.get(hash) ?? [], name]);
  }
}
const bundle = scripts.join('\n');
const manifest = JSON.parse(await readFile(join(resources, 'package.json'), 'utf8'));
const themes = new Set(manifest.contributes.themes.map(theme => basename(theme.path)));
const checked = new Set();
const failures = [];
for (const theme of themes) {
  const pending = [theme];
  while (pending.length) {
    const name = pending.pop();
    if (checked.has(name)) continue;
    checked.add(name);
    const bytes = await readFile(join(resources, name));
    const matches = emitted.get(digest(bytes)) ?? [];
    if (!matches.some(file => bundle.includes(`/assets/${file}`))) {
      failures.push(`${name}: missing an unchanged, externally referenced production asset`);
    }
    const include = JSON.parse(bytes.toString('utf8')).include;
    if (include) pending.push(basename(include));
  }
}
if (failures.length) {
  throw new Error(`Packaged editor themes cannot load under the application CSP:\n${failures.join('\n')}\nDo not inline registered editor resources or relax connect-src to data:.`);
}
console.log(`Packaged editor asset check passed: ${checked.size} unchanged theme files and includes are externally referenced.`);
