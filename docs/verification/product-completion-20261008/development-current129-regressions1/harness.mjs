import { mkdir, writeFile, readFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { freemem, loadavg } from 'node:os';
import { sourceSnapshot, unchanged } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/release-evidence.mjs';
import { runCommand } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/qualification-run.mjs';
const root='/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const directory=process.argv[2];
if (!/^development-current129-regressions\d+$/.test(directory??'')) throw Error('Fresh named attempt required');
const output=`${root}/docs/verification/product-completion-20261008/${directory}`;
await mkdir(output);
const source=await sourceSnapshot(root);
await writeFile(`${output}/source-before.json`,JSON.stringify(source,null,2)+'\n');
const native=(...args)=>['node','scripts/native.mjs','cargo',...args];
const lib=(packageName, filter, extra=[])=>native('test','-p',packageName,'--lib',filter,'--offline','--locked','--','--test-threads=1',...extra);
const suite=[
 ['current-cache',lib('codeswitch-storage','namespace_initialization::current::tests::',['--nocapture'])],
 ['provider-cold',lib('codeswitch-storage','owned_existing_registry_requires_complete_current_proof_and_keeps_history_original',['--nocapture'])],
 ['provider-admission-cold',native('test','-p','codeswitch-orchestrator','--test','admission','reconnecting_the_same_subscription_account_does_not_reset_its_usage','--offline','--locked','--','--exact','--test-threads=1','--nocapture')],
 ['provider-metadata-cut',lib('codeswitch-storage','namespace_initialization::provider_connections::metadata::tests::',['--nocapture'])],
 ['provider-metadata-service',lib('codeswitch-orchestrator','connections::metadata_upgrade::tests::',['--nocapture'])],
 ['provider-metadata-startup',lib('codeswitch-desktop','startup::provider_connections::upgrade::tests::',['--nocapture'])],
 ['ordinary-startup',lib('codeswitch-orchestrator','ordinary_history::append::send_origin::startup::',['--nocapture'])],
 ['archive-send',lib('codeswitch-desktop','direct_chat::archive_codec::pending::send_tests',['--nocapture'])],
 ['archive-runtime',lib('codeswitch-desktop','direct_chat::archive_codec::runtime::tests',['--nocapture'])],
 ['qualification',lib('codeswitch-orchestrator','qualification::tests',['--nocapture'])],
 ['provider-submission',lib('codeswitch-orchestrator','connections::submission::tests',['--nocapture'])],
 ['reviewer-reservation-smoke',native('test','-p','codeswitch-storage','--lib','request_claims::reviewer_namespace::import::tests::reservation_campaign::seeded_reviewer_reservation_crash_campaign','--offline','--locked','--','--ignored','--exact','--test-threads=1','--nocapture')],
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
