import { defineConfig } from 'vite'
import { svelte } from '@sveltejs/vite-plugin-svelte'

export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  server: {
    // Windows often reserves a port range that includes 5173.
    port: 18765,
    strictPort: true,
    // The mock reads the built-in keymap from src-tauri.
    fs: { allow: ['..'] },
  },
  // TipTap makes the single bundle large. That is fine, because it is loaded
  // from disk, not over the network.
  build: { target: 'es2022', chunkSizeWarningLimit: 1500 },
})
