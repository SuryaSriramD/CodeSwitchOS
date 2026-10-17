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
const audit=JSON.parse(await readFile(`${root}/docs/verification/product-completion-20261008/baseline-sequence-20261015/qualification-command-audit.json`,'utf8'));
const cohorts=audit.uncoveredHistoricalFailedCases.cohorts;
const admissionSentinel='tool_approvals::user_approve_once_requires_existing_exact_ceiling_and_commits_one_decision_outbox_receipt';
const suite=[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--keep-going','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['minimum-rust',native('+1.88.0','check','--workspace','--all-targets','--offline','--locked')],
 group('storage-fixed-dependencies','codeswitch-storage',[
  'execution_receipts::experiment::intent::tests::',
  'execution_receipts::experiment::positive::tests::',
  'execution_receipts::experiment::restricted::tests::',
  'evidence_read_budget::tests::',
 ]),
 group('orchestrator-source-controls','codeswitch-orchestrator',[
  'experiment_workspace::native::positive_control::tests::fixed_real_runner_control_has_exact_full_native_stream_and_no_input_or_authority_changes',
  'experiment_workspace::native::positive_control::tests::post_read_stop_and_file_substitution_are_rechecked_before_spawn',
  'experiment_workspace::native::positive_control::tests::deadline_uses_original_sticky_token_and_cannot_be_reset_by_claim_ack_retry',
  'experiment_workspace::native::restricted_canary::tests::original_owner_fixed_sequence_has_actual_pipe_receipts_eof_and_outer_terminal_only',
  'experiment_workspace::native::restricted_canary::tests::reported_command_success_does_not_replace_missing_outer_eof',
  'experiment_workspace::native::restricted_canary::tests::live_source_',
  'experiment_workspace::native::restricted_canary::tests::expired_original_stage_budget_never_spawns_or_rearms',
 ]),
 group('desktop-historical-failures','codeswitch-desktop',[
  ...cohorts['desktop-recovery.log'],...cohorts['desktop-transport.log']
 ]),
 integration('integration-admission-sentinel','admission',[admissionSentinel]),
 integration('integration-admission','admission',cohorts['integration-admission.log'].filter(name=>name!==admissionSentinel)),
 integration('integration-storage-volumes','workspace_storage',cohorts['integration-storage-volumes.log']),
 group('orchestrator-historical-failures','codeswitch-orchestrator',[
  ...cohorts['orchestrator-admission.log'],...cohorts['orchestrator-evaluation.log'],
  ...cohorts['orchestrator-originals.log'],...cohorts['orchestrator-workers.log']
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
const result={scope:"Active step1 BASE-03: fixed same-transaction dependency reuse, original source controls and 30 unresolved historical cases; full workspace/application and installed baseline remain open",status:outcomes.length===suite.length&&outcomes.every(r=>r.status==='passed')?'passed':'failed',outcomes,notRun:suite.slice(outcomes.length).map(([n])=>n),...(sourceError?{sourceError}:{})};
await writeFile(`${output}/source-after.json`,JSON.stringify(after,null,2)+'\n');await writeFile(`${output}/result.json`,JSON.stringify(result,null,2)+'\n');process.exitCode=result.status==='passed'?0:1;
