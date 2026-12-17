import { useEffect, useRef, useState } from 'react';
import { IconChevronDown, IconPlus, IconX } from '@tabler/icons-react';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import type { TerminalInfo } from '@koy/shared';
import { api, terminalStreamUrl } from '../api/client';
import { useUi } from '../state';
import { useT } from '../i18n';

interface Tab { key: string; info: TerminalInfo | null; run?: string }
const HEIGHT_KEY = 'koy.terminal.height';

/**
 * Run a command in a new terminal tab (opening the panel): "Set in terminal" buttons and chat's "Run in terminal". Used
 * for secrets — `afliz secret set …` asks for the value there, hidden; the app itself never has a field for one.
 */
let pending: string[] = []; const runners = new Set<(cmd: string) => void>();
export function runInTerminal(command: string, open: (v: boolean) => void) {
  if (runners.size) runners.forEach((f) => f(command)); else pending.push(command);
  open(true);
}

/**
 * Terminals at the bottom of the main area (the terminal button in the top bar): your shell — Terminal on macOS and
 * Linux, PowerShell on Windows — in the project folder, as many tabs as you like. They keep running when the panel is
 * hidden, and come back (with their output) after a reload.
 */
export function TerminalPanel() {
  const ui = useUi(); const t = useT();
  const [tabs, setTabs] = useState<Tab[]>([]); const [active, setActive] = useState<string | null>(null);
  const [height, setHeight] = useState(() => { try { return Number(localStorage.getItem(HEIGHT_KEY)) || 260; } catch { return 260; } });
  const n = useRef(0);
  const add = () => { const key = `new-${++n.current}`; setTabs((t) => [...t, { key, info: null }]); setActive(key); };
  const addRun = (run: string) => { const key = `run-${++n.current}`; setTabs((t) => [...t, { key, info: null, run }]); setActive(key); };
  useEffect(() => { runners.add(addRun); return () => { runners.delete(addRun); }; }, []);
  // Reattach to the terminals that are still running; open one if there are none (or the command that opened the panel).
  useEffect(() => {
    const queued = pending; pending = [];
    void api.get<TerminalInfo[]>('/terminals').then((list) => {
      const alive = list.filter((t) => t.alive);
      if (alive.length) { setTabs(alive.map((info) => ({ key: info.id, info }))); setActive(alive[0]!.id); } else if (!queued.length) add();
      queued.forEach(addRun);
    }).catch(() => { if (queued.length) queued.forEach(addRun); else add(); });
  }, []);
  const close = (key: string) => {
    const t = tabs.find((x) => x.key === key); if (t?.info) void api.del(`/terminals/${t.info.id}`).catch(() => {});
    const rest = tabs.filter((x) => x.key !== key); setTabs(rest);
    if (active === key) setActive(rest.at(-1)?.key ?? null);
    if (!rest.length) ui.setTermOpen(false);
  };
  const drag = (e: React.MouseEvent) => {
    const y0 = e.clientY; const h0 = height;
    const move = (m: MouseEvent) => setHeight(Math.min(window.innerHeight * 0.75, Math.max(120, h0 + (y0 - m.clientY))));
    const up = () => { window.removeEventListener('mousemove', move); window.removeEventListener('mouseup', up); try { localStorage.setItem(HEIGHT_KEY, String(Math.round(height))); } catch { /* storage off */ } };
    window.addEventListener('mousemove', move); window.addEventListener('mouseup', up);
  };
  return (
    <section className="terminals" style={{ height }} aria-label={t('Terminals')}>
      <div className="term-drag" onMouseDown={drag} />
      <div className="term-tabs" role="tablist">
        {tabs.map((tb) => (
          <div key={tb.key} role="tab" aria-selected={active === tb.key} className={`term-tab ${active === tb.key ? 'active' : ''}`} onClick={() => setActive(tb.key)}>
            <span>{tb.info?.title ?? t('Starting…')}</span>
            <button className="icon-btn" aria-label={tb.info?.title ? t('Close {name}', { name: tb.info.title }) : t('Close terminal')} onClick={(e) => { e.stopPropagation(); close(tb.key); }}><IconX size={12} /></button>
          </div>))}
        <button className="icon-btn" aria-label={t('New terminal')} onClick={add}><IconPlus size={14} /></button>
        <span style={{ flex: 1 }} />
        <button className="icon-btn" aria-label={t('Hide terminals')} data-tip={t('Hide (they keep running)')} onClick={() => ui.setTermOpen(false)}><IconChevronDown size={15} /></button>
      </div>
      <div className="term-body" dir="ltr">
        {tabs.map((t) => <TermView key={t.key} tab={t} visible={active === t.key} height={height}
          onStarted={(info) => setTabs((all) => all.map((x) => (x.key === t.key ? { ...x, info } : x)))} />)}
      </div>
    </section>
  );
}

function TermView({ tab, visible, height, onStarted }: { tab: Tab; visible: boolean; height: number; onStarted(info: TerminalInfo): void }) {
  const ui = useUi(); const t = useT(); const el = useRef<HTMLDivElement>(null);
  const fit = useRef<FitAddon | null>(null);
  useEffect(() => {
    const term = new Terminal({ fontFamily: '"JetBrains Mono", Menlo, monospace', fontSize: 12.5, cursorBlink: true, allowProposedApi: false,
      theme: { background: getComputedStyle(document.documentElement).getPropertyValue('--surface-1').trim() || '#121314' } });
    const f = new FitAddon(); term.loadAddon(f); fit.current = f;
    term.open(el.current!); f.fit();
    let es: EventSource | null = null; let id = tab.info?.id ?? null; let pty = tab.info?.pty ?? true; let live = true;
    // Without a pseudo-terminal the app echoes what you type — except after an "(input hidden…)" prompt, up to Enter.
    let tail = ''; let hidden = false;
    const attach = (tid: string) => {
      es = new EventSource(terminalStreamUrl(tid));
      es.onmessage = (m) => { const s = JSON.parse(m.data) as string; term.write(s); tail = (tail + s).slice(-200); if (!pty && /input hidden[^\n]*:\s*$/.test(tail.replace(/\x1b\[[0-9;]*[A-Za-z]/g, ''))) hidden = true; };
      es.addEventListener('exit', () => { term.write(`\r\n\x1b[2m[${t('process ended')}]\x1b[0m\r\n`); es?.close(); });
    };
    const start = async () => {
      if (!id) {
        const info = await api.post<TerminalInfo>('/terminals', { cols: term.cols, rows: term.rows });
        if (!live) { void api.del(`/terminals/${info.id}`); return; }
        id = info.id; pty = info.pty; onStarted(info);
        // A command to run (e.g. afliz secret set …): typed once the shell is ready, then it's yours.
        if (tab.run) { const cmd = tab.run; setTimeout(() => { queued += `${cmd}\r`; if (!pty) term.write(`${cmd}\r\n`); void flush(); }, pty ? 700 : 300); }
      }
      attach(id);
    };
    void start().catch((e) => term.write(`\r\n[${t("Couldn't open a terminal: {error}", { error: (e as Error).message })}]\r\n`));
    // What you type goes to the shell, in order: keystrokes queue up and go one batch at a time
    // (PowerShell without a terminal: echoed here).
    let queued = ''; let sending = false;
    const flush = async () => {
      if (sending || !queued || !id) return;
      sending = true; const data = queued; queued = '';
      try { await api.post(`/terminals/${id}/input`, { data }); } catch { /* the terminal ended */ }
      sending = false; void flush();
    };
    const sub = term.onData((d) => {
      if (!pty) { if (!hidden) term.write(d.replace(/\r/g, '\r\n')); else if (d.includes('\r')) { hidden = false; tail = ''; } }
      queued += d; void flush();
    });
    return () => { live = false; sub.dispose(); es?.close(); term.dispose(); };
  }, []);
  useEffect(() => { if (visible) requestAnimationFrame(() => fit.current?.fit()); }, [visible, height, ui.chatOpen, ui.panelW, ui.chatW]);
  return <div ref={el} className="term-view" dir="ltr" style={{ display: visible ? 'block' : 'none' }} />;
}
