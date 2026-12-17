import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import type { ChatEffect, Project, RailKey, Settings } from '@koy/shared';
import { api, ApiError, bridge, setProjectId } from './api/client';
import { runInTerminal } from './components/Terminals';
import { connectEvents, useFetch } from './api/hooks';
import { tNow } from './i18n';
import { requestRobotics } from './views/roboticsRequest';

type DialogState =
  | { kind: 'composer'; goal?: string; requestId?: string | null; projectId?: string }
  | { kind: 'branch-switch'; target: string } | { kind: 'add-provider'; providerType?: string }
  | { kind: 'app-connect'; appKey: string } | { kind: 'provider-key'; providerId: string } | { kind: 'github-signin' } | { kind: 'github-repos' } | { kind: 'device-setup' }
  | { kind: 'settings'; section?: string } | { kind: 'telemetry' } | { kind: 'updates' } | { kind: 'feedback' } | { kind: 'free-compute' }
  | { kind: 'account' } | { kind: 'welcome' } | { kind: 'upgrade'; feature?: 'subagents' | 'access-tokens' | 'multi-folder' | 'robotics' } | null;

interface ConfirmOpts {
  title?: string; message: string; confirmLabel?: string; danger?: boolean; reason?: boolean;
  /** Text field with a starting value (an in-app prompt — the desktop web view has no window.prompt). `select` = [start, end] to pre-select. */
  input?: { value?: string; placeholder?: string; select?: [number, number] };
  /** An optional checkbox; its state comes back as `checked`. */
  checkbox?: string;
}
type AskOpts = Omit<ConfirmOpts, 'reason' | 'input'> & { value?: string; placeholder?: string; select?: [number, number] };
type ConnTab = 'models' | 'apps';
interface Toast { id: number; text: string; kind: 'ok' | 'error' | 'info' }

interface Ui {
  project: Project | null; openProject(path: string, isNew: boolean): Promise<void>;
  /** Take over a project the gateway already opened (e.g. one just created from Chat). */
  adoptProject(r: { project: Project; trustRequired: boolean }): void; closeProject(): Promise<void>; pickAndOpen(): Promise<void>;
  rail: RailKey; go(r: RailKey, id?: string): void;
  taskId: string | null; setTaskId(id: string | null): void; modelId: string | null; setModelId(id: string | null): void;
  openFiles: string[]; activeFile: string | null; openFile(p: string): void; closeFile(p: string): void; setActiveFile(p: string | null): void;
  dialog: DialogState; setDialog(d: DialogState): void;
  /** The open project still needs a Workspace Trust decision (shown above every other dialog). */
  needsTrust: boolean; setNeedsTrust(v: boolean): void;
  confirm(o: ConfirmOpts): Promise<{ ok: boolean; reason?: string; checked?: boolean }>;
  /** Ask for one line of text; null when cancelled. */
  ask(o: AskOpts): Promise<string | null>; confirmState: { opts: ConfirmOpts; resolve(r: { ok: boolean; reason?: string; checked?: boolean }): void } | null;
  toast(text: string, kind?: Toast['kind']): void; toasts: Toast[];
  settings: Settings | null; patchSettings(p: Partial<Settings>): Promise<void>;
  applyEffects(effects: ChatEffect[]): void; guard<T>(fn: () => Promise<T>): Promise<T | undefined>;
  connTab: ConnTab; setConnTab(t: ConnTab): void; connSel: string | null; setConnSel(s: string | null): void;
  panelW: number; setPanelW(n: number): void; chatW: number; setChatW(n: number): void;
  /** The chat panel on the right: expanded, or collapsed to a thin bar (remembered per viewer). */
  chatOpen: boolean; setChatOpen(v: boolean): void;
  /** The terminals at the bottom of the main area. */
  termOpen: boolean; setTermOpen(v: boolean): void;
  /** Focus mode: monochrome, only the editor and chat, quiet (errors still show). Remembered on this device. */
  focus: boolean; setFocus(v: boolean): void;
}
const Ctx = createContext<Ui>(null as never);
export const useUi = () => useContext(Ctx);
/** Files open in an editor with changes not saved yet: a window reload would lose them. */
export const unsavedFiles = new Set<string>();

export function UiProvider({ children }: { children: ReactNode }) {
  const [project, setProject] = useState<Project | null>(null);
  const [rail, setRail] = useState<RailKey>('explorer');
  const [taskId, setTaskId] = useState<string | null>(null);
  const [modelId, setModelId] = useState<string | null>(null);
  const [openFiles, setOpenFiles] = useState<string[]>([]);
  const [activeFile, setActiveFile] = useState<string | null>(null);
  const [dialog, setDialog] = useState<DialogState>(null);
  const [needsTrust, setNeedsTrust] = useState(false);
  const [confirmState, setConfirmState] = useState<Ui['confirmState']>(null);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [panelW, setPanelW] = useState(260); const [chatW, setChatW] = useState(340);
  const [chatOpen, setChatOpenState] = useState(() => { try { return localStorage.getItem('koy.chat.open') !== '0'; } catch { return true; } });
  const setChatOpen = useCallback((v: boolean) => { setChatOpenState(v); try { localStorage.setItem('koy.chat.open', v ? '1' : '0'); } catch { /* storage off */ } }, []);
  const [termOpen, setTermOpen] = useState(false);
  const [focus, setFocusState] = useState(() => { try { return localStorage.getItem('koy.focus') === '1'; } catch { return false; } });
  const setFocus = useCallback((v: boolean) => { setFocusState(v); try { localStorage.setItem('koy.focus', v ? '1' : '0'); } catch { /* storage off */ } }, []);
  const [connTab, setConnTab] = useState<ConnTab>('models'); const [connSel, setConnSel] = useState<string | null>(null);
  const nid = useRef(1); const consentChosen = useRef(false); const deviceAsked = useRef(false);
  const settingsQ = useFetch<Settings>('/settings');
  const settings = settingsQ.data;

  useEffect(() => { connectEvents(project?.id ?? null); }, [project?.id]);
  useEffect(() => {
    if (!settings) return;
    document.documentElement.dataset.theme = settings.theme; document.documentElement.dataset.text = settings.textScale;
    // First-run consent (PRD-10): asked once no other dialog is open and Workspace Trust has been answered.
    // The first launch: the welcome tour, which ends with the usage-sharing choice.
    if (settings.telemetryConsent === null && !dialog && !needsTrust && !consentChosen.current) setDialog((d) => d ?? { kind: 'welcome' });
    // Then, once: what this computer can run (local model size, parallel local runners, routing).
    else if (settings.telemetryConsent !== null && !settings.deviceCheckDone && !dialog && !needsTrust && !deviceAsked.current) { deviceAsked.current = true; setDialog((d) => d ?? { kind: 'device-setup' }); }
  }, [settings, dialog]);

  const toast = useCallback((text: string, kind: Toast['kind'] = 'info') => {
    const id = nid.current++; setToasts((t) => [...t, { id, text, kind }]);
    setTimeout(() => setToasts((t) => t.filter((x) => x.id !== id)), 4500);
  }, []);
  const guard = useCallback(async <T,>(fn: () => Promise<T>) => {
    try { return await fn(); } catch (e) {
      // A KOY Pro feature: offer the upgrade (with that feature first) instead of an error.
      if (e instanceof ApiError && e.code === 'PLAN_REQUIRED') { setDialog({ kind: 'upgrade', feature: e.details?.feature }); return undefined; }
      // A change that conflicts with what landed since: which files, why, and both sides — too much for a toast.
      if (e instanceof ApiError && e.code === 'MERGE_CONFLICT') {
        setConfirmState({ opts: { title: tNow('Merge conflict'), message: e.message, confirmLabel: tNow('OK') }, resolve: () => setConfirmState(null) }); return undefined;
      }
      toast(e instanceof ApiError ? e.message : String(e), 'error'); return undefined;
    }
  }, [toast]);

  const confirm = useCallback((opts: ConfirmOpts) => new Promise<{ ok: boolean; reason?: string; checked?: boolean }>((resolve) => {
    setConfirmState({ opts, resolve: (r) => { setConfirmState(null); resolve(r); } });
  }), []);
  const ask = useCallback(async ({ value, placeholder, select, ...o }: AskOpts) => {
    const r = await confirm({ confirmLabel: tNow('OK'), ...o, input: { value, placeholder, select } });
    return r.ok ? (r.reason ?? '') : null;
  }, [confirm]);

  const adoptProject = useCallback((r: { project: Project; trustRequired: boolean }) => {
    setProjectId(r.project.id); setProject(r.project); setOpenFiles([]); setActiveFile(null); setTaskId(null); setRail('explorer');
    // Trust has its own slot: no other dialog can hide it, and it stays until answered.
    setNeedsTrust(r.trustRequired);
  }, []);
  const openProject = useCallback(async (path: string, isNew: boolean) => {
    const r = await guard(() => api.post<{ project: Project; trustRequired: boolean }>('/projects/open', { path, isNew }));
    if (r) adoptProject(r);
  }, [guard, adoptProject]);

  const pickAndOpen = useCallback(async () => {
    let p: string | null = null;
    if (bridge) p = await bridge.pickFolder(); else p = await ask({ title: tNow('Open folder'), message: tNow('Folder path to open as project'), placeholder: '/Users/me/code/my-project' });
    if (!p) return;
    // One project per window: a window that already has a project hands the folder to a new window.
    if (project && bridge) { await bridge.openWindow(p); return; }
    await openProject(p, true);
  }, [project, openProject, ask]);

  const closeProject = useCallback(async () => {
    if (!project) return;
    await guard(() => api.post(`/projects/${project.id}/close`));
    setProjectId(null); setProject(null); setOpenFiles([]); setActiveFile(null); setTaskId(null); setNeedsTrust(false);
  }, [project, guard]);

  useEffect(() => { // new window launched with ?open=<path>
    const p = new URLSearchParams(location.search).get('open');
    if (p) void openProject(p, true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const go = useCallback((r: RailKey, id?: string) => {
    if (r === 'connections') return setDialog({ kind: 'settings', section: 'connections' }); // Connections are in Settings
    setRail(r); if (r === 'tasks' && id) setTaskId(id);
  }, []);
  const openFile = useCallback((p: string) => { setOpenFiles((f) => (f.includes(p) ? f : [...f, p])); setActiveFile(p); setRail('explorer'); }, []);
  const closeFile = useCallback((p: string) => {
    setOpenFiles((f) => { const n = f.filter((x) => x !== p); setActiveFile((a) => (a === p ? n[n.length - 1] ?? null : a)); return n; });
  }, []);
  const patchSettings = useCallback(async (p: Partial<Settings>) => { if (p.telemetryConsent !== undefined) consentChosen.current = true; await guard(() => api.patch('/settings', p)); settingsQ.reload(); }, [guard, settingsQ]);

  const applyEffects = useCallback((effects: ChatEffect[]) => {
    for (const e of effects) {
      switch (e.type) {
        case 'open-task-composer': setDialog({ kind: 'composer', goal: e.goal, requestId: e.requestId }); break;
        case 'navigate': go(e.to, e.id); break;
        case 'open-robotics': requestRobotics(e.view, e.goal); go('robotics'); break;
        case 'open-upgrade': setDialog({ kind: 'upgrade', feature: e.feature }); break;
        case 'open-branch-switch': setDialog({ kind: 'branch-switch', target: e.target }); break;
        case 'open-add-provider': setDialog({ kind: 'add-provider', providerType: e.providerType }); break;
        case 'open-app-connect': setDialog({ kind: 'app-connect', appKey: e.appKey }); break;
        case 'run-in-terminal': setDialog(null); runInTerminal(e.command, setTermOpen); break;
        case 'select-file': openFile(e.path); break;
        case 'confirm': void confirm({ message: e.message, danger: true, checkbox: e.remember?.label }).then(async (r) => {
          if (!r.ok) return;
          const body = e.remember && r.checked ? { ...(e.body as object), [e.remember.field]: true } : e.body;
          const res = await guard(() => api[e.method === 'DELETE' ? 'del' : e.method === 'PUT' ? 'put' : 'post']<{ message?: string }>(e.url, body as never));
          if (res?.message) toast(res.message, 'ok');
        }); break;
        case 'refresh': break; // views refetch on gateway events
      }
    }
  }, [go, openFile, confirm, guard]);

  const value = useMemo<Ui>(() => ({
    project, openProject, adoptProject, closeProject, pickAndOpen, rail, go, taskId, setTaskId, modelId, setModelId,
    openFiles, activeFile, openFile, closeFile, setActiveFile, dialog, setDialog, needsTrust, setNeedsTrust, confirm, ask, confirmState, toast, toasts,
    settings, patchSettings, applyEffects, guard, panelW, setPanelW, chatW, setChatW, connTab, setConnTab, connSel, setConnSel,
    chatOpen, setChatOpen, termOpen, setTermOpen, focus, setFocus,
  }), [connTab, connSel, project, openProject, adoptProject, closeProject, pickAndOpen, rail, go, taskId, modelId, openFiles, activeFile, openFile, closeFile, dialog, needsTrust, confirm, ask, confirmState, toast, toasts, settings, patchSettings, applyEffects, guard, panelW, chatW, chatOpen, setChatOpen, termOpen, focus, setFocus]);
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}
