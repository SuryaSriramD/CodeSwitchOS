import pathlib, json, hashlib, subprocess, tarfile, io, os, stat, datetime
root=pathlib.Path.cwd(); w=root/'target/completion178'; external=pathlib.Path((w/'external-directory.txt').read_text().strip()); clone=external/'recovery'; bundle=external/'codeswitch-core-beta.bundle'
commit=(w/'checkpoint-commit.txt').read_text().strip()
source=json.loads((w/'checkpoint-source-audit/source-inventory-v2.json').read_text())
backup=json.loads((w/'checkpoint-source-audit/backup-archive-bindings-v1.json').read_text())
evidence=json.loads((w/'evidence-checkpoint/stage-classification-v1.json').read_text())
manifest=json.loads((w/'stage-manifest.json').read_text())
def run(args, name, cwd=root):
 r=subprocess.run(args,cwd=cwd,capture_output=True);(w/(name+'.stdout')).write_bytes(r.stdout);(w/(name+'.stderr')).write_bytes(r.stderr);assert r.returncode==0,(name,r.returncode,r.stderr[:500]);return r.stdout
assert not clone.exists()
run(['git','bundle','verify',str(bundle)],'bundle-verify')
run(['git','clone','--no-checkout','--no-hardlinks','--branch','codex/core-beta',str(bundle),str(clone)],'bundle-clone')
assert run(['git','rev-parse','HEAD'],'clone-head',clone).decode().strip()==commit
assert not (clone/'.git/objects/info/alternates').exists()
assert run(['git','rev-list','--parents','-n','1',commit],'clone-parent',clone).decode().strip().split()==[commit,manifest['parent']]
changed=run(['git','diff-tree','--no-commit-id','--name-only','-r','-z',commit],'clone-changed-paths',clone)
assert {p.decode() for p in changed.split(b'\0') if p}=={e['path'] for e in manifest['entries']}
run(['git','fsck','--full','--no-reflogs'],'clone-fsck',clone)
tree={}
for row in run(['git','ls-tree','-r','-z',commit],'clone-tree',clone).split(b'\0'):
 if row:
  meta,p=row.split(b'\t',1);mode,kind,oid=meta.decode().split();tree[p.decode()]=(mode,kind,oid)
regular=[e for e in manifest['entries'] if not e.get('deleted')]
requests=[tree[e['path']][2] for e in regular]
raw=subprocess.check_output(['git','cat-file','--batch'],input=''.join(x+'\n' for x in requests).encode(),cwd=clone)
pos=0
for e in regular:
 end=raw.index(b'\n',pos);header=raw[pos:end].decode().split();assert header[1]=='blob';n=int(header[2]);pos=end+1;body=raw[pos:pos+n];pos+=n;assert raw[pos:pos+1]==b'\n';pos+=1
 assert tree[e['path']][0]==e['gitMode'];assert n==e['bytes'] and hashlib.sha256(body).hexdigest()==e['sha256'],e['path']
assert pos==len(raw)
for e in manifest['entries']:
 if e.get('deleted'):assert e['path'] not in tree
for p in manifest['excludedPaths']:assert p not in tree,p
backups={b['workingPath']:b for b in backup['backups']}
source_tar=subprocess.check_output(['git','show',commit+':'+backup['archive']['path']],cwd=clone)
assert hashlib.sha256(source_tar).hexdigest()==backup['archive']['sha256']
def safe_write(rel,body,mode):
 p=pathlib.PurePosixPath(rel);assert not p.is_absolute() and '..' not in p.parts
 out=clone.joinpath(*p.parts);out.parent.mkdir(parents=True,exist_ok=True);out.write_bytes(body);out.chmod(mode);assert out.read_bytes()==body and stat.S_IMODE(out.stat().st_mode)==mode
with tarfile.open(fileobj=io.BytesIO(source_tar),mode='r:gz') as tar:
 for e in source['currentNamedEntries']:
  rel=e['path'];assert e['kind']=='file'
  if rel in backups:
   m=tar.getmember(backups[rel]['archiveMember']);assert m.isfile() and m.mode==e['mode'];body=tar.extractfile(m).read()
  else:
   assert rel in tree;body=subprocess.check_output(['git','cat-file','blob',tree[rel][2]],cwd=clone)
  assert len(body)==e['bytes'] and hashlib.sha256(body).hexdigest()==e['sha256'],rel
  safe_write(rel,body,e['mode'])
restored=[]
for e in source['currentNamedEntries']:
 p=clone/e['path'];restored.append({'path':e['path'],'kind':'file','mode':stat.S_IMODE(p.stat().st_mode),'bytes':p.stat().st_size,'sha256':hashlib.sha256(p.read_bytes()).hexdigest()})
assert restored==source['currentNamedEntries']
h=hashlib.sha256(json.dumps(restored,separators=(',',':'),ensure_ascii=False).encode()).hexdigest();assert h==source['acceptedIdentity']['sourceSha256']
archive=evidence['localDesignRestoreMap'][0]['archivePath'];raw_tar=subprocess.check_output(['git','show',commit+':'+archive],cwd=clone)
assert hashlib.sha256(raw_tar).hexdigest()==evidence['localDesignRestoreMap'][0]['archiveSha256']
with tarfile.open(fileobj=io.BytesIO(raw_tar),mode='r:gz') as tar:
 for e in evidence['localDesignRestoreMap']:
  m=tar.getmember(e['member']);assert m.isfile() and m.mode==e['mode'];body=tar.extractfile(m).read();assert len(body)==e['bytes'] and hashlib.sha256(body).hexdigest()==e['sha256'];safe_write(e['originalPath'],body,e['mode'])
r={'schema':1,'at':datetime.datetime.now(datetime.timezone.utc).isoformat(),'workItem':'BASE-01','commit':commit,'parent':manifest['parent'],'actualParentAndExactChangedPathsVerified':True,'inputPins':{str(p.relative_to(root)):{'bytes':p.stat().st_size,'sha256':hashlib.sha256(p.read_bytes()).hexdigest()} for p in [pathlib.Path(__file__).resolve(),w/'stage-manifest.json',w/'checkpoint-source-audit/source-inventory-v2.json',w/'checkpoint-source-audit/backup-archive-bindings-v1.json',w/'evidence-checkpoint/stage-classification-v1.json']},'bundle':{'path':str(bundle),'bytes':bundle.stat().st_size,'sha256':hashlib.sha256(bundle.read_bytes()).hexdigest()},'recoveryDirectory':str(clone),'bundleVerifyExit':0,'independentCloneExit':0,'cloneFsckExit':0,'objectAlternatesAbsent':True,'stagedBlobBodiesVerified':len(regular),'documentedDeletionsVerified':4,'excludedPathsAbsentFromTree':len(manifest['excludedPaths']),'restoredSourceInputs':len(restored),'restoredSourceBytes':sum(x['bytes'] for x in restored),'restoredSourceSha256':h,'sourceFromGit':len(restored)-len(backups),'sourceFromCommittedBackupArchive':len(backups),'restoredLocalDesignFiles':len(evidence['localDesignRestoreMap']),'restoredModesMatchCaptured':True,'buildsOrTestsRun':False,'limitations':['Recovered content matches accepted175/177, but Git provenance changed; old passes are not relabeled for this commit.','Recovery directory intentionally materializes named source/design inputs only; Git object verification covers all reviewed checkpoint paths.','Temporary internal-volume bundle/clone is not a permanent off-device backup.','Dependencies, build caches, signing inputs, application data and ignored target packages are outside this checkpoint.','Previously missing historical storage base/after pair remains unresolved.']}
(w/'recovery-verification.json').write_text(json.dumps(r,indent=2)+'\n');print(json.dumps(r))
