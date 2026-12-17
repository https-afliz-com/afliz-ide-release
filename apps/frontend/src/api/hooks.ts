import { useCallback, useEffect, useRef, useState } from 'react';
import type { KoyEvent } from '@koy/shared';
import { api, ApiError, eventsUrl } from './client';

/**
 * Views refetch from the gateway when it emits events — state is never inferred locally. Events are batched
 * (120 ms) and each fetch only reacts to the event types that can change its data (see TOPICS), so an
 * unrelated event (a chat message, a pull progress tick) doesn't make every open view hit the gateway.
 */
const subs = new Set<(types: Set<string>) => void>();
let es: EventSource | null = null; let esProject: string | null | undefined; let timer: ReturnType<typeof setTimeout> | undefined;
let pending = new Set<string>();

export function connectEvents(projectId: string | null) {
  if (es && esProject === projectId) return;
  es?.close(); esProject = projectId;
  es = new EventSource(eventsUrl(projectId));
  es.onmessage = (m) => {
    try { const ev = JSON.parse(m.data) as KoyEvent; pending.add(ev.type); } catch { /* ignore */ }
    clearTimeout(timer);
    timer = setTimeout(() => { const types = pending; pending = new Set(); subs.forEach((f) => f(types)); }, 120);
  };
}

/** Event-type prefixes that can change the data behind a URL (first match wins; unknown URLs refetch on anything). */
const TOPICS: [RegExp, string[]][] = [
  [/^\/fs\//, ['task.fileModified', 'changeset.reviewed', 'git.', 'project.']],
  [/^\/git\//, ['git.', 'changeset.reviewed', 'task.', 'github.', 'connection.', 'project.']],
  [/^\/(tasks|changesets)/, ['task.', 'changeset.', 'evidence.', 'tool.', 'chat.taskRequestLogged']],
  [/^\/agents/, ['task.', 'model.', 'provider.', 'agents.']],
  [/^\/loops/, ['loop.', 'task.']],
  [/^\/security\/audits/, ['audit.', 'task.']],
  [/^\/(models|providers|routing)/, ['model.', 'provider.', 'ollama.', 'workspace.trustAssessed']],
  [/^\/ollama/, ['ollama.', 'provider.', 'model.']],
  [/^\/(apps|github)/, ['connection.', 'github.']],
  [/^\/mcp/, ['mcp.', 'secret.changed']],
  [/^\/claude-code/, ['provider.']],
  [/^\/chat/, ['chat.']],
  [/^\/notifications/, ['notification.']],
  [/^\/(settings|projects|trust)/, ['workspace.trustAssessed', 'project.']],
  [/^\/account/, ['account.']],
  // the desk (Afliz only): it reads GitHub, so only its own events refetch it
  [/^\/desk\/pairs/, ['desk.pair']],
  [/^\/desk/, ['desk.changed', 'github.']],
  // the cost meter: agent tasks' metered model calls
  [/^\/usage\/cost/, ['task.']],
  // Afliz AI Router: its provider comes and goes with the account, and a reply may hit its limit
  [/^\/router/, ['provider.', 'account.', 'chat.']],
];
const topicsFor = (url: string) => TOPICS.find(([re]) => re.test(url))?.[1] ?? null;

function useTopicTick(url: string | null) {
  const [t, setT] = useState(0);
  useEffect(() => {
    if (!url) return;
    const topics = topicsFor(url);
    const f = (types: Set<string>) => { if (!topics || [...types].some((ty) => topics.some((p) => ty.startsWith(p)))) setT((x) => x + 1); };
    subs.add(f); return () => { subs.delete(f); };
  }, [url]);
  return t;
}

/** GET with automatic refetch on gateway events and manual reload(). Pass null to skip. */
export function useFetch<T>(url: string | null, deps: unknown[] = []) {
  const t = useTopicTick(url);
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const [n, setN] = useState(0);
  const last = useRef(url);
  useEffect(() => {
    if (!url) { setData(null); return; }
    let live = true;
    if (last.current !== url) { setData(null); last.current = url; }
    api.get<T>(url).then((d) => { if (live) { setData(d); setError(null); } }).catch((e) => { if (live) setError(e as ApiError); });
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [url, t, n, ...deps]);
  const reload = useCallback(() => setN((x) => x + 1), []);
  return { data, error, reload };
}
