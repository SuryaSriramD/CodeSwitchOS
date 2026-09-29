import React from "react";
import ReactDOM from "react-dom/client";
import { App } from "./App";
import { createCoordinatorApi } from "./api";
import "./styles.css";
import "./conversation-shell.css";
import "./workspace-ui.css";
import "./codex-shell.css";
import "./appearance.css";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App api={createCoordinatorApi()} />
  </React.StrictMode>,
);
