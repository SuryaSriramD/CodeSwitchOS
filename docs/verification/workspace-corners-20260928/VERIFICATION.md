# Rounded workspace corner verification

Focused WebKit fixture verification passed: **28 visual cases, zero page errors**.

The cases cover Light and Dark at 1400 × 900 and 900 × 640: sidebar open, sidebar closed, Settings, Git diff, Code/Split, application menu, and effort picker. Existing contrast/composer/overflow assertions pass. The narrow-width geometry check accounts for the measured right inset.

Wide sidebar and tool resize handles remain reachable and keyboard resizing changes their widths. Popup/menu/close controls remain reachable. Narrow drawers retain the existing fixed-width behavior and intentionally hide resize handles.

Visual review confirms the right top and bottom corners in chat and Code/Split, rounded drawer edges, the outer inset, and straight internal pane seams. Menus and the effort popup remain visible. Reviewed both themes and window sizes, including the sidebar drawer, Settings, and Git.

- [WebKit report](webkit/report.json)
- [Final run log](webkit-final.log)
- [Light chat, sidebar closed](webkit/appearance-light-sidebar-closed-1400.png)
- [Dark settings, wide](webkit/appearance-dark-settings-1400.png)
- [Light Code/Split](webkit/appearance-light-split-1400.png)
- [Light sidebar drawer, minimum](webkit/appearance-light-sidebar-open-900.png)
- [Dark settings drawer, minimum](webkit/appearance-dark-settings-900.png)
- [Light Git drawer, minimum](webkit/appearance-light-git-900.png)
- [Dark effort picker, minimum](webkit/appearance-dark-picker-900.png)

The report is preserved verbatim; its temporary screenshot paths correspond to image basenames copied alongside it. A temporary wrapper of the existing `scripts/codex-ui-smoke.cjs` provided sidebar toggles, resize checks, and hit-target diagnostics; it is retained as `verification-runner.cjs` for evidence. The repository harness and production sources were not changed by this validation.

These are assembled React fixtures with synthetic native responses. No real authentication, provider execution, project writes, or installed-app acceptance is implied. The first diagnostic run stopped when its wrapper tried to resize a narrow drawer with intentionally hidden handles; the corrected final run restricts resize checks to wide layouts.
