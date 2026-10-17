#!/usr/bin/env python3
"""Offline, bounded, deterministic analysis of the retained sample call tree.

No processes are launched. Call-tree inclusive counts are never summed with
nested counts. Each frontier stops descent, and any uncovered exclusive residual
is assigned once. A function is matched by its exact observed symbol, not a
substring that can occur inside a Rust generic's closure argument.
"""
from pathlib import Path
import collections
import hashlib
import json
import re

ROOT = Path(__file__).resolve().parents[3]
SOURCE = ROOT / 'docs/verification/product-completion-20261008/navigation-profile153'
DEST = Path(__file__).resolve().parent
MAX_BYTES = 32 * 1024 * 1024
MAX_LINES = 100_000

def sha(data):
    return hashlib.sha256(data).hexdigest()

def read(name):
    path = SOURCE / name
    size = path.stat().st_size
    assert size <= MAX_BYTES, (name, size)
    return path.read_bytes()

raw = read('sample.txt')
lines = raw.decode().splitlines()
assert len(lines) <= MAX_LINES
start = lines.index('Call graph:') + 1
end = next(i for i in range(start, len(lines)) if lines[i].startswith('Total number in stack'))
nodes = []
stack = []
for index in range(start, end):
    text = lines[index]
    if not text.strip():
        continue
    match = re.fullmatch(r'([ !:+|]*)([0-9]+) (.+)', text)
    assert match, (index + 1, text)
    depth = len(match[1])
    while stack and nodes[stack[-1]]['depth'] >= depth:
        stack.pop()
    node = {
        'line': index + 1, 'depth': depth, 'count': int(match[2]),
        'symbol': match[3].split('  (in ')[0], 'frame': match[3],
        'parent': stack[-1] if stack else None, 'children': [],
    }
    if stack:
        assert depth == nodes[stack[-1]]['depth'] + 2, (index + 1, depth)
        nodes[stack[-1]]['children'].append(len(nodes))
    nodes.append(node)
    stack.append(len(nodes) - 1)

by_line = {n['line']: i for i, n in enumerate(nodes)}
for node in nodes:
    child_total = sum(nodes[i]['count'] for i in node['children'])
    assert child_total <= node['count'], node['line']
    node['exclusive'] = node['count'] - child_total
roots = [i for i, n in enumerate(nodes) if n['parent'] is None]
assert len(roots) == 2
assert all(nodes[i]['symbol'].startswith('Thread_') for i in roots)
worker = next(i for i in roots if 'tool_approvals::desktop_navigation' in nodes[i]['symbol'])

# Exact seed symbols from independently inspected frames. PC offsets are kept
# separate in the tree but matching observed symbols aggregates disjoint calls.
seed_lines = {
    'project_open': 48,
    'selection_advance': 49,
    'selection_commit': 25208,
    'selection_prepare': 25280,
    'desktop_lower_advance': 50,
    'lifecycle_upper_advance': 12941,
    'lifecycle_lower_advance': 12942,
    'selection_current_core': 22528,
    'lifecycle_check_core': 21056,
    'core_snapshot': 21059,
    'dispatch_guard': 25062,
    'validate_dispatch_guard': 22492,
    'preapproval_qualification': 25307,
    'postwrite_refresh': 40200,
}
symbols = {key: nodes[by_line[value]]['symbol'] for key, value in seed_lines.items()}
assert len(set(symbols.values())) == len(symbols)

def frontier(root_ids, match_symbols, rest_label='other'):
    """Return disjoint weighted nodes plus uncovered exclusive residuals."""
    totals = collections.Counter()
    evidence = collections.defaultdict(list)
    seen = set()
    todo = list(reversed(root_ids))
    while todo:
        i = todo.pop()
        assert i not in seen
        seen.add(i)
        node = nodes[i]
        label = match_symbols.get(node['symbol'])
        if label is not None:
            totals[label] += node['count']
            evidence[label].append({'line': node['line'], 'samples': node['count']})
        else:
            totals[rest_label] += node['exclusive']
            if node['exclusive']:
                evidence[rest_label].append({'line': node['line'], 'samples': node['exclusive']})
            todo.extend(reversed(node['children']))
    assert sum(totals.values()) == sum(nodes[i]['count'] for i in root_ids)
    return dict(sorted(totals.items())), dict(sorted(evidence.items()))

def exact_roots(root_ids, name):
    # Stop at a matching node; generic caller names are not matched.
    found = []
    todo = list(reversed(root_ids))
    while todo:
        i = todo.pop()
        if nodes[i]['symbol'] == symbols[name]:
            found.append(i)
        else:
            todo.extend(reversed(nodes[i]['children']))
    return found

project = exact_roots([worker], 'project_open')
assert [nodes[i]['line'] for i in project] == [48, 25207, 25279]
project_total = sum(nodes[i]['count'] for i in project)
whole_totals, whole_evidence = frontier([worker], {
    symbols['project_open']: 'project_open',
    symbols['preapproval_qualification']: 'preapproval_qualification',
    symbols['postwrite_refresh']: 'postwrite_refresh',
})
phase_totals, phase_evidence = frontier(project, {
    symbols['selection_advance']: 'advance',
    symbols['selection_commit']: 'commit',
    symbols['selection_prepare']: 'prepare',
})
project_totals, project_evidence = frontier(project, {
    symbols['desktop_lower_advance']: 'desktop_lower_advance',
    symbols['lifecycle_lower_advance']: 'lifecycle_lower_advance',
    symbols['core_snapshot']: 'core_snapshot',
    symbols['dispatch_guard']: 'dispatch_guard',
    symbols['validate_dispatch_guard']: 'validate_dispatch_guard',
})
wrapper_totals, wrapper_evidence = frontier(project, {
    symbols['desktop_lower_advance']: 'desktop_lower_advance',
    symbols['lifecycle_lower_advance']: 'lifecycle_lower_advance',
    symbols['selection_current_core']: 'selection_current_core',
    symbols['lifecycle_check_core']: 'lifecycle_check_core',
})
assert wrapper_totals['selection_current_core'] + wrapper_totals['lifecycle_check_core'] == project_totals['core_snapshot']
# The two refresh call sites have separate parent program counters/source lines.
refresh_roots = exact_roots([worker], 'postwrite_refresh')
refresh_callsites = collections.defaultdict(lambda: {'samples': 0, 'root_lines': []})
for i in refresh_roots:
    parent = nodes[nodes[i]['parent']]
    match = re.search(r'tool_approvals.rs:(\d+)$', parent['frame'])
    assert match, parent
    callsite = match[1]
    refresh_callsites[callsite]['samples'] += nodes[i]['count']
    refresh_callsites[callsite]['root_lines'].append(nodes[i]['line'])

log = read('test.log').decode()
phases = {}
for name, elapsed in re.findall(r'navigation-approval phase=([a-z-]+) elapsed_us=(\d+)', log):
    assert name not in phases
    phases[name] = int(elapsed)
assert '0 passed; 1 failed; 0 ignored;' in log
assert 'Permission("Tool approval expired")' in log
assert 'second-availability-complete' not in phases
elapsed = {
    'first_refresh_us': phases['first-refresh-complete'] - phases['first-refresh-start'],
    'project_open_us': phases['project-open-complete'] - phases['project-open-start'],
    'second_refresh_us': phases['second-refresh-complete'] - phases['second-refresh-start'],
    'second_availability_start_us_from_inspect_start': phases['second-availability-start'],
}
# These wall-clock phase differences come only from test.log. Never multiply
# sample weights by the configured interval or infer a speedup from this run.
source_manifest = []
for name in ['sample.txt', 'test.log', 'sampler.log', 'started.json']:
    data = read(name)
    source_manifest.append({'path': str((SOURCE/name).relative_to(ROOT)), 'sha256': sha(data), 'bytes': len(data)})
result_path = SOURCE / 'result.json'
if result_path.exists():
    data = read('result.json')
    source_manifest.append({'path': str(result_path.relative_to(ROOT)), 'sha256': sha(data), 'bytes': len(data)})

output = {
    'schema': 1,
    'kind': 'offline-disjoint-sample-analysis',
    'inputs': source_manifest,
    'parser': {'path': str(Path(__file__).resolve().relative_to(ROOT)), 'sha256': sha(Path(__file__).read_bytes()),
               'limits': {'max_input_bytes': MAX_BYTES, 'max_lines': MAX_LINES},
               'parsed_nodes': len(nodes), 'call_graph_lines': [start+1, end],
               'all_child_sums_bounded_by_parent': True, 'all_depth_steps_equal_two': True,
               'summation': 'Disjoint matching frontiers plus exclusive residual counts. Match exact observed symbols; never use recursive total/top-of-stack summary.'},
    'thread_roots': [{'line': nodes[i]['line'], 'samples': nodes[i]['count'], 'label': nodes[i]['symbol']} for i in roots],
    'denominator': {'thread': nodes[worker]['symbol'], 'samples': nodes[worker]['count'],
                    'other_threads_added': False, 'time_conversion': False},
    'whole_test_thread': {'samples': whole_totals, 'frontier_evidence': whole_evidence},
    'project_open': {'samples': project_total, 'roots': [nodes[i]['line'] for i in project],
                     'phase_samples': phase_totals, 'phase_evidence': phase_evidence,
                     'component_samples': project_totals, 'component_evidence': project_evidence,
                     'core_wrapper_crosscheck': wrapper_totals, 'core_wrapper_evidence': wrapper_evidence},
    'refresh_callsite_samples': dict(sorted(refresh_callsites.items())),
    'recorded_elapsed_from_test_log_only': elapsed,
    'exact_symbol_registry': {key: {'seed_line': seed_lines[key], 'symbol': value} for key, value in sorted(symbols.items())},
    'limitations': [
        'One failed diagnostic invocation; sampling may perturb execution. No acceptance or stability claim.',
        'Inclusive sample weights are neither invocation counts nor elapsed milliseconds. Do not sum the two threads.',
        'Call graph aggregates sampled stacks and cannot identify each lifecycle/project scan, chronology, unsampled work, or a causal saving.',
        'Phase elapsed values are separately recorded test diagnostics, not inferred by multiplying sample count by the 10ms request.',
        'Exact symbols and line anchors bind this parser to the retained sample; reuse for another sample requires deliberate registry review.',
        'Historical native152 byte identity is not established; started.json records the exact current artifact and helper hashes for this diagnostic.',
    ],
}
(DEST / 'analysis.json').write_text(json.dumps(output, indent=2, sort_keys=True) + '\n')
print(json.dumps({'project': project_totals, 'project_total': project_total, 'whole': whole_totals,
                  'refresh_callsites': refresh_callsites, 'elapsed': elapsed,
                  'analysis_sha256': sha((DEST/'analysis.json').read_bytes())}, indent=2, sort_keys=True))
