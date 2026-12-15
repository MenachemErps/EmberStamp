import { defineConfig } from "vite";

// Tauri serves the built files from ../dist; in dev it loads the Vite server on port 5173
// (tools/dev.mjs passes that address to Tauri).
export default defineConfig({
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: {
    target: "es2022",
    outDir: "dist",
    emptyOutDir: true,
    chunkSizeWarningLimit: 2000,
  },
});
