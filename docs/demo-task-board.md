# Single-agent coding demo: task-board status filter

## Purpose

Use a small project with an observable defect, deterministic checks, and a small reviewable change to demonstrate a real coding run. The prepared fixture is `demo-projects/task-board/`. It runs without downloaded packages or external services.

The baseline renders six tasks. Its All / Open / Done buttons update their selected state, but all six tasks remain visible because `filterTasks(tasks, status)` is deliberately incomplete. The rest of the UI is connected and ready.

## Prepare a run

In the desktop app, use **Try Codex demo → Run demo with Codex**. The [native demo](codex-demo.md) automatically creates a fresh copy, commits its baseline, and supplies the fixed request. The manual steps below describe fixture development; they are not prerequisites for the app demo.

1. Copy the entire `demo-projects/task-board/` folder to the disposable project directory used for the demonstration. Use a separate copy so the baseline remains repeatable.
2. Open that copy as a local project in CodeSwitchOS. If the demonstration needs a Git diff, initialize and commit the baseline in that copy before the run; do not run the task against the CodeSwitchOS product repository.
3. Run the baseline check explicitly from the copy:

   ```sh
   node --test filter.demo-check.mjs
   ```

   Expect **3 passes, 3 failures, and exit code 1**. The failing checks are Open, Done, and filtering an alternate dataset. These failures establish the feature to implement; they are not application-test failures.

4. Optionally serve the copy with a local static HTTP server, for example `python3 -m http.server 4175 --bind 127.0.0.1`, and open `http://127.0.0.1:4175/` to see the baseline.

## Exact coding prompt

```text
Implement the All / Open / Done task filter in task-filter.mjs.

All must return every task; Open must show only tasks whose done value is false; Done must show only tasks whose done value is true. Preserve the input data and the original ordering. Use the supplied tasks rather than hard-coded IDs.

Keep the existing interface and seeded tasks unchanged, and leave the checks intact. Run node --test filter.demo-check.mjs and report the result.
```

## Acceptance

- All shows six tasks, Open shows four, and Done shows two.
- Changing the selection and returning to All preserves the task data and order.
- Keyboard activation works through the existing native button behavior. Selected buttons expose `aria-pressed`, and the result count is announced through the status region.
- All six explicit checks pass after implementation.
- The resulting diff implements the filter in `task-filter.mjs`; the provider does not change or remove the checks to produce a passing result.
- Only real tool output should be presented as execution or test results. A prepared fixture alone does not establish that CodeSwitchOS's live provider integration works.

## Files and boundaries

| File | Purpose |
| --- | --- |
| `index.html`, `styles.css` | Responsive task-board interface |
| `app.mjs` | Existing accessible filter controls and rendering |
| `tasks.mjs` | Frozen deterministic seed data |
| `task-filter.mjs` | The only deliberately incomplete function |
| `filter.demo-check.mjs` | Six explicit Node built-in checks |
| `README.md` | Self-contained usage and coding prompt |

The checks use a nonstandard discovery filename and require an explicit command. They are not imported by the normal CodeSwitchOS app tests. This fixture makes no provider calls and requires no credential configuration.
