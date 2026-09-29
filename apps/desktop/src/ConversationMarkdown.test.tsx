import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ConversationMarkdown, conversationFileLink } from "./ConversationMarkdown";

describe("conversation Markdown", () => {
  it("renders headings, lists, tables and safe external links", () => {
    render(<ConversationMarkdown text={'## Summary\n\n- First item\n- **Second** item\n\n| Check | Result |\n| --- | --- |\n| Build | Pass |\n\n[Documentation](https://example.test/docs)'} />);
    expect(screen.getByRole("heading", { name: "Summary", level: 2 })).toBeInTheDocument();
    expect(screen.getAllByRole("listitem")).toHaveLength(2);
    expect(screen.getByRole("table")).toHaveTextContent("BuildPass");
    expect(screen.getByRole("link", { name: "Documentation" })).toHaveAttribute("rel", "noopener noreferrer");
  });
  it("does not execute raw HTML, unsafe URLs, or remote images", () => {
    const view = render(<ConversationMarkdown text={'<script>alert(1)</script>\n\n<img src="https://example.test/track" onerror="alert(1)">\n\n[Run](javascript:alert) [Data](data:text/html,test) [File](file:///etc/passwd)\n\n![Image reference](https://example.test/track)'} />);
    expect(view.container.querySelector("script,img,iframe")).toBeNull();
    expect(screen.queryByRole("link")).not.toBeInTheDocument();
    expect(screen.getByText("Image reference")).toBeInTheDocument();
  });
  it("opens explicit file links through the bound editor callback", () => {
    const onOpenFile = vi.fn();
    render(<ConversationMarkdown text={'[Source](src/main.ts:18) and [Report](</projects/My Project/README.md#L2>) and [License](LICENSE)'} onOpenFile={onOpenFile} />);
    fireEvent.click(screen.getByRole("button", { name: "Source" }));
    fireEvent.click(screen.getByRole("button", { name: "Report" }));
    fireEvent.click(screen.getByRole("button", { name: "License" }));
    expect(onOpenFile.mock.calls).toEqual([["src/main.ts", 18], ["/projects/My Project/README.md", 2], ["LICENSE", undefined]]);
  });
  it("keeps streamed incomplete fences as code and copies their exact content", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const view = render(<ConversationMarkdown text={'```ts\nconst answer ='} />);
    expect(view.container.querySelector("pre code")).toHaveTextContent("const answer =");
    view.rerender(<ConversationMarkdown text={'```ts\nconst answer = 42;\n```'} />);
    fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
    await waitFor(() => expect(screen.getByText("Copied")).toBeInTheDocument());
    expect(writeText).toHaveBeenCalledExactlyOnceWith("const answer = 42;");
  });
  it("reports a denied clipboard operation", async () => {
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: vi.fn().mockRejectedValue(new Error("denied")) } });
    render(<ConversationMarkdown text={'```\nkeep this code\n```'} />);
    fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
    expect(await screen.findByRole("status")).toHaveTextContent("Could not copy");
    expect(screen.getByText("keep this code")).toBeInTheDocument();
  });
  it("does not label newly streamed code as copied by an older clipboard request", async () => {
    let finish!: () => void;
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: vi.fn().mockReturnValue(new Promise<void>(resolve => { finish = resolve; })) } });
    const view = render(<ConversationMarkdown text={'```ts\nconst answer ='} />);
    fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
    view.rerender(<ConversationMarkdown text={'```ts\nconst answer = 42;\n```'} />);
    finish();
    await waitFor(() => expect(screen.getByRole("button", { name: "Copy code" })).toHaveTextContent("Copy"));
    expect(screen.queryByText("Copied")).not.toBeInTheDocument();
  });
  it.each(["javascript:alert(1)", "file:///tmp/secret", "//example.test/x.ts", "%2f%2fexample.test/x.ts", "../secret.txt", "src/%2e%2e/secret.txt", "/tmp/a%00.ts", "src/file.ts#L0", "src/file.ts?edit=1"])("rejects unsafe file destination %s", href => {
    expect(conversationFileLink(href)).toBeNull();
  });
});
