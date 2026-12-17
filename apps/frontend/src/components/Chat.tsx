import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { IconCheck, IconCopy, IconFile, IconFolder, IconHistory, IconLayoutSidebarRightCollapse, IconPaperclip, IconPlayerPlay, IconPlayerStop, IconPlus, IconSend, IconSlash, IconX } from '@tabler/icons-react';
import { CHAT_COMMANDS, type ChatAttachment, type ChatHistoryItem, type ChatSession, type Model, type SendMessageResponseSchema } from '@koy/shared';
import { api, ApiError, bridge, streamChat } from '../api/client';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { tk, useT } from '../i18n';
import { rich } from '../i18n/rich';
import { Logo, ago } from './ui';
import { useSmoothStream } from './smoothStream';
import { formatElapsed } from './elapsed';
import { admit, badge, fileSize, MAX_FILES, MAX_FILE_BYTES, MAX_TOTAL_BYTES, noteOf, pastedName, readChatFile, type ChatFile, type FileNote } from './chatFiles';
import { RouteLine, routeLabel, routeTip, viaLabel, type AppRouterStatus } from './AppRouter';
import { LimitNotice, RouterNotice, RouterWarning, signInOffer, useAllowanceClock, useRouterStatus } from './RouterCard';
import { retriesAtReset } from './routerLimit';

type SendRes = typeof SendMessageResponseSchema extends never ? never : { session: ChatSession; effects: import('@koy/shared').ChatEffect[] };

/** Inline Markdown subset: `code`, **bold**, *italic* / _italic_, [links](https://…), and @file mentions — rendered as React nodes (never as HTML). */
function Inline({ text }: { text: string }) {
  const ui = useUi(); const t = useT();
  const parts = text.split(/(`[^`]+`|\*\*[^*]+\*\*|\*[^*\s][^*]*\*|(?<!\w)_(?![\s_])[^_\n]*?[^\s_]_(?!\w)|\[[^\]]+\]\(https?:\/\/[^)\s]+\)|(?<![\w@])@[\w.\-/]*[\w](?:\.\w+))/g);
  return <>{parts.map((p, i) => {
    if (/^@[\w.\-/]+$/.test(p)) return <button key={i} className="file-chip" title={t('Open {path}', { path: p.slice(1) })} onClick={() => ui.openFile(p.slice(1))}><IconFile size={11} />{p.slice(1)}</button>;
    if (p.startsWith('`') && p.endsWith('`') && p.length > 1) return <code key={i}>{p.slice(1, -1)}</code>;
    if (p.startsWith('**') && p.endsWith('**') && p.length > 4) return <strong key={i}>{p.slice(2, -2)}</strong>;
    if (/^\*[^*]/.test(p) && p.endsWith('*') && p.length > 2) return <em key={i}><Inline text={p.slice(1, -1)} /></em>;
    if (/^_[^_]/.test(p) && p.endsWith('_') && p.length > 2) return <em key={i}><Inline text={p.slice(1, -1)} /></em>;
    const link = /^\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)$/.exec(p);
    if (link) return <a key={i} href={link[2]} target="_blank" rel="noreferrer">{link[1]}</a>;
    return <span key={i}>{p}</span>;
  })}</>;
}

/** A fenced code block with a copy button. */
function Code({ code, lang }: { code: string; lang: string }) {
  const [copied, setCopied] = useState(false); const t = useT();
  return (
    <div className="code-block">
      <div className="code-head"><span>{lang || t('code')}</span>
        <button className="icon-btn" aria-label={t('Copy code')} onClick={() => { void navigator.clipboard?.writeText(code); setCopied(true); setTimeout(() => setCopied(false), 1200); }}>
          {copied ? <IconCheck size={13} /> : <IconCopy size={13} />}</button></div>
      <pre>{code}</pre>
    </div>
  );
}

/** Chat message: fenced code blocks (also while still streaming), list items and paragraphs; everything else inline. */
function Text({ text }: { text: string }) {
  // An unterminated fence (reply still streaming) renders as code too.
  const blocks = text.split(/(```[\s\S]*?(?:```|$))/g);
  return <>{blocks.map((b, i) => {
    if (b.startsWith('```')) { const m = /^```([\w-]*)\n?([\s\S]*?)(?:```)?$/.exec(b)!; return <Code key={i} lang={m[1]!} code={m[2]!} />; }
    const line = (l: string, key: string): React.ReactNode => {
      const h = /^(#{1,3})\s+(.*)$/.exec(l);
      if (h) return <div key={key} className={`md-h md-h${h[1]!.length}`}><Inline text={h[2]!} /></div>;
      const li = /^(\s*)(?:[-*]|(\d+)\.)\s+(.*)$/.exec(l);
      if (li) return <div key={key} className="md-li" style={{ paddingInlineStart: 8 + li[1]!.length * 6 }}><span className="md-bullet">{li[2] ? `${li[2]}.` : '•'}</span><span className="md-li-text"><Inline text={li[3]!} /></span></div>;
      return l.trim() ? <div key={key}><Inline text={l} /></div> : <div key={key} className="md-gap" />;
    };
    // Consecutive "> " lines form one quote box (tips, notes); lines inside it can be lists too.
    const out: React.ReactNode[] = []; const lines = b.split('\n');
    for (let j = 0; j < lines.length; j++) {
      if (/^>\s?/.test(lines[j]!)) {
        const start = j; const inner: React.ReactNode[] = [];
        while (j < lines.length && /^>\s?/.test(lines[j]!)) { inner.push(line(lines[j]!.replace(/^>\s?/, ''), `${i}-${j}`)); j++; }
        j--; out.push(<div key={`${i}-q${start}`} className="md-quote">{inner}</div>);
      } else out.push(line(lines[j]!, `${i}-${j}`));
    }
    return out;
  })}</>;
}

const EXAMPLES = [tk("What's the git status?"), '/task add a farewell(name) function next to greet()', tk('Explain what this project does'), '/help'];

/** The reply being generated right now (shown until the saved session comes back). */
interface Pending { user: string; text: string; modelId?: string; files: ChatAttachment[]; startedAt: number; retry?: string }

/** Attached files as chips: above the message box (removable) and in the message they went with. */
function FileChips({ files, onRemove }: { files: (Pick<ChatAttachment, 'name' | 'kind' | 'size'> & { note?: FileNote; truncated?: boolean })[]; onRemove?(name: string): void }) {
  const t = useT();
  const say = (n: FileNote | undefined, kind: string) => n === 'truncated' ? t('Long file: the model got its start and its end')
    : n === 'not-seen' ? t("The model that answered can't see images")
    : n === 'not-read' ? (kind === 'pdf' ? t("Attached only: KOY doesn't read PDFs yet, so the model got its name") : t('Attached only: the model got its name, not its contents')) : '';
  return <div className="att-chips">{files.map((f) => {
    const note = noteOf(f); const b = badge(f.name);
    return <span key={f.name} className={`att-chip ${note ? 'note' : ''}`} title={[`${f.name} · ${fileSize(f.size)}`, say(note, f.kind)].filter(Boolean).join('\n')}>
      {b && <b>{b}</b>}<span className="att-name">{f.name}</span>
      {onRemove && <button className="icon-btn" aria-label={t('Remove {name}', { name: f.name })} onClick={() => onRemove(f.name)}><IconX size={11} /></button>}
    </span>;
  })}</div>;
}
/** Under a message whose images the model couldn't see. */
function NotSeen({ files }: { files?: ChatAttachment[] }) {
  const t = useT(); const names = (files ?? []).filter((f) => f.note === 'not-seen').map((f) => f.name);
  return names.length ? <div className="att-note">{t("The model that answered can't see images, so it didn't get {files}.", { files: names.join(', ') })}</div> : null;
}

export function Chat() {
  const ui = useUi(); const t = useT();
  const routerOn = (ui.settings?.modelMode ?? 'router') === 'router';
  const models = useFetch<Model[]>('/models');
  const router = useRouterStatus();
  const sessions = useFetch<ChatSession[]>(ui.project ? '/chat/sessions' : null);
  const [active, setActive] = useState<string | null>(null); const [text, setText] = useState(''); const [hist, setHist] = useState(false);
  const [pending, setPending] = useState<Pending | null>(null);
  /** The session as returned by the last reply — shown until the refetched list catches up (no flash, no busy gap). */
  const [fresh, setFresh] = useState<ChatSession | null>(null);
  const [q, setQ] = useState(''); const history = useFetch<ChatHistoryItem[]>(hist && ui.project ? `/chat/history?q=${encodeURIComponent(q)}` : null);
  const bodyRef = useRef<HTMLDivElement>(null); const inputRef = useRef<HTMLTextAreaElement>(null);
  const [caret, setCaret] = useState(0);
  // A completion's caret is placed in the same commit as its text — before the next keystroke can land (a deferred
  // requestAnimationFrame would move the caret back under a fast typist and scramble what they type next).
  const pendingCaret = useRef<number | null>(null);
  useLayoutEffect(() => {
    const c = pendingCaret.current; const el = inputRef.current;
    if (c === null || !el) return;
    pendingCaret.current = null; el.focus(); el.setSelectionRange(c, c);
  }, [text]);
  const menu = useSuggestMenu(text, caret, ui.project?.id ?? null);
  const abort = useRef<AbortController | null>(null); const stick = useRef(true);
  const smooth = useSmoothStream();
  // Files attached to the next message (dropped on the chat, pasted or picked): chips above the message box.
  const [files, setFilesState] = useState<ChatFile[]>([]); const filesRef = useRef<ChatFile[]>([]);
  const setFiles = (f: ChatFile[] | ((cur: ChatFile[]) => ChatFile[])) => { filesRef.current = typeof f === 'function' ? f(filesRef.current) : f; setFilesState(filesRef.current); };
  const [reading, setReading] = useState(0); const [dragging, setDragging] = useState(false); const depth = useRef(0);
  const picker = useRef<HTMLInputElement>(null);
  const addFiles = async (list: File[], pasted = false) => {
    if (!list.length) return;
    setHist(false);
    const named = list.map((f) => ({ f, name: pasted ? pastedName(f.name, f.type) : f.name || pastedName('', f.type), size: f.size }));
    const { accepted, rejected } = admit(filesRef.current, named);
    const said = (r: string) => rejected.filter((x) => x.reason === r).map((x) => x.name).join(', ');
    if (said('too-big')) ui.toast(t('Files can be up to {size} each — not attached: {files}', { size: fileSize(MAX_FILE_BYTES), files: said('too-big') }), 'error');
    if (said('too-many')) ui.toast(t('Up to {n} files per message — not attached: {files}', { n: MAX_FILES, files: said('too-many') }), 'error');
    if (said('total')) ui.toast(t('Up to {size} of files per message — not attached: {files}', { size: fileSize(MAX_TOTAL_BYTES), files: said('total') }), 'error');
    setReading((n) => n + accepted.length);
    const unread: string[] = [];
    await Promise.all(accepted.map(async (i) => {
      const { f, name } = named[i]!;
      const r = await readChatFile(f, name).catch(() => null);
      setReading((n) => n - 1);
      if (r) setFiles((cur) => [...cur.filter((x) => x.name !== r.name), r]); else unread.push(name);
    }));
    if (unread.length) ui.toast(t("Couldn't read {files}", { files: unread.join(', ') }), 'error');
    inputRef.current?.focus();
  };
  const removeFile = (name: string) => setFiles((cur) => cur.filter((x) => x.name !== name));
  // Files dragged over the chat: the drop overlay (only for files — not for text or the rail's own drags).
  const hasFiles = (e: React.DragEvent) => Array.from(e.dataTransfer?.types ?? []).includes('Files');
  const drag = {
    onDragEnter: (e: React.DragEvent) => { if (!hasFiles(e)) return; e.preventDefault(); if (++depth.current === 1) setDragging(true); },
    onDragOver: (e: React.DragEvent) => { if (!hasFiles(e)) return; e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; },
    onDragLeave: (e: React.DragEvent) => { if (!hasFiles(e)) return; if (--depth.current <= 0) { depth.current = 0; setDragging(false); } },
    onDrop: (e: React.DragEvent) => { if (!hasFiles(e)) return; e.preventDefault(); depth.current = 0; setDragging(false); void addFiles(Array.from(e.dataTransfer.files)); },
  };
  // Pasted files and screenshots are attached; pasted text stays text (a copied file's name comes along as text too).
  const onPaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
    const list = Array.from(e.clipboardData?.files ?? []); if (!list.length) return;
    const plain = e.clipboardData.getData('text/plain').trim();
    if (plain && !list.some((f) => plain.split(/\r?\n/).some((l) => l.trim().endsWith(f.name)))) return;
    e.preventDefault(); void addFiles(list, true);
  };
  // A project just started from Chat: its first message goes out once the project is open and trusted.
  useEffect(() => {
    if (!ui.project || ui.needsTrust || !s || busy || !firstMessage.text || firstMessage.projectId !== ui.project.id) return;
    const m = firstMessage.text; firstMessage.text = null; void send(m);
  });
  // A session just created or reopened shows right away, before the session list has reloaded.
  const loaded = sessions.data ?? [];
  const list = fresh && fresh.id === active && !loaded.some((x) => x.id === fresh.id) ? [...loaded, fresh] : loaded;
  const listed = list.find((x) => x.id === active) ?? list[list.length - 1];
  const s = fresh && listed && fresh.id === listed.id && fresh.messages.length > listed.messages.length ? fresh : listed;
  const nameOf = (id?: string) => models.data?.find((m) => m.id === id)?.name ?? id;
  const busy = !!pending;
  // Afliz AI Router refused the latest of these prompts (an allowance used up): kept as "Not answered yet". While the
  // gateway still holds the router's limit, sending stays off (typing doesn't); the daily one is tried again at reset.
  const refused = (s?.messages ?? []).filter((m) => m.role === 'user' && m.unanswered);
  const lastRefused = refused.at(-1);
  const clock = useAllowanceClock(router, !!lastRefused, lastRefused?.unanswered?.until);
  const usedUp = !!lastRefused && clock.held;
  // the note above the input: while the limit holds, and after the reset for the daily one until the conversation moves on
  const lastUser = (s?.messages ?? []).filter((m) => m.role === 'user').at(-1);
  const noticeFor = lastRefused?.unanswered && (clock.held || (retriesAtReset(lastRefused.unanswered.kind) && lastUser === lastRefused)) ? lastRefused : undefined;
  // A ticking clock while a reply is on its way, so it's clear the model is still working.
  const [, setTick] = useState(0);
  useEffect(() => { if (!busy) return; const h = setInterval(() => setTick((n) => n + 1), 1000); return () => clearInterval(h); }, [busy]);
  const working = pending ? formatElapsed(Date.now() - pending.startedAt) : '';
  useEffect(() => { if (!text) setCaret(0); }, [text]);

  // Follow the reply as it streams — unless the user scrolled up to read.
  useEffect(() => { if (stick.current) bodyRef.current?.scrollTo({ top: 1e9 }); }, [s?.messages.length, smooth.shown, pending?.user]);
  useEffect(() => { if (list.length && !list.some((x) => x.id === active)) setActive(list[list.length - 1]!.id); }, [list, active]);
  // Grow the input with its content (up to ~8 lines).
  useEffect(() => { const el = inputRef.current; if (el) { el.style.height = 'auto'; el.style.height = `${Math.min(el.scrollHeight, 180)}px`; } }, [text]);

  const open = (r: ChatSession) => { setFresh(r); setActive(r.id); setHist(false); stick.current = true; sessions.reload(); inputRef.current?.focus(); };
  const newSession = async (m?: string) => { const r = await ui.guard(() => api.post<ChatSession>('/chat/sessions', m ? { modelId: m } : {})); if (r) open(r); };
  const send = async (raw?: string) => {
    const msg = (raw ?? text).trim();
    // Attached files go with what the user types (not with the buttons' commands).
    const sending = raw === undefined ? files : [];
    if (!s || (!msg && !sending.length) || busy || usedUp || (raw === undefined && reading)) return;
    if (sending.length && msg.startsWith('/')) { ui.toast(t('Files go with a question, not with a /command — remove them or ask in words.'), 'error'); return; }
    if (raw === undefined) { setText(''); setFiles([]); }
    stick.current = true;
    setPending({ user: msg, text: '', startedAt: Date.now(), files: sending.map((f) => ({ name: f.name, kind: f.kind, size: f.size, ...(noteOf(f) ? { note: noteOf(f) } : {}) })) }); smooth.reset();
    const ac = new AbortController(); abort.current = ac;
    try {
      const r = await streamChat<SendRes>(s.id, msg, {
        onModel: (m) => setPending((p) => (p ? { ...p, modelId: m } : p)),
        onDelta: (d) => { smooth.push(d); setPending((p) => (p ? { ...p, text: p.text + d } : p)); },
      }, ac.signal, { activeFile: ui.activeFile, openFiles: ui.openFiles, ...(sending.length ? { attachments: sending } : {}) });
      await smooth.drain(); // let the reveal finish, then swap in the saved reply
      setFresh(r.session); setPending(null); sessions.reload();
      ui.applyEffects(r.effects.filter((e) => e.type !== 'suggest-command'));
    } catch (e) {
      if (ac.signal.aborted) { setTimeout(() => sessions.reload(), 250); return; } // the server saves the partial reply
      // a new install without an account: Afliz AI Router is right here, once its warning is read
      if (e instanceof ApiError && e.code === 'NO_ACTIVE_MODEL' && signInOffer(router.data)) ui.toast(t('Sign in to use Afliz AI Router, or add a key in Connections.'), 'info');
      else if (e instanceof ApiError && e.code === 'NO_ACTIVE_MODEL') { ui.toast(t('No usable model — add a key or turn on a local model in Connections.'), 'error'); ui.go('connections'); ui.setConnTab('models'); }
      else ui.toast((e as Error).message, 'error');
      if (raw === undefined) { setText(msg); setFiles((cur) => [...sending.filter((f) => !cur.some((x) => x.name === f.name)), ...cur]); }
    } finally {
      abort.current = null; setPending(null); smooth.reset();
    }
  };
  /** "Try again": the prompt the router didn't answer goes again, in this conversation, as it was (its files too). */
  const retry = async (id: string) => {
    const m = s?.messages.find((x) => x.id === id);
    if (!s || !m || busy || usedUp) return;
    stick.current = true;
    setPending({ user: m.text, text: '', startedAt: Date.now(), files: m.attachments ?? [], retry: id }); smooth.reset();
    const ac = new AbortController(); abort.current = ac;
    try {
      const r = await streamChat<SendRes>(s.id, '', {
        onModel: (mid) => setPending((p) => (p ? { ...p, modelId: mid } : p)),
        onDelta: (d) => { smooth.push(d); setPending((p) => (p ? { ...p, text: p.text + d } : p)); },
      }, ac.signal, { activeFile: ui.activeFile, openFiles: ui.openFiles, retry: id });
      await smooth.drain();
      setFresh(r.session); setPending(null); sessions.reload(); router.reload();
      ui.applyEffects(r.effects.filter((e) => e.type !== 'suggest-command'));
    } catch (e) {
      if (ac.signal.aborted) { setTimeout(() => sessions.reload(), 250); return; }
      ui.toast((e as Error).message, 'error');
      sessions.reload();
    } finally {
      abort.current = null; setPending(null); smooth.reset();
    }
  };
  const stop = () => abort.current?.abort();
  const close = async (id: string) => { await ui.guard(() => api.post(`/chat/sessions/${id}/close`)); sessions.reload(); };
  // the prompt being tried again shows as the one on its way, not twice
  const shown = (s?.messages ?? []).filter((m) => !pending?.retry || m.id !== pending.retry);
  // The Orchestrator's route (KOY AI Router status line), refreshed after each reply.
  const chatRoute = useFetch<AppRouterStatus>(ui.project ? '/routing/app-router' : null, [s?.messages.length, ui.settings?.modelMode]);
  // While a reply streams, the saved session may already contain the user's line: don't show it twice.
  const showPendingUser = pending && !(shown.at(-1)?.role === 'user' && shown.at(-1)?.text === pending.user);

  if (!ui.project) return <StartProject />;
  return (
    <div className="chat-pane" {...drag}>
      {dragging && <div className="chat-drop" aria-hidden><div><b>{t('Drop files here')}</b><span>{t('Images, logs, documents: attached to your question, not copied into the project.')}</span></div></div>}
      <div className="chat-head">
        <strong style={{ flex: 1, fontSize: 12.5 }}>{t('Chat')}</strong>
        {/* The model follows the Orchestrator's routing profile (Manage Agents); each reply names the model that answered. */}
        {chatRoute.data?.chat?.route && <span style={{ minWidth: 0, display: 'flex' }}><RouteLine route={chatRoute.data.chat.route} /></span>}
        {!routerOn && <button className="link-btn small muted" data-tip={t("Chat follows the Orchestrator's routing profile — change it in Manage Agents. Each reply shows the model that answered.")} onClick={() => ui.go('agents')}>{t('Routing: profiles')}</button>}
        <button className="icon-btn" aria-label={t('History')} onClick={() => setHist((h) => !h)}><IconHistory size={16} /></button>
        <button className="icon-btn" aria-label={t('New session')} onClick={() => void newSession()}><IconPlus size={16} /></button>
        <button className="icon-btn" aria-label={t('Collapse chat')} onClick={() => ui.setChatOpen(false)}><IconLayoutSidebarRightCollapse size={16} /></button>
      </div>
      {hist ? (
        <div className="chat-body"><input type="search" placeholder={t('Search history')} aria-label={t('Search history')} value={q} onChange={(e) => setQ(e.target.value)} />
          {history.data?.map((h) => <div key={h.id} className="row click" onClick={async () => { const r = await ui.guard(() => api.post<ChatSession>(`/chat/sessions/${h.id}/reopen`)); if (r) open(r); }}>
            <span className="label"><b>{h.title}</b><div className="small muted">{h.preview}</div></span><span className="small muted">{ago(h.savedAt)}</span></div>)}
          {history.data && !history.data.length && <div className="empty">{t('No saved sessions.')}</div>}</div>
      ) : <>
        <div className="stabs" role="tablist">{list.map((x) => <div key={x.id} role="tab" aria-selected={x.id === s?.id} className={`stab ${x.id === s?.id ? 'active' : ''}`} onClick={() => setActive(x.id)}>
          {x.title}<button className="icon-btn" aria-label={t('Close session')} onClick={(e) => { e.stopPropagation(); void close(x.id); }}><IconX size={11} /></button></div>)}</div>
        <div className="chat-body" ref={bodyRef} aria-live="polite" onScroll={(e) => { const el = e.currentTarget; stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60; }}>
          {s && !shown.length && !pending && <div className="welcome"><Logo size={36} /><div className="t">{t('What are we building?')}</div>
            <div className="small">{t('Ask anything, type {slash} for commands and {at} to mention a file.', { slash: '/', at: '@' })}</div>
            <div className="chips">{EXAMPLES.map((x) => <button key={x} className="chip" onClick={() => void send(x.startsWith('/') ? x : t(x))}>{x.startsWith('/') ? x : t(x)}</button>)}</div></div>}
          {shown.map((m) => <div key={m.id} className={`msg ${m.role === 'user' ? 'user' : 'agent'}${m.unanswered ? ' unanswered' : ''}`}>
            {!!m.attachments?.length && <FileChips files={m.attachments} />}
            <Text text={m.text} />
            <NotSeen files={m.attachments} />
            {m.unanswered && <div className="unanswered-tag" data-testid="not-answered">{t('Not answered yet')}
              {m !== noticeFor && retriesAtReset(m.unanswered.kind) && !clock.held && <button className="link-btn" disabled={busy} onClick={() => void retry(m.id)}>{t('Try again')}</button>}</div>}
            {(m.modelId || m.durationMs !== undefined) && <div className="msg-model" data-tip={m.route ? routeTip(t, m.route) : m.hint}>{m.modelId ? viaLabel(t, m.via, m.route ? routeLabel(t, m.route) : nameOf(m.modelId)) : null}{m.durationMs !== undefined && `${m.modelId ? ' · ' : ''}${formatElapsed(m.durationMs)}`}</div>}
            {/* why KOY AI Router picked the model, under the latest reply (on the others: the model line's tooltip) */}
            {m.hint && m === shown.at(-1) && <div className="msg-hint" data-testid="model-hint">{m.hint}</div>}
            {m === shown.at(-1) && !!m.actions?.length && <div className="suggest">{m.actions.map((it) => <button key={it.command} className="btn sm primary" disabled={busy} onClick={() => void send(it.command)} title={it.command}><IconPlayerPlay size={11} /> {it.label}</button>)}</div>}
          </div>)}
          {showPendingUser && <div className="msg user">{!!pending!.files.length && <FileChips files={pending!.files} />}<Text text={pending!.user} /></div>}
          {pending && <div className="msg agent streaming">
            {smooth.shown ? <><Text text={smooth.shown} /><span className="cursor" aria-hidden /></>
              : <div className="thinking-row" aria-label={t('Thinking')}><div className="thinking"><i /><i /><i /></div><span className="small muted">{pending.modelId ? t('{name} is thinking…', { name: nameOf(pending.modelId) ?? '' }) : t('Thinking…')}</span><span className="small muted" aria-hidden>{working}</span></div>}
            {pending.modelId ? <div className="msg-model">{viaLabel(t, routerOn ? 'router' : undefined, nameOf(pending.modelId))}{smooth.shown && <span aria-hidden> · {working}</span>}</div>
              : smooth.shown && <div className="msg-model" aria-hidden>{working}</div>}
          </div>}
        </div>
        {noticeFor?.unanswered && !pending && <LimitNotice refusal={noticeFor.unanswered} status={router} busy={busy} onRetry={() => void retry(noticeFor.id)} />}
        <RouterNotice limitShown={!!noticeFor} />
        {!noticeFor && <RouterWarning status={router} />}
        <div className={`chat-input ${files.length || reading ? 'has-files' : ''}`}>
          <Suggest text={text} caret={caret} input={inputRef} onPick={(v, c) => { if (v === text) { inputRef.current?.focus(); inputRef.current?.setSelectionRange(c, c); } else pendingCaret.current = c; setText(v); setCaret(c); }} menu={menu} />
          {(!!files.length || !!reading) && <div className="att-row">
            <FileChips files={files} onRemove={removeFile} />
            {!!reading && <span className="att-chip" aria-label={t('Loading…')}><span className="spinner" /></span>}
          </div>}
          <button className="icon-btn att-clip" aria-label={t('Attach files')} data-tip={t('Attach files — or drop or paste them into the chat')} onClick={() => picker.current?.click()}><IconPaperclip size={16} /></button>
          <input ref={picker} type="file" multiple hidden data-testid="chat-file-picker" onChange={(e) => { const l = Array.from(e.target.files ?? []); e.target.value = ''; void addFiles(l); }} />
          <textarea ref={inputRef} rows={1} placeholder={t('Message KOY — / for commands, @ for files')} value={text} aria-label={t('Chat message')}
            aria-autocomplete="list" aria-expanded={menu.open} onPaste={onPaste}
            onChange={(e) => { setText(e.target.value); setCaret(e.target.selectionStart ?? e.target.value.length); }}
            onSelect={(e) => setCaret(e.currentTarget.selectionStart ?? 0)}
            onKeyDown={(e) => { if (menu.onKey(e)) return; if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); void send(); } }} />
          {busy
            ? <button className="btn" aria-label={t('Stop')} title={t('Stop generating')} onClick={stop}><IconPlayerStop size={14} /></button>
            : <button className="btn primary" aria-label={t('Send')} data-tip={usedUp ? t('Sending is off until Afliz AI Router’s allowance is back') : undefined} disabled={(!text.trim() && !files.length) || !!reading || usedUp} onClick={() => void send()}><IconSend size={14} /></button>}
        </div>
      </>}
    </div>
  );
}

/* ───────── "/" command menu and "@" file picker (like Copilot Chat in VS Code) ───────── */

interface Item { key: string; title: string; detail: string; insert: string; icon: 'cmd' | 'file' }
/** The token being typed at the caret: a /command at the very start, or an @mention anywhere. */
function tokenAt(text: string, caret: number): { kind: 'cmd' | 'file'; start: number; query: string } | null {
  const before = text.slice(0, caret);
  // An @mention at the caret wins, even inside a /command line ("/task … @src/ma").
  const at = /(?:^|\s)@([\w.\-/]*)$/.exec(before);
  if (at) return { kind: 'file', start: caret - at[1]!.length - 1, query: at[1]! };
  const cmd = /^\/(\S*)(?:\s(.*))?$/.exec(before);
  if (cmd && !before.includes('\n')) return { kind: 'cmd', start: 0, query: before.slice(1) };
  return null;
}

function useSuggestMenu(text: string, caret: number, projectId: string | null) {
  const t = useT();
  const [sel, setSel] = useState(0); const [closedFor, setClosedFor] = useState<string | null>(null);
  const tok = tokenAt(text, caret);
  const files = useFetch<string[]>(tok?.kind === 'file' && projectId ? `/fs/files?q=${encodeURIComponent(tok.query)}&limit=12` : null, [tok?.query]);
  let items: Item[] = [];
  if (tok?.kind === 'cmd') {
    const [name = '', ...rest] = tok.query.split(' ');
    const exact = CHAT_COMMANDS.find((c) => c.name === name.toLowerCase());
    if (exact && rest.length > 1) {
      items = []; // past the subcommand: the user is typing arguments, stay out of the way
    } else if (exact && tok.query.includes(' ')) {
      // "/git ch" → the command's usages, filtered by what follows the name.
      const typed = rest.join(' ').toLowerCase();
      items = exact.usage.filter((u) => u.syntax.slice(exact.name.length + 2).toLowerCase().startsWith(typed.split(' ')[0] ?? ''))
        .map((u) => ({ key: u.syntax, title: u.syntax, detail: t(u.description), insert: u.syntax.replace(/\s*[<[].*$/, '') + ' ', icon: 'cmd' as const }));
    } else {
      items = CHAT_COMMANDS.filter((c) => c.name.startsWith(name.toLowerCase()))
        .map((c) => ({ key: c.name, title: `/${c.name}`, detail: t(c.summary), insert: `/${c.name} `, icon: 'cmd' as const }));
    }
  } else if (tok?.kind === 'file') {
    items = (files.data ?? []).map((p) => ({ key: p, title: p.split('/').pop()!, detail: p, insert: `@${p} `, icon: 'file' as const }));
  }
  const id = tok ? `${tok.kind}:${tok.start}:${tok.query}` : '';
  const open = !!tok && items.length > 0 && closedFor !== id;
  useEffect(() => setSel(0), [id]);
  const pick = (it: Item) => {
    if (!tok) return null;
    const after = text.slice(caret).replace(/^\S*/, '');
    const next = tok.kind === 'cmd' ? it.insert + (it.insert.trim().split(' ').length > 1 ? '' : after.trimStart()) : text.slice(0, tok.start) + it.insert + after.trimStart();
    const at = tok.kind === 'cmd' ? it.insert.length : tok.start + it.insert.length;
    return { text: next, caret: at };
  };
  return {
    open, items, sel, setSel, pick, close: () => setClosedFor(id),
    /** Keyboard handling for the textarea; returns true when the menu consumed the key. */
    onKey(e: React.KeyboardEvent<HTMLTextAreaElement>): boolean {
      if (!open) return false;
      if (e.key === 'ArrowDown') { e.preventDefault(); setSel((x) => (x + 1) % items.length); return true; }
      if (e.key === 'ArrowUp') { e.preventDefault(); setSel((x) => (x - 1 + items.length) % items.length); return true; }
      if (e.key === 'Escape') { e.preventDefault(); setClosedFor(id); return true; }
      if ((e.key === 'Enter' && !e.shiftKey) || e.key === 'Tab') {
        const r = pick(items[sel]!); if (!r) return false;
        e.preventDefault();
        // Complete the token; Enter on a finished command line with nothing left to complete sends instead.
        if (e.key === 'Enter' && r.text.trim() === text.trim()) return false;
        (e.currentTarget as HTMLTextAreaElement).dispatchEvent(new CustomEvent('koy-pick', { detail: r, bubbles: true }));
        return true;
      }
      return false;
    },
  };
}

function Suggest({ input, onPick, menu }: { text: string; caret: number; input: React.RefObject<HTMLTextAreaElement>; onPick(t: string, c: number): void; menu: ReturnType<typeof useSuggestMenu> }) {
  // The textarea announces keyboard picks; mouse picks call onPick directly.
  useEffect(() => {
    const el = input.current; if (!el) return;
    const h = (e: Event) => { const d = (e as CustomEvent<{ text: string; caret: number }>).detail; onPick(d.text, d.caret); };
    el.addEventListener('koy-pick', h); return () => el.removeEventListener('koy-pick', h);
  }, [input, onPick]);
  const t = useT();
  if (!menu.open) return null;
  return (
    <div className="suggest-menu" role="listbox" aria-label={t('Suggestions')}>
      {menu.items.map((it, i) => (
        <div key={it.key} role="option" aria-selected={i === menu.sel} className={`suggest-item ${i === menu.sel ? 'sel' : ''}`}
          onMouseEnter={() => menu.setSel(i)} onMouseDown={(e) => { e.preventDefault(); const r = menu.pick(it); if (r) onPick(r.text, r.caret); }}>
          {it.icon === 'cmd' ? <IconSlash size={13} /> : <IconFile size={13} />}
          <span className="suggest-title">{it.title}</span><span className="suggest-detail">{it.detail}</span>
        </div>
      ))}
      <div className="suggest-foot">{t('↑↓ to move · Tab/Enter to insert · Esc to close')}</div>
    </div>
  );
}

/** The first message of a project started from Chat (sent once its folder is open and trusted). */
const firstMessage: { text: string | null; projectId: string | null } = { text: null, projectId: null };

/**
 * Chat with no folder open: describe what to build and KOY starts a new project for it — a folder (in ~/KOY Projects
 * unless you choose another place) with Git and a README — opens it, and hands your request to the Orchestrator.
 */
function StartProject() {
  const ui = useUi(); const t = useT(); const [text, setText] = useState(''); const [busy, setBusy] = useState(false);
  const where = ui.settings?.projectsDir ?? '~/KOY Projects';
  const start = async () => {
    const msg = text.trim(); if (!msg || busy) return;
    setBusy(true);
    const r = await ui.guard(() => api.post<{ project: { id: string; path: string }; trustRequired: boolean; warning: string | null }>('/projects/create', { description: msg }));
    setBusy(false);
    if (!r) return;
    firstMessage.text = msg; firstMessage.projectId = r.project.id;
    ui.adoptProject(r as never);
    ui.toast(r.warning ?? t('New project in {path}', { path: r.project.path }), r.warning ? 'error' : 'ok');
  };
  const choose = async () => { const p = bridge ? await bridge.pickFolder() : null; if (p) await ui.patchSettings({ projectsDir: p }); };
  const ideas = [t('A CLI todo list: 1. a TodoStore saved to todos.json 2. add / list / done commands 3. tests'),
    t('A REST API for notes with Express: create, list, update and delete notes, with input validation and tests'),
    t('A static landing page for a coffee shop: menu, opening hours and a contact form')];
  const ref = useRef<HTMLTextAreaElement>(null);
  useEffect(() => { const el = ref.current; if (el) { el.style.height = 'auto'; el.style.height = `${Math.min(el.scrollHeight, 200)}px`; } }, [text]);
  return (
    <>
      <div className="chat-head"><strong style={{ flex: 1, fontSize: 12.5 }}>{t('Chat')}</strong><span className="small muted">{t('No folder open')}</span>
        <button className="icon-btn" aria-label={t('Collapse chat')} onClick={() => ui.setChatOpen(false)}><IconLayoutSidebarRightCollapse size={16} /></button></div>
      <div className="chat-body">
        <div className="start-intro">
          <Logo size={36} />
          <div className="t">{t('What do you want to build?')}</div>
          <p>{t('Describe it below. KOY creates a project folder for it, and the Orchestrator plans the work with the agents.')}</p>
          <div className="start-ideas">
            <div className="small muted">{t('Try one')}</div>
            {ideas.map((x) => <button key={x} className="start-idea" onClick={() => { setText(x); ref.current?.focus(); }}>{x}</button>)}
          </div>
          <div className="small muted">{rich(t('Already have the code? <b>Open folder…</b> in the Explorer.'))}</div>
        </div>
      </div>
      <div className="chat-input start-input">
        <textarea ref={ref} rows={2} aria-label={t('Describe a new project')} placeholder={t('Describe your project — numbered requirements (1. 2. 3.) become separate tasks')} value={text}
          onChange={(e) => setText(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); void start(); } }} />
        <button className="btn primary" aria-label={t('Start new project')} title={t('Start new project')} disabled={!text.trim() || busy} onClick={() => void start()}>{busy ? <span className="spinner" /> : <IconSend size={14} />}</button>
      </div>
      <div className="start-where small muted">
        <IconFolder size={12} /> {t('New folder in')} <span className="mono">{where}</span>
        {bridge && <button className="link-btn" onClick={() => void choose()}>{t('Change…')}</button>}
      </div>
    </>
  );
}
