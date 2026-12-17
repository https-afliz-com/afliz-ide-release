import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

/**
 * Content-Security-Policy for the built app (not the dev server, whose React refresh needs an inline script): only KOY's
 * own scripts run, and the page talks only to the local gateway (and the desktop shell's IPC). A second line of defence behind React's escaping of
 * model output. Monaco needs inline styles and blob: workers.
 */
const CSP = [
  "default-src 'self'", "script-src 'self'", "style-src 'self' 'unsafe-inline'", "img-src 'self' data: blob:", "font-src 'self' data:",
  "worker-src 'self' blob:", "connect-src 'self' http://127.0.0.1:* http://localhost:* ipc: http://ipc.localhost", "object-src 'none'", "base-uri 'none'", "frame-src 'none'", "form-action 'none'",
].join('; ');
const csp = { name: 'koy-csp', apply: 'build' as const, transformIndexHtml: (html: string) => html.replace('<head>', `<head>\n    <meta http-equiv="Content-Security-Policy" content="${CSP}" />`) };

export default defineConfig({
  plugins: [react(), csp],
  base: './',               // relative asset paths (the desktop shell serves the built app from its own origin)
  server: { port: 5173, strictPort: true },
  build: {
    outDir: 'dist',
    // Source maps for Monaco's ~5 MB of code exhaust Node's default heap; set KOY_SOURCEMAP=1 to build them anyway.
    sourcemap: process.env.KOY_SOURCEMAP === '1',
    chunkSizeWarningLimit: 4096,
  },
  worker: { format: 'es' },
});
