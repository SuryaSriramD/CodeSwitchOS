import {mkdir,readFile,writeFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {sourceSnapshot,unchanged} from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/release-evidence.mjs';
import {runCommand} from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/qualification-run.mjs';
const root='/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const output=`${root}/docs/verification/product-completion-20261008/skills-evidence-frontend-attempt14`;
await mkdir(output);
const source=await sourceSnapshot(root);await writeFile(`${output}/source-before.json`,JSON.stringify(source,null,2)+'\n');
await writeFile(`${output}/harness.mjs`,await readFile(new URL(import.meta.url)));
const suite=[['typecheck',['pnpm','typecheck']],['skills-evidence',['pnpm','--filter','@codeswitchos/desktop','exec','vitest','run','src/SkillsHubSave.test.tsx','src/SkillsHub.test.tsx','src/skills-hub-api.test.ts','src/skills-hub-validation.test.ts','src/CheckpointSearch.test.tsx','src/CheckpointSearchExport.test.tsx','src/CheckpointArchiveExport.test.tsx','src/ChatArchiveExport.test.tsx','src/checkpoint-search-api.test.ts','src/ReleasePreparationPanel.test.tsx','src/ReleaseDownloadPanel.test.tsx','src/release-download-api.test.ts']]];
const outcomes=[];
for(const [name,command] of suite){
 const startedAt=new Date().toISOString();await writeFile(`${output}/${name}.started.json`,JSON.stringify({command,startedAt},null,2)+'\n');
 const result=await runCommand(command,{root,logPath:`${output}/${name}.log`});const bytes=await readFile(`${output}/${name}.log`);
 outcomes.push({name,command,startedAt,finishedAt:new Date().toISOString(),...result,status:result.exitCode===0?'passed':'failed',logSha256:createHash('sha256').update(bytes).digest('hex')});
}
const after=await sourceSnapshot(root);let sourceStable=true,sourceError;try{unchanged(source,after);}catch(e){sourceStable=false;sourceError=e.message;}
await writeFile(`${output}/source-after.json`,JSON.stringify(after,null,2)+'\n');
const result={status:sourceStable&&outcomes.every(r=>r.status==='passed')?'passed':'failed',sourceStable,sourceError,outcomes};
await writeFile(`${output}/result.json`,JSON.stringify(result,null,2)+'\n');process.stdout.write(JSON.stringify(result)+'\n');process.exitCode=result.status==='passed'?0:1;
