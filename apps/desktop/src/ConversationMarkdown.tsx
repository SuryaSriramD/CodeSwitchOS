import { Children, isValidElement, useEffect, useRef, useState, type ReactNode } from "react";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { Check, Copy } from "lucide-react";

export type ConversationFileLink = { path: string; line?: number };

/** Links identify a file; the native editor still resolves it in the bound copy. */
export function conversationFileLink(href: string): ConversationFileLink | null {
  if (!href || href.startsWith("//")) return null;
  let path: string;
  try { path = decodeURIComponent(href); } catch { return null; }
  if (/[\u0000-\u001f\u007f\\]/.test(path)) return null;
  let line: number | undefined;
  const suffix = path.match(/(?::(\d+)|#L(\d+)(?:-L\d+)?)$/);
  if (suffix) {
    line = Number(suffix[1] ?? suffix[2]);
    if (!Number.isSafeInteger(line) || line < 1) return null;
    path = path.slice(0, -suffix[0].length);
  }
  if (/^[a-z][a-z\d+.-]*:/i.test(path) || /[?#]/.test(path) || path.startsWith("//") || path.split("/").includes("..")) return null;
  path = path.replace(/^\.\//, "");
  if (!path || path === "." || path === "/") return null;
  return { path, ...(line ? { line } : {}) };
}

const externalLink = (href: string) => /^(https?:\/\/|mailto:)/i.test(href) && !/[\u0000-\u0020\u007f]/.test(href);
function textOf(node: ReactNode): string {
  return Children.toArray(node).map(child => typeof child === "string" || typeof child === "number" ? String(child)
    : isValidElement<{ children?: ReactNode }>(child) ? textOf(child.props.children) : "").join("");
}
function CodeBlock({ children }: { children: ReactNode }) {
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">("idle");
  const source = textOf(children).replace(/\n$/, "");
  const currentSource = useRef(source); currentSource.current = source;
  useEffect(() => setCopyState("idle"), [source]);
  const element = Children.toArray(children).find(child => isValidElement(child));
  const language = isValidElement<{ className?: string }>(element) ? element.props.className?.replace(/^language-/, "") : "";
  return <div className="dc-code-block"><div className="dc-code-toolbar"><span>{language || "Code"}</span>
    <button type="button" aria-label="Copy code" onClick={async () => {
      try { await navigator.clipboard.writeText(source); if (currentSource.current === source) setCopyState("copied"); }
      catch { if (currentSource.current === source) setCopyState("failed"); }
    }}>{copyState === "copied" ? <Check size={13} aria-hidden /> : <Copy size={13} aria-hidden />}<span>{copyState === "copied" ? "Copied" : "Copy"}</span></button>
  </div><pre>{children}</pre>{copyState === "failed" && <p role="status">Could not copy. Select the code to copy it manually.</p>}</div>;
}

export function ConversationMarkdown({ text, onOpenFile }: { text: string; onOpenFile?: (path: string, line?: number) => void }) {
  return <div className="dc-message-text"><Markdown remarkPlugins={[remarkGfm]} skipHtml
    urlTransform={href => externalLink(href) || conversationFileLink(href) ? href : ""}
    components={{
      pre: ({ children }) => <CodeBlock>{children}</CodeBlock>,
      a: ({ href = "", children }) => {
        const file = conversationFileLink(href);
        if (file && onOpenFile) return <button type="button" className="dc-file-link" title={href} onClick={() => onOpenFile(file.path, file.line)}>{children}</button>;
        if (externalLink(href)) return <a href={href} target="_blank" rel="noopener noreferrer">{children}</a>;
        return <span>{children}</span>;
      },
      img: ({ alt }) => <span className="dc-image-reference">{alt || "Image"}</span>,
      table: ({ children }) => <div className="dc-table-scroll"><table>{children}</table></div>,
    }}>{text}</Markdown></div>;
}
