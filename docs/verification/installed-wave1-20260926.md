# Installed-app verification — 26 September 2026

## Scope

First assembled shared-context build installed at `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app`. This is an intermediate build; subsequent provider/context/plugin/recovery source changes require rebuilding. Verification profile `parallel-sept26` used a separately derived encryption key and catalogue. Normal user catalogue was unchanged.

## Observed GUI journey

- Native folder picker opened the disposable Git fixture `codeswitch-installed-parallel-_lxr7pfz`; composer displayed its actual name.
- First Codex conversation changed `calculator.py` from subtraction to addition and reported one passing unittest.
- Follow-up in that same conversation added a negative-number regression test and reported two passing tests. Independent `python3 -m unittest -v` verified both tests passed.
- A third turn requested a harmless thirty-second sleep. Stop settled to the visible Stopped state and restored the composer.
- Agents panel showed the two completed coding turns; Context showed observed file updates separately from model reports. Found stale background refresh and obsolete manual-task execution copy; corrected in source for the next build.
- Source Control showed exactly the two changed files. Opening calculator.py displayed the actual subtraction-to-addition diff in the right panel while conversation remained visible. Stage moved it to Staged changes and returned succeeded. Unstage was requested before opening Explorer; final unstaged state still needs GUI confirmation.
- Mac locked before Explorer, editor, final restart, responsive layout and extension UI checks. Further GUI checks await unlock.

## Packaging

First stage-copy verification failed because AppleDouble metadata resources from the external source volume had been signed, then consumed by ditto. This failure occurred before replacing the installed app. The staged bundle was re-signed after metadata removal and passed `codesign --verify --deep --strict`. Build preparation now filters/removes generated AppleDouble sidecars; the final ordinary build/copy path must verify this fix. Previous app retained in Trash as `CodeSwitchOS previous 622cbc90.app`.

Installed main executable SHA-256: `1c305b0c7cb496e3092d592831111d43fc82dc299a7ba77b2f43f1576891866d`.
CodeResources SHA-256: `afa06f2124ae888ab93047137fe684d49811f4f4b736e85a5696a0e999fe04df`.

## Limits

No notarization or release qualification claimed. Claude live coding remains blocked on official sign-in. The separate real two-independent-Codex broker test passed simultaneous execution, isolated edits and acknowledged shared decisions; see provider-runtime-20260926.md. Neither broker proof nor this intermediate GUI check establishes the unfinished recovery/learning/editor-copy features.
