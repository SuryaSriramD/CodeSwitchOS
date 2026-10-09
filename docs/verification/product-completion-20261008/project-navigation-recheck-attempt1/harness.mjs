import {mkdir,readFile,writeFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {sourceSnapshot,unchanged} from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/release-evidence.mjs';
import {runCommand} from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/qualification-run.mjs';
const root='/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const output=`${root}/docs/verification/product-completion-20261008/project-navigation-recheck-attempt1`;
for (;;) {
 let prior; try { prior=JSON.parse(await readFile(`${root}/docs/verification/product-completion-20261008/integrated-frontend-attempt13/result.json`,'utf8')); } catch(e) { if(e.code!=='ENOENT')throw e; }
 if(prior) break;
 await new Promise(r=>setTimeout(r,1000));
}
await mkdir(output);
const source=await sourceSnapshot(root);await writeFile(`${output}/source-before.json`,JSON.stringify(source,null,2)+'\n');
await writeFile(`${output}/harness.mjs`,await readFile(new URL(import.meta.url)));
const suite=[['project-navigation',['pnpm','--filter','@codeswitchos/desktop','exec','vitest','run','src/AppProjects.test.tsx']],['ide-services',['pnpm','test:ide-services']],['production-build',['pnpm','build']]];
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
