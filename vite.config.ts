import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  // Cargo output must stay out of the watcher: while cargo writes there the file handles
  // are locked and chokidar dies with EBUSY, killing the dev server. That holds for every
  // target folder (src-tauri, installer), not only the app's.
  server: {
    host: "127.0.0.1",
    port: 1433,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**", "**/installer/**", "**/target/**", "**/_dev/**"] },
  },
  build: {
    target: "es2021",
    sourcemap: false,
    // notice.html: the one-time notice window (src-tauri/src/notice.rs).
    rollupOptions: { input: { main: "index.html", notice: "notice.html" } },
  },
});
