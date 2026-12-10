import fs from 'node:fs';
import path from 'node:path';
import { compile, preprocess } from 'svelte/compiler';
import { render } from 'svelte/server';
import { svelte, vitePreprocess } from '@sveltejs/vite-plugin-svelte';
import { createServer as createViteServer, defineConfig, type Plugin } from 'vite';

const srcDir = path.join(__dirname, 'src');
const outDir = path.join(__dirname, '..', '..', 'out', 'static');
// Gateway dev-server port the dev proxy targets. Defaults to the gateway's
// documented default (20128); override with RAPROUTER_DEV_PORT when the local
// devstart instance is bound elsewhere.
const devPort = process.env.RAPROUTER_DEV_PORT || '20128';

// The home page is fully prerendered: the HTML ships with real content so SEO,
// LCP, and readers without JS all get the same markup. Svelte hydrates it for
// the interactive status bar. The other pages are client-rendered.
function prerenderLanding(): Plugin {
  return {
    name: 'raprouter-prerender-landing',
    apply: 'build',
    enforce: 'post',
    async closeBundle() {
      const htmlPath = path.join(outDir, 'landing.html');
      if (!fs.existsSync(htmlPath)) return;

      // The component tree imports Svelte files and TypeScript, so Node cannot
      // load the compiled module directly. Vite's SSR pipeline resolves them;
      // a static import is impossible because the module only exists on demand.
      const server = await createViteServer({
        configFile: false,
        root: srcDir,
        appType: 'custom',
        logLevel: 'error',
        plugins: [svelte()],
        server: { middlewareMode: true },
      });
      try {
        const mod = await server.ssrLoadModule('/Landing.svelte');
        const { body } = render(mod.default, { props: { page: 'home' } });
        const html = fs.readFileSync(htmlPath, 'utf8');
        const marker = '<div id="app"></div>';
        if (!html.includes(marker)) {
          throw new Error(`landing.html is missing the app mount point (${marker})`);
        }
        fs.writeFileSync(htmlPath, html.replace(marker, `<div id="app">${body}</div>`));
      } finally {
        await server.close();
      }
    },
  };
}

// Public site: home, community key, gateway status, and request logs share one
// static bundle. Landing builds last so it can read the emitted HTML.
export default defineConfig({
  root: srcDir,
  plugins: [svelte(), prerenderLanding()],
  publicDir: path.join(__dirname, '..', 'shared-public'),
  build: {
    outDir,
    emptyOutDir: false,
    rollupOptions: {
      input: {
        landing: path.join(srcDir, 'landing.html'),
        bansos: path.join(srcDir, 'bansos.html'),
        status: path.join(srcDir, 'status.html'),
        logs: path.join(srcDir, 'logs.html'),
        login: path.join(srcDir, 'login-page.html'),
        checkapikey: path.join(srcDir, 'checkapikey.html'),
      },
    },
  },
  server: {
    port: 5174,
    proxy: {
      '/api': `http://127.0.0.1:${devPort}`,
      '/v1': `http://127.0.0.1:${devPort}`,
      '/partials': `http://127.0.0.1:${devPort}`,
    },
  },
});
