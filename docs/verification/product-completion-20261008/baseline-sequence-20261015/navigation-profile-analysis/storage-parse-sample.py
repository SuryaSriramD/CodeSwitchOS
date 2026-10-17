"""Parse Apple's counted tree without summing nested inclusive weights.
No runtime sampling or source execution. Every metric sums residual exclusive
weights, assigned once per partition; each root must conserve its sample count.
"""
from pathlib import Path
import collections, hashlib, json, re

ROOT = Path('/Volumes/HD-B1/HD-Projects/CodeSwitchOS')
SOURCE = ROOT / 'docs/verification/product-completion-20261008/navigation-profile153/sample.txt'
OUT = ROOT / 'target/completion153/storage-profile-review'
rows = SOURCE.read_text().splitlines()
nodes = []
stack = []
started = False
for line, text in enumerate(rows, 1):
    if text == 'Call graph:':
        started = True
        continue
    if not started:
        continue
    if text.startswith('Total number in stack'):
        break
    match = re.fullmatch(r'([ +!|:]*)(\d+) (.*)', text)
    if not match:
        assert not text.strip(), (line, text)
        continue
    prefix, weight, body = match.groups()
    symbol = body.split('  (in ', 1)[0]
    while stack and nodes[stack[-1]]['depth'] >= len(prefix):
        stack.pop()
    parent = stack[-1] if stack else None
    index = len(nodes)
    node = dict(line=line, depth=len(prefix), weight=int(weight), symbol=symbol,
                body=body, parent=parent, children=[])
    nodes.append(node)
    if parent is not None:
        nodes[parent]['children'].append(index)
    stack.append(index)

# Match the actual function's leading path, never a caller name embedded in a
# Rust generic/closure type later in another function's mangled symbol.
storage = r'^_R(?:I)?Nv(?:Nt)+C[A-Za-z0-9]+_18codeswitch_storage'
receipt = storage + r'13commit_engine18execution_receipts'
patterns = {
    'fixed': receipt + r'5fixed$',
    'inventory_proof': storage + r'9inventory28authenticate_inventory_proof$',
    'latest_inventory': storage + r'9inventory42authenticated_latest_projection_bounded_in$',
    'projection_ownership': storage + r'9inventory37projection_revision_with_ownership_in$',
    'command_inventory': storage + r'9inventory43authenticated_command_projection_bounded_in$',
    'read_page': receipt + r'12census_range9read_page',
    'physical': receipt + r'12census_range9namespace8physical',
    'namespace_original': receipt + r'12census_range9namespace8original',
    'inventory_origin': receipt + r'12census_range9namespace16inventory_origin',
    'controls': receipt + r'12census_range8controls12authenticate',
    'event_relation': receipt + r'12census_range15event_relations',
    'original_companion': receipt + r'18original_companion',
    'footprint_read': receipt + r'9footprint4read$',
    'anchor': receipt + r'6anchor$',
    'receipt_charged': receipt + r'12census_range15receipt_charged',
    'command_at': receipt + r'12census_range10command_at',
    'related_original': receipt + r'12census_range9namespace29authenticate_related_original',
    'scan': r'^_RINvM(?:Nt)+C[A-Za-z0-9]+_18codeswitch_storage13commit_engine18execution_receipts12census_range9namespaceNtB[0-9A-Za-z]+_4Scan7advance',
    'project_open': r'^_RNvXNtC[A-Za-z0-9]+_9admission25project_selection_fixture.*20open_project_fixture$',
}
compiled = {key: re.compile(pattern) for key, pattern in patterns.items()}
for node in nodes:
    node['exclusive'] = node['weight'] - sum(nodes[i]['weight'] for i in node['children'])
    assert node['exclusive'] >= 0, node
    node['roles'] = [name for name, pattern in compiled.items() if pattern.match(node['symbol'])]
# Build paths without repeated linear index lookups.
for index, node in enumerate(nodes):
    node['path'] = ([] if node['parent'] is None else nodes[node['parent']]['path']) + [index]
roots = [i for i, n in enumerate(nodes) if n['parent'] is None]
for root in roots:
    assert sum(n['exclusive'] for n in nodes if n['path'][0] == root) == nodes[root]['weight']
worker = next(i for i in roots if 'tool_approvals::desktop_navigation' in nodes[i]['symbol'])

scopes = {name: collections.Counter() for name in ['worker', 'project_open', 'outside_project_open']}
branches = {name: collections.Counter() for name in scopes}
fixed_branches = {name: collections.Counter() for name in scopes}
stages = {name: collections.Counter() for name in scopes}
direct_scan = {name: collections.Counter() for name in scopes}
for node in nodes:
    w = node['exclusive']
    if not w or node['path'][0] != worker:
        continue
    path = [nodes[i] for i in node['path']]
    roles = set(role for n in path for role in n['roles'])
    selected_scopes = ['worker', 'project_open' if 'project_open' in roles else 'outside_project_open']
    scan_positions = [i for i,n in enumerate(path) if 'scan' in n['roles']]
    scan = bool(scan_positions)
    under = path[scan_positions[-1]+1:] if scan else []
    under_roles = set(role for n in under for role in n['roles'])
    if 'physical' in under_roles:
        branch = 'physical'
        if 'controls' in under_roles: sub = 'physical_private_control'
        elif 'event_relation' in under_roles: sub = 'physical_event_relation'
        elif 'original_companion' in under_roles: sub = 'physical_projection_second_proof'
        elif 'inventory_origin' in under_roles: sub = 'physical_public_inventory'
        elif 'namespace_original' in under_roles: sub = 'physical_ordinary_original'
        else: sub = 'physical_other'
    elif 'read_page' in under_roles:
        branch = sub = 'original_page_read_page'
    elif under and set(under[0]['roles']) & {'footprint_read','receipt_charged','command_at','related_original'}:
        branch = sub = 'original_page_post_read'
    elif scan: branch = sub = 'scan_other'
    else: branch = sub = 'outside_scan'
    fixed_positions = [i for i,n in enumerate(path) if 'fixed' in n['roles']]
    fixed = bool(fixed_positions)
    inventory = 'inventory_proof' in roles
    fixed_inventory = fixed and inventory and any('inventory_proof' in n['roles'] for n in path[fixed_positions[-1]+1:])
    if fixed_inventory:
        within = set(role for n in path[fixed_positions[-1]+1:] for role in n['roles'])
        stage = 'C_projection' if 'projection_ownership' in within else ('B_latest_command' if 'latest_inventory' in within else 'A_original_command')
    else: stage = 'not_inventory_under_fixed'
    fixed_parent = 'none'
    if fixed:
        prev = path[fixed_positions[-1]-1] if fixed_positions[-1] else None
        fixed_parent = ('footprint' if prev and 'footprint_read' in prev['roles'] else
                        'anchor' if prev and 'anchor' in prev['roles'] else 'other_private_content')
    for scope in selected_scopes:
        s=scopes[scope];s['total']+=w;s[branch]+=w
        if scan:s['scan_total']+=w
        if fixed:s['fixed_total']+=w
        if inventory:s['inventory_proof_total']+=w
        if fixed_inventory:s['inventory_under_fixed_total']+=w
        if scan and fixed:s['scan_fixed_total']+=w
        if scan and inventory:s['scan_inventory_total']+=w
        if scan and fixed_inventory:s['scan_inventory_under_fixed_total']+=w
        branches[scope][sub]+=w
        if scan and fixed:fixed_branches[scope][sub+' / '+fixed_parent]+=w
        if scan and fixed_inventory:stages[scope][sub+' / '+stage]+=w
        if scan:
            label = ','.join(under[0]['roles']) if under else 'exclusive_scan'
            direct_scan[scope][label or under[0]['symbol']]+=w
for scope,s in scopes.items():
    assert sum(branches[scope].values())==s['total']
    assert sum(fixed_branches[scope].values())==s['scan_fixed_total']
    assert sum(stages[scope].values())==s['scan_inventory_under_fixed_total']
assert scopes['project_open']['total']+scopes['outside_project_open']['total']==scopes['worker']['total']
result = dict(format=1, source=str(SOURCE.relative_to(ROOT)), sourceSha256=hashlib.sha256(SOURCE.read_bytes()).hexdigest(),
    parser='Tree before Total number in stack only; residual=count-sum(immediate children); count each residual once under actual anchored symbol paths. No nested inclusive sums, no conversion to time.',
    nodes=len(nodes), roots=[dict(line=nodes[i]['line'],name=nodes[i]['symbol'],weight=nodes[i]['weight']) for i in roots],
    patterns=patterns, roles={r:dict(nodes=sum(r in n['roles'] for n in nodes),symbols=sorted(set(n['symbol'] for n in nodes if r in n['roles']))) for r in patterns},
    scopes={s:dict(c) for s,c in scopes.items()}, disjointBranches={s:dict(c) for s,c in branches.items()},
    disjointScanFixedBranches={s:dict(c) for s,c in fixed_branches.items()}, disjointScanFixedInventoryStages={s:dict(c) for s,c in stages.items()},
    immediateScanChildren={s:dict(c) for s,c in direct_scan.items()})
(OUT/'counts.json').write_text(json.dumps(result,indent=2)+'\n')
print(json.dumps({k:result[k] for k in ['nodes','roots','scopes','disjointBranches','disjointScanFixedBranches','disjointScanFixedInventoryStages']},indent=2))
print('ROLE MATCHES',json.dumps({k:v['nodes'] for k,v in result['roles'].items()}))
