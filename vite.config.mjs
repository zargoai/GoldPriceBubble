import { defineConfig } from 'vite';
import vue from '@vitejs/plugin-vue';
import { resolve } from 'node:path';

export default defineConfig({
  root: resolve(__dirname, 'src'),
  base: './',
  plugins: [vue(), {
    name: 'desktop-runtime-full-reload',
    handleHotUpdate({ file, server }) {
      // Imperative handlers attached to v-html nodes need a fresh runtime after DOM replacement.
      if (/\.(?:vue|js|html)$/.test(file)) {
        server.ws.send({ type: 'full-reload' });
        return [];
      }
    },
  }],
  server: {
    host: '127.0.0.1',
    port: 5173,
    strictPort: true,
  },
  build: {
    // WebView2 109 is the last runtime available on Windows 7.
    target: 'chrome109',
    cssTarget: 'chrome109',
    outDir: resolve(__dirname, 'dist'),
    emptyOutDir: true,
    rollupOptions: {
      input: {
        manager: resolve(__dirname, 'src/manager.html'),
        bubble: resolve(__dirname, 'src/bubble.html'),
        'price-alert': resolve(__dirname, 'src/price-alert.html'),
      },
    },
  },
});
