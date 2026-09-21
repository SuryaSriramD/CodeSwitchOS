import { describe, expect, it } from "vitest";
import type { SkillDirectoryPreviewRequest } from "@codeswitchos/shared";
import { DIRECTORY_DECLARATIONS_INPUT_MAX, initialSkillDirectoryDeclarations, validateSkillDirectoryDeclarations, validateSkillDirectoryPreview, validateSkillDirectorySelection } from "./skill-directory-validation";
import { directoryPreview, directorySelection, directorySidecar, hash, id, scope } from "./skills-hub-test-fixtures";
const request = (): SkillDirectoryPreviewRequest => ({ scope, captureId: id(70), captureDigest: directorySelection().captureDigest, sidecar: directorySidecar(), classes: directorySelection().files.map(({ path, class: kind }) => ({ path, class: kind })) });
describe("selected directory validation", () => {
    it("accepts the full exact inert capture with all classes and opaque capture identity", () => {
        const selection = directorySelection();
        expect(validateSkillDirectorySelection(selection, scope)).toEqual(selection);
        expect(new Set(selection.files.map(file => file.class)).size).toBe(6);
        expect(selection.files.some(file => file.path === ".hidden")).toBe(true);
    });
    it("accepts a capture without an instruction class but refuses preparation until explicitly classified", () => {
        const selection = directorySelection();
        selection.files[1].class = "other";
        validateSkillDirectorySelection(selection, scope);
        const classes = selection.files.map(({ path, class: kind }) => ({ path, class: kind }));
        expect(() => validateSkillDirectoryDeclarations(JSON.stringify(directorySidecar()), selection, classes)).toThrow();
        classes[1].class = "instruction";
        expect(validateSkillDirectoryDeclarations(JSON.stringify(directorySidecar()), selection, classes)).toEqual(directorySidecar());
    });
    it("rejects malformed, cross-project, wrong-revision and authority-bearing capture responses", () => {
        for (const value of [null, false, { ...directorySelection(), projectId: id(99) }, { ...directorySelection(), projectRevision: 8 }, { ...directorySelection(), nonAtomic: false }, { ...directorySelection(), effectiveEnabled: true }, { ...directorySelection(), executionAvailable: true }, { ...directorySelection(), absolutePath: "/secret" }, { ...directorySelection(), captureDigest: "bad" }]) {
            expect(() => validateSkillDirectorySelection(value, scope)).toThrow();
        }
    });
    it("rejects changed totals, unsafe file modes, aliases, traversal and incomplete manifests", () => {
        expect(() => validateSkillDirectorySelection({ ...directorySelection(), rawBytes: 1 }, scope)).toThrow();
        for (const changed of [{ mode: 4095 }, { bytes: 8 * 1024 * 1024 + 1 }, { path: "../outside" }, { sha256: "not-a-hash" }]) {
            const selection = directorySelection();
            Object.assign(selection.files[0], changed);
            expect(() => validateSkillDirectorySelection(selection, scope)).toThrow();
        }
        const duplicate = directorySelection();
        duplicate.files.push({ ...duplicate.files[1], path: "skill.md" });
        expect(() => validateSkillDirectorySelection(duplicate, scope)).toThrow();
        const componentAlias = directorySelection();
        componentAlias.files = [{ ...componentAlias.files[0], path: "Docs/a.txt" }, { ...componentAlias.files[0], path: "docs/b.txt" }];
        componentAlias.rawBytes = 12;
        expect(() => validateSkillDirectorySelection(componentAlias, scope)).toThrow();
        expect(() => validateSkillDirectorySelection({ ...directorySelection(), files: [] }, scope)).toThrow();
    });
    it("supports all 1024 valid long-path files and the full aggregate raw-byte bound", () => {
        const selection = directorySelection();
        selection.files = Array.from({ length: 1024 }, (_, index) => ({ path: `${'"'.repeat(250)}/${String(index).padStart(4, "0")}${'"'.repeat(246)}`, class: "other" as const, mode: 0, bytes: 16384, sha256: hash(String(index)) }));
        selection.rawBytes = 16 * 1024 * 1024;
        expect(new TextEncoder().encode(JSON.stringify(selection)).length).toBeGreaterThan(1024 * 1024);
        validateSkillDirectorySelection(selection, scope);
        selection.files.push({ ...selection.files[0], path: "z-extra" });
        expect(() => validateSkillDirectorySelection(selection, scope)).toThrow();
    });
    it("starts identity empty with only a present SKILL.md suggestion and no inferred dependencies", () => {
        const draft = JSON.parse(initialSkillDirectoryDeclarations(directorySelection()));
        expect(draft).toMatchObject({ namespace: "", name: "", version: "", dependencies: [], declaredPermissions: [], entrypoints: ["SKILL.md"] });
        const selection = directorySelection();
        selection.files = selection.files.filter(file => file.path !== "SKILL.md");
        expect(JSON.parse(initialSkillDirectoryDeclarations(selection)).entrypoints).toEqual([]);
        expect(() => validateSkillDirectoryDeclarations(JSON.stringify(draft), directorySelection(), request().classes)).toThrow();
    });
    it("requires exact one-per-file classes and real instruction or script entrypoints", () => {
        const selection = directorySelection(), r = request();
        for (const classes of [r.classes.slice(1), [...r.classes, r.classes[0]], [...r.classes].reverse(), r.classes.map((item, i) => i === 0 ? { ...item, class: "execute" } : item)]) {
            expect(() => validateSkillDirectoryDeclarations(JSON.stringify(r.sidecar), selection, classes as never)).toThrow();
        }
        expect(() => validateSkillDirectoryDeclarations(JSON.stringify({ ...r.sidecar, entrypoints: ["assets/image.bin"] }), selection, r.classes)).toThrow();
        expect(() => validateSkillDirectoryDeclarations(JSON.stringify({ ...r.sidecar, entrypoints: ["absent.sh"] }), selection, r.classes)).toThrow();
    });
    it("rejects unknown or duplicate declaration keys, malformed JSON and excessive nesting before native calls", () => {
        const selection = directorySelection(), r = request(), text = JSON.stringify(r.sidecar);
        for (const input of [text.replace('"name":"directory"', '"name":"first","name":"directory"'), JSON.stringify({ ...r.sidecar, runAutomatically: true }), text + " null", "[".repeat(20) + "0" + "]".repeat(20), " ".repeat(DIRECTORY_DECLARATIONS_INPUT_MAX + 1)]) {
            expect(() => validateSkillDirectoryDeclarations(input, selection, r.classes)).toThrow();
        }
        expect(() => validateSkillDirectoryDeclarations(text.replace('"constraint":"unverified"', '"constraint":"first","constraint":"unverified"'), selection, r.classes)).toThrow();
    });
    it("preserves the complete reviewed sidecar including dependencies, permissions and exact overlay", () => {
        const r = request();
        r.sidecar.dependencies.push({ kind: "authenticatedMcp", server: "declared-service", capabilities: ["read", "write"] });
        r.sidecar.overlayBase = { namespace: "prior", name: "base", version: "2", bundleHash: "a".repeat(64) };
        r.sidecar.nativeOnly = "claude";
        expect(validateSkillDirectoryDeclarations(JSON.stringify(r.sidecar, null, 2), directorySelection(), r.classes)).toEqual(r.sidecar);
    });
    it("binds the derived preview to original files, classifications, declarations and project", () => {
        const r = request(), selection = directorySelection(), preview = directoryPreview(r);
        expect(validateSkillDirectoryPreview(preview, r, selection)).toEqual(preview);
        expect(preview.inputHash).not.toBe(selection.captureDigest);
        for (const changed of [{ mode: 420 }, { bytes: 7 }, { sha256: hash("substitute") }, { class: "asset" }]) {
            const value = directoryPreview(r);
            Object.assign(value.files[0], changed);
            expect(() => validateSkillDirectoryPreview(value, r, selection)).toThrow();
        }
        const sidecar = directoryPreview(r);
        sidecar.sidecar = { ...sidecar.sidecar, declaredPermissions: ["other"] };
        expect(() => validateSkillDirectoryPreview(sidecar, r, selection)).toThrow();
        expect(() => validateSkillDirectoryPreview(preview, { ...r, captureId: id(90) }, selection)).toThrow();
        expect(() => validateSkillDirectoryPreview(preview, { ...r, captureDigest: hash("other") }, selection)).toThrow();
    });
});
