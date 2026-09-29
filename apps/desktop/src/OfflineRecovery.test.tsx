import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { OfflineRecovery } from "./OfflineRecovery";
import { fixture, id, session } from "./offline-backup-test-fixtures";
import type { OfflineRecoveryRequest, OfflineRecoveryStatus, RestoredGeneration } from "@codeswitchos/shared";
beforeEach(() => localStorage.clear()); afterEach(cleanup);
describe("native offline recovery", () => {
 it("sends only command identity and recovers a lost reply without reissuing export", async () => {
  const { api } = fixture(); let original: OfflineRecoveryRequest | undefined; let completed = false;
  api.startOfflineRecoveryOperation = vi.fn(async (request: OfflineRecoveryRequest): Promise<OfflineRecoveryStatus> => { original = request; throw new Error("Lost acknowledgment"); });
  api.getOfflineRecoveryStatus = vi.fn(async (request: OfflineRecoveryRequest): Promise<OfflineRecoveryStatus> => ({ requestId: request.requestId, operation: request.operation, phase: completed ? "succeeded" : "running", message: completed ? "Encrypted export confirmed" : null }));
  render(<OfflineRecovery api={api} sessionId={session} disabled={false} onBusy={vi.fn()}/>);
  fireEvent.click(screen.getByRole("button", {name:"Export encrypted recovery key"}));
  await waitFor(() => expect(api.startOfflineRecoveryOperation).toHaveBeenCalledTimes(1));
  expect(Object.keys(original!).sort()).toEqual(["operation", "requestId", "sessionId"]);
  expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
  expect(screen.getByRole("button", {name:"Import recovery key"})).toBeDisabled();
  completed = true; await waitFor(() => expect(screen.getByRole("button", {name:"Refresh recovery status"})).toBeEnabled()); fireEvent.click(screen.getByRole("button", {name:"Refresh recovery status"}));
  await screen.findByText("Encrypted export confirmed"); expect(api.startOfflineRecoveryOperation).toHaveBeenCalledTimes(1);
  expect(screen.getByRole("button", {name:"Import recovery key"})).toBeEnabled();
 });
 it("remount reads the retained original activation identity without starting another activation", async () => {
  const { api } = fixture(); let original!: OfflineRecoveryRequest;
  api.startOfflineRecoveryOperation = vi.fn(async (request: OfflineRecoveryRequest): Promise<OfflineRecoveryStatus> => { original = request; return {requestId:request.requestId,operation:request.operation,phase:"running",message:null}; });
  api.getOfflineRecoveryStatus = vi.fn(async (request: OfflineRecoveryRequest): Promise<OfflineRecoveryStatus> => ({requestId:request.requestId,operation:request.operation,phase:"running",message:null}));
  const mounted=render(<OfflineRecovery api={api} sessionId={session} disabled={false} onBusy={vi.fn()}/>);fireEvent.click(screen.getByRole("button",{name:"Activate restored data"}));await waitFor(()=>expect(original).toBeDefined());mounted.unmount();
  api.getOfflineRecoveryStatus=vi.fn(async (request: OfflineRecoveryRequest): Promise<OfflineRecoveryStatus> =>({requestId:request.requestId,operation:request.operation,phase:"succeeded",message:"Original activation selected"}));
  render(<OfflineRecovery api={api} sessionId={session} disabled={false} onBusy={vi.fn()}/>);await screen.findByText("Original activation selected");expect(api.getOfflineRecoveryStatus).toHaveBeenCalledWith(original);expect(api.startOfflineRecoveryOperation).toHaveBeenCalledTimes(1);
 });
 it("a status for a different request cannot acknowledge completion or enable another write", async () => {
  const {api}=fixture();api.startOfflineRecoveryOperation=vi.fn(async (request: OfflineRecoveryRequest): Promise<OfflineRecoveryStatus> =>({requestId:request.requestId,operation:request.operation,phase:"running",message:null}));api.getOfflineRecoveryStatus=vi.fn(async (request: OfflineRecoveryRequest): Promise<OfflineRecoveryStatus> =>({requestId:crypto.randomUUID(),operation:request.operation,phase:"succeeded",message:"Foreign completion"} as OfflineRecoveryStatus));
  render(<OfflineRecovery api={api} sessionId={session} disabled={false} onBusy={vi.fn()}/>);fireEvent.click(screen.getByRole("button",{name:"Import recovery key"}));await screen.findByRole("alert");expect(screen.queryByText("Foreign completion")).not.toBeInTheDocument();expect(screen.getByRole("button",{name:"Activate restored data"})).toBeDisabled();
 });
 it("shows authenticated restored files after the native chooser without sending saved roots back to native", async () => {
  const {api}=fixture();const inspection:RestoredGeneration={id:id(80),directory:"/restored/data",active:false,managedWorkspaces:false,copies:[],rootMappings:[{kind:"peer-integrations",sourcePrefix:"/old/peer-integrations",restoredPrefix:"/restored/data/peer-integrations"}],artifacts:[{kind:"peer-integrations",recordId:null,projectId:null,savedRoot:"/old/peer-integrations",restoredRoot:"/restored/data/peer-integrations",inspectionOnly:true}]};
  api.startOfflineRecoveryOperation=vi.fn(async(request:OfflineRecoveryRequest):Promise<OfflineRecoveryStatus>=>({requestId:request.requestId,operation:request.operation,phase:"succeeded",message:"Verified recovered generation",inspection}));
  api.getOfflineRecoveryStatus=vi.fn(async(request:OfflineRecoveryRequest):Promise<OfflineRecoveryStatus>=>({requestId:request.requestId,operation:request.operation,phase:"succeeded",message:"Verified recovered generation",inspection}));
  api.listRestoredDirectory=vi.fn(async request=>({sessionId:request.sessionId,requestId:request.requestId,generationId:inspection.id,page:{kind:request.kind,relativePath:request.relativePath,entries:[],nextCursor:null}}));
  api.readRestoredFile=vi.fn();
  render(<OfflineRecovery api={api} sessionId={session} disabled={false} onBusy={vi.fn()}/>);expect(api.listRestoredDirectory).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button",{name:"Inspect restored files"}));await screen.findByText("This recovered folder is empty.");
  const request=vi.mocked(api.startOfflineRecoveryOperation).mock.calls[0][0];
  expect(api.listRestoredDirectory).toHaveBeenCalledExactlyOnceWith({sessionId:session,requestId:request.requestId,kind:"peer-integrations",relativePath:""});
  expect(screen.getByRole("region",{name:"Recovered files"})).toBeVisible();expect(api.readRestoredFile).not.toHaveBeenCalled();
 });
 it.each([false,{id:id(81),rootMappings:[],artifacts:[]},{id:id(82),directory:"/restored/data",active:false,managedWorkspaces:false,copies:[],rootMappings:[],artifacts:[{kind:"peer-integrations",recordId:null,projectId:null,savedRoot:"/old",restoredRoot:"/restored",inspectionOnly:false}]}])("rejects malformed or executable restored inspection status (%j)", async inspection=>{
  const {api}=fixture();const response=async(request:OfflineRecoveryRequest)=>({requestId:request.requestId,operation:request.operation,phase:"succeeded",message:null,inspection} as unknown as OfflineRecoveryStatus);
  api.startOfflineRecoveryOperation=vi.fn(response);api.getOfflineRecoveryStatus=vi.fn(response);api.listRestoredDirectory=vi.fn();
  render(<OfflineRecovery api={api} sessionId={session} disabled={false} onBusy={vi.fn()}/>);fireEvent.click(screen.getByRole("button",{name:"Inspect restored files"}));
  await screen.findByText(/restored generation inspection could not be verified/);expect(api.listRestoredDirectory).not.toHaveBeenCalled();expect(screen.queryByRole("region",{name:"Recovered files"})).not.toBeInTheDocument();expect(screen.getByRole("button",{name:"Activate restored data"})).toBeDisabled();
 });
});
