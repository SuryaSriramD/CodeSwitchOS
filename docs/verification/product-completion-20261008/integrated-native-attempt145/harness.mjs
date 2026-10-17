import { mkdir, writeFile, readFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { freemem, loadavg } from 'node:os';
import { sourceSnapshot, unchanged } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/release-evidence.mjs';
import { runCommand } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/qualification-run.mjs';
const root='/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const directory=process.argv[2];
if (!/^integrated-native-attempt\d+$/.test(directory??'')) throw Error('Fresh named attempt required');
const output=`${root}/docs/verification/product-completion-20261008/${directory}`;
await mkdir(output);
const source=await sourceSnapshot(root);
await writeFile(`${output}/source-before.json`,JSON.stringify(source,null,2)+'\n');
const native=(...args)=>['node','scripts/native.mjs','cargo',...args];
const lib=(packageName, filter, extra=[])=>native('test','-p',packageName,'--lib',filter,'--offline','--locked','--','--test-threads=1',...extra);
const group=(name, packageName, filters)=>[name,native('test','-p',packageName,'--lib','--offline','--locked','--','--test-threads=1','--nocapture',...filters),filters];
const integration=(name,target,filters=[])=>[name,native('test','-p','codeswitch-orchestrator','--test',target,'--offline','--locked','--','--test-threads=1','--nocapture',...filters),filters];
const suite=[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--keep-going','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 group('orchestrator-census-and-deadline','codeswitch-orchestrator',[
  'worker_artifact::tests::artifact_consumption::initialization_reply_invalidation_prevents_next_write_without_poll_lease',
  'experiment_workspace::native::restricted_canary::tests::reported_command_success_does_not_replace_missing_outer_eof',
  'experiment_workspace::native::restricted_canary::tests::live_source_',
 ]),
 integration('integration-admission-repairs','admission',[
  "tool_approvals::actual_pipe_approve_and_deny_use_committed_outbox_guard_and_separate_receipts",
  "tool_approvals::later_genuine_user_scope_cannot_be_substituted_into_an_older_immutable_decision",
  "tool_approvals::replacement_and_revoke_fence_decision_prepare_and_claim_without_rebinding_old_intent",
  "tool_approvals::real_user_rule_bound_intersects_even_a_qualified_exact_effect",
  "tool_approvals::desktop_navigation_and_conversation_rename_do_not_revoke_original_worker_scope",
  "tool_approvals::missing_original_user_decision_proof_refuses_prepare_and_claim_without_new_authority",
  "tool_approvals::mismatched_original_user_decision_proof_refuses_prepare_and_claim_without_new_authority",
  "tool_approvals::policy_replacement_native_resolution_and_current_account_revocation_fence_response_claims",
  "tool_approvals::qualified_exact_effect_without_real_user_scope_cannot_approve_once",
  "tool_approvals::user_scope_revocation_blocks_actual_queue_and_preserves_unknown_reply"
]),
];
await writeFile(`${output}/harness.mjs`,await readFile(new URL(import.meta.url)));
const outcomes=[];
for(const [name,command,filters=[]] of suite){
 const startedAt=new Date().toISOString();const start=process.hrtime.bigint();
 await writeFile(`${output}/${name}.started.json`,JSON.stringify({command,startedAt,host:{loadAverage:loadavg(),freeMemoryBytes:freemem()},diagnosticEnvironment:{CODESWITCH_INTEGRATION_AUTH_TIMING:process.env.CODESWITCH_INTEGRATION_AUTH_TIMING??null,CODESWITCH_REQUEST_CLAIM_CRASH_TRIALS:null,CODESWITCH_REQUEST_CLAIM_CRASH_SEED:null},launch:'caffeinate -i; temporary idle sleep inhibition only'},null,2)+'\n');
 const result=await runCommand(command,{root,logPath:`${output}/${name}.log`});
 const bytes=await readFile(`${output}/${name}.log`);
 const record={name,command,startedAt,finishedAt:new Date().toISOString(),durationMs:Number((process.hrtime.bigint()-start)/1000000n),...result,sourceStable:null,status:result.exitCode===0?'passed':'failed',logSha256:createHash('sha256').update(bytes).digest('hex')};
 if(command[0]==='node' && command.includes('test') && ![...bytes.toString().matchAll(/test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed/g)].some(m=>Number(m[1])+Number(m[2])>0)){record.status='failed';record.selectionError='No native tests executed; not acceptance';}
 if(filters.length){
  const selected=[...bytes.toString().matchAll(/^test ([^\n]+?) \.\.\. /gm)].map(m=>m[1]);
  record.filterCoverage=filters.map(filter=>({filter,selected:selected.filter(name=>name.includes(filter)).length}));
  if(record.filterCoverage.some(row=>row.selected===0)){record.status='failed';record.selectionError='At least one required filter selected zero tests; not acceptance';}
 }
 outcomes.push(record);await writeFile(`${output}/${name}.result.json`,JSON.stringify(record,null,2)+'\n');process.stdout.write(`${name}: ${record.status}\n`);
 if(record.status!=='passed' && ['format','clippy','minimum-rust','integration-admission-sentinel'].includes(name))break;
}
const after=await sourceSnapshot(root);let stable=true;let sourceError;
try{unchanged(source,after);}catch(e){stable=false;sourceError=e.message;}
for(const r of outcomes){r.sourceStable=stable;r.sourceVerification='Frozen batch source snapshots before first command and after last; no source edits or Git mutations during execution.';if(!stable)r.status='failed';await writeFile(`${output}/${r.name}.result.json`,JSON.stringify(r,null,2)+'\n');}
const result={scope:"Active step1 BASE-03: reviewed test fixture corrections and bounded current-inspection/census/source-stage diagnostics; original predicates and deadlines unchanged. Minimum Rust passed preceding production C source; test-only increment not full candidate qualification.",status:outcomes.length===suite.length&&outcomes.every(r=>r.status==='passed')?'passed':'failed',outcomes,notRun:suite.slice(outcomes.length).map(([n])=>n),...(sourceError?{sourceError}:{})};
await writeFile(`${output}/source-after.json`,JSON.stringify(after,null,2)+'\n');await writeFile(`${output}/result.json`,JSON.stringify(result,null,2)+'\n');process.exitCode=result.status==='passed'?0:1;
