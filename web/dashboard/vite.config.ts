import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { visualizer } from 'rollup-plugin-visualizer';
import path from 'node:path';

const srcDir = path.join(__dirname, 'src');
// Gateway dev-server port the dev proxy targets. Defaults to the gateway's
// documented default (20128); override with RAPROUTER_DEV_PORT when the local
// devstart instance is bound elsewhere.
const devPort = process.env.RAPROUTER_DEV_PORT || '20128';

// Dashboard app: each page maps to a static HTML asset served by the gateway.
// Build output lands in out/static (repo root), which Docker copies into
// /app/static. The landing app builds into the same directory afterwards.
export default defineConfig(({ mode }) => ({
  root: srcDir,
  plugins: [
    svelte(),
    mode === 'analyze' && visualizer({ filename: 'dist/stats.html', open: false }),
  ].filter(Boolean),
  publicDir: path.join(__dirname, '..', 'shared-public'),
  build: {
    outDir: path.join(__dirname, '..', '..', 'out', 'static'),
    emptyOutDir: true,
    rollupOptions: {
      input: {
        index: path.join(srcDir, 'index.html'),
        user: path.join(srcDir, 'user.html'),
      },
    },
  },
  server: {
    port: 5173,
    proxy: {
      '/api': `http://127.0.0.1:${devPort}`,
      '/v1': `http://127.0.0.1:${devPort}`,
      '/partials': `http://127.0.0.1:${devPort}`,
    },
  },
}));