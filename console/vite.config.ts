import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { fileURLToPath } from "node:url"
import { defineConfig } from "vite"

const backend = process.env.GYRCORA_DEV_BACKEND ?? "http://127.0.0.1:8787"

export default defineConfig({
  // The gateway serves the console here. `build:app` overrides it for Tauri.
  base: "/console/",
  plugins: [react(), tailwindcss()],
  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },
  server: { proxy: { "/admin/api": backend, "/v1/oauth": backend } },
  build: {
    // Android WebViews without updates stay on Chrome 108.
    target: ["chrome108", "firefox121", "safari16.4"],
    // Inlined fonts would need a data: source in the content security policy.
    assetsInlineLimit: 0,
    chunkSizeWarningLimit: 700,
  },
})
