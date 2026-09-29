import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach, beforeEach } from "vitest";

beforeEach(() => {
  localStorage.removeItem("codeswitchos.workbench.layout.v1");
  localStorage.removeItem("codeswitchos.workbench.layout.v2");
});

afterEach(cleanup);
