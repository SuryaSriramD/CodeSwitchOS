import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ContinuationCheckpointEvidence } from "./ContinuationCheckpointEvidence";
import { validateCheckpointEvidence, type CheckpointEvidenceObservation, type CheckpointEvidenceRequest } from "./continuation-checkpoint-evidence";
import type { DirectChatApi } from "./direct-chat-api";
const project="10000000-0000-4000-8000-000000000001", conversation="20000000-0000-4000-8000-000000000002";
const command="30000000-0000-4000-8000-000000000003", handoff="40000000-0000-4000-8000-000000000004";
const request:CheckpointEvidenceRequest={projectId:project,conversationId:conversation,checkpointCommandId:command,expectedDigest:"a".repeat(64)};
const evidence=():CheckpointEvidenceObservation=>({state:"available",evidence:{schema:"codeswitchos.continuation-checkpoint.evidence.v1",
  projectId:project,conversationId:conversation,checkpointCommandId:command,checkpointSchemaVersion:2,handoffId:handoff,
  sourceConversationId:handoff,sourceProvider:"codex",targetProvider:"claude",content:"Exact saved context",contentSha256:request.expectedDigest,
  recordedOmittedTurns:1,recordedOmissions:["An older turn was omitted."],recordedDenials:{commands:true,fileWrites:true},
  headerSource:{epoch:project,revision:"3",lifecycleRevision:"1",canonicalBodySha256:"b".repeat(64),canonicalBodyBytes:"200"},
  handoffSource:{epoch:project,revision:"5",lifecycleRevision:"1",canonicalBodySha256:"c".repeat(64),canonicalBodyBytes:"300"},
  interpretation:"historicalDtoWithLegacyDefaults",rawProviderEvidenceAvailable:false,executionAvailable:false,omissions:["Original provider wire is unavailable."]}});
function api() {
  return {readCheckpointEvidence:vi.fn<NonNullable<DirectChatApi["readCheckpointEvidence"]>>().mockResolvedValue(evidence())} as Pick<DirectChatApi,"readCheckpointEvidence">;
}
describe("selected checkpoint evidence",()=>{
  it("reads only on request and renders a read-only historical preview",async()=>{
    const source=api();render(<ContinuationCheckpointEvidence api={source as DirectChatApi} request={request} observationGeneration={1} enabled />);
    expect(source.readCheckpointEvidence).not.toHaveBeenCalled();fireEvent.click(screen.getByRole("button",{name:"Preview saved context"}));
    expect(await screen.findByText("Exact saved context")).toBeInTheDocument();expect(source.readCheckpointEvidence).toHaveBeenCalledExactlyOnceWith(request);
    expect(screen.getByText("Original provider wire is unavailable.")).toBeInTheDocument();expect(screen.queryByRole("button",{name:/^(Save|Send|Resume)\b/i})).not.toBeInTheDocument();
  });
  it("discards a late result after the original source observation is invalidated",async()=>{
    const source=api();let resolve!:(value:CheckpointEvidenceObservation)=>void;
    vi.mocked(source.readCheckpointEvidence!).mockReturnValue(new Promise(done=>{resolve=done;}));
    const ui=render(<ContinuationCheckpointEvidence api={source as DirectChatApi} request={request} observationGeneration={1} enabled />);
    fireEvent.click(screen.getByRole("button",{name:"Preview saved context"}));
    ui.rerender(<ContinuationCheckpointEvidence api={source as DirectChatApi} request={request} observationGeneration={2} enabled={false} />);
    resolve(evidence());await waitFor(()=>expect(screen.getByRole("button",{name:"Preview saved context"})).toBeDisabled());
    expect(screen.queryByText("Exact saved context")).not.toBeInTheDocument();
  });
  it("discards displayed and late results when the exact reader changes",async()=>{
    const source=api();const replacement=api();
    const ui=render(<ContinuationCheckpointEvidence api={source as DirectChatApi} request={request} observationGeneration={1} enabled />);
    fireEvent.click(screen.getByRole("button",{name:"Preview saved context"}));await screen.findByText("Exact saved context");
    let resolve!:(value:CheckpointEvidenceObservation)=>void;
    vi.mocked(source.readCheckpointEvidence!).mockReturnValue(new Promise(done=>{resolve=done;}));
    fireEvent.click(screen.getByRole("button",{name:"Preview saved context"}));
    ui.rerender(<ContinuationCheckpointEvidence api={replacement as DirectChatApi} request={request} observationGeneration={1} enabled />);
    expect(screen.queryByText("Exact saved context")).not.toBeInTheDocument();
    resolve(evidence());await waitFor(()=>expect(screen.getByRole("button",{name:"Preview saved context"})).toBeEnabled());
    expect(screen.queryByText("Exact saved context")).not.toBeInTheDocument();
    expect(replacement.readCheckpointEvidence).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button",{name:"Preview saved context"}));await screen.findByText("Exact saved context");
    expect(replacement.readCheckpointEvidence).toHaveBeenCalledExactlyOnceWith(request);
  });
  it("never resurrects a displayed result after disable and re-enable without parent generation change",async()=>{
    const source=api();
    const ui=render(<ContinuationCheckpointEvidence api={source as DirectChatApi} request={request} observationGeneration={1} enabled />);
    fireEvent.click(screen.getByRole("button",{name:"Preview saved context"}));await screen.findByText("Exact saved context");
    ui.rerender(<ContinuationCheckpointEvidence api={source as DirectChatApi} request={request} observationGeneration={1} enabled={false} />);
    ui.rerender(<ContinuationCheckpointEvidence api={source as DirectChatApi} request={request} observationGeneration={1} enabled />);
    expect(screen.queryByText("Exact saved context")).not.toBeInTheDocument();
    expect(source.readCheckpointEvidence).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button",{name:"Preview saved context"}));await screen.findByText("Exact saved context");
    expect(source.readCheckpointEvidence).toHaveBeenCalledTimes(2);
  });
  it("rejects an old pending response after source away and back without parent generation change",async()=>{
    const source=api();let resolve!:(value:CheckpointEvidenceObservation)=>void;
    vi.mocked(source.readCheckpointEvidence!).mockReturnValueOnce(new Promise(done=>{resolve=done;}));
    const ui=render(<ContinuationCheckpointEvidence api={source as DirectChatApi} request={request} observationGeneration={1} enabled />);
    fireEvent.click(screen.getByRole("button",{name:"Preview saved context"}));
    ui.rerender(<ContinuationCheckpointEvidence api={source as DirectChatApi} request={{...request,conversationId:handoff}} observationGeneration={1} enabled />);
    ui.rerender(<ContinuationCheckpointEvidence api={source as DirectChatApi} request={request} observationGeneration={1} enabled />);
    resolve(evidence());await waitFor(()=>expect(screen.getByRole("button",{name:"Preview saved context"})).toBeEnabled());
    expect(screen.queryByText("Exact saved context")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button",{name:"Preview saved context"}));await screen.findByText("Exact saved context");
    expect(source.readCheckpointEvidence).toHaveBeenCalledTimes(2);
  });
  it("shows native source unavailability without using visible conversation text",async()=>{
    const source=api();vi.mocked(source.readCheckpointEvidence!).mockResolvedValue({state:"unavailable",reason:"Original handoff needs recovery."});
    render(<ContinuationCheckpointEvidence api={source as DirectChatApi} request={request} observationGeneration={1} enabled />);
    fireEvent.click(screen.getByRole("button",{name:"Preview saved context"}));expect(await screen.findByRole("status")).toHaveTextContent("Original handoff needs recovery.");
    expect(screen.queryByText("Exact saved context")).not.toBeInTheDocument();
  });
  it.each(["scope","command","digest","authority","raw","source-lifecycle"])("rejects %s mismatch",kind=>{
    const value=evidence();if(value.state!=="available")throw Error("fixture");const e=value.evidence;
    if(kind==="scope")e.conversationId=project;if(kind==="command")e.checkpointCommandId=project;if(kind==="digest")e.contentSha256="d".repeat(64);
    if(kind==="authority")Object.assign(e,{executionAvailable:true});if(kind==="raw")Object.assign(e,{rawProviderEvidenceAvailable:true});
    if(kind==="source-lifecycle")e.handoffSource!.lifecycleRevision="2";
    expect(()=>validateCheckpointEvidence(value,request)).toThrow();
  });
});
