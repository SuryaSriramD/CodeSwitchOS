# CodeSwitchOS: conversation-led product direction

## Product promise

Open a repository, choose a connected Claude Code or Codex runtime, describe what you want in a text box, and let the coding agent work with you on the code. CodeSwitchOS is an agentic coding tool. The conversation is the primary workspace; editing, tool approvals, progress, code changes, checks, and follow-up requests belong in that workflow.

The intended provider connections use the official local runtimes and their supported account authentication, including subscription access where the provider supports it. CodeSwitchOS does not introduce a separate subscription entitlement or promise that every provider surface supports the same authentication or execution features. A working runtime connection must be verified before the UI offers live execution.

A supervisor with two workers was an example of collaboration, not a required product topology. A direct coding session needs no supervisor or worker-creation step. For tasks that benefit from delegation, a supervisor can coordinate a task-appropriate number of agents within explicit capacity and permission limits. Single-agent work remains a complete product journey.

Shared context is the product's distinguishing capability: each agent receives relevant project decisions, peer progress, and dependencies, with visible freshness. The application cannot promise that a model understands every update or has access to another agent's private reasoning.

## Default layout

- **Left sidebar:** projects, recent conversations, New conversation, and Settings.
- **Main area:** selected conversation with the active coding agent, or the supervisor when delegation is enabled. Most of the window belongs to this area.
- **Bottom composer:** persistent multiline input, project/file attachment, connected runtime choice, Send, and an accessible Stop control while work runs.
- **Conversation header:** project, conversation title, overall activity, and compact Team / Changes buttons.
- **Right panel:** collapsible details for the active agent, an optional team, shared context, or Changes. It does not replace the conversation.
- **Empty state:** “What would you like to build?” with the active project and a few optional example prompts.
- Prefer natural-language titles and task names. Keep internal identifiers, revisions, recovery internals, and raw records in optional diagnostic details.
- On narrow windows, drawers become overlays; keep conversation and composer usable with keyboard and assistive technology.

## Default user journey

1. Open or choose a repository.
2. Choose a connected Claude Code or Codex runtime. If it is unavailable, show the supported connection steps and the actual connection state.
3. Type a goal: “Add validation to the login form and run its tests.”
4. The coding agent responds, reads relevant project context, asks essential questions, and starts the authorized work. Present a plan when the task or the user's selected workflow calls for one.
5. Show real tool activity and editing progress in the conversation. Surface required tool approvals inline, before the corresponding action runs.
6. Important decisions, blockers, approval requests, and results appear as conversation cards; routine tool output stays collapsed.
7. The user can send follow-up instructions. Show whether each message is saved, queued, or delivered according to the runtime's supported input boundaries.
8. The agent presents changed files, check results, and unresolved issues. Make the diff available beside the conversation and make the location of edits clear.
9. Where changes require integration from an isolated working copy, let the user review and approve applying the result. Do not imply edits are unapplied when they already exist in the selected repository.
10. Stop and reopening preserve the true execution state. Restore conversation history and expose supported resume actions, including any interrupted activity requiring attention.

### Optional collaboration

The user can request delegation, or the active agent can propose it when the task warrants it. An inline plan identifies the supervisor, delegated tasks, dependencies, provider choices, capacity limit, and expected checks. After the required approval, supported agents run and publish relevant progress into the shared project record. The supervisor collects their results and presents one coherent outcome. A compact team strip appears when there is a team to inspect; every ordinary prompt does not require assembling one.

### Continuing with another provider

Switching providers creates or resumes an appropriate session through that provider's supported interface. Supply a reviewable checkpoint containing the user's goal, accepted decisions, current code state, completed work, check results, outstanding tasks, and relevant source references. Clearly identify the new session and the context supplied to it. This is continuation from explicit project evidence; it does not transfer a model's hidden state or guarantee that provider-specific session state can be resumed by another runtime.

## Conversation content

- User and agent messages are visually distinct and support formatted text, code, and file references.
- Agent updates answer: what happened, what is being worked on, and what needs the user. During delegation, identify the responsible agent.
- Inline cards support tool approval, optional plan approval, an agent question, an important shared decision, a blocked task, and final changes.
- Give each pending question a single clear response location; answering should not require navigating to a separate administration page.
- Tool activity expands within its message or agent drawer. Large logs do not dominate the main conversation.
- A user's prompt must remain visible if sending fails, with a clear retry action that does not duplicate a saved request.
- Do not display fabricated assistant replies, token streams, or worker activity when no provider produced them.

## Agent drilldown

Selecting an agent opens a drawer with:

- Human-readable task, provider, current state, and parent supervisor when one exists.
- Latest observed action and its timestamp; distinguish current activity from a retained older observation.
- The assignment and acceptance checks.
- Published progress, questions, tool activity, changed files, and available results.
- Relevant dependencies and which peer result the agent is using.
- **Context** section showing the project decisions and peer updates supplied to that agent.
- Direct sessions route follow-ups to the active coding agent. Delegated tasks offer “Ask supervisor about this task” or “Request a change” to keep the instruction chain clear.

Native child agents appear beneath their actual parent only when the provider exposes that relationship. Unknown or unavailable child activity is stated plainly. The UI must not invent a supervisor or fixed worker pair to display a direct session.

## Shared context and freshness

The coordinator records project goals, decisions, assignments, observed activity, blockers, and published outputs. Direct sessions retrieve relevant project context without requiring a supervisor. During delegation, the supervisor curates relevant peer updates; the coordinator delivers them at supported provider input boundaries.

Each recipient has its own delivery status. A project-wide “Everyone knows” badge is insufficient.

| User-facing state | Meaning |
| --- | --- |
| Available | The update is saved for the project. |
| Waiting to send | The update is queued for this agent. |
| Sent | The runtime accepted the input at a recorded delivery point. |
| Received | Explicit provider acknowledgment exists, where supported. |
| Newer update available | The agent has not received the latest relevant version. |
| Status unavailable | Current delivery could not be confirmed. |

Use only the states the adapter can prove. Sending or receiving does not establish model understanding.

Example: “API response changed · Sent to Frontend at 10:42 · Waiting to send to Tests.” Opening the item shows the actual change and affected tasks.

When a required dependency changes, notify the affected agent and its supervisor when present, identify the version currently in use, and refresh at a supported boundary before dependent work proceeds. Queue updates during uninterrupted turns unless that provider supports safe mid-turn delivery. Show this honestly.

Project awareness is shared through relevant summaries and retrievable source material; copying every full transcript to every agent is unnecessary. Private reasoning is never used as the context feed.

## Honest current-product states

- Opening the redesigned shell does not imply native execution is ready.
- If real execution is unavailable, the composer may prepare an unsent draft and open the existing explicit conversation-save flow. Show “Unsent draft” until an authenticated save succeeds; only then say the objective was saved.
- Label the action Review draft or Save draft according to what it actually does. Offer the available setup details without making them the primary screen.
- A sample workflow is an explicit opt-in **Demo** with a persistent Demo label. Do not mix sample messages with real project history.
- A provider setting only selects the intended provider; it does not establish a working connection.
- Subscription access is provided by the connected runtime under the provider's supported authentication and entitlement rules. Do not show a connected account, available quota, or executable task without evidence.
- Stop changes to “Stopping…” until the runtime confirms cleanup. Show “Needs attention” when cleanup cannot be confirmed.
- Interrupted work restores the last known state without presenting stale observations as live progress.

## First usable acceptance criteria

### Conversation shell increment

- A user can choose a project, open a conversation, type a multiline prompt, save it, and reopen it without loss.
- A central conversation and persistent composer are visible on first launch; users do not need to assemble a workflow across administration tabs.
- Switching projects cannot display or send the previous project's messages, drafts, or agent context.
- Team, context, and changes can be inspected without losing the composer or current conversation position.
- Loading, failure, draft-only, demo, and unavailable execution states are clear and accessible.

### Current direct conversation implementation

The main conversation now uses [direct Codex chat](direct-chat.md): choose a project, type, and Send. Follow-ups stay in the same saved conversation. The composer exposes Stop during a turn; actual provider messages, activity, and reported token usage appear in the transcript. Project-scoped drafts survive inspection navigation. No team creation or plan review is required.

This first live path supports Codex through its official installed CLI and existing sign-in. Claude direct chat, mid-turn instructions, interactive tool approvals, and optional delegation remain later increments. Earlier saved teams and the prepared sample demo remain available in Settings rather than the normal conversation path.

### Historical first UI pass

The first shell introduced Conversation, a persistent composer, a collapsible Team/context panel, and saved native teams in the project sidebar. Native input prepared a separate new-task draft through explicit plan/conversation creation. That draft-only default is superseded by direct chat. Unsent composer text continues to survive opening inspection views within the same project/conversation.

The legacy team implementation still assumes a supervisor and a fixed worker pair. It is separate from the new direct-chat model. Generalized delegation, inline native questions/approvals, provider-native session resume, and continuous peer-context delivery remain work.

### Direct coding milestones

- Complete the direct coding journey with one supported provider, then qualify the same journey with the other provider. Both Claude Code and Codex are product targets; they may be implemented and verified sequentially.
- A developer opens a repository, selects a verified connection, sends a prompt, and sees a real coding agent perform authorized edits without creating a supervisor or worker team.
- Actual progress, questions, required tool approvals, changed files, and check results return to the conversation.
- Follow-up requests reach the intended session without duplicate execution; unsupported mid-turn messages remain visibly queued.
- Relevant project context is supplied with evidence-backed delivery status.
- Stop and reopening preserve the true work state; interrupted or uncertain outcomes remain visible.
- Final changes can be reviewed, with checks and remaining issues clearly separated from the agent's summary.

### Optional collaboration milestone

- After both direct provider journeys work, qualify optional supervised delegation with a task-appropriate bounded agent count. Two concurrent agents are a useful acceptance scenario, not a mandatory product topology.
- Delegated agents publish updates into the shared project record, with accurate parent relationships, task ownership, and capacity limits.
- A peer dependency changes; the affected agent receives the correct update and result version before its dependent work continues.
- The user can identify what each agent is doing and which updates each has received without reading raw logs.
- The supervisor reconciles delegated outputs and presents one reviewed outcome in the main conversation.
- Direct sessions continue to work without delegation enabled.
