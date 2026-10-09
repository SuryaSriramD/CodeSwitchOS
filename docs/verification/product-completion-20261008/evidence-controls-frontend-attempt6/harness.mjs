import {mkdir,readFile,writeFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {sourceSnapshot,unchanged} from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/release-evidence.mjs';
import {runCommand} from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/qualification-run.mjs';
const root='/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const name=process.argv[2];if(!/^evidence-controls-frontend-attempt\d+$/.test(name??''))throw Error('fresh named attempt required');
const output=`${root}/docs/verification/product-completion-20261008/${name}`;await mkdir(output);
const source=await sourceSnapshot(root);await writeFile(`${output}/source-before.json`,JSON.stringify(source,null,2)+'\n');
await writeFile(`${output}/harness.mjs`,await readFile(new URL(import.meta.url)));
const files=['src/native-check-evidence-validation.test.ts','src/NativeCheckEvidence.test.tsx','src/direct-chat-operation-view.test.ts','src/direct-chat-original-stop.test.ts','src/direct-chat-owner.test.ts','src/direct-chat-history.test.ts','src/DirectConversation.test.tsx','src/ImportedHistoryContext.test.tsx'];
const selectedFiles=process.argv[3]==='learning-native'?['src/learning-native-evidence.test.tsx','src/learning-validation.test.ts','src/learning-wire.test.ts','src/LearningProposals.test.tsx','src/ChatArchive.test.tsx','src/FileEvidence.test.tsx','src/NativeCheckEvidence.test.tsx','src/NativeProcessEvidence.test.tsx','src/ImportedHistoryContext.test.tsx']:process.argv[3]==='project-export'?['src/chat-export-validation.test.ts','src/ChatArchiveExport.test.tsx','src/ImportedHistoryContext.test.tsx']:process.argv[3]==='history-repair'?['src/direct-chat-history.test.ts']:process.argv[3]==='file-evidence'?['src/file-evidence-validation.test.ts','src/FileEvidence.test.tsx','src/ImportedHistoryContext.test.tsx']:files;
const suites=[['typecheck',['pnpm','typecheck']],['focused-ui',['pnpm','--filter','@codeswitchos/desktop','exec','vitest','run',...selectedFiles,'--maxWorkers=1']]];
if(process.argv[3]==='learning-native')suites.push(['release-candidate',['node','--test','scripts/release-candidate.test.mjs']]);
const outcomes=[];
for(const [name,command] of suites){
 const startedAt=new Date().toISOString();await writeFile(`${output}/${name}.started.json`,JSON.stringify({startedAt,command},null,2)+'\n');
 const result=await runCommand(command,{root,logPath:`${output}/${name}.log`});const log=await readFile(`${output}/${name}.log`);
 const record={name,command,startedAt,finishedAt:new Date().toISOString(),...result,status:result.exitCode===0?'passed':'failed',logSha256:createHash('sha256').update(log).digest('hex')};
 outcomes.push(record);await writeFile(`${output}/${name}.result.json`,JSON.stringify(record,null,2)+'\n');process.stdout.write(`${name}: ${record.status}\n`);
 if(record.status!=='passed')break;
}
const after=await sourceSnapshot(root);let sourceStable=true,sourceError;try{unchanged(source,after);}catch(e){sourceStable=false;sourceError=e.message;}
const result={status:sourceStable&&outcomes.length===suites.length&&outcomes.every(r=>r.status==='passed')?'passed':'failed',sourceStable,sourceError,outcomes,notRun:suites.slice(outcomes.length).map(([n])=>n)};
await writeFile(`${output}/source-after.json`,JSON.stringify(after,null,2)+'\n');await writeFile(`${output}/result.json`,JSON.stringify(result,null,2)+'\n');process.exitCode=result.status==='passed'?0:1;
