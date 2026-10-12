import { describe, it, expect, vi } from "vitest";
import type { ExternalHistoryRequest } from "@codeswitchos/shared";
import { createExternalHistoryApi } from "./external-history-api";
const original = "11111111-1111-4111-8111-111111111111", project = "22222222-2222-4222-8222-222222222222", action = "33333333-3333-4333-8333-333333333333";
const view = () => ({ original, project, started: false, stopped: false, returned: false, joined: false });
const request = (): ExternalHistoryRequest => ({ kind: "page", project, after: null, upperBound: null, limit: 32 });
const empty = () => ({ kind: "page", project, page: { actions: [], after: null, upperBound: null, hasMore: false } });
describe("authenticated local GitHub history adapter", () => {
  it("retains the frozen read selection before using the native original once", async () => {
    const invoke = vi.fn().mockResolvedValue(view()), api = createExternalHistoryApi(invoke), selected = request();
    await api.prepare(selected); selected.project = action; invoke.mockResolvedValue(empty());
    await expect(api.read(original)).resolves.toEqual(empty()); await expect(api.read(original)).rejects.toThrow();
    expect(invoke.mock.calls).toEqual([["prepare_github_history_read", { request: request() }], ["read_github_history", { original }]]);
  });
  it("rejects unprepared read, routing credentials, cross-project cursors and oversized pages before IPC", async () => {
    const invoke = vi.fn(), api = createExternalHistoryApi(invoke);
    await expect(api.read(original)).rejects.toThrow();
    for (const bad of [{ ...request(), token: "private" }, { ...request(), limit: 129 }, { ...request(), after: `project.external.action.v1.${action}.${original}` }]) await expect(api.prepare(bad as ExternalHistoryRequest)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
  it("discovery permits status and Stop, never recovering a submission capability", async () => {
    const invoke = vi.fn().mockResolvedValue([view()]), api = createExternalHistoryApi(invoke);
    await api.list(); await expect(api.read(original)).rejects.toThrow();
    invoke.mockResolvedValue(view()); await api.status(original); await api.stop(original);
    expect(invoke.mock.calls.map(c => c[0])).toEqual(["get_github_history_reads", "github_history_read_status", "cancel_github_history_read"]);
  });
  it("rejects cursor drift, duplicate identities and unexpected secret metadata", async () => {
    const key = `project.external.action.v1.${project}.${action}`, status = { original: action, phase: "completed", stopped: false, failure: null };
    for (const bad of [
      { ...empty(), project: action },
      { ...empty(), token: "private" },
      { kind: "page", project, page: { actions: [status], after: key, upperBound: null, hasMore: false } },
      { kind: "page", project, page: { actions: [status, status], after: key, upperBound: key, hasMore: false } },
    ]) { const invoke = vi.fn().mockResolvedValue(view()), api = createExternalHistoryApi(invoke); await api.prepare(request()); invoke.mockResolvedValue(bad); await expect(api.read(original)).rejects.toThrow(); }
  });
  it("binds exact evidence to the requested action and bounds the remote result", async () => {
    const evidence = { project, session: original, setupOriginal: original, approvalOriginal: original, status: { original: action, phase: "completed", stopped: false, failure: null }, tool: "issue_read", arguments: { issue_number: 1 }, catalogDigest: "a".repeat(64), consentDigest: "b".repeat(64), wireDigest: "c".repeat(64), sdkRequestId: 1, result: { text: "<script>remote content</script>" } };
    for (const changed of [evidence, { ...evidence, status: { ...evidence.status, original } }, { ...evidence, result: "x".repeat(310 * 1024) }]) {
      const invoke = vi.fn().mockResolvedValue(view()), api = createExternalHistoryApi(invoke); await api.prepare({ kind: "action", project, original: action }); invoke.mockResolvedValue({ kind: "action", evidence: changed });
      if (changed === evidence) await expect(api.read(original)).resolves.toEqual({ kind: "action", evidence }); else await expect(api.read(original)).rejects.toThrow();
    }
  });
});

it("publication outcome history binds the exact original revision and cannot recover a write capability", async () => {
  const selected: ExternalHistoryRequest = { kind: "publicationWorkflow", project, original: action, revision: 3 };
  const saved = { project, original: action, approval: original, revision: 3, phase: "intent", previewDigest: "a".repeat(64), restDigest: "b".repeat(64), gitDataDigest: "c".repeat(64), request: { index: 0, kind: "blob", digest: "d".repeat(64), expectedOid: "e".repeat(40) }, observation: null, stopped: false };
  for (const outcome of [saved, { ...saved, revision: 2 }, { ...saved, original }, { ...saved, qualified: true }]) {
    const invoke = vi.fn().mockResolvedValue(view()), api = createExternalHistoryApi(invoke); await api.prepare(selected);
    invoke.mockResolvedValue({ kind: "publicationWorkflow", outcome });
    if (outcome === saved) await expect(api.read(original)).resolves.toEqual({ kind: "publicationWorkflow", outcome });
    else await expect(api.read(original)).rejects.toThrow();
    await expect(api.read(original)).rejects.toThrow();
    expect(invoke.mock.calls.map(v => v[0])).toEqual(["prepare_github_history_read", "read_github_history"]);
  }
});

const issueRecord = () => ({original:action,project,revision:2,phase:"prepared",issueAction:original,issueNumber:1,owner:"org",repository:"repo",provider:"claude",title:"Recorded task",instructions:"Recorded implementation request",copyId:`agent:${action}`,baseline:"a".repeat(64),sourceCommit:"b".repeat(40),preparedCopy:{projectId:project,workingCopyId:`agent:${action}`,rootGeneration:"retained-generation"},baselineCommit:"c".repeat(40)});
it("cold issue task records bind exact revision and never grant submission",async()=>{
 const selected:ExternalHistoryRequest={kind:"issueTask",project,original:action,revision:2};
 for(const record of [issueRecord(),{...issueRecord(),original},{...issueRecord(),revision:1},{...issueRecord(),qualified:true}]){
  const invoke=vi.fn().mockResolvedValue(view()),api=createExternalHistoryApi(invoke);await api.prepare(selected);invoke.mockResolvedValue({kind:"issueTask",task:record});
  if(record.original===action && record.revision===2 && !Object.hasOwn(record,"qualified"))await expect(api.read(original)).resolves.toEqual({kind:"issueTask",task:record});else await expect(api.read(original)).rejects.toThrow();
  await expect(api.read(original)).rejects.toThrow();expect(invoke.mock.calls.map(v=>v[0])).toEqual(["prepare_github_history_read","read_github_history"]);
 }
});
it("issue task catalogue freezes the page watermark and refuses duplicates or foreign source keys",async()=>{
 const key=`project.github.issue-task.v1.${project}.${action}`,selected:ExternalHistoryRequest={kind:"issueTasks",project,after:null,upperBound:key,limit:8};
 const page={tasks:[issueRecord()],after:key,upperBound:key,hasMore:false};
 for(const saved of [page,{...page,tasks:[issueRecord(),issueRecord()]},{...page,upperBound:null},{...page,after:`project.external.action.v1.${project}.${action}`}]){
  const invoke=vi.fn().mockResolvedValue(view()),api=createExternalHistoryApi(invoke);await api.prepare(selected);invoke.mockResolvedValue({kind:"issueTasks",project,page:saved});
  if(saved===page)await expect(api.read(original)).resolves.toEqual({kind:"issueTasks",project,page});else await expect(api.read(original)).rejects.toThrow();
 }
 const invoke=vi.fn(),api=createExternalHistoryApi(invoke);await expect(api.prepare({...selected,limit:9})).rejects.toThrow();expect(invoke).not.toHaveBeenCalled();
});
