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
 ['fresh-bootstrap',lib('codeswitch-storage','ordinary_archive::migration::fresh_bootstrap::tests',['--nocapture'])],
 ['namespace-originals',lib('codeswitch-storage','namespace_initialization::',['--nocapture'])],
 ['canonical-output',lib('codeswitch-storage','canonical_chat_evidence::',['--nocapture'])],
 ['reviewer-import',lib('codeswitch-storage','request_claims::reviewer_namespace::import::tests',['--nocapture'])],
 ['continuity-admission',lib('codeswitch-storage','commit_engine::execution_receipts::admission::tests',['--nocapture'])],
 ['continuity-witness',lib('codeswitch-storage','exact_command_witness_lookup_does_not_confuse_an_older_mutable_head_with_new_original',['--nocapture'])],
 ['commit-observer',native('test','-p','codeswitch-storage','--lib','observer_compatibility_and_post_commit_errors_preserve_durable_receipts','--features','fault-injection','--offline','--locked','--','--test-threads=1','--nocapture')],
 ['backup-live-formats',lib('codeswitch-storage','backup::live_source::tests',['--nocapture'])],
 ['evidence-date-bounds',lib('codeswitch-storage','evidence_search_dates::',['--nocapture'])],
 ['evidence-date-ranking',lib('codeswitch-storage','recording_dates_precede',['--nocapture'])],
 ['native-startup-custody',lib('codeswitch-desktop','native_activity::startup_worker::tests',['--nocapture'])],
 ['desktop-archive-evaluation',lib('codeswitch-desktop','direct_chat::archive_codec::evaluation::',['--nocapture'])],
 ['desktop-output-parser',lib('codeswitch-desktop','direct_chat::archive_codec::output::tests::',['--nocapture'])],
 ['desktop-archive-worker',lib('codeswitch-desktop','direct_chat::archive_codec::pending::worker::tests::',['--nocapture'])],
 ['desktop-codex-items',lib('codeswitch-desktop','direct_chat::provider::codex_item::tests::',['--nocapture'])],
 ['desktop-release-workers',lib('codeswitch-desktop','release_update_broker::',['--nocapture'])],
 ['desktop-evaluation-controls',lib('codeswitch-desktop','direct_chat::archive_codec::store_fixture::evaluation_controls_joined_tests',['--nocapture'])],
 ['desktop-history-custody',lib('codeswitch-desktop','native_activity::external_history::',['--nocapture'])],
 ['desktop-publication',lib('codeswitch-desktop','native_activity::github_publication_workflow::',['--nocapture'])],
 ['desktop-memory-custody',lib('codeswitch-desktop','native_activity::learning_memory::tests',['--nocapture'])],
 ['memory-controls',lib('codeswitch-orchestrator','learning_evaluation::tests::memory_controls',['--nocapture'])],
 ['memory-context-delivery',lib('codeswitch-orchestrator','learning_evaluation::tests::context_delivery',['--nocapture'])],
 ['codex-stop',lib('codeswitch-desktop','direct_chat::tests::codex_stop_tests::',['--nocapture'])],
 ['ordinary-output',lib('codeswitch-orchestrator','ordinary_history::append::send_origin::startup::',['--nocapture'])],
 ['ordinary-recovery-reads',lib('codeswitch-orchestrator','ordinary_history::reads::tests',['--nocapture'])],
 ['admission-profile',lib('codeswitch-orchestrator','admission::conversation::tests',['--nocapture'])],
 ['scm-reservations',lib('codeswitch-orchestrator','source_control::reservations::tests',['--nocapture'])],
 ['publication',lib('codeswitch-orchestrator','external_connections::publication',['--nocapture'])],
 ['release-compatibility',lib('codeswitch-orchestrator','release_update::compatibility::',['--nocapture'])],
 ['release-backup-inputs',lib('codeswitch-orchestrator','release_update::bundle::preservation::inputs::',['--nocapture'])],
 ['release-identity',lib('codeswitch-orchestrator','release_update::installed_identity_resource::',['--nocapture'])],
 ['plan-inventory',native('test','-p','codeswitch-orchestrator','--test','plans','inventory::','--offline','--locked','--','--test-threads=1','--nocapture')],
 ['capture-inventory',native('test','-p','codeswitch-orchestrator','--test','capture_archive','inventory::','--offline','--locked','--','--test-threads=1','--nocapture')],
 ['observation-inventory',native('test','-p','codeswitch-orchestrator','--test','workspace_observation','inventory::','--offline','--locked','--','--test-threads=1','--nocapture')],
 ['native-clean-baseline',lib('codeswitch-workspace','source_control::native_read::publication::tests',['--nocapture'])],
 ['issue-task-grants',lib('codeswitch-orchestrator','external_connections::grant::tests',['--nocapture'])],
 ['desktop-issue-task',lib('codeswitch-desktop','native_activity::github_issue_task::',['--nocapture'])],
 ['desktop-broker-joins',lib('codeswitch-desktop','native_activity::external_broker::',['--nocapture'])],
 ['desktop-read-consent',lib('codeswitch-desktop','native_activity::external_grant::',['--nocapture'])],
 ['desktop-publication-consent',lib('codeswitch-desktop','native_activity::github_publication_grant::',['--nocapture'])],
 ['desktop-output-codec',lib('codeswitch-desktop','direct_chat::archive_codec::output_codec::',['--nocapture'])],
 ['memory-export',lib('codeswitch-orchestrator','learning_evaluation::tests::memory_export',['--nocapture'])],
 ['portable-export',lib('codeswitch-orchestrator','chat_export::tests',['--nocapture'])],
 ['desktop-export-checkpoint-memory',lib('codeswitch-desktop','chat_export::writer::checkpoints::tests',['--nocapture'])],
 ['working-copy-materialization',lib('codeswitch-orchestrator','working_copy::materialization::tests',['--nocapture'])],
 ['working-copy-lifecycle',lib('codeswitch-orchestrator','working_copy::lifecycle_tests',['--nocapture'])],
 ['reviewer-reservation',lib('codeswitch-storage','request_claims::reviewer_reservation::',['--nocapture'])],
 ['provider-connection-ownership',lib('codeswitch-orchestrator','connections::ownership_tests::',['--nocapture'])],
 ['qualification-originals',lib('codeswitch-storage','execution_receipts::qualification::tests',['--nocapture'])],
 ['qualification-current',lib('codeswitch-storage','qualification_current',['--nocapture'])],
 ['qualification-current-revocation',lib('codeswitch-storage','valid_old_public_qualification_cannot_hide_protected_revocation',['--nocapture'])],
 ['qualification-orchestration',lib('codeswitch-orchestrator','qualification::tests',['--nocapture'])],
 ['qualification-supervisor',lib('codeswitch-orchestrator','qualification::supervisor_tests',['--nocapture'])],
 ['qualification-desktop',lib('codeswitch-orchestrator','qualification_desktop::tests',['--nocapture'])],
 ['provider-current-activation',lib('codeswitch-storage','namespace_initialization::provider_connections::tests::',['--nocapture'])],
 ['provider-fresh-activation',lib('codeswitch-storage','namespace_initialization::provider_connections::fresh::tests::',['--nocapture'])],
 ['memory-admission-combinations',lib('codeswitch-storage','namespace_initialization::memory::tests::',['--nocapture'])],
 ['reviewer-protocol10',lib('codeswitch-runner','reviewer_v10_has_distinct_originals_no_writer_identity_and_fixed_deadline',['--nocapture'])],
 ['reviewer-session',lib('codeswitch-providers','session::reviewer::tests',['--nocapture'])],
 ['reviewer-submission-history',lib('codeswitch-storage','execution_receipts::learning_review::submission_tests',['--nocapture'])],
 ['reviewer-native-original',lib('codeswitch-orchestrator','learning_review::native::tests',['--nocapture'])],
 ['reviewer-native-results',lib('codeswitch-orchestrator','learning_review::native_result::tests',['--nocapture'])],
 ['reviewer-native-transport',native('test','-p','codeswitch-orchestrator','--test','native_transport','reviewer::','--offline','--locked','--','--test-threads=1','--nocapture')],
 ['external-dns-protocol11',lib('codeswitch-runner','external_dns::tests',['--nocapture'])],
 ['external-dns-original',lib('codeswitch-orchestrator','external_connections::dns::tests',['--nocapture'])],
 ['provider-current-consumers',lib('codeswitch-orchestrator','connections::current::tests',['--nocapture'])],
 ['provider-submission',lib('codeswitch-orchestrator','provider_submission::tests',['--nocapture'])],
 ['admission-initialization',lib('codeswitch-orchestrator','admission::initialization::tests',['--nocapture'])],
 ['desktop-provider-startup',lib('codeswitch-desktop','startup::provider_connections::tests',['--nocapture'])],
 ['desktop-admission-startup',lib('codeswitch-desktop','startup::admission::tests',['--nocapture'])],
 ['desktop-provider-fixtures',lib('codeswitch-desktop','direct_chat::tests::',['--nocapture'])],
 ['desktop-archive-preparation',lib('codeswitch-desktop','direct_chat::archive_codec::preparation_tests',['--nocapture'])],
 ['desktop-archive-runtime',lib('codeswitch-desktop','direct_chat::archive_codec::runtime::tests',['--nocapture'])],
 ['desktop-archive-send',lib('codeswitch-desktop','direct_chat::archive_codec::pending::send_tests',['--nocapture'])],
 ['desktop-archive-controls',lib('codeswitch-desktop','direct_chat::archive_codec::controls::tests',['--nocapture'])],
 ['desktop-learning-review-custody',lib('codeswitch-desktop','native_activity::learning_review::tests',['--nocapture'])],
 ['desktop-publication-preview-custody',lib('codeswitch-desktop','native_activity::external_publication::tests',['--nocapture'])],
 ['reviewer-jobs',lib('codeswitch-orchestrator','learning_review::tests',['--nocapture'])],
 ['worker-requests',lib('codeswitch-orchestrator','worker_request::tests',['--nocapture'])],
 ['supervisor-instructions',lib('codeswitch-orchestrator','supervisor_instructions::tests',['--nocapture'])],
 ['connections-integration',native('test','-p','codeswitch-orchestrator','--test','connections','--offline','--locked','--','--test-threads=1','--nocapture')],
 ['admission-integration',native('test','-p','codeswitch-orchestrator','--test','admission','--offline','--locked','--','--test-threads=1','--nocapture')],
];
await writeFile(`${output}/harness.mjs`,await readFile(new URL(import.meta.url)));
const outcomes=[];
for(const [name,command] of suite){
 const startedAt=new Date().toISOString();const start=process.hrtime.bigint();
 await writeFile(`${output}/${name}.started.json`,JSON.stringify({command,startedAt,host:{loadAverage:loadavg(),freeMemoryBytes:freemem()},diagnosticEnvironment:{CODESWITCH_INTEGRATION_AUTH_TIMING:process.env.CODESWITCH_INTEGRATION_AUTH_TIMING??null,CODESWITCH_REQUEST_CLAIM_CRASH_TRIALS:null,CODESWITCH_REQUEST_CLAIM_CRASH_SEED:null},launch:'caffeinate -i; temporary idle sleep inhibition only'},null,2)+'\n');
 const result=await runCommand(command,{root,logPath:`${output}/${name}.log`});
 const bytes=await readFile(`${output}/${name}.log`);
 const record={name,command,startedAt,finishedAt:new Date().toISOString(),durationMs:Number((process.hrtime.bigint()-start)/1000000n),...result,sourceStable:null,status:result.exitCode===0?'passed':'failed',logSha256:createHash('sha256').update(bytes).digest('hex')};
 if(command[0]==='node' && command.includes('test') && ![...bytes.toString().matchAll(/test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed/g)].some(m=>Number(m[1])+Number(m[2])>0)){record.status='failed';record.selectionError='No executed native tests selected; not acceptance';}
 outcomes.push(record);await writeFile(`${output}/${name}.result.json`,JSON.stringify(record,null,2)+'\n');process.stdout.write(`${name}: ${record.status}\n`);
 if(record.status!=='passed' && (['format','clippy','capture-clippy'].includes(name) || (/error: could not compile/.test(bytes.toString()) && !/^test result: /m.test(bytes.toString()))))break;
}
const after=await sourceSnapshot(root);let stable=true;let sourceError;
try{unchanged(source,after);}catch(e){stable=false;sourceError=e.message;}
for(const r of outcomes){r.sourceStable=stable;r.sourceVerification='Frozen batch source snapshots before first command and after last; no source edits or Git mutations during execution.';if(!stable)r.status='failed';await writeFile(`${output}/${r.name}.result.json`,JSON.stringify(r,null,2)+'\n');}
const result={status:outcomes.length===suite.length&&outcomes.every(r=>r.status==='passed')?'passed':'failed',outcomes,notRun:suite.slice(outcomes.length).map(([n])=>n),...(sourceError?{sourceError}:{})};
await writeFile(`${output}/source-after.json`,JSON.stringify(after,null,2)+'\n');await writeFile(`${output}/result.json`,JSON.stringify(result,null,2)+'\n');process.exitCode=result.status==='passed'?0:1;
