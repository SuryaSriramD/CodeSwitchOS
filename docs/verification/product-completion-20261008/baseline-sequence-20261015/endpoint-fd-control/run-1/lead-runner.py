from pathlib import Path
import subprocess, json, hashlib, re, sys, datetime
root=Path('/Volumes/HD-B1/HD-Projects/CodeSwitchOS')
source=root/'target/completion143/endpoint-fd-control'
run=source/'run-1'
run.mkdir()
result={'scope':'BASE-03 one-shot pure-FD differential; original fileport gates unchanged','startedUtc':datetime.datetime.now(datetime.timezone.utc).isoformat(),'commands':[],'probe':'not run'}
def save():
 (run/'result.json').write_text(json.dumps(result,indent=2)+'\n')
def call(name,args,required=True):
 r=subprocess.run(args,cwd=root,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
 (run/name).write_bytes(r.stdout)
 result['commands'].append({'log':name,'command':args,'exitCode':r.returncode,'sha256':hashlib.sha256(r.stdout).hexdigest()});save()
 if required and r.returncode: raise RuntimeError(name+' failed before subsequent operation')
 return r
try:
 call('source-check.json',['python3',str(source/'verify-source.py')])
 cc=call('compiler-path.txt',['xcrun','--find','clang']).stdout.decode().strip()
 sdk=call('sdk-path.txt',['xcrun','--show-sdk-path']).stdout.decode().strip()
 call('compiler.txt',[cc,'--version'])
 call('sdk-version.txt',['xcrun','--show-sdk-version'])
 call('os.txt',['sw_vers']);call('architecture.txt',['uname','-m'])
 common=[cc,'-isysroot',sdk,'-std=c11','-Wall','-Wextra','-Werror']
 fixture=run/'fd-control-fixture';launcher=run/'fd-control-launcher'
 call('fixture-build.log',common+[str(source/'fd-control-fixture.c'),'-lproc','-lbsm','-o',str(fixture)])
 call('launcher-build.log',common+['-DCODESWITCH_FD_CONTROL_FIXTURE="'+str(fixture)+'"',str(source/'fd-control-probe.c'),str(source/'fd-control-launcher.c'),'-o',str(launcher)])
 result['binaries']=[{'path':str(p),'sha256':hashlib.sha256(p.read_bytes()).hexdigest()} for p in [fixture,launcher]];save()
 imports=call('undefined-symbols.txt',['nm','-u',str(fixture),str(launcher)]).stdout.decode()
 forbidden=re.findall(r'^.*(?:fileport|mach_port_).*$',imports,re.M)
 (run/'forbidden-imports.json').write_text(json.dumps(forbidden)+'\n')
 if forbidden:raise RuntimeError('Forbidden imports; probe not run')
 r=call('probe.log',[str(launcher)],False);result['probe']={'exitCode':r.returncode,'output':r.stdout.decode()}
 call('source-check-after.json',['python3',str(source/'verify-source.py')])
 result['status']='passed' if r.returncode==0 else 'failed'
except Exception as error:
 result['status']='failed';result['error']=str(error)
finally:
 result['finishedUtc']=datetime.datetime.now(datetime.timezone.utc).isoformat();save();print(json.dumps(result,indent=2))
sys.exit(0 if result['status']=='passed' else 1)
