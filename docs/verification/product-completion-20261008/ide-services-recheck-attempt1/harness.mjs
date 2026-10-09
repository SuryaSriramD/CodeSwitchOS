import {mkdir,readFile,writeFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {sourceSnapshot,unchanged} from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/release-evidence.mjs';
import {runCommand} from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/qualification-run.mjs';
const root='/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const output=`${root}/docs/verification/product-completion-20261008/ide-services-recheck-attempt1`;
await mkdir(output);
const source=await sourceSnapshot(root);await writeFile(`${output}/source-before.json`,JSON.stringify(source,null,2)+'\n');
await writeFile(`${output}/harness.mjs`,await readFile(new URL(import.meta.url)));
const command=['pnpm','test:ide-services'];const startedAt=new Date().toISOString();
await writeFile(`${output}/check.started.json`,JSON.stringify({startedAt,command},null,2)+'\n');
const result=await runCommand(command,{root,logPath:`${output}/check.log`});
const bytes=await readFile(`${output}/check.log`);const after=await sourceSnapshot(root);
let sourceStable=true,sourceError;try{unchanged(source,after);}catch(e){sourceStable=false;sourceError=e.message;}
await writeFile(`${output}/source-after.json`,JSON.stringify(after,null,2)+'\n');
const record={command,startedAt,finishedAt:new Date().toISOString(),...result,status:result.exitCode===0&&sourceStable?'passed':'failed',sourceStable,sourceError,logSha256:createHash('sha256').update(bytes).digest('hex')};
await writeFile(`${output}/result.json`,JSON.stringify(record,null,2)+'\n');process.stdout.write(JSON.stringify(record)+'\n');process.exitCode=record.status==='passed'?0:1;
