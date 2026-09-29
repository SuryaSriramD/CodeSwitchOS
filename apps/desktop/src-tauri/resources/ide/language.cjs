// First-party, read-only TypeScript LanguageService host. No project plugins execute.
const ts = require('./typescript/lib/typescript.js');
const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');
const hash = text => crypto.createHash('sha256').update(text).digest('hex');
exports.createLanguage = function(root) {
  const overlays = new Map();
  let files = [], options = {}, configErrors = [];
  const inside = file => { const relative = path.relative(root, file); return relative && !relative.startsWith('../') && !path.isAbsolute(relative); };
  const relative = file => inside(file) ? path.relative(root,file).split(path.sep).join('/') : null;
  const absolute = value => { if (typeof value !== 'string' || path.isAbsolute(value) || value.split(/[\\/]/).some(x => x === '..' || x === '.git')) throw Error('Use a relative project source path'); const file=path.resolve(root,value); if(!inside(file)) throw Error('Source path is outside this project'); return file; };
  const read = file => overlays.get(file)?.content ?? ts.sys.readFile(file);
  const reload = () => {
    const config = ts.findConfigFile(root, ts.sys.fileExists, 'tsconfig.json') || ts.findConfigFile(root,ts.sys.fileExists,'jsconfig.json');
    if (config && inside(config)) { const parsed=ts.getParsedCommandLineOfConfigFile(config, {noEmit:true}, {...ts.sys,onUnRecoverableConfigFileDiagnostic:d=>configErrors.push(d)}); files=parsed?.fileNames ?? []; options=parsed?.options ?? {}; configErrors=parsed?.errors ?? []; }
    else { options={target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.NodeNext,moduleResolution:ts.ModuleResolutionKind.NodeNext,allowJs:true,checkJs:true,noEmit:true,jsx:ts.JsxEmit.ReactJSX}; files=ts.sys.readDirectory(root,['.ts','.tsx','.js','.jsx','.mts','.cts'],['**/node_modules/**','**/dist/**','**/build/**','**/.git/**']); }
    files = files.filter(inside); if(files.length>5000) throw Error('Project has more than 5,000 source files. Narrow tsconfig include paths.');
  };
  const host = {
    getScriptFileNames:()=>[...new Set([...files,...overlays.keys()])],
    getScriptVersion:file=>overlays.get(file)?.version ?? String(ts.sys.getModifiedTime(file)?.getTime() ?? 0),
    getScriptSnapshot:file=>{const text=read(file);return text===undefined?undefined:ts.ScriptSnapshot.fromString(text);},
    getCurrentDirectory:()=>root,getCompilationSettings:()=>options,getDefaultLibFileName:o=>ts.getDefaultLibFilePath(o),
    fileExists:ts.sys.fileExists,readFile:read,readDirectory:ts.sys.readDirectory,directoryExists:ts.sys.directoryExists,getDirectories:ts.sys.getDirectories,realpath:ts.sys.realpath,
  };
  reload(); const service=ts.createLanguageService(host,ts.createDocumentRegistry());
  const location = (file, span) => { const p=relative(file); if(!p)return null; const source=service.getProgram()?.getSourceFile(file);if(!source)return null;const a=source.getLineAndCharacterOfPosition(span.start),b=source.getLineAndCharacterOfPosition(span.start+span.length);return {path:p,start:span.start,length:span.length,line:a.line+1,column:a.character+1,endLine:b.line+1,endColumn:b.character+1}; };
  return request => {
    if (request.method==='sync') {
      if(!Array.isArray(request.documents)||request.documents.length>64)throw Error('Too many open documents');
      const next=new Map();for(const doc of request.documents){const file=absolute(doc.path);if(typeof doc.content!=='string'||Buffer.byteLength(doc.content)>1048576)throw Error('Source buffer exceeds 1 MiB');next.set(file,{content:doc.content,version:hash(doc.content)});}overlays.clear();for(const [file,value]of next)overlays.set(file,value);reload();return {files:files.length,version:ts.version};
    }
    if(request.method==='diagnostics') {
      const result=[];
      for(const diagnostic of [...configErrors,...service.getCompilerOptionsDiagnostics(),...host.getScriptFileNames().flatMap(file=>[...service.getSyntacticDiagnostics(file),...service.getSemanticDiagnostics(file)])]) {
        const where=diagnostic.file?location(diagnostic.file.fileName,{start:diagnostic.start??0,length:diagnostic.length??0}):{path:'tsconfig.json',line:1,column:1,endLine:1,endColumn:1};
        if(where)result.push({...where,message:ts.flattenDiagnosticMessageText(diagnostic.messageText,'\n'),code:diagnostic.code,severity:diagnostic.category===ts.DiagnosticCategory.Error?'error':diagnostic.category===ts.DiagnosticCategory.Warning?'warning':'info'});
        if(result.length>=1000)break;
      }return result;
    }
    const file=absolute(request.path),content=read(file);if(content===undefined)throw Error('Source file no longer exists');const offset=request.offset;
    if(!Number.isInteger(offset)||offset<0||offset>content.length)throw Error('Source position is out of range');
    if(request.method==='definition')return (service.getDefinitionAtPosition(file,offset)??[]).map(item=>location(item.fileName,item.textSpan)).filter(Boolean);
    if(request.method==='references')return (service.getReferencesAtPosition(file,offset)??[]).map(item=>location(item.fileName,item.textSpan)).filter(Boolean);
    if(request.method==='hover'){const value=service.getQuickInfoAtPosition(file,offset);return value?{text:ts.displayPartsToString(value.displayParts),documentation:ts.displayPartsToString(value.documentation),...location(file,value.textSpan)}:null;}
    if(request.method==='completion')return (service.getCompletionsAtPosition(file,offset,{includeCompletionsForModuleExports:false,includeCompletionsWithInsertText:true})?.entries??[]).slice(0,500).map(value=>({label:value.name,kind:value.kind,insertText:value.insertText??value.name,sortText:value.sortText}));
    if(request.method==='rename'){
      if(typeof request.name!=='string'||!/^[$_\p{ID_Start}][$_\u200C\u200D\p{ID_Continue}]*$/u.test(request.name))throw Error('Choose a valid JavaScript identifier');
      const info=service.getRenameInfo(file,offset,{allowRenameOfImportPath:false});if(!info.canRename)throw Error(info.localizedErrorMessage);
      const edits=service.findRenameLocations(file,offset,false,false,true)??[];const groups=new Map();
      for(const edit of edits){const p=relative(edit.fileName);if(!p)throw Error('Rename reaches a file outside this working copy');let group=groups.get(p);if(!group){const text=read(edit.fileName);group={path:p,content:text,hash:hash(text),edits:[]};groups.set(p,group);}group.edits.push({start:edit.textSpan.start,length:edit.textSpan.length,text:(edit.prefixText??'')+request.name+(edit.suffixText??'')});}
      return [...groups.values()];
    }
    throw Error('Unsupported language request');
  };
};
