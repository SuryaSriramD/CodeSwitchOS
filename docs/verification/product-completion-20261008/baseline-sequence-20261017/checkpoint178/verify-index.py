import json, pathlib, subprocess, hashlib, datetime
w=pathlib.Path(__file__).parent
m=json.loads((w/'stage-manifest.json').read_text())
assert subprocess.check_output(['git','rev-parse','HEAD'],text=True).strip()==m['parent']
raw=subprocess.check_output(['git','diff','--cached','--name-only','-z'])
assert set(x.decode() for x in raw.split(b'\0') if x)=={x['path'] for x in m['entries']}
index={}
for row in subprocess.check_output(['git','ls-files','--stage','-z']).split(b'\0'):
 if row:
  meta,p=row.split(b'\t',1);mode,oid,stage=meta.decode().split();assert stage=='0';index[p.decode()]=(mode,oid)
regular=[]
for e in m['entries']:
 if e.get('deleted'): assert e['path'] not in index
 else:
  mode,oid=index[e['path']];assert mode==e['gitMode'],(e['path'],mode,e['gitMode']);assert oid==e['gitBlobSha1'],e['path'];regular.append(e)
raw=subprocess.check_output(['git','cat-file','--batch'],input=''.join(index[e['path']][1]+'\n' for e in regular).encode())
position=0
for e in regular:
 end=raw.index(b'\n',position);header=raw[position:end].decode().split();assert header[1]=='blob';size=int(header[2]);position=end+1
 body=raw[position:position+size];position+=size;assert raw[position:position+1]==b'\n';position+=1
 assert len(body)==e['bytes'] and hashlib.sha256(body).hexdigest()==e['sha256'],e['path']
 assert pathlib.Path(e['path']).read_bytes()==body,e['path']
assert position==len(raw)
check=subprocess.run(['git','diff','--cached','--check'],capture_output=True)
(w/'staged-diff-check.stdout').write_bytes(check.stdout);(w/'staged-diff-check.stderr').write_bytes(check.stderr)
r={'schema':1,'at':datetime.datetime.now(datetime.timezone.utc).isoformat(),'workItem':'BASE-01','parent':m['parent'],'stageManifestSha256':hashlib.sha256((w/'stage-manifest.json').read_bytes()).hexdigest(),'exactPathsVerified':len(m['entries']),'exactBlobBodiesVerified':len(regular),'deleted':len(m['entries'])-len(regular),'workingBytesMatchIndex':True,'modesMatchReviewedManifest':True,'diffCheckExit':check.returncode,'diffCheckStdoutBytes':len(check.stdout),'diffCheckStderrBytes':len(check.stderr),'diffCheckStdoutSha256':hashlib.sha256(check.stdout).hexdigest()}
(w/'index-verification.json').write_text(json.dumps(r,indent=2)+'\n');print(json.dumps(r))
