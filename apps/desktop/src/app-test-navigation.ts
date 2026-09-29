import { fireEvent, screen } from "@testing-library/react";

export function showProjectSidebar() {
  const show = screen.queryByRole("button", { name: "Show project sidebar" });
  if (show) fireEvent.click(show);
}

export function chooseApplicationMenu(name: string) {
  showProjectSidebar();
  fireEvent.click(screen.getByRole("button", { name: "Application menu" }));
  fireEvent.click(screen.getByRole("menuitem", { name }));
}

export function returnToConversation() {
  showProjectSidebar();
  const selectedProject = document.querySelector<HTMLButtonElement>(".pn-project-selected .pn-project-open");
  if (!selectedProject) throw new Error("The selected project is missing from navigation.");
  fireEvent.click(selectedProject);
}
