import { mkdir, writeFile, readFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { sourceSnapshot, unchanged } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/release-evidence.mjs';
import { runCommand } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/qualification-run.mjs';
const root='/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const directory=process.argv[2];
if (!/^integrated-native-attempt\d+$/.test(directory??'')) throw Error('Fresh named attempt required');
process.env.RUSTUP_TOOLCHAIN='1.88.0';
process.env.CARGO_TARGET_DIR='/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/cargo-targets/bb476ba44205babd5604df5f/msrv-1.88.0';
const output=`${root}/docs/verification/product-completion-20261008/${directory}`;
await mkdir(output);
await writeFile(`${output}/environment.json`,JSON.stringify({RUSTUP_TOOLCHAIN:process.env.RUSTUP_TOOLCHAIN,CARGO_TARGET_DIR:process.env.CARGO_TARGET_DIR,scope:'Minimum compiler workspace/all-target compilation only; runtime and installed qualification remain separate.'},null,2)+'\n');
const source=await sourceSnapshot(root);
await writeFile(`${output}/source-before.json`,JSON.stringify(source,null,2)+'\n');
const native=(...args)=>['node','scripts/native.mjs','cargo',...args];
const suites=[
 ['rustc-version',['/Users/suryasriramduvvuri/.cargo/bin/rustc','--version','--verbose']],
 ['cargo-version',['/Users/suryasriramduvvuri/.cargo/bin/cargo','--version','--verbose']],
 ['msrv-workspace',native('check','--workspace','--all-targets','--offline','--locked')]
];
const suite=process.argv[3]==='native'?suites.filter(([name])=>name!=='frontend-operations'):suites;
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
 if(record.status!=='passed')break;
}
const after=await sourceSnapshot(root);let stable=true;let sourceError;
try{unchanged(source,after);}catch(e){stable=false;sourceError=e.message;}
for(const r of outcomes){r.sourceStable=stable;r.sourceVerification='Frozen batch source snapshots before first command and after last; no source edits or Git mutations during execution.';if(!stable)r.status='failed';await writeFile(`${output}/${r.name}.result.json`,JSON.stringify(r,null,2)+'\n');}
const result={status:outcomes.length===suite.length&&outcomes.every(r=>r.status==='passed')?'passed':'failed',outcomes,notRun:suite.slice(outcomes.length).map(([n])=>n),...(sourceError?{sourceError}:{})};
await writeFile(`${output}/source-after.json`,JSON.stringify(after,null,2)+'\n');await writeFile(`${output}/result.json`,JSON.stringify(result,null,2)+'\n');process.exitCode=result.status==='passed'?0:1;
