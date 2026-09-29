import { render, screen, waitFor, fireEvent } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { GitWorkspacePanel, type GitRead } from "./GitWorkspacePanel";
import { buildHistoryGraph } from "./features/git/history-graph";
import type { ScmStatus } from "@codeswitchos/shared";
import type { SourceControlOwner } from "./source-control-owner";
const projectId="11111111-1111-4111-8111-111111111111", repositoryId="repo-one", oid="a".repeat(40), parent="b".repeat(40);
const status={projectId,projectRevision:2,repositoryId,rootPath:"/Projects/product",head:oid,workingCopies:[{id:repositoryId,name:"Original project",path:"/Projects/product",kind:"original",writable:true,blockedReason:null}]} as ScmStatus;
const owner={canWrite:true,selectRepository:vi.fn(),run:vi.fn()} as unknown as SourceControlOwner;
const commit={id:oid,parents:[parent],author:"Developer",authoredAt:"2026-09-25T10:00:00Z",subject:"Add feature",refs:["HEAD -> main"]};
describe("Git history and worktrees",()=>{
  it("shows real commit metadata and requests the chosen immutable file comparison",async()=>{
    const call=vi.fn(async(command:string)=>({projectId,repositoryId,...(command==="get_git_history"?{commits:[commit],refsToken:"t",nextCursor:null}:command==="get_git_commit_files"?{commit:oid,parent,parents:[parent],files:[{path:"src/app.ts",oldPath:null,status:"M"}]}:{commit:oid,parent,path:"src/app.ts",patch:"@@ -1 +1 @@\n-old\n+new\n",before:"old\n",after:"new\n",binary:false,truncated:false})}));
    render(<GitWorkspacePanel status={status} owner={owner} call={call as GitRead}/>);
    fireEvent.click(await screen.findByRole("button",{name:/Add feature/}));
    fireEvent.click(await screen.findByRole("button",{name:/src\/app.ts/}));
    expect(await screen.findByText(`${parent.slice(0,8)} → ${oid.slice(0,8)}`,{exact:false})).toBeTruthy();
    expect(call).toHaveBeenLastCalledWith("get_git_commit_diff",{request:{expectedProjectId:projectId,expectedProjectRevision:2,repositoryId,commit:oid,parent,path:"src/app.ts"}});
  });
  it("rejects crossed-project replies and never displays another project's commits",async()=>{
    const call=vi.fn(async()=>({projectId:"other-project",repositoryId,commits:[commit],refsToken:"t",nextCursor:null}));
    render(<GitWorkspacePanel status={status} owner={owner} call={call as GitRead}/>);
    expect(await screen.findByRole("alert")).toHaveTextContent("different working copy");expect(screen.queryByText("Add feature")).toBeNull();
  });
  it("creates a named worktree at the displayed destination through the retained SCM owner",async()=>{
    const run=vi.fn();const call=vi.fn(async(command:string)=>({projectId,repositoryId,...(command==="get_git_history"?{commits:[],refsToken:"t",nextCursor:null}:{records:[]})}));
    render(<GitWorkspacePanel status={status} owner={{...owner,run} as unknown as SourceControlOwner} call={call as GitRead}/>);
    fireEvent.click(screen.getByRole("tab",{name:"Worktrees"}));
    await waitFor(()=>expect(screen.queryByText("Reading Git…")).toBeNull());
    fireEvent.change(screen.getByLabelText("New branch"),{target:{value:"feature/graph"}});
    fireEvent.click(screen.getByRole("button",{name:"Create from current commit"}));
    expect(run).toHaveBeenCalledWith({kind:"createWorktree",name:"feature/graph",base:oid,path:"/Projects/feature-graph"});
  });
  it("tracks merge parents as separate lanes",()=>{
    const lanes=buildHistoryGraph([{...commit,parents:[parent,"c".repeat(40)]},{...commit,id:parent,parents:[]}]);
    expect(lanes[0].segments).toHaveLength(2);expect(lanes[0].width).toBe(2);expect(lanes[1].segments.filter(segment => segment.kind === "through")).toHaveLength(1);
  });
});
