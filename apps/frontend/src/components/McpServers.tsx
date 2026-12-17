import { useState } from 'react';
import { IconPlus, IconRefresh, IconTrash, IconPencil, IconFileImport, IconAlertTriangle, IconServer2 } from '@tabler/icons-react';
import { api } from '../api/client';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { Badge, Switch, ago } from './ui';
import { Hint } from './Tooltip';
import { SecretViaTerminal } from './SecretViaTerminal';
import { rich, tk, useT } from '../i18n';

export type ToolAccess = 'read' | 'ask' | 'off';
export interface McpTool { name: string; description?: string | null; readOnlyHint?: boolean | null; access: ToolAccess }
export interface McpServer {
  id: string; name: string; transport: 'stdio' | 'http'; command: string | null; args: string[]; env: Record<string, string>; url: string | null;
  headers: Record<string, string>; secrets: string[]; secretsSet: string[]; enabled: boolean; agents: boolean; tools: McpTool[];
  serverInfo: string | null; lastError: string | null; verifiedAt: string | null; source: 'koy' | 'claude-code' | 'claude-desktop';
  status: 'off' | 'needs-secret' | 'error' | 'ready' | 'unchecked';
  /** Tools the server newly says only read: kept at Ask until the user chooses. */
  newlyReadOnly?: string[];
  /** What the user chose per tool; a tool that isn't here follows the server's read-only label. */
  toolAccess?: Record<string, ToolAccess>;
}
interface Importable { source: string; name: string; transport: string; command?: string | null; url?: string | null }

const STATUS: Record<McpServer['status'], [string, 'success' | 'danger' | 'warning' | undefined]> = {
  ready: [tk('ready'), 'success'], error: [tk('error'), 'danger'], 'needs-secret': [tk('needs a secret'), 'warning'], unchecked: [tk('not checked'), 'warning'], off: [tk('off'), undefined],
};
const SOURCE = { koy: '', 'claude-code': tk('from Claude Code'), 'claude-desktop': tk('from Claude Desktop') } as const;

/** `npx -y "@scope/pkg" --flag` → ['npx', '-y', '@scope/pkg', '--flag'] (quotes group words). */
function splitCommand(line: string): string[] {
  return [...line.matchAll(/"([^"]*)"|'([^']*)'|(\S+)/g)].map((m) => m[1] ?? m[2] ?? m[3]);
}
const joinCommand = (cmd: string | null, args: string[]) => [cmd ?? '', ...args].filter(Boolean).map((a) => (/\s/.test(a) ? `"${a}"` : a)).join(' ');
/** KEY=value lines ↔ a map. */
const parsePairs = (text: string, sep: string) => Object.fromEntries(text.split('\n').map((l) => l.trim()).filter(Boolean).map((l) => { const i = l.indexOf(sep); return i < 0 ? [l, ''] : [l.slice(0, i).trim(), l.slice(i + 1).trim()]; }));
const showPairs = (m: Record<string, string>, sep: string) => Object.entries(m).map(([k, v]) => `${k}${sep}${v}`).join('\n');
/** A translated sentence with {name} slots filled by elements. */
const looksSecret = (k: string) => /key|token|secret|password|passwd|auth|credential|cookie|bearer/i.test(k);

function ServerForm({ server, onDone }: { server?: McpServer; onDone(): void }) {
  const ui = useUi(); const t = useT();
  const [name, setName] = useState(server?.name ?? '');
  const [transport, setTransport] = useState<'stdio' | 'http'>(server?.transport ?? 'stdio');
  const [command, setCommand] = useState(server ? joinCommand(server.command, server.args) : '');
  const [url, setUrl] = useState(server?.url ?? '');
  const sep = transport === 'http' ? ':' : '=';
  const [pairs, setPairs] = useState(server ? showPairs(transport === 'http' ? server.headers : server.env, sep) : '');
  const [secrets, setSecrets] = useState((server?.secrets ?? []).join(', '));
  const [busy, setBusy] = useState(false);
  const plain = parsePairs(pairs, sep);
  const leaked = Object.entries(plain).filter(([k, v]) => v && looksSecret(k)).map(([k]) => k);
  const save = async () => {
    const parts = splitCommand(command);
    const secretNames = [...new Set([...secrets.split(/[,\s]+/).filter(Boolean), ...leaked])];
    const clean = Object.fromEntries(Object.entries(plain).filter(([k]) => !leaked.includes(k)));
    const body = { name: name.trim(), transport, ...(transport === 'stdio' ? { command: parts[0] ?? '', args: parts.slice(1), env: clean } : { url: url.trim(), headers: clean }), secrets: secretNames };
    setBusy(true);
    const r = await ui.guard(() => (server ? api.patch<McpServer>(`/mcp/${server.id}`, body) : api.post<McpServer>('/mcp', body)));
    setBusy(false);
    if (!r) return;
    ui.toast(r.status === 'ready' ? (r.tools.length === 1 ? t('{name}: {n} tool', { name: r.name, n: r.tools.length }) : t('{name}: {n} tools', { name: r.name, n: r.tools.length })) : r.status === 'needs-secret' ? (r.secrets.length > 1 ? t('{name} saved — set its secrets in the terminal', { name: r.name }) : t('{name} saved — set its secret in the terminal', { name: r.name })) : r.lastError ? `${r.name}: ${r.lastError}` : t('{name} saved', { name: r.name }), r.status === 'error' ? 'error' : r.status === 'ready' ? 'ok' : 'info');
    onDone();
  };
  return (
    <div className="card" style={{ padding: 12 }}>
      <div className="set-grid">
        <div><label className="field" htmlFor="mcpn">{t('Name')}</label><input id="mcpn" type="text" placeholder="GitHub" value={name} onChange={(e) => setName(e.target.value)} /></div>
        <div><label className="field" htmlFor="mcpt">{t('Runs')}</label>
          <select id="mcpt" value={transport} onChange={(e) => { setTransport(e.target.value as 'stdio' | 'http'); setPairs(''); }}>
            <option value="stdio">{t('On this computer (command)')}</option><option value="http">{t('Remote (URL)')}</option></select></div>
      </div>
      {transport === 'stdio'
        ? <><label className="field" htmlFor="mcpc">{t('Command')}<Hint text={t("The program and its arguments, as you would type them in a terminal. KOY starts it with your terminal's PATH.")} /></label>
          <input id="mcpc" type="text" className="mono" placeholder="npx -y @modelcontextprotocol/server-filesystem ~/Documents" value={command} onChange={(e) => setCommand(e.target.value)} /></>
        : <><label className="field" htmlFor="mcpu">{t('Server URL')}<Hint text={t('Streamable HTTP endpoint, e.g. {url}', { url: 'https://mcp.example.com/mcp' })} /></label>
          <input id="mcpu" type="text" className="mono" placeholder="https://mcp.example.com/mcp" value={url} onChange={(e) => setUrl(e.target.value)} /></>}
      <label className="field" htmlFor="mcpp">{transport === 'stdio' ? t('Environment variables (KEY=value, one per line)') : t('Headers (Name: value, one per line)')}</label>
      <textarea id="mcpp" className="mono" rows={2} value={pairs} onChange={(e) => setPairs(e.target.value)} placeholder={transport === 'stdio' ? 'LOG_LEVEL=info' : 'X-Workspace: my-team'} />
      {!!leaked.length && <div className="strip"><IconAlertTriangle size={13} /> {leaked.length === 1 ? t("{names} looks like a secret: its value won't be saved here — you'll set it in the terminal.", { names: leaked.join(', ') }) : t("{names} look like secrets: their values won't be saved here — you'll set them in the terminal.", { names: leaked.join(', ') })}</div>}
      <label className="field" htmlFor="mcps">{transport === 'stdio' ? t('Secret variables') : t('Secret headers')}<Hint text={t('Names only. Values are typed in the terminal ({command}) and kept in your system keychain.', { command: 'afliz secret set mcp:<server>:<NAME>' })} /></label>
      <input id="mcps" type="text" className="mono" placeholder={transport === 'stdio' ? 'GITHUB_PERSONAL_ACCESS_TOKEN' : 'Authorization'} value={secrets} onChange={(e) => setSecrets(e.target.value)} />
      <div className="btn-row">
        <button className="btn primary" disabled={busy || !name.trim() || (transport === 'stdio' ? !command.trim() : !url.trim())} onClick={() => void save()}>{busy ? t('Checking…') : server ? t('Save & check') : t('Add & check')}</button>
        <button className="btn" onClick={onDone}>{t('Cancel')}</button>
      </div>
    </div>
  );
}

function ServerCard({ s, onEdit }: { s: McpServer; onEdit(): void }) {
  const ui = useUi(); const t = useT(); const [busy, setBusy] = useState(false); const [open, setOpen] = useState(false);
  const [label, kind] = STATUS[s.status];
  const test = async () => { setBusy(true); const r = await ui.guard(() => api.post<{ ok: boolean; message: string }>(`/mcp/${s.id}/test`)); setBusy(false); if (r) ui.toast(r.message, r.ok ? 'ok' : 'error'); };
  const remove = async () => { if ((await ui.confirm({ title: t('Remove {name}?', { name: s.name }), message: t('Agents lose its tools, and its secrets are deleted from the keychain.'), danger: true, confirmLabel: t('Remove') })).ok) await ui.guard(() => api.del(`/mcp/${s.id}`)); };
  const patch = (b: Omit<Partial<McpServer>, 'toolAccess'> & { toolAccess?: Record<string, ToolAccess | null> }) => void ui.guard(() => api.patch(`/mcp/${s.id}`, b));
  return (
    <div className="card mcp-card" style={{ padding: 10 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
        <IconServer2 size={15} /><strong style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis' }}>{s.name}</strong>
        {s.source !== 'koy' && <Badge>{t(SOURCE[s.source])}</Badge>}<Badge>{s.transport === 'http' ? t('remote') : t('local')}</Badge><Badge kind={kind}>{t(label)}</Badge>
        <button className="icon-btn" aria-label={t('Edit {name}', { name: s.name })} onClick={onEdit}><IconPencil size={14} /></button>
        <button className="icon-btn" aria-label={t('Remove {name}', { name: s.name })} onClick={() => void remove()}><IconTrash size={14} /></button>
      </div>
      <div className="small muted mono" style={{ marginTop: 3, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{s.transport === 'http' ? s.url : joinCommand(s.command, s.args)}</div>
      {s.lastError && <div className="small" style={{ color: 'var(--danger)', marginTop: 4 }}><IconAlertTriangle size={11} /> {s.lastError}</div>}
      {s.secrets.filter((n) => !s.secretsSet.includes(n)).map((n) => <SecretViaTerminal key={n} slot={`mcp:${s.id}:${n}`} label={n} isSet={false} />)}
      <div style={{ display: 'flex', alignItems: 'center', gap: 14, marginTop: 8, flexWrap: 'wrap' }}>
        <span style={{ display: 'flex', alignItems: 'center', gap: 6 }}><Switch on={s.enabled} label={t('{name} on', { name: s.name })} onChange={(v) => patch({ enabled: v })} /><span className="small sec">{t('On')}</span></span>
        <span style={{ display: 'flex', alignItems: 'center', gap: 6 }}><Switch on={s.agents} disabled={!s.enabled} label={t('Agents may use {name}', { name: s.name })} onChange={(v) => patch({ agents: v })} /><span className="small sec">{t('Agents may call its tools')}</span></span>
        <span style={{ flex: 1 }} />
        <button className="btn sm" disabled={busy || !s.enabled || s.status === 'needs-secret'} onClick={() => void test()}><IconRefresh size={12} /> {busy ? t('Checking…') : t('Check')}</button>
      </div>
      {s.status !== 'needs-secret' && !!s.tools.length && <button className="linkish small" style={{ marginTop: 6 }} onClick={() => setOpen(!open)}>{open ? (s.tools.length === 1 ? t('Hide {n} tool', { n: s.tools.length }) : t('Hide {n} tools', { n: s.tools.length })) : (s.tools.length === 1 ? t('Show {n} tool', { n: s.tools.length }) : t('Show {n} tools', { n: s.tools.length }))}{s.serverInfo ? ` · ${s.serverInfo}` : ''}{s.verifiedAt ? ` · ${t('checked {ago}', { ago: ago(s.verifiedAt) })}` : ''}</button>}
      {open && <>
        <div className="small sec" style={{ marginTop: 6 }}>{t("Read: agents call it while they work. Ask: each call waits for you. Off: agents can't use it. A tool starts at Ask unless the server says it only reads.")}</div>
        <ul className="mcp-tools">{s.tools.map((tool) => <li key={tool.name} style={{ display: 'flex', alignItems: 'flex-start', gap: 8 }}>
          <span style={{ flex: 1, minWidth: 0 }}><span className="mono">{tool.name}</span>{tool.description && <span className="muted"> — {tool.description}</span>}
            {s.newlyReadOnly?.includes(tool.name) && <div className="small" data-testid="mcp-newly-read-only">{t('The server now says this tool only reads. It stays at Ask until you choose Read.')}</div>}</span>
          <select style={{ width: 'auto', flex: 'none' }} aria-label={t('What agents may do with {tool}', { tool: tool.name })} value={s.toolAccess?.[tool.name] ?? ''} onChange={(e) => patch({ toolAccess: { [tool.name]: (e.target.value || null) as ToolAccess | null } })}>
            <option value="">{t('As the server says ({access})', { access: t(tool.readOnlyHint ? 'Read' : 'Ask') })}</option>
            <option value="read">{t('Read')}</option><option value="ask">{t('Ask')}</option><option value="off">{t('Off')}</option></select></li>)}</ul></>}
    </div>
  );
}

/** Settings → MCP servers: Model Context Protocol servers whose tools agents may call. Not the same as App connectors. */
export function McpServersSection() {
  const ui = useUi(); const t = useT();
  const list = useFetch<McpServer[]>('/mcp'); const importable = useFetch<Importable[]>('/mcp/import');
  const [editing, setEditing] = useState<string | 'new' | null>(null);
  const known = new Set((list.data ?? []).map((s) => s.name));
  const fresh = (importable.data ?? []).filter((i) => !known.has(i.name));
  const doImport = async () => {
    const r = await ui.guard(() => api.post<{ added: string[]; skipped: string[] }>('/mcp/import', {}));
    if (r) { ui.toast(r.added.length === 1 ? t("Imported {n} server — allow them for agents when you're ready", { n: r.added.length }) : t("Imported {n} servers — allow them for agents when you're ready", { n: r.added.length }), 'ok'); list.reload(); importable.reload(); }
  };
  return (
    <div className="mcp-section">
      <p className="small sec" style={{ marginTop: 0 }}>
        {t('MCP servers give agents extra tools (GitHub, databases, docs, design files…) through the Model Context Protocol.')} {rich(t('They are separate from {where}, which KOY itself uses.'), { where: <b>{t('Connections → App connectors')}</b> })} {t('KOY checks each server when you add it; agents only see servers that are on, checked and allowed.')}
      </p>
      {!!fresh.length && <div className="strip ok" style={{ justifyContent: 'space-between' }}>
        <span>{fresh.length === 1 ? t('{n} server found in Claude Code / Claude Desktop: {names}', { n: fresh.length, names: fresh.slice(0, 4).map((i) => i.name).join(', ') }) : t('{n} servers found in Claude Code / Claude Desktop: {names}', { n: fresh.length, names: fresh.slice(0, 4).map((i) => i.name).join(', ') })}{fresh.length > 4 ? '…' : ''}</span>
        <button className="btn sm" onClick={() => void doImport()}><IconFileImport size={12} /> {t('Import')}</button></div>}
      {list.data?.map((s) => editing === s.id ? <ServerForm key={s.id} server={s} onDone={() => setEditing(null)} /> : <ServerCard key={s.id} s={s} onEdit={() => setEditing(s.id)} />)}
      {list.data && !list.data.length && editing !== 'new' && <div className="empty">{t('No MCP servers yet.')}</div>}
      {editing === 'new' ? <ServerForm onDone={() => setEditing(null)} /> : <button className="btn" onClick={() => setEditing('new')}><IconPlus size={13} /> {t('Add MCP server')}</button>}
    </div>
  );
}
