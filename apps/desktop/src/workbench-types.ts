export type Activity = "projects" | "explorer" | "search" | "source-control" | "agents" | "context" | "extensions" | "connections" | "settings";
export const activityTitles: Record<Activity, string> = {
  projects: "Projects & conversations", explorer: "Explorer", search: "Search", "source-control": "Changes", agents: "Agents",
  context: "Shared context", extensions: "Extensions", connections: "Connections", settings: "Settings",
};
