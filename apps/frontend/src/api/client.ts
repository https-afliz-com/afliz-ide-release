import { API_PREFIX, HEADERS, type AppInfo, type ChatAttachmentUpload, type UpdateState } from '@koy/shared';
import { tNow } from '../i18n';

/** Bridge the desktop shell gives each window (src-tauri/src/bridge.rs; absent when running in a plain browser). */
interface KoyBridge {
  gatewayUrl: string; token: string; platform: 'darwin' | 'win32' | 'linux';
  pickFolder(): Promise<string | null>;
  openWindow(folder: string): Promise<void>;
  openSignIn?(url: string): Promise<void>;
  focusWindow?(): Promise<void>;
  onMenu(cb: (cmd: string) => void): () => void;
  appInfo?(): Promise<AppInfo>;
  whatsNewShown?(): Promise<void>;
  updates?: {
    state(): Promise<UpdateState>; check(): Promise<UpdateState>; install(): Promise<boolean>;
    openDownloadPage(): Promise<void>; moveToApplications(): Promise<boolean>; setChannel?(channel: 'stable' | 'beta'): Promise<UpdateState>;
    onChange(cb: (s: UpdateState) => void): () => void;
  };
  /** the window's own buttons, for the Windows app (which has no system title bar) */
  win?: { minimize(): Promise<void>; toggleMaximize(): Promise<void>; close(): Promise<void>; isMaximized(): Promise<boolean>; onResized(cb: () => void): () => void };
}
declare global { interface Window { koy?: KoyBridge } }

export const bridge = window.koy;

/**
 * Open a GitHub sign-in page in the user's real browser (desktop: the default browser; web UI: a new tab). Embedded
 * windows break Google / Apple sign-in on GitHub, and the real browser already has the user's GitHub session.
 */
export function openSignInWindow(url: string) {
  if (bridge?.openSignIn) return void bridge.openSignIn(url).catch(() => window.open(url, '_blank', 'noopener'));
  window.open(url, '_blank', 'noopener');
}
export const GATEWAY = bridge?.gatewayUrl ?? (import.meta.env.VITE_GATEWAY_URL as string | undefined) ?? 'http://127.0.0.1:4317';
const TOKEN = bridge?.token ?? (import.meta.env.VITE_GATEWAY_TOKEN as string | undefined) ?? 'dev-token';
const BASE = GATEWAY + API_PREFIX;
export const platform: 'darwin' | 'win32' | 'linux' = bridge?.platform ?? (/Mac/i.test(navigator.platform) ? 'darwin' : /Win/i.test(navigator.platform) ? 'win32' : 'linux');

export class ApiError extends Error {
  constructor(public status: number, public code: string, message: string, public details?: any) { super(message); }
}

let projectId: string | null = null;
export const setProjectId = (id: string | null) => { projectId = id; };

/** A request in another open project folder (Tasks across folders): `inProject(id, '/tasks')`. */
export const inProject = (pid: string | null | undefined, url: string) => (pid ? `@${pid}${url}` : url);

async function req<T>(method: string, url: string, body?: unknown): Promise<T> {
  let pid = projectId;
  const scoped = /^@([^/?]+)(\/.*)$/.exec(url);
  if (scoped) { pid = scoped[1]!; url = scoped[2]!; }
  const res = await fetch(BASE + url, {
    method,
    headers: {
      authorization: `Bearer ${TOKEN}`, 'content-type': 'application/json',
      [HEADERS.requestId]: crypto.randomUUID(), [HEADERS.schemaVersion]: '1',
      // The app's own screens: the gateway refuses secrets from them (they're entered in the terminal).
      [HEADERS.client]: 'app',
      ...(pid ? { [HEADERS.projectId]: pid } : {}),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  const json = text ? JSON.parse(text) : null;
  if (!res.ok) throw new ApiError(res.status, json?.error?.code ?? 'ERROR', json?.error?.message ?? res.statusText, json?.error?.details);
  return json as T;
}

export const api = {
  get: <T,>(u: string) => req<T>('GET', u),
  post: <T,>(u: string, b?: unknown) => req<T>('POST', u, b ?? {}),
  put: <T,>(u: string, b?: unknown) => req<T>('PUT', u, b ?? {}),
  patch: <T,>(u: string, b?: unknown) => req<T>('PATCH', u, b ?? {}),
  del: <T,>(u: string) => req<T>('DELETE', u),
};

/** A terminal's output stream (EventSource can't send headers: the token goes in the query, as for /events). */
export const terminalStreamUrl = (id: string) => `${BASE}/terminals/${id}/stream?token=${encodeURIComponent(TOKEN)}`;
export const eventsUrl = (pid: string | null) => `${BASE}/events?token=${encodeURIComponent(TOKEN)}${pid ? `&projectId=${pid}` : ''}`;

interface StreamHandlers { onModel?(modelId: string): void; onDelta(text: string): void }
/**
 * Send a chat message and read the reply as it is generated (server-sent events over a POST).
 * Resolves with the saved session and effects; abort `signal` to stop generation (the partial reply is kept).
 */
export async function streamChat<T>(sessionId: string, text: string, h: StreamHandlers, signal: AbortSignal, view: { activeFile?: string | null; openFiles?: string[]; attachments?: ChatAttachmentUpload[]; retry?: string } = {}): Promise<T> {
  const res = await fetch(`${BASE}/chat/sessions/${sessionId}/messages/stream`, {
    method: 'POST', signal,
    headers: { authorization: `Bearer ${TOKEN}`, 'content-type': 'application/json', [HEADERS.requestId]: crypto.randomUUID(), ...(projectId ? { [HEADERS.projectId]: projectId } : {}) },
    body: JSON.stringify({ text, ...view }),
  });
  if (!res.ok || !res.body) throw new ApiError(res.status, 'STREAM_FAILED', res.statusText);
  const reader = res.body.getReader(); const dec = new TextDecoder(); let buf = '';
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    buf += dec.decode(value, { stream: true });
    let i: number;
    while ((i = buf.indexOf('\n\n')) >= 0) {
      const block = buf.slice(0, i); buf = buf.slice(i + 2);
      const event = /^event: (.+)$/m.exec(block)?.[1]; const raw = /^data: (.+)$/m.exec(block)?.[1];
      if (!event || !raw) continue;
      const data = JSON.parse(raw);
      if (event === 'delta') h.onDelta(data.text);
      else if (event === 'model') h.onModel?.(data.modelId);
      else if (event === 'error') throw new ApiError(400, data.code ?? 'ERROR', data.message ?? tNow('Chat failed'), data.details);
      else if (event === 'done') return data as T;
    }
  }
  throw new ApiError(499, 'STREAM_ENDED', tNow('The reply stopped before it finished'));
}
