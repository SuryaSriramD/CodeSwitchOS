import {render,screen,fireEvent,waitFor} from "@testing-library/react";
import {describe,it,expect,vi} from "vitest";
import {PeerIntegration,type IntegrationView,type IntegrationInvoke} from "./PeerIntegration";
import type {ActivityRun} from "../development/ProjectActivity";
const project="project-one";
const run={runId:"run-one",phase:"completed",objective:"Fix the parser",workingCopy:{workingCopyId:"agent:copy-one",projectId:project}} as ActivityRun;
const view:IntegrationView={id:"review-one",projectId:project,runIds:[run.runId],phase:"ready",digest:"exact-digest",candidatePath:"/private/app/integration-one",changedPaths:["a.ts"],conflicts:[],checks:["Project build and test commands have not been run."],message:"Ready for review"};
describe("completed-work integration",()=>{
  it("requires explicit review and applies the exact native candidate digest",async()=>{
    const call=vi.fn(async(command:string)=>command==="get_peer_integrations"?[]:command==="prepare_peer_integration"?view:command==="get_peer_integration_file"?{path:"a.ts",before:"before",after:"after",binary:false,truncated:false}:{...view,phase:"applied",message:"Applied"});
    render(<PeerIntegration projectId={project} runs={[run]} call={call as IntegrationInvoke}/>);
    fireEvent.click(screen.getByLabelText("Fix the parser"));fireEvent.click(screen.getByRole("button",{name:"Prepare review"}));
    expect(await screen.findByRole("button",{name:"Apply reviewed files"})).toBeDisabled();
    fireEvent.click(screen.getByRole("button",{name:"a.ts"}));expect(await screen.findByText("after")).toBeTruthy();
    fireEvent.click(screen.getByLabelText("I reviewed these files and the check results."));fireEvent.click(screen.getByRole("button",{name:"Apply reviewed files"}));
    await waitFor(()=>expect(call).toHaveBeenCalledWith("apply_peer_integration",{request:{projectId:project,id:view.id,expectedDigest:"exact-digest"}}));
    expect(await screen.findByText("Applied")).toBeTruthy();
  });
  it("rejects another project's saved review",async()=>{
    render(<PeerIntegration projectId={project} runs={[]} call={vi.fn(async()=>[{...view,projectId:"other"}]) as IntegrationInvoke}/>);
    expect(await screen.findByRole("alert")).toHaveTextContent("another project");expect(screen.queryByRole("button",{name:"Apply reviewed files"})).toBeNull();
  });
  it("refreshes uncertain operations without replaying their apply request",async()=>{
    const call=vi.fn(async(command:string)=>{if(command==="apply_peer_integration")throw new Error("Reply lost");return [{...view,phase:command==="get_peer_integrations"&&call.mock.calls.length>2?"recoveryRequired":"ready"}];});
    render(<PeerIntegration projectId={project} runs={[run]} call={call as IntegrationInvoke}/>);
    await screen.findByRole("option",{name:/ready · 1/});fireEvent.change(screen.getByLabelText("Saved integration review"),{target:{value:view.id}});
    fireEvent.click(screen.getByLabelText("I reviewed these files and the check results."));fireEvent.click(screen.getByRole("button",{name:"Apply reviewed files"}));
    expect(await screen.findByRole("alert")).toHaveTextContent("Reply lost");await waitFor(()=>expect(call.mock.calls.filter(([command])=>command==="apply_peer_integration")).toHaveLength(1));
    await waitFor(()=>expect(screen.queryByRole("button",{name:"Apply reviewed files"})).toBeNull());
  });
});
