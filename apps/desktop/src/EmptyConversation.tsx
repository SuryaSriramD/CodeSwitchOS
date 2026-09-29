import { ArrowUp, ChevronDown, Folder, MessageSquare } from "lucide-react";
import "./EmptyConversation.css";

export function EmptyConversation({ onChooseProject, actionLabel = "Choose project", choosing = false }: { onChooseProject: () => void; actionLabel?: string; choosing?: boolean }) {
  return <section className="empty-conversation" aria-label="New conversation">
    <div className="empty-chat-welcome"><MessageSquare size={36} strokeWidth={1.35} aria-hidden /><h1>What should we build?</h1></div>
    <div className="empty-chat-composer-wrap">
      <div className="empty-chat-composer-shell">
      <div className="empty-chat-composer"><textarea aria-label="New task" rows={2} disabled placeholder="Describe a task or ask a question…" />
        <div className="empty-chat-actions"><span>Open a project to start chatting</span><button type="button" disabled aria-label="Send message"><ArrowUp size={17} aria-hidden /></button></div>
      </div>
      <div className="empty-chat-project"><button type="button" disabled={choosing} onClick={onChooseProject}><Folder size={14} aria-hidden /><span>{choosing ? "Choosing folder…" : actionLabel}</span><ChevronDown size={12} aria-hidden /></button></div>
      </div>
    </div>
  </section>;
}
