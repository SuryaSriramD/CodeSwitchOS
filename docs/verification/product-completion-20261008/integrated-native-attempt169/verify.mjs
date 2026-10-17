// Offline acceptance accounting. No native execution or original-artifact edits.
import fs from 'node:fs';
import {createHash} from 'node:crypto';
import {validateSnapshot, unchanged} from '../../scripts/release-evidence.mjs';
const dir='docs/verification/product-completion-20261008/integrated-native-attempt169';
const hash=b=>createHash('sha256').update(b).digest('hex');
const read=n=>JSON.parse(fs.readFileSync(`${dir}/${n}`));
const checks=[];
const check=(ok,label)=>{checks.push({label,passed:Boolean(ok)});if(!ok)throw Error(label)};
let report;
try {
 const result=read('result.json'),before=read('source-before.json'),after=read('source-after.json');
 validateSnapshot(before);validateSnapshot(after);unchanged(before,after);
 check(result.sourceStable&&result.status==='passed','Completed original runner reports stable passing source');
 const manifest=read('manifest.json'),review=read('independent-source-review-v1.json');
 check(hash(fs.readFileSync(`${dir}/manifest.json`))===review.manifestSha256&&hash(fs.readFileSync(`${dir}/patch.diff`))===review.patchSha256,'Reviewed manifest and patch unchanged');
 const prior=JSON.parse(fs.readFileSync('docs/verification/product-completion-20261008/integrated-native-attempt168/source-after.json'));
 validateSnapshot(prior);
 const changed=before.inputs.filter(x=>JSON.stringify(x)!==JSON.stringify(prior.inputs.find(y=>y.path===x.path)));
 check(before.inputs.length===prior.inputs.length&&changed.length===5&&manifest.length===5&&manifest.every(m=>changed.some(x=>x.path===m.path&&x.sha256===m.afterSha256&&x.mode===m.mode)&&prior.inputs.some(x=>x.path===m.path&&x.sha256===m.beforeSha256&&x.mode===m.mode)),'Exactly the five reviewed source changes from accepted168');
 const commands=[
 ['format',['node','scripts/native.mjs','cargo','fmt','--all','--check']],
 ['clippy',['node','scripts/native.mjs','cargo','clippy','--workspace','--all-targets','--offline','--locked','--','-D','warnings']],
 ['minimum-rust',['node','scripts/native.mjs','cargo','+1.88.0','check','--workspace','--all-targets','--offline','--locked']],
 ['integration-workspace',['node','scripts/native.mjs','cargo','test','-p','codeswitch-orchestrator','--lib','--offline','--locked','worker_artifact::tests::integration_candidate::integration_workspace::','--','--test-threads=1']]
 ];
 check(result.results.length===commands.length,'Exactly four original commands completed');
 for(let i=0;i<commands.length;i++){
  const [name,command]=commands[i],r=result.results[i],saved=read(`${name}.result.json`),b=fs.readFileSync(`${dir}/${name}.log`);
  check(r.name===name&&JSON.stringify(r.command)===JSON.stringify(command)&&JSON.stringify(r)===JSON.stringify(saved),'Exact original command/result: '+name);
  check(r.exitCode===0&&!r.signal&&!r.interrupted&&!r.spawnError&&r.logBytes===b.length&&r.logSha256===hash(b),'Completed command and original log: '+name);
 }
 const expected=read('expected-tests.json');
 const originalBytes=fs.readFileSync('docs/verification/product-completion-20261008/integrated-native-attempt167/selected-tests.json');
 check(hash(originalBytes)===expected.originalListSha256,'Pinned original test enumeration');
 const prefix='worker_artifact::tests::integration_candidate::integration_workspace::';
 const old=JSON.parse(originalBytes).filter(n=>n.startsWith(prefix));
 const added=['current_batch_reuses_one_journal_read_and_reauthenticates_each_guard','prepared_journal_rejects_foreign_store_and_guard_before_batch_lookup'].map(n=>prefix+'checks::'+n);
 const names=[...old,...added].sort();
 check(old.length===124&&names.length===126&&new Set(names).size===126&&JSON.stringify(names)===JSON.stringify(expected.expected),'Exact original124 plus two reviewed additions');
 const bytes=fs.readFileSync(`${dir}/integration-workspace.log`),text=bytes.toString();
 const announcements=[...text.matchAll(/^running (\d+) tests$/gm)];
 const summaries=[...text.matchAll(/^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out; finished in ([^\r\n]+)$/gm)];
 const outcomes=[...text.matchAll(/^test ([A-Za-z0-9_:]+) \.\.\. (ok|FAILED|ignored)(?:, [^\r\n]*)?$/gm)];
 check(announcements.length===1&&Number(announcements[0][1])===126&&summaries.length===1,'Single126-case announced target and final summary');
 const summary=summaries[0];
 check(summary[1]==='ok'&&Number(summary[2])===126&&summary[3]==='0'&&summary[4]==='0'&&summary[5]==='0'&&Number(summary[6])===JSON.parse(originalBytes).length+2-126,'Summary matches selected and filtered membership');
 check(outcomes.length===126&&outcomes.every(x=>x[2]==='ok'&&x.index>announcements[0].index&&x.index<summary.index)&&new Set(outcomes.map(x=>x[1])).size===126&&JSON.stringify(outcomes.map(x=>x[1]).sort())===JSON.stringify(names),'Every exact selected case has one explicit pass inside the target');
 const observed=read('timeout-observation.json');
 check(hash(bytes.subarray(0,observed.observedLogBytes))===observed.observedLogSha256&&text.split('\n')[observed.line-1]===`test ${observed.test} ... ok`,'Original observed timeout pass retained in final log');
 report={status:'verified-focused-results-pending-owner-settlement',evidenceVerified:true,qualificationAccepted:false,sourceSha256:after.sha256,sourceIdentitySha256:after.identitySha256,sourceInputs:after.inputs.length,selected:126,counts:{passed:126,failed:0,ignored:0},duration:summary[7],outcomes:outcomes.map(x=>({name:x[1],status:x[2]})),actualOuterExit:null,nativeOwnerSettlement:null,checks,limits:'Actual outer exit and separate owner settlement still required. No full-candidate, provider, endpoint or installed acceptance.'};
}catch(error){report={status:'verification-refused',evidenceVerified:false,error:error.message,checks};process.exitCode=1;}
process.stdout.write(JSON.stringify(report,null,2)+'\n');
