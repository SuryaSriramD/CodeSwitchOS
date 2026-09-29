import * as monaco from 'monaco-editor';
import type { IdeWorkspace } from './workspace';
import type { SourceLocation } from './services';
export const modelUri=(projectId:string,path:string)=>monaco.Uri.from({scheme:'codeswitchos',authority:'project',path:`/${projectId}/${path}`});
export function installProjectServices(workspace:IdeWorkspace){
 const service=workspace.development;
 const pathOf=(model:monaco.editor.ITextModel)=>{const prefix=`/${workspace.scopeKey??''}/`;if(model.uri.scheme!=='codeswitchos'||!model.uri.path.startsWith(prefix))return null;return model.uri.path.slice(prefix.length);};
 const range=(item:SourceLocation)=>new monaco.Range(item.line,item.column,item.endLine,item.endColumn);
 const providers:monaco.IDisposable[]=[];
 const location=(item:SourceLocation)=>({uri:modelUri(workspace.scopeKey!,item.path),range:range(item)});
 for(const language of ['typescript','javascript','rust']){
  providers.push(monaco.languages.registerDefinitionProvider(language,{async provideDefinition(model,position,token){const path=pathOf(model);if(!path)return null;const result=await service.languageRequest<SourceLocation[]>({method:'definition',path,offset:model.getOffsetAt(position)});return token.isCancellationRequested?null:result.map(location);}}));
  providers.push(monaco.languages.registerReferenceProvider(language,{async provideReferences(model,position,_context,token){const path=pathOf(model);if(!path)return null;const result=await service.languageRequest<SourceLocation[]>({method:'references',path,offset:model.getOffsetAt(position)});return token.isCancellationRequested?null:result.map(location);}}));
  providers.push(monaco.languages.registerHoverProvider(language,{async provideHover(model,position,token){const path=pathOf(model);if(!path)return null;const result=await service.languageRequest<(SourceLocation&{text:string;documentation:string})|null>({method:'hover',path,offset:model.getOffsetAt(position)});return !result||token.isCancellationRequested?null:{range:range(result),contents:[{value:'```'+language+'\n'+result.text+'\n```'},{value:result.documentation}]};}}));
  providers.push(monaco.languages.registerCompletionItemProvider(language,{triggerCharacters:['.'],async provideCompletionItems(model,position,_context,token){const path=pathOf(model);if(!path)return {suggestions:[]};const result=await service.languageRequest<{label:string;kind:string;insertText:string;sortText:string}[]>({method:'completion',path,offset:model.getOffsetAt(position)});const word=model.getWordUntilPosition(position),r=new monaco.Range(position.lineNumber,word.startColumn,position.lineNumber,word.endColumn);return {suggestions:token.isCancellationRequested?[]:result.map(item=>({...item,kind:monaco.languages.CompletionItemKind.Variable,range:r}))};}}));
 }
 providers.push(monaco.editor.registerEditorOpener({openCodeEditor(_editor,resource,selection){if(resource.scheme!=='codeswitchos')return false;const prefix=`/${workspace.scopeKey??''}/`;if(!resource.path.startsWith(prefix))return false;void workspace.openFile(resource.path.slice(prefix.length),selection?('lineNumber'in selection?selection.lineNumber:selection.startLineNumber):1);return true;}}));
 return ()=>providers.forEach(provider=>provider.dispose());
}
