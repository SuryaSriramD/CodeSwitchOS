import { useEffect, useRef, useState } from "react";
import { createModelReference, type IReference, type ITextFileEditorModel } from "@codingame/monaco-vscode-api/monaco";
import { bindEditorServices } from "./editor-services";
import { modelUri } from "./monaco-services";
import * as monaco from "monaco-editor";
import {installExtensionContributions,restoreExtensionTheme,formatExtensionDocument} from "../extensions/host";
import type { IdeWorkspace } from "./workspace";
import { installProjectServices } from "./monaco-services";
import { editorLifecycle } from "./editor-lifecycle";

export interface EditorProblem { line: number; column: number; message: string; severity: "error" | "warning" | "info"; }
interface Props {
  workspace?: IdeWorkspace;
  projectId: string; path: string; content: string; line: number; readOnly: boolean; visible: boolean;
  onChange(content: string): void; onSave(): void; onProblems(problems: EditorProblem[]): void;
  onSelectionLine?(line: number): void;
}
function language(path: string) {
  const name = path.split("/").at(-1)?.toLowerCase() ?? "", extension = name.split(".").at(-1) ?? "";
  return ({ ts: "typescript", tsx: "typescript", js: "javascript", jsx: "javascript", mjs: "javascript", cjs: "javascript", json: "json", css: "css", scss: "scss", html: "html", md: "markdown", mdx: "markdown", rs: "rust", py: "python", sh: "shell", zsh: "shell", toml: "ini", yml: "yaml", yaml: "yaml", sql: "sql", go: "go", java: "java", c: "c", h: "cpp", cpp: "cpp", swift: "swift", xml: "xml", svg: "xml" } as Record<string, string>)[extension] ?? (name === "dockerfile" ? "dockerfile" : "plaintext");
}

export default function MonacoEditor(props: Props) {
  const editor = useRef<monaco.editor.IStandaloneCodeEditor | null>(null), callbacks = useRef(props); callbacks.current = props;
  const [rename, setRename] = useState<{path:string;offset:number;name:string;uri:string;workspace:IdeWorkspace;bindingGeneration:number;activationGeneration:number;model:monaco.editor.ITextModel;version:number}|null>(null);
  const bindingGeneration = useRef(0);
  const decorations = useRef<monaco.editor.IEditorDecorationsCollection|null>(null);
  const container = useRef<HTMLDivElement>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [ready, setReady] = useState(false);
  const uri = modelUri(props.workspace?.scopeKey ?? props.projectId, props.path).toString();
  useEffect(() => {
    const workspace = props.workspace;
    let identity = workspace ? `${workspace.scopeKey}:${workspace.projectRevision}` : null;
    bindingGeneration.current++;
    return workspace?.subscribe(() => {
      const next = `${workspace.scopeKey}:${workspace.projectRevision}`;
      if (next !== identity) { identity = next; bindingGeneration.current++; setRename(null); }
    });
  }, [props.workspace]);
  const onMount = (instance: monaco.editor.IStandaloneCodeEditor) => {
    editor.current = instance;
    instance.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS, () => callbacks.current.onSave());
    const format = async (selection: boolean) => {
      const model = instance.getModel(); if (!model || callbacks.current.readOnly) return;
      try { await formatExtensionDocument(monaco, model, selection ? instance.getSelection() ?? undefined : undefined, () => modelUri(callbacks.current.workspace?.scopeKey ?? callbacks.current.projectId, callbacks.current.path).toString() === model.uri.toString() && !callbacks.current.readOnly && editor.current === instance && instance.getModel() === model); setFailure(null); }
      catch (error) { setFailure(String(error)); }
    };
    instance.addAction({ id: 'codeswitch.formatDocument', label: 'Format document', keybindings: [monaco.KeyMod.Shift | monaco.KeyMod.Alt | monaco.KeyCode.KeyF], contextMenuGroupId: '1_modification', run: () => format(false) });
    instance.addAction({ id: 'codeswitch.formatSelection', label: 'Format selection', contextMenuGroupId: '1_modification', run: () => format(true) });
    instance.revealLineInCenter(callbacks.current.line);
    instance.setPosition({ lineNumber: callbacks.current.line, column: 1 });
    instance.onDidChangeCursorPosition(event => callbacks.current.onSelectionLine?.(event.position.lineNumber));
    decorations.current = instance.createDecorationsCollection();
    instance.addAction({id:'codeswitch.rename',label:'Rename symbol across project',keybindings:[monaco.KeyCode.F2],contextMenuGroupId:'1_modification',run:()=>{const model=instance.getModel(),position=instance.getPosition(),workspace=callbacks.current.workspace;if(model&&position&&!callbacks.current.readOnly&&workspace?.development.available)setRename({path:callbacks.current.path,offset:model.getOffsetAt(position),name:model.getWordAtPosition(position)?.word??'',uri:model.uri.toString(),workspace,bindingGeneration:bindingGeneration.current,activationGeneration:editorLifecycle.generation,model,version:model.getVersionId()});}});
    instance.onMouseDown(event=>{if(event.target.type===monaco.editor.MouseTargetType.GUTTER_GLYPH_MARGIN&&event.target.position)callbacks.current.workspace?.development.toggleBreakpoint(callbacks.current.path,event.target.position.lineNumber);});
  };
  useEffect(() => {
    let cancelled = false, reference: IReference<ITextFileEditorModel> | undefined;
    let instance: monaco.editor.IStandaloneCodeEditor | undefined;
    const subscriptions: monaco.IDisposable[] = [];
    setReady(false); setFailure(null); setRename(null);
    void (async () => {
      await bindEditorServices(callbacks.current.workspace);
      await restoreExtensionTheme(monaco);
      if (cancelled || !container.current) return;
      installExtensionContributions(monaco);
      reference = await createModelReference(monaco.Uri.parse(uri));
      if (cancelled) { reference.dispose(); return; }
      const model = reference.object.textEditorModel;
      if (!model) throw new Error("The editor model could not be loaded.");
      if (model.getValue() !== callbacks.current.content) model.setValue(callbacks.current.content);
      monaco.editor.setModelLanguage(model, language(callbacks.current.path));
      instance = monaco.editor.create(container.current, { model, editContext: false, glyphMargin: true, automaticLayout: true,
        readOnly: callbacks.current.readOnly, minimap: { enabled: false }, fontFamily: "Menlo, Monaco, monospace", fontSize: 13,
        lineHeight: 21, padding: { top: 16 }, scrollBeyondLastLine: false, tabSize: 2, renderLineHighlight: "line", wordWrap: "off",
        accessibilitySupport: "auto", ariaLabel: `File editor: ${callbacks.current.path}` });
      onMount(instance);
      subscriptions.push(model.onDidChangeContent(() => { if (!cancelled && modelUri(callbacks.current.workspace?.scopeKey ?? callbacks.current.projectId, callbacks.current.path).toString() === uri) callbacks.current.onChange(model.getValue()); }));
      subscriptions.push(monaco.editor.onDidChangeMarkers(resources => {
        if (!cancelled && resources.some(resource => resource.toString() === uri)) callbacks.current.onProblems(monaco.editor.getModelMarkers({ resource: model.uri }).map(marker => ({ line: marker.startLineNumber, column: marker.startColumn, message: marker.message, severity: marker.severity === monaco.MarkerSeverity.Error ? "error" : marker.severity === monaco.MarkerSeverity.Warning ? "warning" : "info" })));
      }));
      setReady(true);
    })().catch(error => { if (!cancelled) setFailure(String(error)); });
    return () => { cancelled = true; subscriptions.forEach(value => value.dispose()); instance?.dispose(); if (reference) { const held = reference; void held.object.revert({ soft: true }).finally(() => held.dispose()); } editor.current = null; decorations.current = null; };
  }, [uri]);
  useEffect(() => { const model = editor.current?.getModel(); if (model && model.getValue() !== props.content) { const position = editor.current?.getPosition(); model.setValue(props.content); if (position) editor.current?.setPosition(position); } }, [props.content, ready]);
  useEffect(() => { editor.current?.updateOptions({ readOnly: props.readOnly }); }, [props.readOnly, ready]);
  useEffect(() => { if (!ready || !props.workspace?.development.available) return; return installProjectServices(props.workspace); }, [props.workspace, ready]);
  useEffect(()=>{const workspace=props.workspace;if(!workspace?.development.available)return;void workspace.development.refresh();},[props.workspace,props.projectId,props.path]);
  useEffect(()=>{decorations.current?.set((props.workspace?.development.breakpoints.get(props.path)??[]).map(line=>({range:new monaco.Range(line,1,line,1),options:{glyphMarginClassName:'ide-breakpoint-glyph',glyphMarginHoverMessage:{value:'Breakpoint · click to remove'}}})));});
  useEffect(()=>{const model=editor.current?.getModel(),workspace=props.workspace;if(!model||!workspace?.development.available)return;monaco.editor.setModelMarkers(model,'codeswitch-project',workspace.development.problems.filter(problem=>problem.path===props.path).map(problem=>({startLineNumber:problem.line,startColumn:problem.column,endLineNumber:problem.endLine,endColumn:Math.max(problem.column+1,problem.endColumn),message:problem.message,code:String(problem.code),severity:problem.severity==='error'?monaco.MarkerSeverity.Error:problem.severity==='warning'?monaco.MarkerSeverity.Warning:monaco.MarkerSeverity.Info})));});
  useEffect(() => {
    editor.current?.setPosition({ lineNumber: props.line, column: 1 }); editor.current?.revealLineInCenter(props.line);
  }, [props.path, props.line]);
  useEffect(() => { if (props.visible) { const frame = requestAnimationFrame(() => editor.current?.layout()); return () => cancelAnimationFrame(frame); } }, [props.visible]);
  const applyRename = async () => {
    if (!rename) return;
    const current = callbacks.current;
    if (current.readOnly || current.workspace !== rename.workspace || modelUri(current.workspace?.scopeKey ?? current.projectId, current.path).toString() !== rename.uri || bindingGeneration.current !== rename.bindingGeneration || editorLifecycle.generation !== rename.activationGeneration || editor.current?.getModel() !== rename.model || rename.model.isDisposed() || rename.model.getVersionId() !== rename.version) {
      setRename(null); setFailure('The file or working copy changed. Start Rename again.'); return;
    }
    const intent = rename;
    try { if (await intent.workspace.development.applyRename(intent.path, intent.offset, intent.name)) setRename(value => value === intent ? null : value); }
    catch (error) { setFailure(String(error)); }
  };
  return <>{rename&&<form className="ide-symbol-rename" onSubmit={event=>{event.preventDefault();void applyRename();}}><label>Rename symbol<input autoFocus aria-label="New symbol name" value={rename.name} onChange={event=>setRename({...rename,name:event.target.value})}/></label><button type="submit">Apply to open buffers</button><button type="button" onClick={()=>setRename(null)}>Cancel</button></form>}<div ref={container} style={{ width: "100%", height: "100%", minHeight: 0 }} />{!ready && !failure && <p className="ide-empty">Opening editor…</p>}{failure && <p role="alert">{ready ? "Editor action failed." : "The editor could not open. Your draft is retained."} {failure}</p>}</>;
}
