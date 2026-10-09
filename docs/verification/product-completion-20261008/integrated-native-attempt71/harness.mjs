import { mkdir, writeFile, readFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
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
const suites=[
 ['format',native('fmt','--all','--','--check')],
 ['typecheck',['pnpm','typecheck']],
 ['frontend-history',['pnpm','--filter','@codeswitchos/desktop','exec','vitest','run','src/direct-chat-history.test.ts','src/direct-chat-operation-view.test.ts','src/direct-chat-owner.test.ts','src/DirectConversation.test.tsx','--maxWorkers=1']],
 ['packaging',['pnpm','test:packaging']],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['storage',native('test','-p','codeswitch-storage','--offline','--locked','--','--test-threads=1')],
 ['native-ownership',native('test','-p','codeswitch-orchestrator','--lib','execution::direct_chat::history_ownership','--offline','--locked','--','--test-threads=1')],
 ['ordinary-history',native('test','-p','codeswitch-orchestrator','--lib','ordinary_history::','--offline','--locked','--','--test-threads=1')],
 ['scm-census',native('test','-p','codeswitch-orchestrator','--lib','source_control::reservations::tests','--offline','--locked','--','--test-threads=1')],
 ['application-census',native('test','-p','codeswitch-orchestrator','--lib','execution::application::census::tests','--offline','--locked','--','--test-threads=1')],
 ['check-census',native('test','-p','codeswitch-orchestrator','--lib','census_tests','--offline','--locked','--','--test-threads=1')],
 ['outbox',native('test','-p','codeswitch-orchestrator','--lib','chat_evidence_outbox::','--offline','--locked','--','--test-threads=1')],
 ['release-update',native('test','-p','codeswitch-orchestrator','--lib','release_update::','--offline','--locked','--','--test-threads=1')],
 ['experiment-custody',native('test','-p','codeswitch-orchestrator','--lib','experiment_workspace::native::tests::retained_application_lease','--offline','--locked','--','--test-threads=1')],
 ['desktop-custody',native('test','-p','codeswitch-desktop','--lib','application_lock::tests','--offline','--locked','--','--test-threads=1')],
 ['runner',native('test','-p','codeswitch-runner','--lib','--offline','--locked','--','--test-threads=1')],
 ['desktop-chat',native('test','-p','codeswitch-desktop','--lib','direct_chat::','--offline','--locked','--','--test-threads=1')]
];
const selected=process.argv[3];
const suite=selected==='copies-originals'?[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['creation',native('test','-p','codeswitch-storage','--lib','creation::tests','--offline','--locked','--','--test-threads=1')],
 ['storage',native('test','-p','codeswitch-storage','--offline','--locked','--','--test-threads=1')],
 ['agent-copy',native('test','-p','codeswitch-workspace','--lib','agent_copy::','--offline','--locked','--','--test-threads=1')],
 ['working-copy',native('test','-p','codeswitch-orchestrator','--lib','working_copy::','--offline','--locked','--','--test-threads=1')],
 ['workspace-jobs',native('test','-p','codeswitch-orchestrator','--lib','workspace_jobs::','--offline','--locked','--','--test-threads=1')],
 ['release-update',native('test','-p','codeswitch-orchestrator','--lib','release_update::','--offline','--locked','--','--test-threads=1')],
 ['providers',native('test','-p','codeswitch-providers','--offline','--locked','--','--test-threads=1')],
 ['native-activity',native('test','-p','codeswitch-desktop','--lib','native_activity','--offline','--locked','--','--test-threads=1')],
 ['workspace-executor',native('test','-p','codeswitch-desktop','--lib','workspace_executor::','--offline','--locked','--','--test-threads=1')],
 ['workspace-dependencies',native('test','-p','codeswitch-desktop','--lib','workspace_dependencies::','--offline','--locked','--','--test-threads=1')],
 ['worker-dispatch',native('test','-p','codeswitch-desktop','--lib','worker_dispatch::','--offline','--locked','--','--test-threads=1')],
 ['desktop-chat',native('test','-p','codeswitch-desktop','--lib','direct_chat::','--offline','--locked','--','--test-threads=1')]
]:selected==='owner-recovery'?[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['storage',native('test','-p','codeswitch-storage','--offline','--locked','--','--test-threads=1')],
 ['project-lifecycle',native('test','-p','codeswitch-orchestrator','--lib','project_lifecycle::','--offline','--locked','--','--test-threads=1')],
 ['providers',native('test','-p','codeswitch-providers','--offline','--locked','--','--test-threads=1')],
 ['ordinary-history',native('test','-p','codeswitch-orchestrator','--lib','ordinary_history::','--offline','--locked','--','--test-threads=1')],
 ['startup',native('test','-p','codeswitch-desktop','--lib','startup::','--offline','--locked','--','--test-threads=1')],
 ['native-activity',native('test','-p','codeswitch-desktop','--lib','native_activity','--offline','--locked','--','--test-threads=1')],
 ['supervisor-dispatch',native('test','-p','codeswitch-desktop','--lib','supervisor_dispatch::','--offline','--locked','--','--test-threads=1')],
 ['release-update-broker',native('test','-p','codeswitch-desktop','--lib','release_update_broker::','--offline','--locked','--','--test-threads=1')],
 ['release-update',native('test','-p','codeswitch-orchestrator','--lib','release_update::','--offline','--locked','--','--test-threads=1')],
 ['desktop-chat',native('test','-p','codeswitch-desktop','--lib','direct_chat::','--offline','--locked','--','--test-threads=1')]
]:selected==='gateway'?[
 ['gateway',native('test','-p','codeswitch-orchestrator','--lib','admission::conversation::egress::responses::','--offline','--locked','--','--test-threads=1')]
]:selected==='lifecycle-repair'?[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['runner-egress-v2-process',native('test','-p','codeswitch-runner','--test','egress_canary_v2','--offline','--locked','--','--test-threads=1')],
 ['desktop-auxiliary-origins',native('test','-p','codeswitch-desktop','--lib','archive_codec::auxiliary_origins::','--offline','--locked','--','--test-threads=1')],
 ['gateway',native('test','-p','codeswitch-orchestrator','--lib','admission::conversation::egress::responses::','--offline','--locked','--','--test-threads=1')],
 ['providers',native('test','-p','codeswitch-providers','--offline','--locked','--','--test-threads=1')],
 ['ordinary-history',native('test','-p','codeswitch-orchestrator','--lib','ordinary_history::','--offline','--locked','--','--test-threads=1')],
 ['runner-library',native('test','-p','codeswitch-runner','--lib','--offline','--locked','--','--test-threads=1')],
 ['storage',native('test','-p','codeswitch-storage','--offline','--locked','--','--test-threads=1')],
 ['execution',native('test','-p','codeswitch-orchestrator','--lib','execution::','--offline','--locked','--','--test-threads=1')],
 ['copy-lifecycle',native('test','-p','codeswitch-orchestrator','--lib','working_copy::lifecycle_tests','--offline','--locked','--','--test-threads=1')],
 ['project-lifecycle',native('test','-p','codeswitch-orchestrator','--lib','project_lifecycle::','--offline','--locked','--','--test-threads=1')],
 ['workspace',native('test','-p','codeswitch-workspace','--offline','--locked','--','--test-threads=1')],
 ['validation-workspace',native('test','-p','codeswitch-orchestrator','--lib','worker_artifact::tests::validation_workspace::','--offline','--locked','--','--test-threads=1')],
 ['learning-evaluation',native('test','-p','codeswitch-orchestrator','--lib','learning_evaluation::','--offline','--locked','--','--test-threads=1')],
 ['release-update',native('test','-p','codeswitch-orchestrator','--lib','release_update::','--offline','--locked','--','--test-threads=1')],
 ['native-activity',native('test','-p','codeswitch-desktop','--lib','native_activity','--offline','--locked','--','--test-threads=1')],
 ['desktop-chat',native('test','-p','codeswitch-desktop','--lib','direct_chat::','--offline','--locked','--','--test-threads=1')]
]:selected==='learning-repair'?[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['helper-stop-diagnostic',native('test','-p','codeswitch-desktop','--lib','direct_chat::tests::proposals_launch_once_and_parent_stop_cancels_only_its_helpers','--offline','--locked','--','--test-threads=1')],
 ['pre-ack-stop',native('test','-p','codeswitch-desktop','--lib','codex_stop_before_original_turn_ack_keeps_uncertain_writer_and_never_replays','--offline','--locked','--','--test-threads=1')],
 ['gateway',native('test','-p','codeswitch-orchestrator','--lib','ordinary_egress::responses::','--offline','--locked','--','--test-threads=1')],
 ['native-activity',native('test','-p','codeswitch-desktop','--lib','native_activity','--offline','--locked','--','--test-threads=1')],
 ['learning',native('test','-p','codeswitch-orchestrator','--lib','learning::','--offline','--locked','--','--test-threads=1')],
 ['learning-evaluation',native('test','-p','codeswitch-orchestrator','--lib','learning_evaluation::','--offline','--locked','--','--test-threads=1')],
 ['native-check-evidence',native('test','-p','codeswitch-orchestrator','--lib','integration_workspace::checks::evidence_tests','--offline','--locked','--','--test-threads=1')],
 ['storage',native('test','-p','codeswitch-storage','--offline','--locked','--','--test-threads=1')],
 ['ordinary-history',native('test','-p','codeswitch-orchestrator','--lib','ordinary_history::','--offline','--locked','--','--test-threads=1')],
 ['execution',native('test','-p','codeswitch-orchestrator','--lib','execution::','--offline','--locked','--','--test-threads=1')],
 ['release-update',native('test','-p','codeswitch-orchestrator','--lib','release_update::','--offline','--locked','--','--test-threads=1')],
 ['providers',native('test','-p','codeswitch-providers','--offline','--locked','--','--test-threads=1')],
 ['runner-egress-v2',native('test','-p','codeswitch-runner','--lib','egress_canary_v2::tests','--offline','--locked','--','--test-threads=1')],
 ['runner-egress-v2-process',native('test','-p','codeswitch-runner','--test','egress_canary_v2','--offline','--locked','--','--test-threads=1')],
 ['workbench',native('test','-p','codeswitch-desktop','--lib','ide_workspace::','--offline','--locked','--','--test-threads=1')],
 ['desktop-archive',native('test','-p','codeswitch-desktop','--lib','direct_chat::archive_codec::','--offline','--locked','--','--test-threads=1')]
]:selected==='compile'?[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')]

]:selected==='native-controls'?[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['learning',native('test','-p','codeswitch-orchestrator','--lib','learning::','--offline','--locked','--','--test-threads=1')],
 ['learning-evaluation',native('test','-p','codeswitch-orchestrator','--lib','learning_evaluation::','--offline','--locked','--','--test-threads=1')],
 ['execution',native('test','-p','codeswitch-orchestrator','--lib','execution::','--offline','--locked','--','--test-threads=1')],
 ['ordinary-history',native('test','-p','codeswitch-orchestrator','--lib','ordinary_history::','--offline','--locked','--','--test-threads=1')],
 ['providers',native('test','-p','codeswitch-providers','--offline','--locked','--','--test-threads=1')],
 ['workspace',native('test','-p','codeswitch-workspace','--lib','--offline','--locked','--','--test-threads=1')],
 ['runner-egress-v2',native('test','-p','codeswitch-runner','--lib','egress_canary_v2::tests','--offline','--locked','--','--test-threads=1')],
 ['runner-owned-ipv4',native('test','-p','codeswitch-runner','--lib','egress_owned_ipv4::tests','--offline','--locked','--','--test-threads=1')],
 ['runner-egress-v2-process',native('test','-p','codeswitch-runner','--test','egress_canary_v2','--offline','--locked','--','--test-threads=1')],
 ['native-activity',native('test','-p','codeswitch-desktop','--lib','native_activity','--offline','--locked','--','--test-threads=1')],
 ['workbench',native('test','-p','codeswitch-desktop','--lib','ide_workspace::','--offline','--locked','--','--test-threads=1')],
 ['source-control',native('test','-p','codeswitch-desktop','--lib','source_control::','--offline','--locked','--','--test-threads=1')],
 ['desktop-chat',native('test','-p','codeswitch-desktop','--lib','direct_chat::','--offline','--locked','--','--test-threads=1')]
]:selected==='export-repair'?[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['storage',native('test','-p','codeswitch-storage','--offline','--locked','--','--test-threads=1')],
 ['ordinary-history',native('test','-p','codeswitch-orchestrator','--lib','ordinary_history::','--offline','--locked','--','--test-threads=1')],
 ['learning',native('test','-p','codeswitch-orchestrator','--lib','learning::','--offline','--locked','--','--test-threads=1')],
 ['chat-export',native('test','-p','codeswitch-orchestrator','--lib','chat_export::','--offline','--locked','--','--test-threads=1')],
 ['native-check-evidence',native('test','-p','codeswitch-orchestrator','--lib','integration_workspace::checks::evidence_tests','--offline','--locked','--','--test-threads=1')],
 ['git-launch-observation',native('test','-p','codeswitch-workspace','--lib','source_control::launch_observation::tests','--offline','--locked','--','--test-threads=1')],
 ['native-activity',native('test','-p','codeswitch-desktop','--lib','native_activity','--offline','--locked','--','--test-threads=1')],
 ['workbench',native('test','-p','codeswitch-desktop','--lib','ide_workspace::','--offline','--locked','--','--test-threads=1')],
 ['source-control',native('test','-p','codeswitch-desktop','--lib','source_control::','--offline','--locked','--','--test-threads=1')],
 ['supervisor-dispatch',native('test','-p','codeswitch-desktop','--lib','supervisor_dispatch::','--offline','--locked','--','--test-threads=1')],
 ['desktop-export',native('test','-p','codeswitch-desktop','--lib','chat_export::','--offline','--locked','--','--test-threads=1')]
]:selected==='exports-backfill'?[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['storage',native('test','-p','codeswitch-storage','--offline','--locked','--','--test-threads=1')],
 ['execution',native('test','-p','codeswitch-orchestrator','--lib','execution::','--offline','--locked','--','--test-threads=1')],
 ['ordinary-history',native('test','-p','codeswitch-orchestrator','--lib','ordinary_history::','--offline','--locked','--','--test-threads=1')],
 ['chat-export',native('test','-p','codeswitch-orchestrator','--lib','chat_export::','--offline','--locked','--','--test-threads=1')],
 ['native-check-evidence',native('test','-p','codeswitch-orchestrator','--lib','integration_workspace::checks::evidence_tests','--offline','--locked','--','--test-threads=1')],
 ['file-operations',native('test','-p','codeswitch-orchestrator','--lib','file_operations::','--offline','--locked','--','--test-threads=1')],
 ['providers',native('test','-p','codeswitch-providers','--offline','--locked','--','--test-threads=1')],
 ['native-activity',native('test','-p','codeswitch-desktop','--lib','native_activity','--offline','--locked','--','--test-threads=1')],
 ['workbench',native('test','-p','codeswitch-desktop','--lib','ide_workspace::','--offline','--locked','--','--test-threads=1')],
 ['source-control',native('test','-p','codeswitch-desktop','--lib','source_control::','--offline','--locked','--','--test-threads=1')],
 ['worker-dispatch',native('test','-p','codeswitch-desktop','--lib','worker_dispatch::','--offline','--locked','--','--test-threads=1')],
 ['supervisor-dispatch',native('test','-p','codeswitch-desktop','--lib','supervisor_dispatch::','--offline','--locked','--','--test-threads=1')],
 ['inbox',native('test','-p','codeswitch-desktop','--lib','inbox_ingestion::','--offline','--locked','--','--test-threads=1')],
 ['startup',native('test','-p','codeswitch-desktop','--lib','startup::','--offline','--locked','--','--test-threads=1')],
 ['recovery',native('test','-p','codeswitch-desktop','--lib','recovery::','--offline','--locked','--','--test-threads=1')],
 ['desktop-export',native('test','-p','codeswitch-desktop','--lib','chat_export::','--offline','--locked','--','--test-threads=1')],
 ['desktop-chat',native('test','-p','codeswitch-desktop','--lib','direct_chat::','--offline','--locked','--','--test-threads=1')]
]:selected==='file-activity'?[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['storage',native('test','-p','codeswitch-storage','--offline','--locked','--','--test-threads=1')],
 ['execution',native('test','-p','codeswitch-orchestrator','--lib','execution::','--offline','--locked','--','--test-threads=1')],
 ['file-operations',native('test','-p','codeswitch-orchestrator','--lib','file_operations::','--offline','--locked','--','--test-threads=1')],
 ['native-activity',native('test','-p','codeswitch-desktop','--lib','native_activity','--offline','--locked','--','--test-threads=1')],
 ['startup',native('test','-p','codeswitch-desktop','--lib','startup::','--offline','--locked','--','--test-threads=1')],
 ['recovery',native('test','-p','codeswitch-desktop','--lib','recovery::','--offline','--locked','--','--test-threads=1')],
 ['desktop-chat',native('test','-p','codeswitch-desktop','--lib','direct_chat::','--offline','--locked','--','--test-threads=1')]
]:selected==='continuity'?[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['storage',native('test','-p','codeswitch-storage','--offline','--locked','--','--test-threads=1')],
 ['execution',native('test','-p','codeswitch-orchestrator','--lib','execution::','--offline','--locked','--','--test-threads=1')],
 ['ordinary-history',native('test','-p','codeswitch-orchestrator','--lib','ordinary_history::','--offline','--locked','--','--test-threads=1')],
 ['project-activity',native('test','-p','codeswitch-orchestrator','--lib','project_activity::','--offline','--locked','--','--test-threads=1')],
 ['baseline-lifecycle',native('test','-p','codeswitch-orchestrator','--lib','working_copy::lifecycle_tests','--offline','--locked','--','--test-threads=1')],
 ['native-check-evidence',native('test','-p','codeswitch-orchestrator','--lib','integration_workspace::checks::evidence_tests','--offline','--locked','--','--test-threads=1')],
 ['native-check-outcomes',native('test','-p','codeswitch-orchestrator','--lib','integration::checks::outcome_tests','--offline','--locked','--','--test-threads=1')],
 ['worker-confirmation',native('test','-p','codeswitch-orchestrator','--lib','worker_request::tests::complete_job_producer_native_confirmation_path_writes_exactly_one_synthetic_turn','--offline','--locked','--','--test-threads=1')],
 ['release-update',native('test','-p','codeswitch-orchestrator','--lib','release_update::','--offline','--locked','--','--test-threads=1')],
 ['desktop-chat',native('test','-p','codeswitch-desktop','--lib','direct_chat::','--offline','--locked','--','--test-threads=1')]
]:selected==='repair'?[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['domain-origins',native('test','-p','codeswitch-storage','--lib','ordinary_archive::publication::domain_origins::','--offline','--locked','--','--test-threads=1')],
 ['ordinary-history',native('test','-p','codeswitch-orchestrator','--lib','ordinary_history::','--offline','--locked','--','--test-threads=1')],
 ['desktop-chat',native('test','-p','codeswitch-desktop','--lib','direct_chat::','--offline','--locked','--','--test-threads=1')]
]:selected==='workspace-tests'?[
 ['workspace',native('test','--workspace','--no-fail-fast','--offline','--locked','--','--test-threads=1')]
]:selected==='workspace'?[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['workspace',native('test','--workspace','--no-fail-fast','--offline','--locked','--','--test-threads=1')]
]:selected==='backup'?[
 ['format',native('fmt','--all','--','--check')],
 ['clippy',native('clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings')],
 ['backup',native('test','-p','codeswitch-storage','--lib','backup::','--offline','--locked','--','--test-threads=1')]
]:selected==='native'?suites.filter(([name])=>!['typecheck','frontend-history','packaging'].includes(name)):selected==='archive'?suites.filter(([name])=>['format','clippy','ordinary-history','release-update','desktop-chat'].includes(name)):suites;
await writeFile(`${output}/harness.mjs`,await readFile(new URL(import.meta.url)));
const outcomes=[];
for(const [name,command] of suite){
 const startedAt=new Date().toISOString();const start=process.hrtime.bigint();
 await writeFile(`${output}/${name}.started.json`,JSON.stringify({command,startedAt,launch:'caffeinate -i; temporary idle sleep inhibition only'},null,2)+'\n');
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
