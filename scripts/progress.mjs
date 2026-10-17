import { readFileSync } from 'node:fs';

const lines = readFileSync(new URL('../Progress.md', import.meta.url), 'utf8').split(/\r?\n/);

function section(title) {
  const start = lines.indexOf(`## ${title}`);
  if (start === -1) throw new Error(`Progress.md is missing the ${title} section.`);
  const following = lines.slice(start + 1);
  const end = following.findIndex(line => /^#{1,2} /.test(line));
  return end === -1 ? following : following.slice(0, end);
}

function cells(line) {
  return line.split(/(?<!\\)\|/).slice(1, -1).map(cell => cell.trim().replaceAll('\\|', '|'));
}

const phaseStates = new Map();
for (const line of section('Delivery phases')) {
  if (!/^\| \d+ \|/.test(line)) continue;
  const [phase, , , state] = cells(line);
  if (phaseStates.has(Number(phase))) throw new Error(`Duplicate delivery phase: ${phase}`);
  phaseStates.set(Number(phase), state);
}

const phases = new Map();
const items = new Map();
let phase;
for (const line of section('Detailed completion register')) {
  const heading = /^### Phase (\d+) (.+)$/.exec(line);
  if (heading) {
    phase = Number(heading[1]);
    if (phases.has(phase)) throw new Error(`Duplicate register phase: ${phase}`);
    if (!phaseStates.has(phase)) throw new Error(`Missing delivery state for phase ${phase}`);
    phases.set(phase, { title: heading[2], count: 0 });
  }
  if (!/^\| [A-Z]+-\d+ \|/.test(line)) continue;
  const [id, existing, remaining] = cells(line);
  if (phase === undefined) throw new Error('Work item has no phase.');
  if (items.has(id)) throw new Error(`Duplicate work ID: ${id}`);
  items.set(id, { phase, existing, remaining });
  phases.get(phase).count += 1;
}
if (!items.size) throw new Error('The detailed completion register has no work items.');

const historicalItems = new Map();
for (const line of section('Original delivery board reference')) {
  if (!/^\| [A-Z]+-\d+ \|/.test(line)) continue;
  const [id, work, status, evidence] = cells(line);
  if (items.has(id) || historicalItems.has(id)) throw new Error(`Duplicate work ID: ${id}`);
  historicalItems.set(id, { work, status, evidence });
}

const selected = process.argv[2];
if (selected) {
  const item = items.get(selected);
  const historical = historicalItems.get(selected);
  if (item) {
    console.log(`${selected} — ${item.phase < 8 ? 'current' : 'deferred'} scope, phase ${item.phase}`);
    console.log(`Existing state: ${item.existing}`);
    console.log(`Remaining deliverable and acceptance: ${item.remaining}`);
  } else if (historical) {
    console.log(`${selected} — historical umbrella item; the detailed completion register governs current progress.`);
    console.log(`Work: ${historical.work}`);
    console.log(`Historical status: ${historical.status}`);
    console.log(`Evidence and current references: ${historical.evidence}`);
  } else {
    throw new Error(`Unknown work ID: ${selected}`);
  }
} else {
  console.log('CodeSwitchOS — Progress.md');
  const current = [...phases].filter(([number]) => number < 8);
  const deferred = [...phases].filter(([number]) => number >= 8);
  console.log(`\nCurrent delivery scope (phases 0–7): ${current.reduce((total, [, entry]) => total + entry.count, 0)} work items`);
  for (const [number, entry] of current) {
    console.log(`Phase ${number}: ${entry.count} items — ${entry.title}`);
    console.log(`  ${phaseStates.get(number)}`);
  }
  console.log(`\nDeferred scope: ${deferred.reduce((total, [, entry]) => total + entry.count, 0)} work items`);
  for (const [number, entry] of deferred) {
    console.log(`Phase ${number}: ${entry.count} items — ${entry.title}`);
    console.log(`  ${phaseStates.get(number)}`);
  }
  console.log('\nCounts describe scope, not percentage completion. The register does not assign completion scores or effort weights.');
  console.log('The original delivery board is historical and is excluded from these totals.');
  console.log('Inspect a current or historical work item with: pnpm progress <ID>');
}
