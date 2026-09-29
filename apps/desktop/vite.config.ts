import { configDefaults, defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  build: {
    // The editor's virtual extension filesystem fetches registered package
    // resources. Keep even small theme includes/grammars as same-origin files;
    // data: URLs are intentionally excluded from the packaged connect-src CSP.
    assetsInlineLimit: (filePath) => filePath.replaceAll("\\", "/").includes("/@codingame/monaco-vscode-") ? false : undefined,
  },
  server: {
    host: "127.0.0.1",
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**", "**/._*"] },
  },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test-setup.ts"],
    restoreMocks: true,
    clearMocks: true,
    exclude: [...configDefaults.exclude, "**/._*", "src-tauri/resources/**"],
  },
});
