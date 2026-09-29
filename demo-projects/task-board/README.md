# Fieldnotes task board

A dependency-free project for a small, real coding demonstration. It shows six seeded tasks in an accessible, responsive task list.

## The deliberate missing feature

The All / Open / Done controls are wired to `filterTasks` in `task-filter.mjs`. That function currently returns all tasks for every choice. It is the only TODO. A coding agent should implement the filter without changing the task data or redesigning the page.

## Check the behavior

Requires a Node.js version with the built-in test runner (Node 20 or newer recommended).

```sh
node --test filter.demo-check.mjs
```

**Baseline expectation: 3 pass, 3 fail, exit code 1.** Open, Done, and the alternate dataset checks fail because filtering has not been implemented. After the task is complete, all six checks should pass.

The filename deliberately does not use `.test` or `.spec`. Run it explicitly; it is not part of CodeSwitchOS's application test suite.

## Preview

Serve this folder with an ordinary static HTTP server. For example, when Python 3 is available:

```sh
python3 -m http.server 4175 --bind 127.0.0.1
```

Then open `http://127.0.0.1:4175/` in a browser. The page uses JavaScript modules, so use an HTTP server rather than opening `index.html` as a file.

## Demo prompt

> Implement the All / Open / Done task filter in task-filter.mjs. All must return every task; Open must show only tasks whose done value is false; Done must show only tasks whose done value is true. Preserve the input data and the original ordering. Use the supplied tasks rather than hard-coded IDs. Keep the existing interface and seeded tasks unchanged, and leave the checks intact. Run node --test filter.demo-check.mjs and report the result.

This folder contains no dependencies, network requests, credentials, or generated artifacts. To repeat the demonstration, use a fresh copy of the baseline fixture; keep the completed run for reviewing its diff.
