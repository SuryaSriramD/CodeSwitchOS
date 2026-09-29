import { useEffect, useReducer, useRef, useState } from "react";
import { FolderOpen } from "lucide-react";
import type { SkillDirectoryClass, SkillDirectorySelection, SkillPreview, SkillScope } from "@codeswitchos/shared";
import { skillsMessage, skillsOwner, type SkillsApi, type SkillsOwner } from "./skills-hub-owner";
import { DIRECTORY_DECLARATIONS_INPUT_MAX, DIRECTORY_FILE_CLASSES, initialSkillDirectoryDeclarations, validateSkillDirectoryDeclarations, validateSkillDirectoryPreview, validateSkillDirectorySelection } from "./skill-directory-validation";
// One physical directory request across API replacement and remount. Losing a UI await never releases it.
let directoryRunning = false;
const directoryListeners = new Set<() => void>();
function notifyDirectory() { for (const listener of directoryListeners)
    listener(); }
export function useSkillDirectoryBusy(): boolean {
    const [, redraw] = useReducer(n => n + 1, 0);
    useEffect(() => { directoryListeners.add(redraw); return () => { directoryListeners.delete(redraw); }; }, []);
    return directoryRunning;
}
export type SkillDirectoryOrigin = {
    api: SkillsApi;
    scope: SkillScope;
    epoch: number;
    previousPreview: SkillsOwner["preview"];
};
type Props = {
    api: SkillsApi;
    scope: SkillScope | null;
    disabled: boolean;
    onPreview(preview: SkillPreview, origin: SkillDirectoryOrigin): boolean;
    onInvalidatePreview(previewId: string): void;
};
export function SkillDirectoryImport(props: Props) {
    const owner = skillsOwner(props.api);
    // SkillsOwner identity is not a public authority. This WeakMap only keys local lifecycle state.
    let ownerId = ownerIds.get(owner);
    if (ownerId === undefined) {
        ownerId = ++nextOwner;
        ownerIds.set(owner, ownerId);
    }
    return <DirectoryForm key={`${ownerId}:${props.scope?.expectedProjectId}:${props.scope?.expectedProjectRevision}`} {...props}/>;
}
const ownerIds = new WeakMap<SkillsOwner, number>();
let nextOwner = 0;
function DirectoryForm({ api, scope, disabled, onPreview, onInvalidatePreview }: Props) {
    const owner = skillsOwner(api), active = useRef(true), publishedPreview = useRef<string | null>(null);
    const heading = useRef<HTMLHeadingElement>(null), globalBusy = useSkillDirectoryBusy();
    const [selection, setSelection] = useState<SkillDirectorySelection | null>(null);
    const [classes, setClasses] = useState<SkillDirectoryClass[]>([]), [declarations, setDeclarations] = useState("");
    const [reviewed, setReviewed] = useState(false), [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
    const available = api.transport === "native" && Boolean(scope && api.chooseSkillDirectory && api.previewSkillDirectory);
    const locked = disabled || globalBusy || Boolean(owner.pending) || owner.running || owner.checking;
    useEffect(() => { active.current = true; return () => { active.current = false; }; }, []);
    function origin(): SkillDirectoryOrigin {
        return { api, scope: { ...scope! }, epoch: owner.epoch, previousPreview: owner.preview };
    }
    function valid(original: SkillDirectoryOrigin): boolean {
        return active.current && api.transport === "native" && owner.epoch === original.epoch && !owner.pending && !owner.running && !owner.checking && owner.preview === original.previousPreview;
    }
    function invalidate() {
        if (publishedPreview.current)
            onInvalidatePreview(publishedPreview.current);
        publishedPreview.current = null;
        setReviewed(false);
    }
    async function choose() {
        if (!available || locked || directoryRunning || !scope || !api.chooseSkillDirectory)
            return;
        const original = origin();
        directoryRunning = true;
        setBusy(true);
        setError(null);
        notifyDirectory();
        try {
            const raw = await api.chooseSkillDirectory({ scope: original.scope });
            if (!valid(original))
                return;
            // Explicit cancellation retains both the prior draft and the existing prepared bundle.
            if (raw === null)
                return;
            const next = validateSkillDirectorySelection(raw, original.scope);
            invalidate();
            setSelection(next);
            setClasses(next.files.map(({ path, class: kind }) => ({ path, class: kind })));
            setDeclarations(initialSkillDirectoryDeclarations(next));
        }
        catch (cause) {
            if (valid(original))
                setError(skillsMessage(cause));
        }
        finally {
            directoryRunning = false;
            notifyDirectory();
            if (active.current)
                setBusy(false);
        }
    }
    async function prepare() {
        if (!available || locked || directoryRunning || !scope || !selection || !reviewed || !api.previewSkillDirectory)
            return;
        const original = origin();
        let sidecar;
        try {
            sidecar = validateSkillDirectoryDeclarations(declarations, selection, classes);
        }
        catch (cause) {
            setError(skillsMessage(cause));
            return;
        }
        const request = { scope: original.scope, captureId: selection.captureId, captureDigest: selection.captureDigest, sidecar, classes: classes.map(item => ({ ...item })) };
        directoryRunning = true;
        setBusy(true);
        setError(null);
        notifyDirectory();
        try {
            const result = validateSkillDirectoryPreview(await api.previewSkillDirectory(request), request, selection);
            if (!valid(original))
                return;
            if (onPreview(result, original))
                publishedPreview.current = result.previewId;
        }
        catch (cause) {
            if (valid(original))
                setError(skillsMessage(cause));
        }
        finally {
            directoryRunning = false;
            notifyDirectory();
            if (active.current)
                setBusy(false);
        }
    }
    return <section className="skills-directory-import" aria-label="Import selected skill directory">
    <span className="skills-card-icon" aria-hidden><FolderOpen size={20} /></span>
    <h3 ref={heading} tabIndex={-1}>Preview a skill directory</h3>
    <p>Choose a local skill folder to review its instructions and supporting files. Nothing is executed.</p>
    {!available ? <p>Directory import requires a selected project and the native directory service.</p> : <>
      <button disabled={locked} onClick={() => void choose()}>Choose skill directory</button>
      <details><summary>What gets imported</summary><p>Every accepted regular file is retained, including hidden files and provider metadata. Review the captured files before preparing a bundle.</p></details>
      {busy && <p role="status">Reading the selected directory or preparing its bundle…</p>}
      {!busy && globalBusy && <p role="status">An earlier directory request is still pending. Its response cannot replace this project's preview.</p>}
      {error && <p role="alert">{error}</p>}
      {selection && <>
        <p>{selection.files.length} captured files · {selection.rawBytes} bytes. This traversal is not an atomic filesystem snapshot. Only regular file bytes and permission modes become bundle entries; source owners, ACLs, timestamps and empty directories are not preserved. The macOS com.apple.provenance attribute may be present but is not included in the bundle. Resource forks and all other extended attributes are rejected.</p>
        <p>Class suggestions describe paths only. Review every class and declaration; provider metadata is preserved without interpreting or enabling it.</p>
        <details><summary>Original capture identity</summary><code>{selection.captureId}</code><p>Capture digest: <code>{selection.captureDigest}</code></p></details>
        <ul>{selection.files.map((file, index) => <li key={file.path}>
          <code>{file.path}</code> · mode {file.mode.toString(8).padStart(3, "0")} · {file.bytes} bytes · SHA-256 <code>{file.sha256}</code>
          <label>Class for {file.path}<select aria-label={`Class for ${file.path}`} value={classes[index].class} disabled={locked} onChange={event => {
                        invalidate();
                        setClasses(previous => previous.map((item, i) => i === index ? { ...item, class: event.target.value as SkillDirectoryClass["class"] } : item));
                    }}>{DIRECTORY_FILE_CLASSES.map(kind => <option key={kind} value={kind}>{kind}</option>)}</select></label>
        </li>)}</ul>
        <label>Directory bundle declarations (JSON)<textarea aria-label="Directory bundle declarations (JSON)" rows={16} maxLength={DIRECTORY_DECLARATIONS_INPUT_MAX} value={declarations} disabled={locked} onChange={event => { invalidate(); setDeclarations(event.target.value); setError(null); }}/></label>
        <p>Enter namespace, name and version. Review origin, license, entrypoints, all skill/tool/runtime/MCP dependencies, permissions, native-only provider and any exact overlay base. Empty dependency and permission lists are starting values, not a completeness finding. SKILL.md is suggested only when present; choose actual instruction or script entrypoints. Declarations are limited to 16 KiB after JSON encoding.</p>
        <label><input type="checkbox" checked={reviewed} disabled={locked} onChange={event => { if (!event.target.checked)
                invalidate(); setReviewed(event.target.checked); }}/>I reviewed all captured files, classes, entrypoints, dependencies and permissions.</label>
        <button disabled={locked || !reviewed} onClick={() => void prepare()}>Prepare directory bundle preview</button>
        <p>Preparing uses the retained captured bytes, even if the source directory has since changed. It creates a derived portable container with a separate input hash. Review that bundle below, then use Import explicitly; nothing is saved or enabled here.</p>
        <button disabled={locked} onClick={event => {
                    const focused = document.activeElement === event.currentTarget;
                    invalidate();
                    setSelection(null);
                    setClasses([]);
                    setDeclarations("");
                    setError(null);
                    if (focused)
                        heading.current?.focus();
                }}>Discard directory draft</button>
      </>}
    </>}
  </section>;
}
