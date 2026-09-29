import { readFileSync } from 'node:fs';
const tracker = readFileSync(new URL('../PRODUCT_TRACKER.md', import.meta.url), 'utf8');
const rows = tracker.split('\n').filter(line => /^\| (IDE|CHAT|GIT|EXT|ORCH|DATA|REL)-\d+ \|/.test(line));
const items = rows.map(line => line.split('|').slice(1, -1).map(cell => cell.trim()));
const ids = new Set();
const counts = {};
for (const [id, , status] of items) {
  if (ids.has(id)) throw new Error(`Duplicate work ID: ${id}`);
  ids.add(id);
  counts[status] = (counts[status] || 0) + 1;
}
if (!items.length) throw new Error('The central tracker has no work items.');
const selected = process.argv[2];
if (selected) {
  const row = items.find(([id]) => id === selected);
  if (!row) throw new Error(`Unknown work ID: ${selected}`);
  console.log(row.join('\n'));
} else {
  console.log('CodeSwitchOS — PRODUCT_TRACKER.md');
  for (const [status, count] of Object.entries(counts)) console.log(`${status}: ${count}`);
  console.log('\nIn progress:');
  for (const [id, work, status] of items) if (status === 'In progress') console.log(`${id}: ${work}`);
  console.log('\nCounts describe work items, not percentage completion.');
}
