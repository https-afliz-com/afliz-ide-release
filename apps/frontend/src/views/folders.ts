import { useCallback, useEffect, useState } from 'react';
import { api, ApiError, bridge, inProject } from '../api/client';
import { useUi } from '../state';
import { tNow, useT } from '../i18n';

/** Another project folder in Tasks (KOY Pro): its tasks run there, each in its own worktree. */
export interface Folder { path: string; id: string | null; name: string; locked: boolean }
const KEY = 'koy.workspace.folders';
const names = new Map<string, string>();
/** A folder's name by its project id (for badges). */
export const folderName = (id: string) => names.get(id) ?? id;
const load = (): string[] => { try { return JSON.parse(localStorage.getItem(KEY) ?? '[]'); } catch { return []; } };
const save = (paths: string[]) => { try { localStorage.setItem(KEY, JSON.stringify(paths)); } catch { /* storage off */ } };

/**
 * The extra project folders in Tasks: opened in the gateway next to this window's project (not replacing it). Kept
 * per viewer; re-opened when KOY starts. Without KOY Pro they show locked, with the upgrade one click away.
 */
export function useWorkspaceFolders() {
  const ui = useUi(); const t = useT();
  const [folders, setFolders] = useState<Folder[]>(() => load().map((path) => ({ path, id: null, name: path.split(/[\\/]/).pop() ?? path, locked: false })));
  const open = useCallback(async (path: string): Promise<Folder> => {
    const name = path.split(/[\\/]/).pop() ?? path;
    try {
      const r = await api.post<{ project: { id: string; name: string }; trustRequired: boolean }>('/projects/open', { path, workspace: true });
      if (r.trustRequired) {
        const ok = (await ui.confirm({ title: tNow('Trust "{name}"?', { name: r.project.name }), message: tNow('Agents will read this folder, run its checks and make changes you review — in {path}.', { path }), confirmLabel: tNow('Trust') })).ok;
        if (!ok) throw new Error('not trusted');
        await api.post(inProject(r.project.id, '/trust/accept'), { mode: 'trust-defaults' });
      }
      names.set(r.project.id, r.project.name);
      return { path, id: r.project.id, name: r.project.name, locked: false };
    } catch (e) {
      if (e instanceof ApiError && e.code === 'PLAN_REQUIRED') return { path, id: null, name, locked: true };
      throw e;
    }
  }, [ui]);
  useEffect(() => { let live = true; void Promise.all(load().map((p) => open(p).catch(() => null))).then((fs) => { if (live) setFolders(fs.filter((f): f is Folder => !!f)); }); return () => { live = false; }; }, [open]);
  const add = async () => {
    const path = bridge ? await bridge.pickFolder() : await ui.ask({ title: t('Add a project folder to Tasks'), message: t('Folder path'), placeholder: '/Users/me/code/other-project' });
    if (!path || path === ui.project?.path || folders.some((f) => f.path === path)) return;
    try {
      const f = await open(path);
      if (f.locked) return ui.setDialog({ kind: 'upgrade', feature: 'multi-folder' });
      const next = [...folders, f]; setFolders(next); save(next.map((x) => x.path)); ui.toast(t('{name} added to Tasks', { name: f.name }), 'ok');
    } catch (e) { if ((e as Error).message !== 'not trusted') ui.toast((e as Error).message, 'error'); }
  };
  const remove = (path: string) => { const next = folders.filter((f) => f.path !== path); setFolders(next); save(next.map((x) => x.path)); void api.post('/projects/workspace/release', { path }).catch(() => {}); };
  return { folders, add, remove };
}
