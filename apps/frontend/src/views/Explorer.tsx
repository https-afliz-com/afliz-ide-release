import { lazy, Suspense, useEffect, useRef, useState } from 'react';
import { IconChevronDown, IconChevronRight, IconFile, IconFolder, IconFolderOpen, IconFilePlus, IconFolderPlus, IconTrash, IconPencil, IconX, IconHistory, IconBrandGithub } from '@tabler/icons-react';
import type { FileNode, FsContentSchema, GitStatus } from '@koy/shared';
import { api } from '../api/client';
import { useFetch } from '../api/hooks';
import { decorations } from '../components/gitDecor';
import { unsavedFiles, useUi } from '../state';
import { Logo } from '../components/ui';
import { useT } from '../i18n';
// Monaco (~4.5 MB + workers) loads the first time a file is opened, not at startup.
const CodeEditor = lazy(() => import('../components/CodeEditor').then((m) => ({ default: m.CodeEditor })));

type Content = typeof FsContentSchema extends never ? never : { path: string; content: string; binary?: boolean; size?: number; mime?: string; data?: string };

const kb = (n = 0) => (n < 1024 ? `${n} B` : n < 1024 * 1024 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1024 / 1024).toFixed(1)} MB`);

export function ExplorerPanel() {
  const ui = useUi(); const t = useT();
  const recent = useFetch<{ path: string; name: string }[]>(ui.project ? null : '/projects/recent');
  const tree = useFetch<FileNode[]>(ui.project ? '/fs/tree' : null);
  const git = useFetch<GitStatus>(ui.project ? '/git/status' : null);
  const decor = decorations(git.data);
  const [open, setOpen] = useState<Record<string, boolean>>({});

  // Recent is shown only when no project is open — never both (PRD-12).
  if (!ui.project) return (
    <>
      <div className="panel-title">{t('Explorer')}</div>
      <button className="btn primary block" onClick={() => void ui.pickAndOpen()}>{t('Open folder…')}</button>
      <button className="btn block" style={{ marginTop: 6 }} onClick={() => ui.setDialog({ kind: 'github-repos' })}><IconBrandGithub size={14} /> {t('Clone from GitHub…')}</button>
      <div className="panel-sub"><IconHistory size={11} /> {t('Recent')}</div>
      {recent.data?.length ? recent.data.map((r) => (
        <div key={r.path} className="row click" onClick={() => void ui.openProject(r.path, false)} title={r.path}>
          <IconFolder size={15} /><span className="label">{r.name}</span><span className="small muted">{r.path.split('/').slice(-2, -1)}</span>
        </div>
      )) : <div className="empty">{t('No recent folders.')}<br />{t('Open a folder to start a project.')}</div>}
    </>
  );

  const act = async (fn: () => Promise<unknown>) => { const r = await ui.guard(fn); tree.reload(); return r !== undefined; };
  /** Files open in tabs at or under `p` (a folder rename/delete affects all of them). */
  const openUnder = (p: string) => ui.openFiles.filter((f) => f === p || f.startsWith(`${p}/`));

  const newEntry = async (parent: string, type: 'file' | 'folder') => {
    const name = await ui.ask({ title: type === 'file' ? t('New file') : t('New folder'), message: parent ? t('Create in {path}', { path: `${parent}/` }) : t('Create in the project root'), placeholder: type === 'file' ? t('name.ts or sub/dir/name.ts') : t('folder-name') });
    if (!name) return;
    const rel = (parent ? `${parent}/${name}` : name).replace(/\/+$/, '');
    if (!(await act(() => api.post('/fs/entries', { path: rel, type })))) return;
    // Reveal it: expand every folder on the way down, and open a new file in the editor.
    const parts = rel.split('/'); const dirs = type === 'folder' ? parts : parts.slice(0, -1);
    setOpen((o) => ({ ...o, ...Object.fromEntries(dirs.map((_, i) => [dirs.slice(0, i + 1).join('/'), true])) }));
    if (type === 'file') ui.openFile(rel);
  };
  const rename = async (n: FileNode) => {
    const slash = n.path.lastIndexOf('/') + 1; const dot = n.type === 'file' ? n.name.lastIndexOf('.') : -1;
    const to = await ui.ask({ title: n.type === 'file' ? t('Rename file') : t('Rename folder'), message: t('New name (include a folder path to move it)'), value: n.path, confirmLabel: t('Rename'),
      select: [slash, dot > 0 ? slash + dot : n.path.length] });
    if (!to || to === n.path) return;
    const affected = openUnder(n.path);
    if (!(await act(() => api.patch('/fs/entries', { path: n.path, newPath: to })))) return;
    // Keep renamed files open under their new paths.
    affected.forEach((f) => { ui.closeFile(f); ui.openFile(to + f.slice(n.path.length)); });
  };
  const remove = async (n: FileNode) => {
    if (!(await ui.confirm({ title: n.type === 'file' ? t('Delete file') : t('Delete folder'), message: n.type === 'folder' ? t('Delete {path}? Everything inside it is deleted too.', { path: n.path }) : t('Delete {path}?', { path: n.path }), danger: true, confirmLabel: t('Delete') })).ok) return;
    if (await act(() => api.del(`/fs/entries?path=${encodeURIComponent(n.path)}`))) openUnder(n.path).forEach((f) => ui.closeFile(f));
  };
  const render = (nodes: FileNode[], depth: number): React.ReactNode => nodes.map((n) => { const g = decor.get(n.path); return (
    <div key={n.path}>
      <div className={`row click ${ui.activeFile === n.path ? 'sel' : ''} ${g?.cls ?? ''}`} style={{ paddingInlineStart: 6 + depth * 12 }} title={g ? `${n.path} — ${t(g.title)}` : undefined}
        onClick={() => (n.type === 'folder' ? setOpen((o) => ({ ...o, [n.path]: !o[n.path] })) : ui.openFile(n.path))}>
        {n.type === 'folder' ? (open[n.path] ? <IconChevronDown size={13} /> : <IconChevronRight size={13} />) : <span style={{ width: 13 }} />}
        {n.type === 'folder' ? (open[n.path] ? <IconFolderOpen size={15} /> : <IconFolder size={15} />) : <IconFile size={15} />}
        <span className="label">{n.name}</span>
        {g && <span className="git-letter" aria-label={t(g.title)}>{g.letter}</span>}
        <span className="acts" onClick={(e) => e.stopPropagation()}>
          {n.type === 'folder' && <><button className="icon-btn" aria-label={t('New file in {name}', { name: n.name })} title={t('New file')} onClick={() => void newEntry(n.path, 'file')}><IconFilePlus size={14} /></button>
            <button className="icon-btn" aria-label={t('New folder in {name}', { name: n.name })} title={t('New folder')} onClick={() => void newEntry(n.path, 'folder')}><IconFolderPlus size={14} /></button></>}
          <button className="icon-btn" aria-label={t('Rename {name}', { name: n.name })} title={t('Rename')} onClick={() => void rename(n)}><IconPencil size={14} /></button>
          <button className="icon-btn" aria-label={t('Delete {name}', { name: n.name })} title={t('Delete')} onClick={() => void remove(n)}><IconTrash size={14} /></button>
        </span>
      </div>
      {n.type === 'folder' && open[n.path] && n.children && render(n.children, depth + 1)}
    </div>
  ); });
  return (
    <>
      <div className="panel-title"><span style={{ flex: 1 }}>{ui.project.name}</span>
        <button className="icon-btn" aria-label={t('New file')} title={t('New file')} onClick={() => void newEntry('', 'file')}><IconFilePlus size={15} /></button>
        <button className="icon-btn" aria-label={t('New folder')} title={t('New folder')} onClick={() => void newEntry('', 'folder')}><IconFolderPlus size={15} /></button>
        <button className="icon-btn" aria-label={t('Close folder')} title={t('Close folder')} onClick={() => void ui.closeProject()}><IconX size={15} /></button>
      </div>
      {tree.data ? render(tree.data, 0) : <div className="muted small">{t('Loading…')}</div>}
    </>
  );
}

/** Opens a file the right way: text in the editor, images in the viewer, other binary files as a short note. */
function FilePane({ path }: { path: string }) {
  const ui = useUi(); const t = useT();
  const [file, setFile] = useState<Content | null>(null);
  const [source, setSource] = useState(false);
  useEffect(() => { let live = true; setFile(null); setSource(false); api.get<Content>(`/fs/content?path=${encodeURIComponent(path)}`).then((r) => { if (live) setFile(r); }).catch((e) => ui.toast(String(e.message), 'error')); return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [path]);
  if (file === null) return <div className="empty">{t('Loading {path}…', { path })}</div>;
  const svg = file.mime === 'image/svg+xml' && !file.binary;
  if (file.mime && !source) return <ImagePane file={file} onSource={svg ? () => setSource(true) : undefined} />;
  if (file.binary) return <div className="empty" style={{ margin: 'auto' }}><b>{path.split('/').pop()}</b> {t('is a binary file ({size}).', { size: kb(file.size) })}<br />{t("KOY IDE 2 can't show it — open it in another app.")}</div>;
  return <EditorPane path={path} initial={file.content} onPreview={svg ? () => setSource(false) : undefined} />;
}

/** An image: fit to the pane or actual size, on a checkerboard so transparency shows; size and dimensions on top. */
function ImagePane({ file, onSource }: { file: Content; onSource?: () => void }) {
  const t = useT();
  const [fit, setFit] = useState(true);
  const [dims, setDims] = useState<{ w: number; h: number } | null>(null);
  const [broken, setBroken] = useState(false);
  const src = file.data ? `data:${file.mime};base64,${file.data}` : null;
  return (
    <div style={{ display: 'flex', flexDirection: 'column', flex: 1, minHeight: 0 }}>
      <div className="small muted" style={{ padding: '6px 14px', display: 'flex', gap: 10, alignItems: 'center' }}>
        <span className="mono">{file.path}</span>
        <span>{[dims && `${dims.w} × ${dims.h}`, kb(file.size)].filter(Boolean).join(' · ')}</span>
        <span style={{ marginInlineStart: 'auto', display: 'flex', gap: 6 }}>
          {src && !broken && <button className="btn sm" onClick={() => setFit(!fit)}>{fit ? t('Actual size') : t('Fit')}</button>}
          {onSource && <button className="btn sm" onClick={onSource}>{t('Edit source')}</button>}
        </span>
      </div>
      <div className={`img-view ${fit ? 'fit' : ''}`}>
        {!src ? <div className="empty">{t('This image is too large to preview ({size}).', { size: kb(file.size) })}</div>
          : broken ? <div className="empty">{t("This image can't be shown — the file may be damaged or in a format this Mac can't display.")}</div>
          : <img src={src} alt={file.path} onLoad={(e) => setDims({ w: e.currentTarget.naturalWidth, h: e.currentTarget.naturalHeight })} onError={() => setBroken(true)} onClick={() => setFit(!fit)} />}
      </div>
    </div>
  );
}

function EditorPane({ path, initial, onPreview }: { path: string; initial: string; onPreview?: () => void }) {
  const ui = useUi(); const t = useT();
  const [orig, setOrig] = useState<string | null>(initial); const [text, setText] = useState(initial);
  const dirty = orig !== null && text !== orig;
  // Monaco's Cmd/Ctrl+S can run before React re-renders after the last keystroke, so it passes the editor's own text.
  const origRef = useRef(orig); origRef.current = orig;
  useEffect(() => { if (dirty) unsavedFiles.add(path); else unsavedFiles.delete(path); return () => void unsavedFiles.delete(path); }, [dirty, path]);
  const save = async (content = text) => { if (await ui.guard(() => api.put('/fs/content', { path, content }))) { setOrig(content); ui.toast(t('Saved'), 'ok'); } };
  // Cmd/Ctrl+S inside Monaco is bound by the editor itself; this covers focus elsewhere in the window.
  useEffect(() => { const k = (e: KeyboardEvent) => { if ((e.metaKey || e.ctrlKey) && e.key === 's') { e.preventDefault(); if (dirty) void save(); } }; window.addEventListener('keydown', k); return () => window.removeEventListener('keydown', k); });
  if (orig === null) return <div className="empty">{t('Loading {path}…', { path })}</div>;
  return (
    <div style={{ display: 'flex', flexDirection: 'column', flex: 1, minHeight: 0 }}>
      <div className="small muted" style={{ padding: '6px 14px', display: 'flex', gap: 10, alignItems: 'center' }}>
        <span className="mono">{path}</span>{dirty && <span className="badge warning">{t('unsaved')}</span>}
        {onPreview && <button className="btn sm" style={{ marginInlineStart: 'auto' }} onClick={onPreview}>{t('Preview')}</button>}
        <button className="btn sm primary" style={onPreview ? undefined : { marginInlineStart: 'auto' }} disabled={!dirty} onClick={() => void save()}>{t('Save')}</button>
      </div>
      <Suspense fallback={<div className="empty">{t('Loading editor…')}</div>}><CodeEditor path={path} value={text} onChange={setText} onSave={(v) => { if (origRef.current !== null && v !== origRef.current) void save(v); }} theme={ui.settings?.theme ?? 'dark'} /></Suspense>
    </div>
  );
}

export function ExplorerMain() {
  const ui = useUi(); const t = useT();
  if (!ui.project) return <div className="empty" style={{ margin: 'auto' }}><Logo size={46} /><div className="h1" style={{ marginTop: 12 }}>{t('Welcome to KOY IDE 2')}</div>{t('Open a folder to start. One project per window.')}<br /><br /><button className="btn primary" onClick={() => void ui.pickAndOpen()}>{t('Open folder…')}</button></div>;
  return (
    <>
      <div className="etabs" role="tablist">
        {ui.openFiles.map((f) => (
          <div key={f} role="tab" aria-selected={f === ui.activeFile} className={`etab ${f === ui.activeFile ? 'active' : ''}`} onClick={() => ui.setActiveFile(f)}>
            {f.split('/').pop()}<button className="icon-btn" aria-label={t('Close {name}', { name: f })} onClick={(e) => { e.stopPropagation(); ui.closeFile(f); }}><IconX size={12} /></button>
          </div>
        ))}
      </div>
      {ui.activeFile ? <FilePane key={ui.activeFile} path={ui.activeFile} /> : <div className="empty" style={{ margin: 'auto' }}>{ui.focus ? t('Open a file with {key}.', { key: navigator.platform.startsWith('Mac') ? '⌘K' : 'Ctrl+K' }) : t('Select a file from the Explorer.')}</div>}
    </>
  );
}
