# Codex layout and Apple interaction design

Updated: 27 September 2026. This supplements the product tracker and supersedes the earlier screenshot baseline for application chrome.

## References

- User screenshot: Codex, 27 September 2026 at 2:47 PM. The outer application is the reference, not the smaller image displayed in its preview pane.
- [Apple Design](https://developer.apple.com/design/) and [Designing for macOS](https://developer.apple.com/design/human-interface-guidelines/designing-for-macos): spacious content, flexible windows, precise input and keyboard access.
- [Apple materials](https://developer.apple.com/design/human-interface-guidelines/materials): reserve translucency for navigation and controls; keep reading/editing surfaces clear and solid.
- [Emil Kowalski’s Apple Design skill](https://github.com/emilkowalski/skills/blob/main/skills/apple-design/SKILL.md): immediate press feedback, direct manipulation, restrained depth, system typography and accessibility preferences.

## Applied structure

| Area | Decision |
| --- | --- |
| App navigation | A 46px rail for Chats, Project library, Skills and Extensions. The application menu remains reachable when projects are hidden. This is application navigation, separate from project tools. |
| Window toolbar | One 44px toolbar aligned across columns. Real macOS window buttons and a draggable overlay title bar; no simulated traffic lights. |
| Projects | Resizable 280px default sidebar, rounded upper corner, independently expanded project groups, title search and 32px conversation rows. Native Open folder and verified project switching remain authoritative. |
| Conversation | 15px system text, a 760px readable column, pale green user messages, quiet assistant labels and generous paragraph spacing. |
| Composer | Project/copy chips above the rounded input, one model/effort trigger below the text, compact options and visible Send/Stop. The 6:42 PM reference opens an effort card with centered label, model link, reset and discrete slider; model/provider choices live in a secondary view. The 8:49 PM recording refines motion: normal efforts have green partial fill/ticks, Ultra reveals a flowing teal/purple gradient and drifting particles, and the white thumb glides with the fill. Reduced motion keeps a static presentation. |
| Workspace | Code, Changes, Agents and Context in the top toolbar; retained editor/chat owners; right panes and dismissible narrow-window drawers. |

## Interaction and accessibility

Use immediate pointer-down feedback and short color/shadow transitions. Resize follows the pointer directly, retaining the initial grab offset and cleaning listeners on release/unmount. Do not animate layout widths or delay input to finish effects. No spring or animation dependency is required for these interactions.

Use subtle translucent toolbar/menu surfaces with opaque reading surfaces. This is an Apple-inspired web treatment inside Tauri, not a claim of native Liquid Glass rendering. Respect reduced motion, reduced transparency, increased contrast and forced colors. Provide labeled controls, visible keyboard focus, arrow-key rail/menu navigation and Escape focus return.

No new voice, attachment, notification, browser-tab or account features are implied by the screenshot. Existing provider authentication, frozen execution settings, encrypted state, Git admission and draft ownership remain unchanged.

Implementation and observed validation are recorded separately in PRODUCT_TRACKER.md and the dated verification record.
