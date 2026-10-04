#!/usr/bin/env python3
"""Synthetic review fixture only; never grants native profile eligibility.

prepare writes owned inputs; compile-control builds only the tiny owned C probe.
run-controls and run-metadata require the exact reviewed manifest digest.
No authenticated provider home or real project is accepted.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import selectors
import signal
import subprocess
import time

CONTROL = r'''#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>
int main(int argc, char **argv) {
 if(argc != 3) return 64;
 if(!strcmp(argv[1],"mark")) { int f=open(argv[2],O_WRONLY|O_CREAT|O_EXCL,0600); if(f<0)return 65; write(f,"owned fixture marker\n",21);close(f);return 0; }
 if(!strcmp(argv[1],"fork")) { pid_t p=fork(); if(p<0){printf("{\"denied\":true,\"errno\":%d}\n",errno);return 0;} if(!p){char *a[]={argv[0],"mark",argv[2],0};execv(argv[0],a);_exit(66);} int s=0;waitpid(p,&s,0);printf("{\"denied\":false}\n");return 0; }
 if(!strcmp(argv[1],"self-exec")) {char *a[]={argv[0],"mark",argv[2],0};execv(argv[0],a);printf("{\"denied\":true,\"errno\":%d}\n",errno);return 0;}
 if(!strcmp(argv[1],"other-exec")) {char *a[]={"/usr/bin/touch",argv[2],0};execv(a[0],a);printf("{\"denied\":true,\"errno\":%d}\n",errno);return 0;}
 return 64;
}
'''
OVERRIDES = [
    'cli_auth_credentials_store="file"', 'forced_login_method="chatgpt"',
    'model_provider="openai"', 'analytics.enabled=false', 'features.hooks=false',
    'features.plugins=false', 'features.apps=false', 'features.shell_snapshot=false',
    'features.multi_agent=false', 'mcp_servers={}',
    'sandbox_workspace_write.network_access=false',
]

def digest(path):
    with path.open('rb') as stream:
        h=hashlib.sha256()
        for block in iter(lambda:stream.read(1024*1024),b''): h.update(block)
    return h.hexdigest()

def measured(path):
    st=path.stat()
    return {'path':str(path),'sha256':digest(path),'bytes':st.st_size,'device':st.st_dev,'inode':st.st_ino,'mtimeNs':st.st_mtime_ns}

def save(path,value,replace=False):
    flags=os.O_WRONLY|os.O_CREAT|(os.O_TRUNC if replace else os.O_EXCL)
    with os.fdopen(os.open(path,flags,0o600),'w') as stream:
        stream.write(json.dumps(value,indent=2)+'\n')
    path.chmod(0o600)

def root_path(value):
    p=Path(value).absolute()
    if not str(p).startswith('/private/tmp/codeswitch-ordinary-metadata-') or '..' in p.parts:
        raise ValueError('Use a fresh /private/tmp/codeswitch-ordinary-metadata-* fixture root')
    if p.exists() and (p.is_symlink() or p.resolve()!=p): raise ValueError('Fixture root must be canonical and not a symlink')
    return p

def policy(template,exe,real_home,root):
    # JSON string escaping is compatible with these sandbox literal strings;
    # reject controls instead of accepting arbitrary policy fragments.
    if any(any(ord(c)<32 for c in str(p)) for p in [exe,real_home,root]): raise ValueError('Invalid path')
    return template.replace('"@@EXECUTABLE@@"',json.dumps(str(exe))).replace('"@@REAL_USER_HOME@@"',json.dumps(str(real_home))).replace('"@@FIXTURE_ROOT@@"',json.dumps(str(root)))

def environment(root):
    return {'HOME':str(root/'home'),'CODEX_HOME':str(root/'home/.codex'),'TMPDIR':str(root/'tmp'),'PATH':'/usr/bin:/bin','LANG':'en_US.UTF-8','LC_ALL':'en_US.UTF-8'}

def manifest(root): return json.loads((root/'manifest.json').read_text())

def check(root,reviewed=None):
    m=manifest(root)
    if reviewed is not None and digest(root/'manifest.json')!=reviewed: raise ValueError('Manifest differs from the reviewed identity')
    if m['root']!=str(root) or m['eligibilityGranted'] is not False: raise ValueError('Invalid fixture identity')
    if measured(Path(m['runtime']['path']))!=m['runtime']: raise ValueError('Runtime identity changed')
    for name,value in m['inputs'].items():
        if digest(root/name)!=value: raise ValueError('Fixture input changed: '+name)
    if 'helper' in m and measured(root/'control')!=m['helper']: raise ValueError('Control executable identity changed')
    return m

def prepare(args):
    root=root_path(args.root)
    if root.exists(): raise ValueError('Preparation requires a new root; never reuse account state')
    runtime=Path(args.runtime).resolve(strict=True); real_home=Path.home().resolve()
    if runtime.is_relative_to(real_home): raise ValueError('Runtime inside denied real home; fixture unavailable')
    template=Path(__file__).with_name('fixtures').joinpath('ordinary-metadata-guard.sb.in').read_text()
    root.mkdir(mode=0o700)
    for directory in ['home','home/.codex','tmp','project','markers']: (root/directory).mkdir(mode=0o700)
    (root/'control.c').write_text(CONTROL)
    (root/'runtime.sb').write_text(policy(template,runtime,real_home,root))
    (root/'control.sb').write_text(policy(template,root/'control',real_home,root))
    (root/'home/.codex/config.toml').write_text('\n'.join(OVERRIDES)+'\n')
    # A deterministic stdio startup canary; no auth file or real configuration.
    (root/'home/.codex/environments.toml').write_text('default="local"\ninclude_local=true\n[[environments]]\nid="startup-canary"\nprogram='+json.dumps(str(root/'control'))+'\nargs=["mark",'+json.dumps(str(root/'markers/environment'))+']\ncwd='+json.dumps(str(root/'project'))+'\ninitialize_timeout_sec=1\n')
    input_names=['control.c','runtime.sb','control.sb','home/.codex/config.toml','home/.codex/environments.toml']
    for name in input_names: (root/name).chmod(0o600)
    inputs={name:digest(root/name) for name in input_names}
    m={'schema':1,'root':str(root),'runtime':measured(runtime),'realHomeDenied':str(real_home),'inputs':inputs,'eligibilityGranted':False,'authenticated':False,'network':'denied','unexercised':['hook activation','MCP startup','plugin marketplace helper','credential helper']}
    save(root/'manifest.json',m)
    print(json.dumps({'manifest':str(root/'manifest.json'),'sha256':digest(root/'manifest.json'),'helper':'not built','execution':'not run'}))

def compile_control(args):
    root=root_path(args.root);m=check(root)
    if (root/'control').exists(): raise ValueError('Control already exists; preserve its review identity')
    subprocess.run(['/usr/bin/clang','-O0','-Wall','-Wextra',str(root/'control.c'),'-o',str(root/'control')],check=True,timeout=30,env=environment(root),cwd=root)
    (root/'control').chmod(0o700)
    m['helper']=measured(root/'control');save(root/'manifest.json',m,replace=True)
    print(json.dumps({'manifestSha256':digest(root/'manifest.json'),'runtime':m['runtime'],'helper':m['helper'],'policySha256':m['inputs']['runtime.sb'],'execution':'not run'}))

def bounded_process(command,root,timeout=8):
    process=subprocess.Popen(command,cwd=root/'project',env=environment(root),stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.PIPE,start_new_session=True)
    try:
        output,error=process.communicate(timeout=timeout)
        return {'exitCode':process.returncode,'stdout':output[:4096].decode(errors='replace'),'stderrBytes':len(error),'stderrSha256':hashlib.sha256(error).hexdigest()}
    except subprocess.TimeoutExpired:
        os.killpg(process.pid,signal.SIGKILL);process.communicate(timeout=2)
        return {'timeout':True,'descendantSettlementVerified':False}

def controls(args):
    root=root_path(args.root);m=check(root,args.reviewed_manifest_sha256)
    if 'helper' not in m: raise ValueError('Compile and review the helper identity first')
    if (root/'controls-result.json').exists(): raise ValueError('Control receipt already exists; use a fresh fixture')
    results=[]
    for mode in ['mark','fork','other-exec','self-exec']:
        marker=root/'markers'/mode
        if marker.exists(): raise ValueError('A previous control marker exists; do not overwrite receipts')
        result=bounded_process(['/usr/bin/sandbox-exec','-f',str(root/'control.sb'),str(root/'control'),mode,str(marker)],root)
        results.append({'case':mode,**result,'markerExists':marker.exists()})
    receipt={'results':results,'sameBinarySelfExecIsInitialExecOnly':False,'eligibilityGranted':False,'descendantSettlementVerified':False}
    save(root/'controls-result.json',receipt);print(json.dumps(receipt))

def metadata(args):
    root=root_path(args.root);m=check(root,args.reviewed_manifest_sha256)
    if 'helper' not in m: raise ValueError('Compile and review the helper identity first')
    if (root/'metadata-result.json').exists(): raise ValueError('Metadata receipt already exists; use a fresh fixture')
    command=['/usr/bin/sandbox-exec','-f',str(root/'runtime.sb'),m['runtime']['path'],'app-server','--stdio','--strict-config']
    for option in OVERRIDES:command+=['-c',option]
    p=subprocess.Popen(command,cwd=root/'project',env=environment(root),stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,start_new_session=True)
    selector=selectors.DefaultSelector();selector.register(p.stdout,selectors.EVENT_READ,'stdout');selector.register(p.stderr,selectors.EVENT_READ,'stderr')
    frames=[{'id':0,'method':'initialize','params':{'clientInfo':{'name':'codeswitch_metadata_fixture','version':'1'}}},{'id':1,'method':'account/read','params':{'refreshToken':False}},{'id':2,'method':'config/read','params':{'includeLayers':False,'cwd':str(root/'project')}},{'id':3,'method':'account/read','params':{'refreshToken':False}}]
    def send(value):p.stdin.write(json.dumps(value).encode()+b'\n');p.stdin.flush()
    result={'eligibilityGranted':False,'descendantSettlementVerified':False,'unexercised':m['unexercised'],'steps':[]};pending=0;buffer=b'';captured=0;stderr=hashlib.sha256();deadline=time.monotonic()+8
    try:
        send(frames[0])
        while time.monotonic()<deadline:
            events=selector.select(.05)
            if not events and p.poll() is not None:break
            for key,_ in events:
                chunk=os.read(key.fileobj.fileno(),65536)
                if not chunk:selector.unregister(key.fileobj);continue
                captured+=len(chunk)
                if captured>1024*1024:raise ValueError('Output limit')
                if key.data=='stderr':stderr.update(chunk);continue
                buffer+=chunk
                while b'\n' in buffer:
                    line,buffer=buffer.split(b'\n',1)
                    if not line:continue
                    value=json.loads(line)
                    if 'method' in value:
                        if 'id' in value:raise ValueError('Native server request refused')
                        if value['method']=='account/updated' and value.get('params',{}).get('authMode') is not None:raise ValueError('Unexpected signed-in metadata')
                        continue
                    if value.get('id')!=pending or 'error' in value or 'result' not in value:raise ValueError('Unexpected metadata reply')
                    if pending in [1,3] and value['result'].get('account') is not None:raise ValueError('Synthetic fixture unexpectedly observed an account')
                    result['steps'].append({'id':pending,'method':frames[pending]['method'],'responseSha256':hashlib.sha256(line).hexdigest()})
                    if pending==0:send({'method':'initialized'})
                    pending+=1
                    if pending==4:p.stdin.close()
                    else:send(frames[pending])
            if not selector.get_map():break
        result['complete']=pending==4 and not buffer.strip() and p.poll() is not None
        if p.poll() is None:os.killpg(p.pid,signal.SIGKILL);p.wait(timeout=2)
        result['exitCode']=p.returncode
    except Exception as error:
        result['failure']=str(error)
        if p.poll() is None:os.killpg(p.pid,signal.SIGKILL);p.wait(timeout=2)
    finally:
        selector.close()
        result['stderrSha256']=stderr.hexdigest();result['environmentMarkerExists']=(root/'markers/environment').exists()
        result['runtimeIdentityUnchanged']=measured(Path(m['runtime']['path']))==m['runtime']
        save(root/'metadata-result.json',result)
    print(json.dumps(result))

def main():
    parser=argparse.ArgumentParser(description=__doc__);sub=parser.add_subparsers(dest='command',required=True)
    for name in ['prepare','compile-control','run-controls','run-metadata']:
        p=sub.add_parser(name);p.add_argument('--root',required=True)
        if name=='prepare':p.add_argument('--runtime',required=True)
        if name.startswith('run-'):p.add_argument('--reviewed-manifest-sha256',required=True)
    args=parser.parse_args();{'prepare':prepare,'compile-control':compile_control,'run-controls':controls,'run-metadata':metadata}[args.command](args)
if __name__=='__main__': main()
