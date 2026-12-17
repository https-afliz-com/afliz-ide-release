/**
 * KOY IDE 2 for end-to-end tests. Playwright can't drive the desktop shell's system web view (WKWebView, WebView2,
 * WebKitGTK), so the tests run the same app — the built UI (apps/frontend/dist) and the Rust gateway — in Chromium,
 * with `window.koy` provided the way the shell provides it (src-tauri/src/bridge.rs): gateway address and token,
 * folder picker, new windows, menu commands, app info and updates.
 *
 *   launch({ env })                     a gateway of its own (target/debug/koy-ide's gateway: koy-gateway)
 *   launch({ env, executablePath })     a packaged KOY IDE 2: its in-process gateway, found through gateway.json
 */
import { chromium, type Browser, type BrowserContext, type Page } from '@playwright/test';
import { spawn, type ChildProcess } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';

const root = path.resolve(__dirname, '..');
const dist = path.join(root, 'apps', 'frontend', 'dist');
const exe = (n: string) => (process.platform === 'win32' ? `${n}.exe` : n);
export const GATEWAY_BIN = process.env.KOY_GATEWAY_BIN ?? path.join(root, 'target', 'debug', exe('koy-gateway'));
const VERSION = JSON.parse(fs.readFileSync(path.join(root, 'apps', 'desktop', 'package.json'), 'utf8')).version as string;
const CHANGELOG = fs.readFileSync(path.join(root, 'CHANGELOG.md'), 'utf8');

const TYPES: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.png': 'image/png', '.woff2': 'font/woff2', '.woff': 'font/woff', '.ttf': 'font/ttf', '.json': 'application/json', '.wasm': 'application/wasm' };
/** The built UI, as the shell serves it (one origin, index.html for every page). */
async function serveUi(port = 0): Promise<http.Server> {
  if (!fs.existsSync(path.join(dist, 'index.html'))) throw new Error(`${dist} is missing — run \`npm run build -w @koy/frontend\` first`);
  const s = http.createServer((q, r) => {
    const p = decodeURIComponent(new URL(q.url!, 'http://x').pathname);
    let f = path.join(dist, p);
    if (!f.startsWith(dist) || !fs.existsSync(f) || fs.statSync(f).isDirectory()) f = path.join(dist, 'index.html');
    r.setHeader('content-type', TYPES[path.extname(f)] ?? 'application/octet-stream');
    fs.createReadStream(f).pipe(r);
  });
  await new Promise<void>((ok) => s.listen(port, '127.0.0.1', ok));
  return s;
}

/** `window.koy` as the desktop shell defines it; the native parts answer from the test (see KoyApp). */
function bridge(g: { url: string; token: string; platform: string; version: string; changelog: string }) {
  const w = window as any;
  w.__koyMenu = new Set<(c: string) => void>();
  w.koy = Object.freeze({
    gatewayUrl: g.url, token: g.token, platform: g.platform,
    pickFolder: () => w.__koyPickFolder(),
    openWindow: (folder: string) => w.__koyOpenWindow(String(folder)),
    openSignIn: async () => {},
    focusWindow: async () => {},
    appInfo: async () => ({ version: g.version, changelog: g.changelog, updatedFrom: null }),
    whatsNewShown: async () => {},
    updates: Object.freeze({
      state: async () => ({ status: 'disabled', current: g.version, channel: 'stable', reason: 'Updates are checked in installed builds only (npm run release).',
        downloadUrl: 'https://github.com/https-afliz-com/koy-ide-releases/releases/latest',
        storage: { cacheDir: '', free: null, needed: null, enough: true, installDir: '', recommendedDir: '', inRecommendedDir: true, advice: '' } }),
      check: async () => w.koy.updates.state(), install: async () => false, openDownloadPage: async () => {}, moveToApplications: async () => false,
      setChannel: async () => w.koy.updates.state(), onChange: () => () => {},
    }),
    onMenu: (cb: (c: string) => void) => { w.__koyMenu.add(cb); return () => w.__koyMenu.delete(cb); },
  });
}

export interface LaunchOptions {
  env?: Record<string, string | undefined>; executablePath?: string;
  /** Attach to an app that is already running (its gateway.json): nothing is started or stopped but the browser. */
  attach?: string;
  /** The port the UI is served on (the attached app must allow it: KOY_CORS_ORIGINS=http://127.0.0.1:<port>). */
  uiPort?: number;
}
export class KoyApp {
  private pages: Page[] = [];
  private folder: string | null = null;
  private constructor(public readonly gateway: { url: string; token: string }, private proc: ChildProcess | null, private ui: http.Server, private browser: Browser, private context: BrowserContext, private uiUrl: string) {}

  static async launch(o: LaunchOptions = {}): Promise<KoyApp> {
    const ui = await serveUi(o.uiPort);
    const uiUrl = `http://127.0.0.1:${(ui.address() as { port: number }).port}`;
    const env = { ...process.env, ...o.env, KOY_CORS_ORIGINS: uiUrl } as Record<string, string>;
    let proc: ChildProcess | null = null; let gateway: { url: string; token: string };
    if (o.attach) {
      const g = JSON.parse(fs.readFileSync(o.attach, 'utf8')); gateway = { url: g.url, token: g.token };
    } else if (o.executablePath) {
      // A packaged app: it announces its gateway in gateway.json (under KOY_DATA_DIR/desktop/koy for isolated runs).
      if (!env.KOY_DATA_DIR) throw new Error('A packaged app needs KOY_DATA_DIR');
      const file = path.join(env.KOY_DATA_DIR, 'desktop', 'koy', 'gateway.json');
      fs.rmSync(file, { force: true });
      proc = spawn(o.executablePath, [], { env, stdio: ['ignore', 'pipe', 'pipe'] });
      const t0 = Date.now();
      while (!fs.existsSync(file)) { if (Date.now() - t0 > 60_000 || proc.exitCode !== null) throw new Error(`${o.executablePath} didn't start its gateway`); await new Promise((r) => setTimeout(r, 200)); }
      const g = JSON.parse(fs.readFileSync(file, 'utf8')); gateway = { url: g.url, token: g.token };
    } else {
      if (!fs.existsSync(GATEWAY_BIN)) throw new Error(`${GATEWAY_BIN} is missing — run \`cargo build -p koy-gateway\` first`);
      const token = crypto.randomBytes(24).toString('hex');
      proc = spawn(GATEWAY_BIN, ['--ready-json'], { env: { ...env, KOY_PORT: '0', KOY_TOKEN: token }, stdio: ['pipe', 'pipe', 'pipe'] });
      gateway = await new Promise((resolve, reject) => {
        let buf = '';
        proc.stdout!.on('data', (d) => { buf += d; const nl = buf.indexOf('\n'); if (nl >= 0) resolve(JSON.parse(buf.slice(0, nl))); });
        proc.on('exit', (c) => reject(new Error(`koy-gateway exited (${c})`)));
      });
    }
    proc?.stdout?.resume(); proc?.stderr?.resume();
    const browser = await chromium.launch();
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const platform = process.platform === 'win32' ? 'win32' : process.platform === 'darwin' ? 'darwin' : 'linux';
    await context.addInitScript(bridge, { url: gateway.url, token: gateway.token, platform, version: VERSION, changelog: CHANGELOG });
    const app = new KoyApp(gateway, proc, ui, browser, context, uiUrl);
    await context.exposeFunction('__koyPickFolder', () => app.folder);
    await context.exposeFunction('__koyOpenWindow', (folder: string) => void app.open(folder));
    await app.open(env.KOY_OPEN || null);
    return app;
  }

  private async open(folder: string | null): Promise<Page> {
    const page = await this.context.newPage();
    this.pages.push(page);
    await page.goto(`${this.uiUrl}/${folder ? `?open=${encodeURIComponent(folder)}` : ''}`);
    return page;
  }
  async firstWindow(): Promise<Page> { return this.pages[0]!; }
  windows(): Page[] { return [...this.pages]; }
  /** The next native folder picker answers with this folder (null: cancelled). */
  pickFolder(folder: string | null) { this.folder = folder; }
  /** A command from the native menu (macOS) to the given window. */
  async menu(cmd: string, page?: Page) { await (page ?? this.pages[0]!).evaluate((c) => (window as any).__koyMenu.forEach((f: (c: string) => void) => f(c)), cmd); }
  process(): ChildProcess | null { return this.proc; }
  async close() {
    await this.browser.close().catch(() => {});
    this.ui.close();
    const p = this.proc;
    if (!p || p.exitCode !== null) return;
    const done = new Promise<void>((r) => p.once('exit', () => r()));
    if (p.stdin) p.stdin.end(); else p.kill('SIGTERM');
    await Promise.race([done, new Promise((r) => setTimeout(r, 10_000))]);
    if (p.exitCode === null) p.kill('SIGKILL');
  }
}
export const launch = (o: LaunchOptions = {}) => KoyApp.launch(o);
