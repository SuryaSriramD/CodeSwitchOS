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
 ['release-compatibility',lib('codeswitch-orchestrator','release_update::compatibility::tests::')],
 ['release-install-inputs',lib('codeswitch-orchestrator','release_update::bundle::preservation::inputs::tests::')],
 ['release-legacy-digest',lib('codeswitch-orchestrator','legacy_missing_request_format_roundtrips_with_unchanged_original_digest')],
 ['release-identity',lib('codeswitch-orchestrator','release_update::installed_identity_resource::tests::')],
 ['release-runner-capabilities',lib('codeswitch-runner','build_compatibility::tests::')],
 ['release-backup-formats',lib('codeswitch-storage','original_store_source_creates_and_revalidates_one_exact_borrowed_package')],
 ['external-connections',lib('codeswitch-orchestrator','external_connections::')],
 ['native-external-broker',lib('codeswitch-desktop','native_activity::external_broker::')],
 ['native-external-history',lib('codeswitch-desktop','native_activity::external_history::')],
 ['native-external-grant',lib('codeswitch-desktop','native_activity::external_grant::')],
 ['execution-inventory',lib('codeswitch-orchestrator','execution::inventory_tests::')],
 ['execution-application',lib('codeswitch-orchestrator','execution::application::tests::')],
 ['project-checks',lib('codeswitch-orchestrator','project_checks::tests::')],
 ['learning-review',lib('codeswitch-orchestrator','learning_review::tests::')],
 ['native-learning-review',lib('codeswitch-desktop','native_activity::learning_review::tests::')],
 ['native-process-evidence',lib('codeswitch-orchestrator','native_process_evidence::tests::')],
 ['learning-context',lib('codeswitch-orchestrator','learning_evaluation::tests::context_delivery::')],
 ['provider-submission',lib('codeswitch-orchestrator','connections::submission::tests::')],
 ['conversation-admission',lib('codeswitch-orchestrator','admission::conversation::tests::')],
 ['provider-failure',lib('codeswitch-desktop','direct_chat::provider::failure::')],
 ['claude-protocol',lib('codeswitch-desktop','direct_chat::provider::claude::')],
 ['scm-recovery',lib('codeswitch-desktop','native_activity::scm_recovery::')],
 ['reviewer-namespace',lib('codeswitch-storage','request_claims::reviewer_namespace::tests::')],
 ['reviewer-request-identities',lib('codeswitch-storage','request_claims::reviewer::tests::')],
 ['request-census-point',lib('codeswitch-storage','request_claims::census_point::tests::')],
 ['request-census-range',lib('codeswitch-storage','request_claims::census_range::tests::')],
 ['request-publication',lib('codeswitch-storage','native_request_publication_census_joins_children_after_head_change_and_body_loss')],
 ['storage-append-intent',lib('codeswitch-storage','append_intent_census_reader_authenticates_native_recipe_expected_refs_and_missing_original')],
 ['storage-source-census',lib('codeswitch-storage','ordinary_archive::migration::census::tests::')],
 ['storage-physical-census',lib('codeswitch-storage','ordinary_archive::migration::census::physical::tests::')],
 ['desktop-source-census',lib('codeswitch-desktop','direct_chat::archive_codec::domain_backfill::driver::source_tests::')],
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
