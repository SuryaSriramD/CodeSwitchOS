import type { SkillDirectoryClass, SkillDirectoryPreviewRequest, SkillDirectorySelection, SkillFileClass, SkillPreview, SkillScope, SkillSidecar } from "@codeswitchos/shared";
import { same, validateSkillManifest, validateSkillPreview, validateSkillSidecar } from "./skills-hub-validation";
export const DIRECTORY_DECLARATIONS_INPUT_MAX = 128 * 1024;
export const DIRECTORY_FILE_CLASSES: readonly SkillFileClass[] = ["instruction", "script", "reference", "asset", "providerMetadata", "other"];
const bytes = (text: string) => new TextEncoder().encode(text).length;
function requireDirectory(condition: unknown): asserts condition {
    if (!condition)
        throw new Error("The directory data or declarations are invalid. Review the original selection and try again.");
}
function shape(value: unknown, keys: string): asserts value is Record<string, unknown> {
    requireDirectory(value !== null && typeof value === "object" && !Array.isArray(value));
    const expected = keys.split(" ");
    requireDirectory(Object.keys(value).length === expected.length && expected.every(key => Object.hasOwn(value, key)));
}
const uuid = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value) && value !== "00000000-0000-0000-0000-000000000000";
const hash = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
export function validateSkillDirectorySelection(value: unknown, scope: SkillScope): SkillDirectorySelection {
    shape(value, "projectId projectRevision captureId captureDigest files rawBytes nonAtomic effectiveEnabled executionAvailable");
    requireDirectory(value.projectId === scope.expectedProjectId && uuid(value.projectId) && value.projectRevision === scope.expectedProjectRevision && Number.isSafeInteger(value.projectRevision) && (value.projectRevision as number) > 0);
    requireDirectory(uuid(value.captureId) && hash(value.captureDigest) && value.nonAtomic === true && value.effectiveEnabled === false && value.executionAvailable === false);
    const files = validateSkillManifest(value.files);
    const components = new Map<string, string>();
    for (const file of files) {
        let prefix = "";
        for (const component of file.path.split("/")) {
            prefix = prefix ? `${prefix}/${component}` : component;
            const folded = prefix.replace(/[A-Z]/g, letter => letter.toLowerCase());
            requireDirectory(!components.has(folded) || components.get(folded) === prefix);
            components.set(folded, prefix);
        }
    }
    requireDirectory(Number.isSafeInteger(value.rawBytes) && (value.rawBytes as number) >= 0 && (value.rawBytes as number) <= 16 * 1024 * 1024 && files.reduce((sum, file) => sum + file.bytes, 0) === value.rawBytes);
    // Covers the full 1024-file manifest, including worst-case JSON escaping of valid paths.
    requireDirectory(bytes(JSON.stringify(value)) <= 2 * 1024 * 1024);
    return { projectId: value.projectId, projectRevision: value.projectRevision as number, captureId: value.captureId, captureDigest: value.captureDigest, files, rawBytes: value.rawBytes as number, nonAtomic: true, effectiveEnabled: false, executionAvailable: false };
}
/** Bounded JSON syntax walk rejects duplicate keys before ordinary JSON.parse can discard them. */
function strictJson(text: string): unknown {
    requireDirectory(bytes(text) <= DIRECTORY_DECLARATIONS_INPUT_MAX);
    let at = 0, nodes = 0;
    const whitespace = () => { while (/[\t\n\r ]/.test(text[at] ?? "x"))
        at++; };
    function string(): string {
        requireDirectory(text[at] === '"');
        const start = at++;
        while (at < text.length) {
            if (text[at] === "\\") {
                at += 2;
                continue;
            }
            if (text[at++] === '"')
                return JSON.parse(text.slice(start, at)) as string;
        }
        throw new Error("Declarations contain an unterminated JSON string.");
    }
    function visit(depth: number): void {
        requireDirectory(depth <= 16 && ++nodes <= 32768);
        whitespace();
        const token = text[at];
        if (token === '"') {
            string();
            return;
        }
        if (token === "{") {
            at++;
            whitespace();
            const keys = new Set<string>();
            if (text[at] === "}") {
                at++;
                return;
            }
            while (true) {
                whitespace();
                const key = string();
                requireDirectory(!keys.has(key) && keys.size < 32);
                keys.add(key);
                whitespace();
                requireDirectory(text[at++] === ":");
                visit(depth + 1);
                whitespace();
                if (text[at] === "}") {
                    at++;
                    return;
                }
                requireDirectory(text[at++] === ",");
            }
        }
        if (token === "[") {
            at++;
            whitespace();
            let count = 0;
            if (text[at] === "]") {
                at++;
                return;
            }
            while (true) {
                requireDirectory(++count <= 1024);
                visit(depth + 1);
                whitespace();
                if (text[at] === "]") {
                    at++;
                    return;
                }
                requireDirectory(text[at++] === ",");
            }
        }
        const primitive = /^(?:true|false|null|-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)/.exec(text.slice(at));
        requireDirectory(primitive);
        at += primitive[0].length;
    }
    visit(0);
    whitespace();
    requireDirectory(at === text.length);
    return JSON.parse(text) as unknown;
}
export function validateSkillDirectoryDeclarations(text: string, selection: SkillDirectorySelection, classes: SkillDirectoryClass[]): SkillSidecar {
    const sidecar = validateSkillSidecar(strictJson(text));
    validateSkillDirectoryClasses(selection, classes, sidecar);
    return sidecar;
}
function validateSkillDirectoryClasses(selection: SkillDirectorySelection, classes: SkillDirectoryClass[], sidecar: SkillSidecar) {
    requireDirectory(Array.isArray(classes) && classes.length === selection.files.length);
    for (const [index, item] of classes.entries()) {
        shape(item, "path class");
        requireDirectory(item.path === selection.files[index].path && DIRECTORY_FILE_CLASSES.includes(item.class as SkillFileClass));
    }
    requireDirectory(classes.some(item => item.class === "instruction") && sidecar.entrypoints.every(path => classes.some(item => item.path === path && (item.class === "instruction" || item.class === "script"))));
}
/** The input hash identifies derived portable bytes; it is deliberately not equated to the directory capture digest. */
export function validateSkillDirectoryPreview(value: unknown, request: SkillDirectoryPreviewRequest, selection: SkillDirectorySelection): SkillPreview {
    requireDirectory(request.captureId === selection.captureId && request.captureDigest === selection.captureDigest && request.scope.expectedProjectId === selection.projectId && request.scope.expectedProjectRevision === selection.projectRevision);
    validateSkillDirectoryClasses(selection, request.classes, request.sidecar);
    requireDirectory(value !== null && typeof value === "object" && hash((value as Record<string, unknown>).inputHash));
    const preview = validateSkillPreview(value, request.scope, (value as {
        inputHash: string;
    }).inputHash);
    const files = selection.files.map((file, index) => ({ ...file, class: request.classes[index].class }));
    requireDirectory(same(preview.sidecar, request.sidecar) && same(preview.files, files) && preview.rawBytes === selection.rawBytes);
    return preview;
}
export function initialSkillDirectoryDeclarations(selection: SkillDirectorySelection): string {
    return JSON.stringify({ namespace: "", name: "", version: "", origin: "", license: "", entrypoints: selection.files.some(file => file.path === "SKILL.md") ? ["SKILL.md"] : [], dependencies: [], declaredPermissions: [], nativeOnly: null, overlayBase: null }, null, 2);
}
