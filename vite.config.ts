import { defineConfig } from "vite";

export default defineConfig({
  build: { outDir: "dist-web" },
  clearScreen: false,
  server: {
    watch: {
      ignored: ["**/src-tauri/**"]
    }
  }
});
