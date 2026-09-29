import {describe,it,expect} from "vitest";
import {deliveryLabel,type ActivityRun} from "./ProjectActivity";
const run={deliveredThroughSequence:4,acknowledgedThroughSequence:0,delivery:{state:"pending"}} as ActivityRun;
describe("honest context delivery",()=>{
  it("shows waiting updates even when a prior brief was acknowledged",()=>expect(deliveryLabel({...run,delivery:{...run.delivery!,state:"providerAcknowledged"}},9)).toBe("5 updates pending"));
  it("does not turn transport delivery into provider acknowledgment",()=>expect(deliveryLabel({...run,delivery:{...run.delivery!,state:"delivered"}},4)).toContain("acknowledgment pending"));
  it("only labels an observed provider acknowledgment as acknowledged",()=>expect(deliveryLabel({...run,delivery:{...run.delivery!,state:"providerAcknowledged"}},4)).toBe("Context acknowledged"));
});
