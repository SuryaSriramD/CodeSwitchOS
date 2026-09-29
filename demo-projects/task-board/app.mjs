import { filterTasks } from "./task-filter.mjs";
import { tasks } from "./tasks.mjs";

const list = document.querySelector("#task-list");
const buttons = [...document.querySelectorAll("[data-filter]")];
const finished = tasks.filter((task) => task.done).length;

document.querySelector("#task-total").textContent = String(tasks.length);
document.querySelector("#progress-value").textContent = `${finished} of ${tasks.length}`;
document.querySelector("#progress-fill").style.width = `${(finished / tasks.length) * 100}%`;

function render(status) {
  const visibleTasks = filterTasks(tasks, status);
  const fragment = document.createDocumentFragment();

  for (const task of visibleTasks) {
    const item = document.createElement("li");
    item.className = `task-row${task.done ? " task-done" : ""}`;

    const indicator = document.createElement("span");
    indicator.className = "task-indicator";
    indicator.setAttribute("aria-label", task.done ? "Done" : "Open");
    indicator.textContent = task.done ? "✓" : "";

    const text = document.createElement("div");
    text.className = "task-text";
    const title = document.createElement("h3");
    title.textContent = task.title;
    const detail = document.createElement("p");
    detail.textContent = task.detail;
    text.append(title, detail);

    const category = document.createElement("span");
    category.className = `category category-${task.category.toLowerCase()}`;
    category.textContent = task.category;

    item.append(indicator, text, category);
    fragment.append(item);
  }

  list.replaceChildren(fragment);
  document.querySelector("#empty-state").hidden = visibleTasks.length !== 0;
  document.querySelector("#result-summary").textContent = `${visibleTasks.length} ${status === "all" ? "total" : status} tasks shown.`;
  for (const button of buttons) button.setAttribute("aria-pressed", String(button.dataset.filter === status));
}

for (const button of buttons) button.addEventListener("click", () => render(button.dataset.filter));
render("all");
