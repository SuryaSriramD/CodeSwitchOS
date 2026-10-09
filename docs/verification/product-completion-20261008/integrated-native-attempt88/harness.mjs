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
 ['capture-clippy',native('clippy','-p','codeswitch-orchestrator','--features','fixture-dispatch','--test','capture_archive','--offline','--locked','--','-D','warnings')],
 ['packaging',['pnpm','test:packaging']],
 ['fileport-fixture',lib('codeswitch-providers','endpoint_fileport_probe::',['--nocapture'])],
 ['guarded-original-receipts',lib('codeswitch-storage','commit_engine::execution_receipts::')],
 ['storage-blocker-controls',lib('codeswitch-storage','blocker_control_tests::')],
 ['postactivation-accounting',lib('codeswitch-storage','postactivation_accounting_tests::')],
 ['archive-identities',lib('codeswitch-storage','ordinary_archive::migration::identities::')],
 ['storage-frozen-intent',lib('codeswitch-storage','frozen_content_intent_preserves_manifest_original_without_live_digest',['--nocapture'])],
 ['storage-domain-accounting',lib('codeswitch-storage','domain_origins::accounting::tests::')],
 ['storage-read-budget',lib('codeswitch-storage','reads::budget_tests::')],
 ['turn-original',lib('codeswitch-orchestrator','ordinary_history::turn_original::tests::')],
 ['claude-retained-stop',lib('codeswitch-orchestrator','claude_original_stop_before_spawn_and_after_core_revocation_retains_fresh_and_writer')],
 ['archive-codec',lib('codeswitch-desktop','direct_chat::archive_codec::')],
 ['evaluation-read',lib('codeswitch-orchestrator','ordinary_history::evaluation_read::tests::')],
 ['release-negative-cleanup',lib('codeswitch-orchestrator','release_update::installed_identity::commands::cleanup_tests::')],
 ['release-worker',lib('codeswitch-desktop','release_update_broker::')],
 ['auxiliary-read',lib('codeswitch-orchestrator','ordinary_history::reads::auxiliary_read::tests::')],
 ['native-activity',lib('codeswitch-desktop','native_activity::')],
 ['ide-services-native',lib('codeswitch-desktop','ide_workspace::services::')],
 ['ide-input-native',lib('codeswitch-orchestrator','execution::direct_chat::ide_input::tests::')],
 ['terminal-start',lib('codeswitch-desktop','ide_workspace::terminal_start::tests::')],
 ['scm-original-child',lib('codeswitch-workspace','source_control::process::owner::tests::')],
 ['scm-native',lib('codeswitch-orchestrator','source_control::tests::')],
 ['scm-desktop',lib('codeswitch-desktop','source_control::owner_tests::')],
 ['integration-candidates',lib('codeswitch-desktop','integration_candidates::')],
 ['application-review-native',lib('codeswitch-orchestrator','integration_candidate::application_review::')],
 ['review-timers',lib('codeswitch-workspace','review_timers::tests::')],
 ['candidate-destination',lib('codeswitch-workspace','candidate_destination::tests::')],
 ['candidate-application',lib('codeswitch-workspace','candidate_application::tests::')],
 ['capture-archive',native('test','-p','codeswitch-orchestrator','--features','fixture-dispatch','--test','capture_archive','--offline','--locked','--','--test-threads=1')],
 ['seeded-crash-smoke',['node','scripts/crash-campaign.mjs','--output',`docs/verification/product-completion-20261008/${directory}-crash-smoke`,'--seed','20261009','--trials','7']],
];
await writeFile(`${output}/harness.mjs`,await readFile(new URL(import.meta.url)));
const outcomes=[];
for(const [name,command] of suite){
 const startedAt=new Date().toISOString();const start=process.hrtime.bigint();
 await writeFile(`${output}/${name}.started.json`,JSON.stringify({command,startedAt,host:{loadAverage:loadavg(),freeMemoryBytes:freemem()},diagnosticEnvironment:{CODESWITCH_INTEGRATION_AUTH_TIMING:process.env.CODESWITCH_INTEGRATION_AUTH_TIMING??null,CODESWITCH_REQUEST_CLAIM_CRASH_TRIALS:null,CODESWITCH_REQUEST_CLAIM_CRASH_SEED:null},launch:'caffeinate -i; temporary idle sleep inhibition only'},null,2)+'\n');
 const result=await runCommand(command,{root,logPath:`${output}/${name}.log`});
 const bytes=await readFile(`${output}/${name}.log`);
 const record={name,command,startedAt,finishedAt:new Date().toISOString(),durationMs:Number((process.hrtime.bigint()-start)/1000000n),...result,sourceStable:null,status:result.exitCode===0?'passed':'failed',logSha256:createHash('sha256').update(bytes).digest('hex')};
 if(command[0]==='node' && command.includes('test') && ![...bytes.toString().matchAll(/test result: (?:ok|FAILED)\. (\d+) passed/g)].some(m=>Number(m[1])>0)){record.status='failed';record.selectionError='No passing native tests selected; not acceptance';}
 outcomes.push(record);await writeFile(`${output}/${name}.result.json`,JSON.stringify(record,null,2)+'\n');process.stdout.write(`${name}: ${record.status}\n`);
 if(record.status!=='passed' && ['format','clippy','capture-clippy'].includes(name))break;
}
const after=await sourceSnapshot(root);let stable=true;let sourceError;
try{unchanged(source,after);}catch(e){stable=false;sourceError=e.message;}
for(const r of outcomes){r.sourceStable=stable;r.sourceVerification='Frozen batch source snapshots before first command and after last; no source edits or Git mutations during execution.';if(!stable)r.status='failed';await writeFile(`${output}/${r.name}.result.json`,JSON.stringify(r,null,2)+'\n');}
const result={status:outcomes.length===suite.length&&outcomes.every(r=>r.status==='passed')?'passed':'failed',outcomes,notRun:suite.slice(outcomes.length).map(([n])=>n),...(sourceError?{sourceError}:{})};
await writeFile(`${output}/source-after.json`,JSON.stringify(after,null,2)+'\n');await writeFile(`${output}/result.json`,JSON.stringify(result,null,2)+'\n');process.exitCode=result.status==='passed'?0:1;
