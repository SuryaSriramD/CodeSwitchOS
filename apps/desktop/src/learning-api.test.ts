import { describe, expect, it, vi } from "vitest";
import { createLearningApi } from "./learning-api";
import { createSkillsHubApi } from "./skills-hub-api";
const methods = [
    ["reserveLearningRead", "reserve_learning_read"],
    ["getLearningReadReservation", "get_learning_read_reservation"],
    ["previewLearningBundle", "preview_learning_bundle"],
    ["prepareLearningProposal", "prepare_learning_proposal"],
    ["stageLearningProposal", "stage_learning_proposal"],
    ["getLearningStageStatus", "get_learning_stage_status"],
    ["getLearningStageLookup", "get_learning_stage_lookup"],
    ["readLearningData", "read_learning_data"],
    ["getLearningReadStatus", "get_learning_read_status"],
] as const;
describe("Learning explicit API", () => {
    it("maps all nine exact wrappers without work during construction", async () => {
        const invoke = vi.fn().mockResolvedValue(null), api = createLearningApi(invoke);
        expect(invoke).not.toHaveBeenCalled();
        for (const [method, command] of methods) {
            const request = { original: method };
            await (api[method] as (r: unknown) => Promise<unknown>)(request);
            expect(invoke).toHaveBeenLastCalledWith(command, { request });
        }
    });
    it("keeps every browser method unavailable without a simulated success", async () => {
        const api = createLearningApi(null);
        for (const [method] of methods)
            await expect((api[method] as (r: unknown) => Promise<unknown>)({})).rejects.toThrow("native desktop");
    });
    it("extends the existing Skills factory without changing its request adapter", async () => {
        const invoke = vi.fn().mockResolvedValue(null), api = createSkillsHubApi(invoke);
        await (api.getLearningStageLookup as (r: unknown) => Promise<unknown>)({ commandId: "original" });
        expect(invoke).toHaveBeenLastCalledWith("get_learning_stage_lookup", { request: { commandId: "original" } });
        await (api.getSkills as (r: unknown) => Promise<unknown>)({ scope: "original" });
        expect(invoke).toHaveBeenLastCalledWith("get_skills", { request: { scope: "original" } });
    });
});
