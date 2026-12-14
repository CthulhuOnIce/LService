import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

const agent = process.env.LSERVICE_DEV_AGENT ?? 'http://127.0.0.1:7820';

export default defineConfig({
  plugins: [svelte()],
  build: {
    target: 'es2022',
    chunkSizeWarningLimit: 1500,
    rollupOptions: {
      output: {
        manualChunks: {
          xterm: ['@xterm/xterm', '@xterm/addon-fit', '@xterm/addon-webgl', '@xterm/addon-search', '@xterm/addon-web-links', '@xterm/addon-unicode11'],
          codemirror: ['codemirror', '@codemirror/state', '@codemirror/view', '@codemirror/language', '@codemirror/language-data', '@codemirror/merge'],
        },
      },
    },
  },
  server: {
    proxy: {
      '/api': { target: agent, ws: true, changeOrigin: false },
      '/manifest.webmanifest': agent,
      '/icon': agent,
      '/hook': agent,
    },
  },
  test: { environment: 'node', include: ['src/**/*.test.ts'] },
});
