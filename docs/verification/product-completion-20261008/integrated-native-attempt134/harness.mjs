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
 ['minimum-rust',native('+1.88.0','check','--workspace','--all-targets','--offline','--locked')],
 group('storage-recovery','codeswitch-storage',[
  'namespace_initialization::current::tests::',
  'namespace_initialization::memory::tests::',
  'canonical_chat_evidence::tests::',
  'execution_receipts::tests::',
  'execution_receipts::tool_approval::tests::',
  'execution_receipts::lifecycle::tests::',
 ]),
 group('desktop-transport','codeswitch-desktop',[
  'direct_chat::provider::claude::tests::',
  'direct_chat::tests::',
  'direct_chat::continuation::tests::draft_denial_profile_cannot_launch_with_only_catalogue_filtering',
 ]),
 group('desktop-recovery','codeswitch-desktop',[
  'direct_chat::archive_codec::pending::activity::tests::',
  'direct_chat::archive_codec::pending::worker::tests::',
  'native_activity::scm_task::tests::',
  'native_activity::workspace_task::tests::',
  'native_activity::startup_worker::tests::',
  'native_activity::learning_reviewer::tests::',
  'native_activity::learning_evaluation_prepare::tests::',
  'native_activity::github_publication_workflow::tests::',
 ]),
 group('orchestrator-admission','codeswitch-orchestrator',[
  'admission::policy_tests::',
  'admission::supervisor_read_tools::tests::',
  'execution::continuity::inference::tests::',
  'supervisor_request::tests::',
  'supervisor_review_selection::tests::',
  'supervisor_triggers::tests::',
 ]),
 group('orchestrator-native-dispatch','codeswitch-orchestrator',[
  'native_dispatch::input::tests::',
  'native_dispatch::inventory_tests::',
 ]),
 group('orchestrator-evaluation','codeswitch-orchestrator',[
  'learning_evaluation::tests::context_delivery::versioned_memory_restrictions_change_actual_context_and_stop_prepared_outbound',
  'learning_evaluation::tests::lifecycle::',
  'learning_evaluation::tests::output_publication::',
  'recall::tests::',
 ]),
 group('orchestrator-workers','codeswitch-orchestrator',[
  'worker_artifact::tests::artifact_consumption::',
  'worker_artifact::tests::inventory::reopened_store_reads_exact_artifact_mapping_without_republication',
  'worker_artifact::tests::integration_candidate::inventory_tests::candidate_inventory_accepts_first_catalog_selection_and_fences_switched_owner',
  'worker_artifact::tests::integration_candidate::inventory_tests::candidate_inventory_accepts_reselected_migrated_legacy_and_keeps_original_history',
  'worker_artifact::tests::integration_candidate::integration_workspace::checks::selection::required_checks_accept_first_catalog_selection_and_fence_switch_without_rewriting_receipt',
  'worker_artifact::tests::integration_candidate::integration_workspace::checks::selection::required_checks_accept_reselected_migrated_legacy_and_preserve_original_receipt',
  'worker_request::tests::',
  'worker_tool_scope::tests::',
 ]),
 group('orchestrator-originals','codeswitch-orchestrator',[
  'external_connections::publication_workflow::http::tests::',
  'ordinary_history::append::send_origin::startup::tests::profile_consent::',
  'ordinary_history::append::send_origin::startup::tests::output_tests::',
  'workspace_lifecycle::',
  'managed_workspace::detach::tests::',
 ]),
 integration('integration-admission','admission'),
 integration('integration-managed-workspaces','managed_workspace'),
 integration('integration-storage-volumes','workspace_storage'),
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
 if(record.status!=='passed' && ['format','clippy','minimum-rust'].includes(name))break;
}
const after=await sourceSnapshot(root);let stable=true;let sourceError;
try{unchanged(source,after);}catch(e){stable=false;sourceError=e.message;}
for(const r of outcomes){r.sourceStable=stable;r.sourceVerification='Frozen batch source snapshots before first command and after last; no source edits or Git mutations during execution.';if(!stable)r.status='failed';await writeFile(`${output}/${r.name}.result.json`,JSON.stringify(r,null,2)+'\n');}
const result={scope:"Focused integrated repair regressions; not full workspace or installed acceptance",status:outcomes.length===suite.length&&outcomes.every(r=>r.status==='passed')?'passed':'failed',outcomes,notRun:suite.slice(outcomes.length).map(([n])=>n),...(sourceError?{sourceError}:{})};
await writeFile(`${output}/source-after.json`,JSON.stringify(after,null,2)+'\n');await writeFile(`${output}/result.json`,JSON.stringify(result,null,2)+'\n');process.exitCode=result.status==='passed'?0:1;
