import { useEffect, useRef } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import type { IdeTerminal } from "./api";
import type { IdeWorkspace } from "./workspace";
import "@xterm/xterm/css/xterm.css";
import { getAppearanceSnapshot, subscribeAppearance } from "../../appearance";
import { terminalTheme } from "./terminal-theme";

export default function TerminalPane({ workspace, session, visible }: { workspace: IdeWorkspace; session: IdeTerminal; visible: boolean }) {
  const host = useRef<HTMLDivElement>(null), fitRef = useRef<(() => void) | null>(null);
  useEffect(() => {
    if (!host.current) return;
    const terminal = new Terminal({ cursorBlink: true, fontSize: 12, fontFamily: "Menlo, Monaco, monospace", scrollback: 3000, allowProposedApi: false, theme: terminalTheme(getAppearanceSnapshot().resolved) });
    const fit = new FitAddon(); terminal.loadAddon(fit); terminal.open(host.current);
    const unsubscribeAppearance = subscribeAppearance(() => { terminal.options.theme = terminalTheme(getAppearanceSnapshot().resolved); });
    let stopped = false, timer: number | undefined, cursor = session.nextSequence;
    let writeQueue = Promise.resolve(), lastSize = "";
    const scope = { projectId: session.projectId, sessionId: session.sessionId };
    if (session.output) terminal.write(session.output);
    const resize = () => {
      if (stopped || !host.current || !host.current.clientWidth || !host.current.clientHeight) return;
      fit.fit(); const size = `${terminal.rows}:${terminal.cols}`;
      if (size !== lastSize) {
        lastSize = size;
        void workspace.api.resizeTerminal({ ...scope, rows: terminal.rows, cols: terminal.cols }).catch(error => { if (!stopped) workspace.reportTerminalError(error); });
      }
    };
    fitRef.current = resize;
    const observer = new ResizeObserver(resize); observer.observe(host.current); resize();
    const input = terminal.onData(data => {
      writeQueue = writeQueue.then(async () => { if (!stopped) await workspace.api.writeTerminal({ ...scope, data }); })
        .catch(error => { if (!stopped) workspace.reportTerminalError(error); });
    });
    const poll = async () => {
      if (stopped) return;
      try {
        const result = await workspace.api.readTerminal({ ...scope, afterSequence: cursor });
        if (stopped) return;
        if (result.projectId !== scope.projectId || result.sessionId !== scope.sessionId) throw new Error("Terminal output belongs to another session.");
        if (result.reset) terminal.reset();
        if (result.output) terminal.write(result.output);
        cursor = result.nextSequence; workspace.updateTerminal(result);
        terminal.options.disableStdin = result.phase !== "running";
        if (result.phase === "exited" || result.phase === "unknown") return;
      } catch (error) { if (!stopped) workspace.reportTerminalError(error); }
      if (!stopped) timer = window.setTimeout(() => void poll(), 200);
    };
    void poll();
    return () => { stopped = true; if (timer !== undefined) window.clearTimeout(timer); fitRef.current = null; observer.disconnect(); unsubscribeAppearance(); input.dispose(); terminal.dispose(); };
  }, [workspace, session.sessionId, session.projectId]);
  useEffect(() => { if (visible) { const frame = requestAnimationFrame(() => fitRef.current?.()); return () => cancelAnimationFrame(frame); } }, [visible]);
  return <div className="ide-terminal-canvas" ref={host} aria-label={`Terminal in ${session.rootPath}`} />;
}
