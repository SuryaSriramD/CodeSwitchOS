import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { ChatExportCheckpointRequest, ChatExportOperation, ChatExportSaveRequest } from "@codeswitchos/shared";
import fixture from "../../../docs/fixtures/chat-export-wire-v1.json";
import { CheckpointArchiveExport } from "./ChatArchiveExport";
import { acceptExportUpdate, validateChatExportOperation } from "./chat-export-validation";
import { deferred } from "./project-history-test-fixtures";
const selected = { conversationId: "10000000-0000-4000-8000-000000000003", checkpointCommandId: "10000000-0000-4000-8000-000000000004", expectedDigest: "a".repeat(64) };
function ready(id:string): ChatExportOperation {
  const selection = { previewOperationId:id,codec:"codeswitchos.continuation-checkpoint.evidence.v1" as const,count:1,selectors:[selected],normalizedBytes:100,digest:"b".repeat(64),maxSelected:16 as const,maxNormalizedBytes:1048576 as const };
  return { ...structuredClone(fixture.ready),operationId:id,checkpoints:selection,
    progress:{...structuredClone(fixture.ready.progress),checkpoints:{afterIndex:1,normalizedBytes:100,digest:selection.digest}},
    seal:{...structuredClone(fixture.ready.seal),format:"codeswitchos.project-evidence.v4",checkpoints:selection} } as ChatExportOperation;
}
function apiFixture() {return {transport:"native",getChatExportContext:vi.fn().mockResolvedValue(structuredClone(fixture.context)),
  previewChatExport:vi.fn(),previewCheckpointExport:vi.fn(async(r:ChatExportCheckpointRequest)=>ready(r.requestId)),
  inspectChatExport:vi.fn(),saveChatExport:vi.fn(async(r:ChatExportSaveRequest)=>{
    const source=ready(r.previewOperationId);if(source.phase!=="ready") throw new Error("fixture");const {seal:_seal,...rest}=source;return {...rest,phase:"choosingDestination",operationId:r.requestId,operationKind:"save",controlRevision:1,
      progress:{...source.progress,revision:1,afterSequence:0,checkpoints:{afterIndex:0,normalizedBytes:0,digest:"c".repeat(64)}}} as ChatExportOperation;
  }),cancelChatExport:vi.fn(),listChatExportOperations:vi.fn()};}
function view(api:ReturnType<typeof apiFixture>, enabled=true, checkpoint:typeof selected|null=selected,generation=1,revision=1) {
 return <CheckpointArchiveExport api={api} projectId={fixture.context.projectId} snapshotRevision={revision} checkpoint={checkpoint} enabled={enabled} observationGeneration={generation}/>;
}
const clickPreview=()=>fireEvent.click(screen.getByRole("button",{name:"Preview export with selected checkpoint"}));
describe("selected checkpoint uses the original export owner",()=>{
 it("previews one explicit selected source and saves only with the existing explicit Save action",async()=>{
  const api=apiFixture();render(view(api));expect(api.previewCheckpointExport).not.toHaveBeenCalled();clickPreview();
  const save=await screen.findByRole("button",{name:"Choose destination and export this preview"});expect(api.previewChatExport).not.toHaveBeenCalled();expect(api.saveChatExport).not.toHaveBeenCalled();
  expect(api.previewCheckpointExport).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({checkpoints:[selected],expectedLifecycleGeneration:7}));
  fireEvent.click(save);await waitFor(()=>expect(api.saveChatExport).toHaveBeenCalledOnce());
  expect(api.saveChatExport.mock.calls[0][0]).toEqual(expect.objectContaining({previewOperationId:api.previewCheckpointExport.mock.calls[0][0].requestId,previewDigest:fixture.ready.seal.previewDigest}));
 });
 it("keeps a lost original across selection away-and-back without accepting its late reply or resubmitting",async()=>{
  const api=apiFixture(),pending=deferred<ChatExportOperation>();api.previewCheckpointExport.mockReturnValue(pending.promise);const rendered=render(view(api));clickPreview();await waitFor(()=>expect(api.previewCheckpointExport).toHaveBeenCalledOnce());
  const id=api.previewCheckpointExport.mock.calls[0][0].requestId;
  rendered.rerender(view(api,true,{...selected,conversationId:"20000000-0000-4000-8000-000000000002"}));rendered.rerender(view(api));
  await act(async()=>pending.resolve(ready(id)));expect(screen.queryByRole("button",{name:"Choose destination and export this preview"})).toBeNull();
  expect(screen.getByRole("button",{name:"Preview export with selected checkpoint"})).toBeDisabled();
  api.inspectChatExport.mockResolvedValue(ready(id));fireEvent.click(screen.getByRole("button",{name:"Inspect original export status"}));await screen.findByRole("button",{name:"Choose destination and export this preview"});expect(api.previewCheckpointExport).toHaveBeenCalledOnce();
 });
 it("invalidates displayed selection on access/lifecycle drift while preserving its original inspection",async()=>{
  const api=apiFixture();const rendered=render(view(api));clickPreview();await screen.findByRole("button",{name:"Choose destination and export this preview"});const id=api.previewCheckpointExport.mock.calls[0][0].requestId;
  rendered.rerender(view(api,false,null,2,2));expect(screen.queryByRole("button",{name:"Choose destination and export this preview"})).toBeNull();expect(screen.getByRole("button",{name:"Preview export with selected checkpoint"})).toBeDisabled();
  api.inspectChatExport.mockResolvedValue(ready(id));fireEvent.click(screen.getByRole("button",{name:"Inspect original export status"}));await waitFor(()=>expect(api.inspectChatExport).toHaveBeenCalledWith({projectId:fixture.context.projectId,operationId:id}));expect(api.saveChatExport).not.toHaveBeenCalled();
 });
 it("refuses a returned preview that omits or substitutes the selected identity",async()=>{
  const api=apiFixture();api.previewCheckpointExport.mockImplementation(async r=>({...structuredClone(fixture.ready),operationId:r.requestId}) as ChatExportOperation);render(view(api));clickPreview();await screen.findByRole("alert");expect(screen.queryByRole("button",{name:"Choose destination and export this preview"})).toBeNull();expect(api.saveChatExport).not.toHaveBeenCalled();
 });
});
describe("v4 exact selected commitment validation",()=>{
 it("preserves old v1 status acceptance without adding selected fields",()=>{expect(validateChatExportOperation(structuredClone(fixture.ready) as ChatExportOperation,{projectId:fixture.ready.projectId,operationId:fixture.ready.operationId}).checkpoints).toBeUndefined();});
 it("refuses out of bound, mismatched, or incomplete selected seals",()=>{
  const id=fixture.ready.operationId;for(const mutate of [
    (v:ChatExportOperation)=>{v.checkpoints!.count=17;},
    (v:ChatExportOperation)=>{v.checkpoints!.normalizedBytes=1048577;},
    (v:ChatExportOperation)=>{v.progress.checkpoints!.afterIndex=0;},
    (v:ChatExportOperation)=>{v.progress.checkpoints!.digest="f".repeat(64);},
  ]) {const value=ready(id);mutate(value);expect(()=>validateChatExportOperation(value,{projectId:value.projectId,operationId:id})).toThrow();}
 });
 it("ignores an older original progress response before checking monotonic selected counters",()=>{
  const previous=ready(fixture.ready.operationId),older=ready(fixture.ready.operationId);
  previous.controlRevision=3;previous.progress.revision=4;older.controlRevision=2;older.progress.revision=2;
  older.progress.checkpoints={afterIndex:0,normalizedBytes:0,digest:"c".repeat(64)};
  expect(acceptExportUpdate(previous,older)).toBe(false);
  const regressed=ready(fixture.ready.operationId);regressed.controlRevision=4;regressed.progress.revision=5;
  regressed.progress.checkpoints={afterIndex:0,normalizedBytes:0,digest:"c".repeat(64)};
  expect(()=>acceptExportUpdate(previous,regressed)).toThrow();
 });
 it("refuses changing an already observed original selection even at a later revision",()=>{
  const previous=ready(fixture.ready.operationId),next=ready(fixture.ready.operationId);next.controlRevision++;next.progress.revision++;next.checkpoints!.selectors[0]={...selected,expectedDigest:"e".repeat(64)};
  expect(()=>acceptExportUpdate(previous,next)).toThrow();
 });
});
