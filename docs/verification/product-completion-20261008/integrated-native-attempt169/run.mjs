import fs from 'node:fs';
import {createHash} from 'node:crypto';
import {runCommand} from '../../scripts/qualification-run.mjs';
import {sourceSnapshot, validateSnapshot, unchanged} from '../../scripts/release-evidence.mjs';
const root=process.cwd();
const output=`${root}/docs/verification/product-completion-20261008/integrated-native-attempt169`;
const save=(name,value)=>fs.writeFileSync(`${output}/${name}`,JSON.stringify(value,null,2)+'\n',{flag:'wx',mode:0o600});
const hash=b=>createHash('sha256').update(b).digest('hex');
const assert=(v,m)=>{if(!v)throw Error(m)};
assert(!fs.existsSync(`${root}/docs/verification/product-completion-20261008/integrated-native-attempt168/active-native`),'Original run must be settled');
assert(process.env.CARGO_NET_OFFLINE==='true'&&process.env.CARGO_BUILD_JOBS==='1','Offline single Cargo lane required');
fs.mkdirSync(output);fs.mkdirSync(`${output}/active-native`);
save('owner.json',{pid:process.pid,ppid:process.ppid,at:new Date().toISOString()});
const controller=new AbortController();const stop=()=>controller.abort();process.on('SIGINT',stop);process.on('SIGTERM',stop);
const commands=[
 ['format',['node','scripts/native.mjs','cargo','fmt','--all','--check']],
 ['clippy',['node','scripts/native.mjs','cargo','clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings']],
 ['minimum-rust',['node','scripts/native.mjs','cargo','+1.88.0','check','--workspace','--all-targets','--offline','--locked']],
 ['integration-workspace',['node','scripts/native.mjs','cargo','test','-p','codeswitch-orchestrator','--lib','--offline','--locked','worker_artifact::tests::integration_candidate::integration_workspace::','--','--test-threads=1']]
];
const results=[];let before,after,error;
try {
 before=await sourceSnapshot(root);validateSnapshot(before);save('source-before.json',before);
 const prior=JSON.parse(fs.readFileSync(`${root}/docs/verification/product-completion-20261008/integrated-native-attempt168/source-after.json`));
 const changed=before.inputs.filter(x=>JSON.stringify(x)!==JSON.stringify(prior.inputs.find(y=>y.path===x.path)));
 const manifest=JSON.parse(fs.readFileSync(`${root}/target/completion169/manifest.json`));
 assert(before.inputs.length===prior.inputs.length&&changed.length===manifest.length&&manifest.every(m=>changed.some(c=>c.path===m.path&&c.sha256===m.afterSha256)&&prior.inputs.some(p=>p.path===m.path&&p.sha256===m.beforeSha256)),'Only reviewed journal reuse increment permitted');
 save('plan.json',{scope:'Step1 BASE-03 same-guard prepared-journal reuse only. Independent review required before launch; all126 integration-workspace tests, strict workspace Clippy, actual Rust1.88 and formatting. Original deadlines and authority predicates unchanged.',commands,sourceSha256:before.sha256,sourceIdentitySha256:before.identitySha256});
 for (const [name,command] of commands){
  assert(!controller.signal.aborted,'Interrupted before launch');
  const startedAt=new Date().toISOString();console.log(`Running ${name}`);
  save(`${name}.started.json`,{command,startedAt});
  const result=await runCommand(command,{root,logPath:`${output}/${name}.log`,signal:controller.signal});
  const bytes=fs.readFileSync(`${output}/${name}.log`);
  const entry={name,command,startedAt,finishedAt:new Date().toISOString(),...result,logBytes:bytes.length,logSha256:hash(bytes)};
  results.push(entry);save(`${name}.result.json`,entry);
  assert(result.exitCode===0&&!result.signal&&!result.interrupted&&!result.spawnError,'Command failed or interrupted');
  if(name==='integration-workspace'){
   const text=bytes.toString();
   assert(/^test result: ok\. 126 passed; 0 failed; 0 ignored;/m.test(text),'Expected all126 enabled integration-workspace tests');
   const required=['actual_execution_timeout_records_interruption_without_rearming','current_batch_reuses_one_journal_read_and_reauthenticates_each_guard','prepared_journal_rejects_foreign_store_and_guard_before_batch_lookup'];
   for(const test of required)assert(text.includes(`::checks::${test} ... ok`),`Required exact case did not pass: ${test}`);
  }
 }
} catch(e){error=e.message;}
let sourceStable=false;
try{after=await sourceSnapshot(root);validateSnapshot(after);save('source-after.json',after);unchanged(before,after);sourceStable=true;}catch(e){error=[error,e.message].filter(Boolean).join('; ');}
const passed=!error&&sourceStable&&!controller.signal.aborted&&results.length===commands.length;
save('result.json',{status:passed?'passed':'failed-or-incomplete',results,sourceStable,error,activityFenceRetained:true,limits:'Separate owner settlement and full-candidate/installed qualification required.'});
process.exitCode=passed?0:1;console.log(passed?'passed':'failed-or-incomplete');
