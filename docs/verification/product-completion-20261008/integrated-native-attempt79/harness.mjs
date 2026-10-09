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
const suite=[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['fileport-diagnostic',lib('codeswitch-providers','endpoint_fileport_probe::',['--nocapture'])],
 ['source-mutation-diagnostic',lib('codeswitch-orchestrator','source_mutation_by_real_child_is_not_eligible_check_evidence',['--nocapture'])],
 ['storage',native('test','-p','codeswitch-storage','--offline','--locked','--','--test-threads=1')],
 ['claim-crash-smoke',lib('codeswitch-storage','request_claims::tests::campaign::seeded_request_claim_crash_campaign',['--ignored','--exact','--nocapture'])],
 ['skills',lib('codeswitch-orchestrator','skills::')],
 ['ordinary-history',lib('codeswitch-orchestrator','ordinary_history::')],
 ['canonical-evidence',lib('codeswitch-orchestrator','chat_evidence_query::')],
 ['native-process-evidence',lib('codeswitch-orchestrator','native_process_evidence::')],
 ['native-process-search',lib('codeswitch-orchestrator','native_process_evidence_query::')],
 ['learning-evaluation',lib('codeswitch-orchestrator','learning_evaluation::')],
 ['working-copy',lib('codeswitch-orchestrator','working_copy::')],
 ['agent-copy',native('test','--workspace','agent_copy::','--offline','--locked','--','--test-threads=1')],
 ['capture-library',lib('codeswitch-orchestrator','capture_archive::')],
 ['capture-archive',native('test','-p','codeswitch-orchestrator','--features','fixture-dispatch','--test','capture_archive','--offline','--locked','--','--test-threads=1')],
 ['check-inbox',lib('codeswitch-orchestrator','check_inbox::')],
 ['candidate-inventory',lib('codeswitch-orchestrator','clean_publication_maps_eight_rows_and_six_exact_blob_edges')],
 ['integration-checks',lib('codeswitch-orchestrator','integration_workspace::checks::',['--nocapture'])],
 ['release-native',lib('codeswitch-orchestrator','release_update::')],
 ['release-desktop',lib('codeswitch-desktop','release_update_broker::')],
 ['release-startup',lib('codeswitch-desktop','startup::release_cohort::')],
 ['native-activity',lib('codeswitch-desktop','native_activity::')],
 ['runtime-inspection',lib('codeswitch-desktop','runtime_inspection::')],
 ['experiment-broker',lib('codeswitch-desktop','experiment_broker::tests::')],
 ['experiment-controls',lib('codeswitch-desktop','experiment_controls::tests::')],
 ['skills-desktop',lib('codeswitch-desktop','skills_hub::')],
 ['checkpoint-desktop',lib('codeswitch-desktop','checkpoint_evidence::')],
 ['checkpoint-search-joined',lib('codeswitch-desktop','checkpoint_search_tests::')],
 ['checkpoint-exports',lib('codeswitch-desktop','chat_export::')],

];
await writeFile(`${output}/harness.mjs`,await readFile(new URL(import.meta.url)));
const outcomes=[];
for(const [name,command] of suite){
 if(name==='fileport-diagnostic'){
  const frontend=`${root}/docs/verification/product-completion-20261008/skills-evidence-frontend-attempt15/result.json`;
  const waitStarted=new Date().toISOString();
  for(;;){let result;try{result=JSON.parse(await readFile(frontend,'utf8'));}catch(e){if(e.code!=='ENOENT')throw e;}if(result){await writeFile(`${output}/frontend-completion-gate.json`,JSON.stringify({waitStarted,finishedAt:new Date().toISOString(),frontendResult:frontend,status:result.status,reason:'Do not overlap native deadline diagnostics with UI qualification'},null,2)+'\n');break;}await new Promise(r=>setTimeout(r,1000));}
 }
 if(name==='claim-crash-smoke'){process.env.CODESWITCH_REQUEST_CLAIM_CRASH_TRIALS='7';process.env.CODESWITCH_REQUEST_CLAIM_CRASH_SEED='20261009';}else{delete process.env.CODESWITCH_REQUEST_CLAIM_CRASH_TRIALS;delete process.env.CODESWITCH_REQUEST_CLAIM_CRASH_SEED;}
 const startedAt=new Date().toISOString();const start=process.hrtime.bigint();
 await writeFile(`${output}/${name}.started.json`,JSON.stringify({command,startedAt,host:{loadAverage:loadavg(),freeMemoryBytes:freemem()},diagnosticEnvironment:{CODESWITCH_INTEGRATION_AUTH_TIMING:process.env.CODESWITCH_INTEGRATION_AUTH_TIMING??null,CODESWITCH_REQUEST_CLAIM_CRASH_TRIALS:process.env.CODESWITCH_REQUEST_CLAIM_CRASH_TRIALS??null,CODESWITCH_REQUEST_CLAIM_CRASH_SEED:process.env.CODESWITCH_REQUEST_CLAIM_CRASH_SEED??null},launch:'caffeinate -i; temporary idle sleep inhibition only'},null,2)+'\n');
 const result=await runCommand(command,{root,logPath:`${output}/${name}.log`});
 const bytes=await readFile(`${output}/${name}.log`);
 const record={name,command,startedAt,finishedAt:new Date().toISOString(),durationMs:Number((process.hrtime.bigint()-start)/1000000n),...result,sourceStable:null,status:result.exitCode===0?'passed':'failed',logSha256:createHash('sha256').update(bytes).digest('hex')};
 if(command[0]==='node' && command.includes('test') && ![...bytes.toString().matchAll(/test result: (?:ok|FAILED)\. (\d+) passed/g)].some(m=>Number(m[1])>0)){record.status='failed';record.selectionError='No passing native tests selected; not acceptance';}
 outcomes.push(record);await writeFile(`${output}/${name}.result.json`,JSON.stringify(record,null,2)+'\n');process.stdout.write(`${name}: ${record.status}\n`);
 if(record.status!=='passed' && ['format','clippy'].includes(name))break;
}
const after=await sourceSnapshot(root);let stable=true;let sourceError;
try{unchanged(source,after);}catch(e){stable=false;sourceError=e.message;}
for(const r of outcomes){r.sourceStable=stable;r.sourceVerification='Frozen batch source snapshots before first command and after last; no source edits or Git mutations during execution.';if(!stable)r.status='failed';await writeFile(`${output}/${r.name}.result.json`,JSON.stringify(r,null,2)+'\n');}
const result={status:outcomes.length===suite.length&&outcomes.every(r=>r.status==='passed')?'passed':'failed',outcomes,notRun:suite.slice(outcomes.length).map(([n])=>n),...(sourceError?{sourceError}:{})};
await writeFile(`${output}/source-after.json`,JSON.stringify(after,null,2)+'\n');await writeFile(`${output}/result.json`,JSON.stringify(result,null,2)+'\n');process.exitCode=result.status==='passed'?0:1;
