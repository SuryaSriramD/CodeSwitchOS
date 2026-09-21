import { createHash } from "node:crypto";
import { describe, expect, it } from "vitest";
import type { SkillDirectoryPreviewRequest, SkillImportRequest, SkillScope, SkillVersionRef } from "@codeswitchos/shared";
import nativeWire from "./fixtures/skills-directory-native-wire.json";
import { validateSkillDirectoryPreview, validateSkillDirectorySelection } from "./skill-directory-validation";
import { validateSkillReceipt } from "./skills-hub-validation";
// The root-owned fixture is the unchanged actual native encrypted journey output.
// No frontend-authored JSON is accepted as producer evidence.
const wire = nativeWire as {
    scope: SkillScope;
    selection: unknown;
    previewRequest: SkillDirectoryPreviewRequest;
    preview: unknown;
    importRequest: SkillImportRequest;
    receipt: unknown;
    export: {
        reference: SkillVersionRef;
        content: string;
        contentHash: string;
        fileCount: number;
        rawBytes: number;
        effectiveEnabled: false;
        executionAvailable: false;
    };
};
describe("actual native selected-directory wire", () => {
    it("decodes the original six-class capture and exact reviewed derived preview", () => {
        const capture = validateSkillDirectorySelection(wire.selection, wire.scope);
        const preview = validateSkillDirectoryPreview(wire.preview, wire.previewRequest, capture);
        expect(capture.files).toHaveLength(6);
        expect(preview.files.map(file => file.class).sort()).toEqual(["asset", "instruction", "other", "providerMetadata", "reference", "script"]);
        expect(preview.files.map(file => file.path)).toEqual([".hidden", "SKILL.md", "agents/provider.yaml", "assets/image.bin", "references/café-雪.md", "scripts/run.sh"]);
        expect(capture.nonAtomic).toBe(true);
        expect(preview.inputHash).not.toBe(capture.captureDigest);
        expect(preview.effectiveEnabled).toBe(false);
        expect(preview.executionAvailable).toBe(false);
    });
    it("binds the actual original import receipt to the prepared exact bundle and capture scope", () => {
        const capture = validateSkillDirectorySelection(wire.selection, wire.scope), preview = validateSkillDirectoryPreview(wire.preview, wire.previewRequest, capture);
        const receipt = validateSkillReceipt(wire.receipt, { kind: "import", request: wire.importRequest });
        expect(wire.importRequest.scope).toEqual(wire.scope);
        expect(wire.importRequest.previewId).toBe(preview.previewId);
        expect(wire.importRequest.inputHash).toBe(preview.inputHash);
        expect(wire.importRequest.reference).toEqual(preview.reference);
        expect(receipt.effectiveEnabled).toBe(false);
        expect(receipt.executionAvailable).toBe(false);
    });
    it("checks every exported original file byte hash, mode and class without exporting scope authority", () => {
        const capture = validateSkillDirectorySelection(wire.selection, wire.scope), preview = validateSkillDirectoryPreview(wire.preview, wire.previewRequest, capture);
        expect(createHash("sha256").update(wire.export.content).digest("hex")).toBe(wire.export.contentHash);
        expect(wire.export.reference).toEqual(preview.reference);
        const portable = JSON.parse(wire.export.content) as {
            format: string;
            sidecar: unknown;
            files: {
                path: string;
                class: string;
                mode: number;
                dataBase64: string;
            }[];
        };
        expect(Object.keys(portable).sort()).toEqual(["files", "format", "sidecar"]);
        expect(portable.format).toBe("codeswitchos.skill.v1");
        expect(portable.sidecar).toEqual(wire.previewRequest.sidecar);
        const manifest = portable.files.map(file => { const raw = Buffer.from(file.dataBase64, "base64"); return { path: file.path, class: file.class, mode: file.mode, bytes: raw.length, sha256: createHash("sha256").update(raw).digest("hex") }; });
        expect(manifest).toEqual(preview.files);
        expect(wire.export.fileCount).toBe(manifest.length);
        expect(wire.export.rawBytes).toBe(manifest.reduce((sum, file) => sum + file.bytes, 0));
        expect(wire.export.effectiveEnabled).toBe(false);
        expect(wire.export.executionAvailable).toBe(false);
    });
});
