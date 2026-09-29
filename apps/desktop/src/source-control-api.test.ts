import { describe, expect, it, vi } from "vitest";
import { createSourceControlApi } from "./source-control-api";
describe("native source control API", () => {
  it("forwards exact scoped requests and caller-owned operation IDs", async () => {
    const invoke=vi.fn().mockResolvedValue(null); const api=createSourceControlApi(invoke);
    const scope={expectedProjectId:"project",expectedProjectRevision:3,repositoryId:"original"};
    const request={...scope,requestId:"request",stateToken:"token",action:{kind:"stage" as const,paths:["a.txt"]}};
    await api.getSourceControlStatus(scope); await api.startSourceControlOperation(request);
    await api.getSourceControlOperation({...scope,requestId:request.requestId});
    expect(invoke).toHaveBeenNthCalledWith(1,"get_source_control_status",{request:scope});
    expect(invoke).toHaveBeenNthCalledWith(2,"start_source_control_operation",{request});
    expect(invoke).toHaveBeenNthCalledWith(3,"get_source_control_operation",{request:{...scope,requestId:"request"}});
  });
  it("browser preview cannot fabricate Git status or operations", async () => {
    const api=createSourceControlApi(null);
    await expect(api.getSourceControlStatus({expectedProjectId:"project",expectedProjectRevision:1,repositoryId:"original"})).rejects.toThrow("native desktop");
  });
});
