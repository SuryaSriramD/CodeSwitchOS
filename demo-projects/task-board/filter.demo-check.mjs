import assert from "node:assert/strict";
import test from "node:test";
import { filterTasks } from "./task-filter.mjs";
import { tasks } from "./tasks.mjs";

const ids = (entries) => entries.map((task) => task.id);

test("All shows every seeded task in its existing order", () => {
  assert.deepEqual(ids(filterTasks(tasks, "all")), ["copy", "palette", "signup", "tests", "story", "launch"]);
});

test("Open shows only unfinished tasks in their existing order", () => {
  assert.deepEqual(ids(filterTasks(tasks, "open")), ["copy", "signup", "tests", "launch"]);
});

test("Done shows only completed tasks in their existing order", () => {
  assert.deepEqual(ids(filterTasks(tasks, "done")), ["palette", "story"]);
});

test("Changing filters and returning to All preserves the source data", () => {
  const before = JSON.stringify(tasks);
  filterTasks(tasks, "open");
  filterTasks(tasks, "done");
  assert.equal(JSON.stringify(tasks), before);
  assert.deepEqual(ids(filterTasks(tasks, "all")), ["copy", "palette", "signup", "tests", "story", "launch"]);
});

test("Filtering an empty list returns an empty list", () => {
  for (const status of ["all", "open", "done"]) assert.deepEqual(filterTasks(Object.freeze([]), status), []);
});

test("Filtering uses the supplied tasks rather than hard-coded demo IDs", () => {
  const otherTasks = Object.freeze([
    Object.freeze({ id: "first", title: "Different task", done: true }),
    Object.freeze({ id: "second", title: "Another task", done: false }),
    Object.freeze({ id: "third", title: "Last task", done: true }),
  ]);
  assert.deepEqual(ids(filterTasks(otherTasks, "open")), ["second"]);
  assert.deepEqual(ids(filterTasks(otherTasks, "done")), ["first", "third"]);
});
