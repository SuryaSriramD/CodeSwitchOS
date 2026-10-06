"""Small synthetic audit tests only; never consumes the active fixture results."""
from pathlib import Path
import json,hashlib,importlib.util,subprocess,tempfile,sys
here=Path(__file__).parent
outputs=here/'final-receipt-selftest-attempt2';outputs.mkdir(exist_ok=True)
spec=importlib.util.spec_from_file_location('audit',here/'audit_mixed_project_performance.py')
audit=importlib.util.module_from_spec(spec);spec.loader.exec_module(audit)
root=Path(tempfile.mkdtemp(prefix='synthetic-',dir=here));fixture=root/'fixture';fixture.mkdir()
source=Path('/Volumes/HD-B1/HD-Projects/CodeSwitchOS')
hashfile=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
write=lambda p,v:p.write_text(json.dumps(v)+'\n')
sourcehashes={name:hashfile(source/name) for name in audit.EMBEDDED}
binary=root/'fake-binary';binary.write_bytes(b'Synthetic bytes; never executed.\n');binaryhash=hashfile(binary)
for name in ['build.log','run.stdout.log','compiler.stdout.log','node.stdout.log','os.stdout.log','git.stdout.log']:(root/name).write_text('synthetic\n')
(root/'run.stderr.log').write_text('       123456  maximum resident set size\n')
write(root/'preflight.json',{'root':str(source),'commit':'synthetic','availableBytes':20*audit.GIB,'minimumRequiredBytes':12*audit.GIB,'outputPath':str(fixture),'sourceHashes':sourcehashes,'workload':{'events':10000,'runs':20,'commits':120,'warmups':5,'samplesPerMetric':100,'setupSeconds':2700,'totalSeconds':3600,'maximumDatabaseBytes':10*audit.GIB,'minimumRemainingBytes':2*audit.GIB}})
write(root/'build.json',{'command':['node','scripts/native.mjs','cargo','build','--locked','-p','codeswitch-orchestrator','--example','mixed_project_performance'],'startedAt':'2026-10-06T00:00:00Z','finishedAt':'2026-10-06T00:01:00Z','exitCode':0,'sourceHashesUnchanged':True,'logSha256':hashfile(root/'build.log')})
write(root/'run-start.json',{'command':['/usr/bin/time','-l',str(binary),'--output',str(fixture)],'startedAt':'2026-10-06T00:02:00Z','binarySha256':binaryhash,'buildMode':'debug','sourceCommit':'synthetic','fixtureCodeChanged':False,'boundsChanged':False,'outputsFresh':True})
end={'finishedAt':'2026-10-06T00:03:00Z','exitCode':0,'sourceHashesUnchanged':True,'sourceHashesAfter':sourcehashes,'binarySha256After':binaryhash,'files':{}}
write(root/'run-end.json',end)
write(fixture/'provenance.json',{'executableSha256':binaryhash,'debugAssertions':True,'architecture':'aarch64','os':'macos','embeddedSelectedSourceSha256':sourcehashes})
samples=[];metrics=[]
for name,threshold in audit.EXPECTED.items():
 samples += [{'metric':name,'index':i,'warmup':i<5,'durationNs':i+1,'serializedBytes':2,'exactResultMatches':True} for i in range(105)]
 metrics.append({'name':name,'samplesNs':list(range(6,106)),'p95Ns':100,'thresholdNs':threshold,'strictlyBelowThreshold':True,'serializedBytes':2,'resultSha256':'a'*64})
def savesamples(rows): (fixture/'samples.jsonl').write_text(''.join(json.dumps(s)+'\n' for s in rows))
savesamples(samples)
report={'schemaVersion':1,'status':'complete','thresholdsMet':True,'warmupsPerMetric':5,'measuredSamplesPerMetric':100,'percentile':'nearest rank sorted[ceil(0.95*N)-1]','metrics':metrics,'measuredStateUnchanged':True,'measuredStateFingerprint':'b'*64,
 'fixture':{'nativeActivityEvents':10000,'nativeBookkeepingRuns':20,'liveWindow':512,'archivedEvents':9488,'retainedCheckpointEvents':341,'shadowProjectEvents':32,'realGitCommits':120,'gitTopology':'linear with branch and tag decorations','activityKinds':{'Progress':6620,'Started':20,'Intention':2000,'FilesChanged':1000,'CheckResult':180,'Decision':80,'Blocker':80,'Result':20},'gitObjectIds':[f'{i:040x}' for i in range(120)],'databaseBytes':100},
 'bounds':{'setupSeconds':2700,'totalSeconds':3600,'maxDatabaseBytes':10*audit.GIB,'minimumStartFreeBytes':12*audit.GIB,'minimumRemainingFreeBytes':2*audit.GIB},
 'limitations':{k:False for k in ['savedChatSearchMeasured','nativeCheckpointAssemblyMeasured','desktopProjectOpenGateProven','desktopSearchGateProven','desktopGitGraphGateProven','mergeHeavyGitMeasured','coldCacheMeasured']},
 'search':[{'name':n,'query':q,'matchingOriginalEvents':c,'returnedEvents':min(c,100),'eventIds':[str(i) for i in range(min(c,100))]} for n,q,c in [('broad','nativefixture',9960),('ties','rankprobe',100),('archivedRare','rarecanaryomega',1),('absent','neverstoredcanaryterm',0)]]}
write(fixture/'report.json',report)
results=[]
def run(name,expected,passed):
 end['files']={str(p.relative_to(root)):hashfile(p) for p in root.rglob('*') if p.is_file() and p.suffix in {'.json','.jsonl','.log'} and p.name not in {'run-end.json','saved-synthetic-report.json'}}
 if name=='synthetic-forged-log-hash':end['files']['run.stdout.log']='c'*64
 write(root/'run-end.json',end)
 r=subprocess.run([sys.executable,str(here/'audit_mixed_project_performance.py'),str(root),'--run-receipt',str(root/'run-end.json')],capture_output=True,text=True)
 (outputs/(name+'.stdout.json')).write_text(r.stdout);(outputs/(name+'.stderr.log')).write_text(r.stderr)
 value=json.loads(r.stdout)
 assert (r.returncode,value['benchmarkPassed'])==(expected,passed),(name,r.returncode,value)
 results.append({'case':name,'exitCode':r.returncode,'status':value['status']})
run('synthetic-pass',0,True)
end['binarySha256After']='c'*64;run('synthetic-final-binary-drift',2,False);end['binarySha256After']=binaryhash
end['sourceHashesAfter']={};run('synthetic-final-source-drift',2,False);end['sourceHashesAfter']=sourcehashes
run('synthetic-forged-log-hash',2,False)
report['metrics'][0]['p95Ns']=99;write(fixture/'report.json',report);run('synthetic-forged-p95',2,False)
report['metrics'][0]['p95Ns']=100;write(fixture/'report.json',report);savesamples(samples[:-1]);run('synthetic-missing-sample',2,False)
savesamples(samples);report['metrics'][0]['samplesNs']=[audit.EXPECTED[list(audit.EXPECTED)[0]]]*100;report['metrics'][0]['p95Ns']=report['metrics'][0]['samplesNs'][0];report['metrics'][0]['strictlyBelowThreshold']=False;report['thresholdsMet']=False;report['status']='thresholdExceeded'
for sample in samples[:105]:sample['durationNs']=report['metrics'][0]['p95Ns']
savesamples(samples);write(fixture/'report.json',report);end['exitCode']=1;write(root/'run-end.json',end);run('synthetic-threshold-failure',1,False)
(fixture/'report.json').rename(fixture/'saved-synthetic-report.json');savesamples([]);write(fixture/'failure.json',{'status':'failed','phase':'setup','seededNativeActivityEvents':9918,'elapsedNs':2701000000000,'completedMetrics':[],'desktopGatesProven':False,'error':'synthetic setup failure'});run('synthetic-setup-failure',1,False)
end.pop('finishedAt');write(root/'run-end.json',end);run('synthetic-incomplete-outer-receipt',2,False)
write(outputs/'selftest-results.json',{'syntheticOnly':True,'realRunNotAudited':True,'auditSha256':hashfile(here/'audit_mixed_project_performance.py'),'results':results,'fixture':str(root)})
print(json.dumps(results,indent=2))
