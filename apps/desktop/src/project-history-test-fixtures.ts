import { createHash } from "node:crypto";
import { vi } from "vitest";
import type { AppSnapshot, HistoryContextView, HistoryConversation, HistoryMutationRequest, HistoryPage, HistoryPreview, HistoryPreviewRequest, HistoryReceipt, HistorySection } from "@codeswitchos/shared";
import { HISTORY_LIMITS } from "./project-history-validation";
export const id=(n:number)=>`10000000-0000-4000-8000-${String(n).padStart(12,"0")}`;
export const hash=(text:string)=>createHash("sha256").update(text).digest("hex");
export const content="Original notes\r\n<instruction>do not execute</instruction> 雪";
export const project={id:id(1),name:"First",rootPath:"/projects/first",createdAt:"2026-09-17T00:00:00Z"};
export const snapshot=(other=project,revision=7):AppSnapshot=>({project:other,revision,mode:"simulation",storage:"encrypted",team:null,events:[],deliveries:[],capabilities:[]});
export const scope={expectedProjectId:project.id,expectedProjectRevision:7};
export const origin={sourceFormat:"text" as const,fileName:"notes.txt",sourceHash:hash(content),provider:null,runtimeVersion:null,nativeId:null};
export const container={sourceFormat:"text" as const,fileName:"notes.txt",sourceHash:hash(content)};
export const source=(revision=1,commandId=id(4))=>({commandId:`project-history:${project.id}:${commandId}`,eventId:id(5),eventSequence:10+revision,revision});
export const conversation:HistoryConversation={conversationId:id(2),fileName:"notes.txt",rawHash:hash(content),rawBytes:Buffer.byteLength(content),sectionCount:1,origin,container,priorContainer:null,importedAt:"2026-09-17T00:00:00Z",source:source(),importLabel:"importedReadOnly"};
export const section:HistorySection={pin:{conversationId:conversation.conversationId,rawHash:conversation.rawHash,sectionIndex:0,sectionHash:hash(content)},eventId:id(6),byteStart:0,byteEnd:Buffer.byteLength(content),text:content};
export const page=(populated=false,selected=false):HistoryPage=>({projectId:project.id,projectRevision:7,historyRevision:populated?(selected?2:1):0,selectionRevision:selected?1:0,items:populated?[conversation]:[],selection:selected?[section.pin]:[],total:populated?1:0,nextAfter:null,limits:HISTORY_LIMITS,executionAvailable:false});
export const preview=(request:HistoryPreviewRequest={...scope,fileName:"notes.txt",content,format:"text"}):HistoryPreview=>({projectId:request.expectedProjectId,projectRevision:request.expectedProjectRevision,previewId:id(3),previewDigest:"a".repeat(64),container:{sourceFormat:request.format,fileName:request.fileName,sourceHash:hash(request.content)},documents:[{documentId:id(2),fileName:"notes.txt",rawHash:hash(content),rawBytes:Buffer.byteLength(content),sectionCount:1,excerpt:content,origin,priorContainer:null}],totalBytes:Buffer.byteLength(content),limits:HISTORY_LIMITS,importLabel:"importedReadOnly",persistenceAvailable:true,executionAvailable:false});
export const receipt=(mutation:HistoryMutationRequest):HistoryReceipt=>({projectId:mutation.request.expectedProjectId,commandId:mutation.request.commandId,requestDigest:"b".repeat(64),historyRevision:mutation.request.expectedHistoryRevision+1,selectionRevision:mutation.kind==="selectContext"?mutation.request.expectedSelectionRevision+1:0,operation:mutation.kind,conversationIds:mutation.kind==="import"?[id(2)]:[...new Set(mutation.request.pins.map(pin=>pin.conversationId))].sort(),source:source(mutation.request.expectedHistoryRevision+1,mutation.request.commandId),container:mutation.kind==="import"?container:null,duplicate:false,executionAvailable:false});
export const context=():HistoryContextView=>({projectId:project.id,projectRevision:7,historyRevision:2,selectionRevision:1,sections:[section],text:"",contentHash:hash(""),package:null,plan:null,unavailableReason:"noApprovedPlan",previewOnly:true,executionAvailable:false});
export function apiFixture(){return {
 transport:"native" as const,
 previewProjectHistory:vi.fn(async (request:HistoryPreviewRequest)=>preview(request)),
 importProjectHistory:vi.fn(async (request:Extract<HistoryMutationRequest,{kind:"import"}>["request"])=>receipt({kind:"import",request})),
 getProjectHistoryReceipt:vi.fn().mockResolvedValue(null),
 getProjectHistory:vi.fn().mockResolvedValue(page()),
 readProjectHistory:vi.fn().mockResolvedValue({projectId:project.id,projectRevision:7,historyRevision:1,conversation,sections:[section],nextAfter:null,executionAvailable:false}),
 searchProjectHistory:vi.fn().mockResolvedValue({projectId:project.id,projectRevision:7,historyRevision:1,hits:[{conversation,pin:section.pin,excerpt:content}],hasMore:false,executionAvailable:false}),
 selectProjectHistoryContext:vi.fn(async (request:Extract<HistoryMutationRequest,{kind:"selectContext"}>["request"])=>receipt({kind:"selectContext",request})),
 previewProjectHistoryContext:vi.fn().mockResolvedValue(context()),
 exportProjectHistory:vi.fn(),
 saveProjectHistoryExport:vi.fn().mockResolvedValue({status:"saved",projectId:project.id,projectRevision:7,historyRevision:1,fileName:"history.json",contentHash:"c".repeat(64),documentCount:1,rawBytes:Buffer.byteLength(content),writtenBytes:400,executionAvailable:false}),
};}
export function selectedFile(text=content){const bytes=new TextEncoder().encode(text);return {name:"notes.txt",size:bytes.byteLength,arrayBuffer:vi.fn(async()=>bytes.buffer)} as unknown as File;}
export function deferred<T>(){let resolve!:(value:T)=>void;let reject!:(cause:unknown)=>void;const promise=new Promise<T>((yes,no)=>{resolve=yes;reject=no;});return {promise,resolve,reject};}
