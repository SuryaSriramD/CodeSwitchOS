# Composer and appearance browser verification

Final isolated assembled-React fixture runs completed on 27 September 2026. These exercise the production UI with synthetic native responses; they do not establish installed-app or live-provider acceptance.

| Engine | Appearance cases | Continuity journeys | Screenshots | Page errors | Result |
| --- | ---: | ---: | ---: | ---: | --- |
| Chromium | 42 | 2 | 44 | 0 | Pass |
| WebKit | 42 | 2 | 44 | 0 | Pass |

Each engine covers Light and Dark at 1400 × 900 and 900 × 640: empty chat, new project chat, populated chat, effort picker, composer options, application menu, settings, Git diff, and Code/Split. Wide cases additionally cover Skills, Connections, and the Claude sign-in waiting card.

Each engine completes one continuity journey per size: explicit Light/Dark overrides the OS, System follows OS appearance changes, preferences survive reload, and theme changes retain the exact conversation input/editor instances, unsent draft, and unsaved editor text without sending or saving. The real Monaco editor background is verified after startup and live appearance changes.

Layout checks confirm the project/working-copy footer is below the input, model/send controls remain aligned on the right without overlap, and the application has no viewport overflow. Primary text/control contrast checks pass at 4.5:1 or better. These targeted assertions do not replace a complete accessibility audit.

## Evidence

- [Chromium report](chromium/report.json) and [run log](chromium-final.log)
- [WebKit report](webkit/report.json) and [run log](webkit-final.log)
- Each engine directory includes all 42 scene screenshots plus 2 continuity screenshots. Original reports are preserved verbatim; their screenshot paths name the temporary run location, while the corresponding image basenames are copied alongside each report here.

## Visual review

Reviewed final wide and minimum-size screenshots directly: Chromium dark Code/Split and minimum-size effort picker; WebKit light new chat and minimum-size settings; WebKit dark Skills, Connections, Claude sign-in, and minimum-size Git diff. The footer placement, right-aligned controls, dark editor, readable cards, and responsive drawers are consistent. No blocking visual defect was found in these reviewed scenes.

Browser runs used the existing installed Chromium/WebKit executables and a canonical Vite cache path. No provider calls, real login, repository mutations, or dependency downloads were performed by this fixture verification.
