import datetime, hashlib, json, os, pathlib, subprocess, time
root=pathlib.Path('/Volumes/HD-B1/HD-Projects/CodeSwitchOS')
now=lambda: datetime.datetime.now(datetime.timezone.utc).isoformat()
runroot=pathlib.Path('/private/tmp')/('codeswitch-mixed-performance-ca86eb3-'+datetime.datetime.now(datetime.timezone.utc).strftime('%Y%m%dT%H%M%SZ'))
runroot.mkdir()
print('Evidence directory:',runroot,flush=True)
files=['Cargo.lock','Cargo.toml','crates/orchestrator/examples/mixed_project_performance.rs','crates/orchestrator/src/project_activity.rs','crates/orchestrator/src/projects.rs','crates/orchestrator/src/direct_chat.rs','crates/orchestrator/src/service.rs','crates/orchestrator/src/execution.rs','crates/storage/src/lib.rs','crates/workspace/src/source_control.rs','crates/workspace/src/source_control_history.rs','crates/workspace/src/source_control_process.rs','scripts/native.mjs','scripts/native-environment.mjs']
sha=lambda p: hashlib.sha256(p.read_bytes()).hexdigest()
hashes=lambda: {f:sha(root/f) for f in files}
write=lambda name,value:(runroot/name).write_text(json.dumps(value,indent=2)+'\n')
fs=os.statvfs(runroot)
pre={'recordedAt':now(),'root':str(root),'commit':subprocess.check_output(['git','rev-parse','HEAD'],cwd=root,text=True).strip(),'sourceHashes':hashes(),'availableBytes':fs.f_bavail*fs.f_frsize,'minimumRequiredBytes':12*1024**3,'outputPath':str(runroot/'fixture'),'workload':{'events':10000,'runs':20,'commits':120,'warmups':5,'samplesPerMetric':100,'setupSeconds':2700,'totalSeconds':3600,'maximumDatabaseBytes':10*1024**3,'minimumRemainingBytes':2*1024**3},'isolation':'Synthetic fixture with public fixed fixture key, no provider calls, no app store, no Keychain, no GUI.'}
write('preflight.json',pre)
if pre['availableBytes']<pre['minimumRequiredBytes']:
 write('completion.json',{'status':'blocked-before-build','reason':'Less than unchanged12GiB required'});raise SystemExit(2)
env=os.environ.copy();env.pop('CARGO_INCREMENTAL',None);env['MACOSX_DEPLOYMENT_TARGET']='14.0';env['CARGO_BUILD_JOBS']='1'
cmd=['node','scripts/native.mjs','cargo','build','--locked','-p','codeswitch-orchestrator','--example','mixed_project_performance']
start=now();t=time.monotonic()
with (runroot/'build.log').open('x') as log:
 code=subprocess.run(cmd,cwd=root,env=env,stdout=log,stderr=subprocess.STDOUT).returncode
build={'command':cmd,'startedAt':start,'finishedAt':now(),'elapsedSeconds':time.monotonic()-t,'exitCode':code,'logSha256':sha(runroot/'build.log'),'sourceHashesUnchanged':hashes()==pre['sourceHashes']}
write('build.json',build);print('Build:',code,'Elapsed:',round(build['elapsedSeconds'],2),flush=True)
if code or not build['sourceHashesUnchanged']:
 write('completion.json',{'status':'build-failed-or-source-drift','build':build});raise SystemExit(code or 3)
binary=pathlib.Path('/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/cargo-targets/bb476ba44205babd5604df5f/debug/examples/mixed_project_performance')
cmd=['/usr/bin/time','-l',str(binary),'--output',str(runroot/'fixture')]
env['CODESWITCH_VERIFY_MIXED_PERFORMANCE']='1'
start=now();t=time.monotonic();write('run-start.json',{'command':cmd,'startedAt':start,'binarySha256':sha(binary),'buildMode':'debug','sourceCommit':pre['commit'],'fixtureCodeChanged':False,'boundsChanged':False,'outputsFresh':not (runroot/'fixture').exists()})
print('Benchmark starting with unchanged workload and limits.',flush=True)
with (runroot/'run.stdout.log').open('x') as out,(runroot/'run.stderr.log').open('x') as err:
 code=subprocess.run(cmd,cwd=root,env=env,stdout=out,stderr=err).returncode
result={'status':'completed' if code==0 else 'failed','startedAt':start,'finishedAt':now(),'elapsedSeconds':time.monotonic()-t,'exitCode':code,'sourceHashesUnchanged':hashes()==pre['sourceHashes'],'sourceHashesAfter':hashes(),'binarySha256After':sha(binary),'files':{str(p.relative_to(runroot)):sha(p) for p in runroot.rglob('*') if p.is_file() and (p.suffix in ['.json','.jsonl','.log'])},'fixturePath':str(runroot/'fixture'),'limitations':['Debug backend fixture, not installed UI acceptance.','Threshold flags and correctness must be reviewed independently of process exit status.']}
write('completion.json',result)
print('Benchmark exit:',code,'Elapsed:',round(result['elapsedSeconds'],2),'Evidence:',runroot,flush=True)
raise SystemExit(code)
