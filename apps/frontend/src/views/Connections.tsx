import { useEffect, useState } from 'react';
import { IconPlus, IconTrash, IconPlugConnected, IconKey, IconRefresh, IconDownload, IconAlertTriangle, IconPlayerPause, IconPlayerPlay, IconX, IconTerminal2, IconCircleCheck } from '@tabler/icons-react';
import { PROFILE_CHOICE_OF, PROFILE_CHOICES, type App, type Model, type ModelDetail, type OllamaStatus, type ProfileResolution, type Provider, type ProviderTestResult, type ProviderTypeInfo, type RoutingProfileKey } from '@koy/shared';
import { api, ApiError, platform } from '../api/client';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { SecretViaTerminal } from '../components/SecretViaTerminal';
import { Hint } from '../components/Tooltip';
import { AppIcon } from '../components/AgentIcon';
import { Badge, Switch, ago } from '../components/ui';
import { useT } from '../i18n';
import { rich } from '../i18n/rich';
import { RouterCard } from '../components/RouterCard';
import { AppRouterPool, ModelModePicker, RouteLine, type AppRouterStatus } from '../components/AppRouter';
import { FreeComputeLink } from '../components/FreeCompute';

/** connSel value that shows the Ollama model manager in the main pane. */
const OLLAMA_SEL = '__ollama';
/** connSel value that shows Jira in the main pane. */
const JIRA_SEL = '__jira';
const gb = (n: number) => (n >= 1e9 ? `${(n / 1e9).toFixed(1)} GB` : `${Math.round(n / 1e6)} MB`);
/** Common coding models on the Ollama library — just suggestions; any tag works. */
const SUGGESTED = ['qwen2.5-coder:7b', 'qwen2.5-coder:14b', 'llama3.1:8b', 'deepseek-r1:8b', 'gemma3:12b', 'phi4:14b'];

interface ClaudeCodeStatus { installed: boolean; path: string | null; version: string | null; loggedIn: boolean; authMethod: string | null; plan: string | null;
  account: string | null; ok: boolean; message: string; checkedAt: string | null; fix: string | null }
interface ClaudeCodeInfo { status: ClaudeCodeStatus; added: boolean; models: [string, string][] }

/**
 * Claude Code on the user's paid Claude plan: KOY finds the `claude` CLI and checks its sign-in and plan by itself
 * (at start, every 30 minutes, and on Re-check) and adds it as a provider as soon as it is ready — no API key. This card
 * only shows while it isn't added: not ready yet, or removed by the user (then one click adds it back).
 */
function ClaudeCodeCard() {
  const ui = useUi(); const t = useT(); const [force, setForce] = useState(0);
  const q = useFetch<ClaudeCodeInfo>(`/claude-code${force ? `?refresh=1&n=${force}` : ''}`);
  const [busy, setBusy] = useState(false);
  const s = q.data?.status;
  if (!q.data || !s || q.data.added) return null;
  const use = async () => {
    if (!(await ui.confirm({ title: t('Use Claude Code'), message: t('Agents and chat can run on your {plan} plan through Claude Code. Allow KOY to send workspace data (code, file contents, prompts) to Anthropic this way?', { plan: s.plan ? `Claude ${s.plan[0].toUpperCase()}${s.plan.slice(1)}` : 'Claude' }), confirmLabel: t('Allow & add'), danger: true })).ok) return;
    setBusy(true);
    const p = await ui.guard(() => api.post<Provider>('/providers', { type: 'claude-code', dataTransferAllowed: true }));
    setBusy(false);
    if (p) ui.toast(p.lastError ? t('Claude Code added, but: {error}', { error: p.lastError }) : t('Claude Code added — its models are on'), p.lastError ? 'error' : 'ok');
  };
  const recheck = async () => { setBusy(true); setForce((n) => n + 1); setTimeout(() => setBusy(false), 600); };
  return (
    <div className="card cc-card" style={{ padding: 10 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}><IconTerminal2 size={15} /><strong style={{ flex: 1 }}>Claude Code</strong>
        <Badge kind={s.ok ? 'success' : s.installed ? 'warning' : undefined}>{s.ok ? (s.plan ? `Claude ${s.plan[0].toUpperCase()}${s.plan.slice(1)}` : t('signed in')) : s.installed ? t('not ready') : t('not installed')}</Badge></div>
      <div className="small sec" style={{ marginTop: 4 }}>{s.ok ? <><IconCircleCheck size={11} /> {s.message}</> : s.message}{s.version ? ` · v${s.version}` : ''}</div>
      {s.fix && <div className="small muted cc-fix">{s.fix}</div>}
      <div className="btn-row">
        {s.ok && <button className="btn sm primary" disabled={busy} onClick={() => void use()}><IconPlus size={12} /> {t('Use my Claude plan')}</button>}
        <button className="btn sm" disabled={busy} onClick={() => void recheck()}><IconRefresh size={12} /> {t('Re-check')}</button>
        {!s.installed && <a className="btn sm" href="https://claude.com/claude-code" target="_blank" rel="noreferrer">{t('Get Claude Code')}</a>}
      </div>
    </div>
  );
}

function ProviderCard({ p }: { p: Provider }) {
  const ui = useUi(); const t = useT(); const [busy, setBusy] = useState(false);
  const toggleTransfer = async (allowed: boolean) => {
    if (allowed) {
      const c = await ui.confirm({ title: t('Allow data transfer'), message: t('Allow KOY to send workspace data (code, file contents, prompts) to {name}?', { name: p.name }), confirmLabel: t('Allow'), danger: true });
      if (!c.ok) return;
    }
    await ui.guard(() => api.put(`/providers/${p.id}/data-transfer`, { allowed, confirm: allowed }));
  };
  const remove = async () => {
    try { await api.del(`/providers/${p.id}`); }
    catch (e) {
      if (e instanceof ApiError && e.status === 409) { if ((await ui.confirm({ message: e.message, danger: true, confirmLabel: t('Remove anyway') })).ok) await ui.guard(() => api.del(`/providers/${p.id}?confirm=true`)); }
      else ui.toast((e as Error).message, 'error');
    }
  };
  const test = async () => {
    setBusy(true);
    const r = await ui.guard(() => api.post<ProviderTestResult>(`/providers/${p.id}/test`));
    setBusy(false);
    if (r) ui.toast(r.message, r.ok ? 'ok' : 'error');
  };
  const ok = p.status === 'connected' || p.status === 'no-key-needed';
  return (
    <div className="card" style={{ padding: 10 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}><strong style={{ flex: 1 }}>{p.name}</strong>
        <Badge kind={p.lastError ? 'danger' : ok ? 'success' : p.status === 'failed' ? 'danger' : 'warning'}>{p.lastError ? t('error') : p.status}</Badge>
        <button className="icon-btn" aria-label={t('Remove {name}', { name: p.name })} onClick={() => void remove()}><IconTrash size={14} /></button></div>
      {p.endpoint && <div className="small muted mono" style={{ marginTop: 3 }}>{p.endpoint}</div>}
      {p.lastError && <div className="small" style={{ color: 'var(--danger)', marginTop: 4 }}><IconAlertTriangle size={11} /> {p.lastError}</div>}
      <div className="btn-row">
        {((p.kind === 'cloud' && p.type !== 'claude-code') || p.type === 'lmstudio' || p.type === 'mlx' || p.type === 'ollama') && <button className="btn sm" onClick={() => ui.setDialog({ kind: 'provider-key', providerId: p.id })}><IconKey size={12} /> {p.kind === 'cloud' ? (p.hasKey ? t('Change key') : t('Add key')) : t('Endpoint')}</button>}
        <button className="btn sm" disabled={busy} onClick={() => void test()}><IconRefresh size={12} /> {busy ? t('Testing…') : t('Test & refresh models')}</button>
      </div>
      {p.checkedAt && <div className="small muted" style={{ marginTop: 4 }}>{t('Checked {when}', { when: ago(p.checkedAt) })}</div>}
      {p.kind === 'cloud' ? <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginTop: 6 }}>
        <Switch on={!!p.dataTransferAllowed} label={t('Allow workspace data to {name}', { name: p.name })} onChange={(v) => void toggleTransfer(v)} /><span className="small sec">{p.dataTransferAllowed ? t('Workspace data allowed') : t('Workspace data blocked')}</span></div>
        : <div className="small muted" style={{ marginTop: 4 }}>{t('Local — data never leaves this machine.')}</div>}
    </div>
  );
}

export function ConnectionsPanel() {
  const ui = useUi(); const t = useT();
  const models = useFetch<Model[]>('/models'); const providers = useFetch<Provider[]>('/providers');
  const apps = useFetch<App[]>(ui.connTab === 'apps' ? '/apps' : null);
  const jira = useFetch<JiraStatus>(ui.connTab === 'apps' ? '/jira' : null);
  const ollama = useFetch<OllamaStatus>(ui.connTab === 'models' ? '/ollama' : null);
  const prof = ui.settings?.routingProfile ?? 'balanced';
  const res = useFetch<ProfileResolution>(`/routing/profiles/${prof}/resolve`, [prof]);
  const routerOn = (ui.settings?.modelMode ?? 'router') === 'router';
  // The model chat really uses (router pick, or the Orchestrator's choice incl. Claude Code) — not just this profile's.
  const chat = useFetch<AppRouterStatus>(routerOn ? null : '/routing/app-router', [routerOn]);
  const tab = (k: typeof ui.connTab, label: string) => <button className={`pill ${ui.connTab === k ? 'active' : ''}`} onClick={() => ui.setConnTab(k)}>{label}</button>;
  const local = providers.data?.filter((p) => p.kind === 'local') ?? [];
  // MLX is offered on macOS on Apple silicon only (the gateway lists what this computer can add)
  const types = useFetch<ProviderTypeInfo[]>(ui.connTab === 'models' ? '/providers/types' : null);
  const mlx = !!types.data?.some((x) => x.type === 'mlx');

  return (
    <>
      <div className="panel-title">{t('Connections')}</div>
      <div className="pill-tabs">{tab('models', t('Model keys'))}{tab('apps', t('App connectors'))}</div>
      {ui.connTab === 'models' && <>
        <RouterCard />
        <ModelModePicker />
        <AppRouterPool />
        {!routerOn && <>
        <label className="field" htmlFor="rp">{t('Routing profile')}</label>
        <select id="rp" value={PROFILE_CHOICE_OF[prof]} onChange={(e) => void ui.patchSettings({ routingProfile: e.target.value as RoutingProfileKey })}>
          {PROFILE_CHOICES.map((c) => <option key={c.key} value={c.key}>{t(c.label)} — {t(c.hint)}</option>)}
        </select>
        {chat.data?.chat?.route ? <div style={{ marginTop: 4 }}><RouteLine route={chat.data.chat.route} wrap /></div> : chat.data?.chat?.name && <div className="small sec" style={{ marginTop: 4 }}>{t('Chat uses: {model}', { model: chat.data.chat.name })}</div>}
        {res.data && <div className="profile-detail">
          {res.data.requested === 'auto' && <div>{t('Auto')} → <b>{t(PROFILE_CHOICES.find((c) => c.key === PROFILE_CHOICE_OF[res.data!.resolved])!.label)}</b>{res.data.autoReason ? `: ${res.data.autoReason}` : ''}</div>}
          <div>{res.data.profile.summary}</div><div>{t('Model: {model} · Data: {data}', { model: res.data.modelName ?? '—', data: res.data.profile.dataBoundary })}</div>
          <div>{t('Tools: {tools}', { tools: res.data.profile.toolBoundary })} · {res.data.profile.latency} · {res.data.profile.cost}</div>
          {res.data.reason && <div className="small muted">{res.data.reason}</div>}
          {res.data.warning && <div style={{ color: 'var(--warning)' }}>⚠ {res.data.warning}</div>}</div>}
        </>}
        <div className="panel-sub">{t('Models')}</div>
        {models.data?.map((m) => (
          <div key={m.id} className={`row click ${ui.connSel === m.id ? 'sel' : ''}`} onClick={() => ui.setConnSel(m.id)} title={m.id}>
            <span className="label">{m.name}</span><Badge kind={m.active ? 'success' : undefined}>{m.active ? t('on') : t('off')}</Badge><Badge>{m.kind}</Badge></div>
        ))}
        <div className="panel-sub">{t('Your Claude plan')}<Hint text={t('Claude Pro, Max, Team or Enterprise through the Claude Code CLI — no API key. KOY checks the install, sign-in and plan automatically.')} /></div>
        <ClaudeCodeCard />
        {providers.data?.filter((p) => p.type === 'claude-code').map((p) => <ProviderCard key={p.id} p={p} />)}
        <div className="panel-sub" style={{ display: 'flex', alignItems: 'center' }}><span style={{ flex: 1 }}>{t('Cloud providers')}</span><button className="icon-btn" aria-label={t('Add provider')} onClick={() => ui.setDialog({ kind: 'add-provider' })}><IconPlus size={14} /></button></div>
        {providers.data?.filter((p) => p.kind === 'cloud' && p.type !== 'claude-code' && p.id !== 'shared-afliz-ai-router').map((p) => <ProviderCard key={p.id} p={p} />)}

        <div className="panel-sub">{t('Local LLM')}<Hint text={t('Local models run on this machine; prompts and code never leave it. For LM Studio, start its local server (Developer → Start server) first.')} /></div>
        <div className={`card click ${ui.connSel === OLLAMA_SEL ? 'sel' : ''}`} style={{ padding: 10, cursor: 'pointer' }} onClick={() => ui.setConnSel(OLLAMA_SEL)}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}><strong style={{ flex: 1 }}>{t('Ollama models')}</strong>
            {ollama.data && <Badge kind={ollama.data.reachable ? 'success' : 'warning'}>{ollama.data.reachable ? `v${ollama.data.version}${ollama.data.managed ? ` · ${t('light runner')}` : ''}` : ollama.data.canStart ? t('stopped') : t('not running')}</Badge>}</div>
          <div className="small sec" style={{ marginTop: 4 }}>{ollama.data?.reachable ? t('{n} installed · {on} on', { n: ollama.data.models.length, on: ollama.data.models.filter((m) => m.active).length }) : t('Pull, switch on and delete local models')}</div>
          <button className="btn sm" style={{ marginTop: 8 }} onClick={(e) => { e.stopPropagation(); ui.setConnSel(OLLAMA_SEL); }}><IconDownload size={12} /> {t('Manage models')}</button>
        </div>
        {local.map((p) => <ProviderCard key={p.id} p={p} />)}
        {!local.some((p) => p.type === 'lmstudio') && <button className="btn block" onClick={() => ui.setDialog({ kind: 'add-provider', providerType: 'lmstudio' })}><IconPlus size={13} /> {t('Add LM Studio')}</button>}
        {mlx && !local.some((p) => p.type === 'mlx') && <button className="btn block" style={{ marginTop: 6 }} onClick={() => ui.setDialog({ kind: 'add-provider', providerType: 'mlx' })}><IconPlus size={13} /> {t('Add MLX (Apple silicon)')}</button>}
        <div className="small muted" style={{ marginTop: 8 }}>{t('llama.cpp: start llama-server, then add a Custom OpenAI-compatible provider with the endpoint http://127.0.0.1:8080/v1.')}</div>
        <div style={{ marginTop: 6 }}><FreeComputeLink /></div>
      </>}
      {ui.connTab === 'apps' && <>
        <div className="panel-sub">{t('App connectors')}<Hint text={t('Services KOY itself works with. Tools for agents over MCP are in Settings → MCP servers. Shell integration for {os}: {shell}. Credentials are verified with each service and stored encrypted.', { os: platform === 'darwin' ? 'macOS' : platform === 'win32' ? 'Windows' : 'Linux', shell: platform === 'win32' ? 'PowerShell' : 'Terminal' })} /></div>
        {apps.data?.map((a) => (
          <div key={a.key} className={`row click ${ui.connSel === a.key ? 'sel' : ''}`} onClick={() => { ui.setConnSel(a.key); ui.setDialog({ kind: 'app-connect', appKey: a.key }); }} title={a.account ?? ''}>
            <AppIcon k={a.key} size={15} /><span className="label">{a.name}{a.account && <span className="small muted"> · {a.account}</span>}</span>
            {a.lastError && <Badge kind="danger">{t('error')}</Badge>}
            <Badge kind={a.connected ? 'success' : undefined}>{a.connected ? t('connected') : t('not connected')}</Badge></div>))}
        <div className={`row click ${ui.connSel === JIRA_SEL ? 'sel' : ''}`} onClick={() => ui.setConnSel(JIRA_SEL)}>
          <AppIcon k="jira" size={15} /><span className="label">Jira{jira.data?.site && <span className="small muted"> · {jira.data.site.name}</span>}</span>
          <Badge kind={jira.data?.connected ? 'success' : undefined}>{jira.data?.connected ? t('connected') : t('not connected')}</Badge></div>
      </>}
    </>
  );
}

function OllamaManager() {
  const ui = useUi(); const t = useT();
  const st = useFetch<OllamaStatus>('/ollama');
  const models = useFetch<Model[]>('/models');
  const [name, setName] = useState(''); const [starting, setStarting] = useState(false);
  const s = st.data;
  const start = async () => { setStarting(true); await ui.guard(() => api.post('/ollama/start')); setStarting(false); st.reload(); };
  const pull = async (n: string) => { if (await ui.guard(() => api.post('/ollama/pull', { name: n.trim() }))) { setName(''); ui.toast(t('Downloading {name}…', { name: n }), 'info'); } };
  const del = async (n: string) => { if ((await ui.confirm({ title: t('Delete model'), message: t('Delete {name} from disk? You can pull it again later.', { name: n }), danger: true, confirmLabel: t('Delete') })).ok) await ui.guard(() => api.del(`/ollama/models?name=${encodeURIComponent(n)}`)); };
  const setUse = async (n: string, on: boolean) => {
    const m = models.data?.find((x) => x.providerId === 'ollama' && (x.remoteId ?? x.id) === n);
    if (!m) { await ui.guard(() => api.post('/providers/ollama/test')); models.reload(); return void ui.toast(t('Model registered — toggle again to switch it on'), 'info'); }
    try { await api.put(`/models/${encodeURIComponent(m.id)}/active`, { active: on }); }
    catch (e) {
      if (e instanceof ApiError && e.status === 409) { if ((await ui.confirm({ title: t('Turn off model?'), message: e.message, danger: true, confirmLabel: t('Turn off') })).ok) await ui.guard(() => api.put(`/models/${encodeURIComponent(m.id)}/active`, { active: on, confirm: true })); }
      else ui.toast((e as Error).message, 'error');
    }
  };
  return (
    <div className="main-scroll">
      <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}><h2 className="h1" style={{ flex: 1 }}>{t('Local models · Ollama')}</h2>
        <button className="btn sm" onClick={() => st.reload()}><IconRefresh size={12} /> {t('Refresh')}</button></div>
      <div className="small muted">{s?.endpoint}{s?.version ? ` · Ollama ${s.version}` : ''}. {t('Models run on this machine; prompts and code never leave it.')}</div>
      {s && !s.reachable && <div className="strip"><IconAlertTriangle size={14} /> <span style={{ flex: 1 }}>{s.error}</span>
        {s.canStart ? <button className="btn sm primary" disabled={starting} onClick={() => void start()}>{starting ? t('Starting…') : t('Start light runner')}</button>
          : <a href="https://ollama.com/download" target="_blank" rel="noreferrer">{t('Download Ollama')}</a>}</div>}
      {s?.managed && <div className="small muted" style={{ marginTop: 4 }}>{t("Running KOY's light runner — it stops when KOY quits and starts again automatically when a local model is used.")}</div>}

      <h3 className="h1" style={{ marginTop: 18 }}>{t('Download a model')}</h3>
      <div style={{ display: 'flex', gap: 8 }}>
        <input type="text" placeholder={t('e.g. {example}', { example: 'qwen2.5-coder:7b' })} value={name} onChange={(e) => setName(e.target.value)} aria-label={t('Model to pull')}
          onKeyDown={(e) => { if (e.key === 'Enter' && name.trim()) void pull(name); }} disabled={!s?.reachable} />
        <button className="btn primary" disabled={!s?.reachable || !name.trim()} onClick={() => void pull(name)}><IconDownload size={13} /> {t('Pull')}</button></div>
      <div className="btn-row">{SUGGESTED.filter((n) => !s?.models.some((m) => m.name === n)).map((n) => <button key={n} className="btn sm" disabled={!s?.reachable} onClick={() => void pull(n)}>{n}</button>)}</div>
      <div className="small muted" style={{ marginTop: 4 }}>{t('Any tag from')} <a href="https://ollama.com/library" target="_blank" rel="noreferrer">ollama.com/library</a> {t('works. Pulled models are switched on automatically.')}</div>

      {s?.pulls.map((p) => (
        <div key={p.name} className="card" style={{ padding: 10, marginTop: 10 }}>
          <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}><strong className="mono" style={{ flex: 1 }}>{p.name}</strong>
            <span className="small" style={{ color: p.error ? 'var(--danger)' : 'var(--text-secondary)' }}>{p.error ?? p.status}{p.total ? ` · ${gb(p.completed)} / ${gb(p.total)}` : ''}</span>
            {!p.done && (p.paused
              ? <button className="btn sm" aria-label={t('Resume {name}', { name: p.name })} onClick={() => void ui.guard(() => api.post('/ollama/pull', { name: p.name }))}><IconPlayerPlay size={12} /> {t('Resume')}</button>
              : <button className="btn sm" aria-label={t('Pause {name}', { name: p.name })} onClick={() => void ui.guard(() => api.post('/ollama/pull/pause', { name: p.name }))}><IconPlayerPause size={12} /> {t('Pause')}</button>)}
            {!p.done && <button className="btn sm danger" aria-label={t('Cancel {name}', { name: p.name })} onClick={async () => { if ((await ui.confirm({ title: t('Cancel {name}?', { name: p.name }), message: t('The download stops and what was downloaded so far is deleted.'), danger: true, confirmLabel: t('Cancel download') })).ok) await ui.guard(() => api.post('/ollama/pull/cancel', { name: p.name })); }}><IconX size={12} /> {t('Cancel')}</button>}</div>
          {!p.error && p.status !== 'cancelled' && <div className={`progress ${p.paused ? 'paused' : ''}`}><i style={{ width: `${p.done ? 100 : p.total ? Math.round((p.completed / p.total) * 100) : 3}%` }} /></div>}
        </div>))}

      <h3 className="h1" style={{ marginTop: 18 }}>{t('Installed')}</h3>
      {s?.reachable && !s.models.length && <div className="empty">{t('No models yet — pull one above.')}</div>}
      {!!s?.models.length && <table className="tbl"><thead><tr><th>{t('Model')}</th><th>{t('Size')}</th><th>{t('Params')}</th><th>{t('Quant')}</th><th>{t('Use in KOY')}</th><th /></tr></thead><tbody>
        {s.models.map((m) => <tr key={m.name}>
          <td className="mono">{m.name} {m.running && <Badge kind="accent">{t('loaded')}</Badge>}</td><td>{gb(m.size)}</td><td>{m.parameterSize ?? '—'}</td><td>{m.quantization ?? '—'}</td>
          <td><Switch on={m.active} label={t('Use {name} in KOY', { name: m.name })} onChange={(v) => void setUse(m.name, v)} /></td>
          <td><button className="icon-btn" aria-label={t('Delete {name}', { name: m.name })} onClick={() => void del(m.name)}><IconTrash size={14} /></button></td></tr>)}
      </tbody></table>}
    </div>
  );
}

function AppDetail({ appKey }: { appKey: string }) {
  const ui = useUi(); const t = useT(); const apps = useFetch<App[]>('/apps'); const a = apps.data?.find((x) => x.key === appKey);
  if (!a) return null;
  return (
    <div className="main-scroll">
      <h2 className="h1"><AppIcon k={a.key} /> {a.name}</h2>
      <div className="kv">
        <div><div className="k">{t('Status')}</div><div className="v">{a.connected ? t('Connected') : t('Not connected')}</div></div>
        <div><div className="k">{t('Account')}</div><div className="v">{a.account ?? '—'}</div></div>
        <div><div className="k">{t('Used in')}</div><div className="v">{a.usedIn}</div></div>
        <div><div className="k">{t('Last verified')}</div><div className="v">{a.verifiedAt ? ago(a.verifiedAt) : '—'}</div></div>
      </div>
      {a.lastError && <div className="strip danger"><IconAlertTriangle size={14} /> {a.lastError}</div>}
      <button className="btn primary" onClick={() => ui.setDialog({ kind: 'app-connect', appKey: a.key })}>{a.connected ? t('Manage connection…') : t('Connect…')}</button>
    </div>
  );
}

interface JiraStatus { connected: boolean; site: { id: string; url: string; name: string } | null; sites: { id: string; url: string; name: string }[]; account: string | null;
  jql: string; defaultJql: string; lastSync: string | null; clientIdSet: boolean; clientSecretSet: boolean; redirectUri: string }

/** Jira: connect with Atlassian's sign-in page, choose which tickets become tasks, pull them; statuses sync both ways. */
function JiraDetail() {
  const ui = useUi(); const t = useT(); const q = useFetch<JiraStatus>('/jira'); const s = q.data; const [busy, setBusy] = useState(false);
  if (!s) return null;
  const connect = async () => {
    setBusy(true); const r = await ui.guard(() => api.post<{ url: string }>('/jira/sign-in')); setBusy(false);
    if (r) { window.open(r.url, '_blank', 'noopener'); ui.toast(t('Finish connecting Jira in your browser'), 'info'); for (let i = 0; i < 40; i++) { await new Promise((x) => setTimeout(x, 3000)); const st = await api.get<JiraStatus>('/jira').catch(() => null); if (st?.connected) { q.reload(); ui.toast(t('Jira connected — {site}', { site: st.site?.name ?? '' }), 'ok'); break; } } }
  };
  const pull = async () => {
    if (!ui.project) return ui.toast(t('Open a folder first: tickets become tasks in that project'), 'error');
    setBusy(true); const r = await ui.guard(() => api.post<{ created: unknown[]; linked: number }>('/jira/pull')); setBusy(false);
    if (r) { ui.toast(t('{n} new ticket(s) as draft tasks · {linked} in sync', { n: r.created.length, linked: r.linked }), 'ok'); q.reload(); }
  };
  return (
    <div className="main-scroll">
      <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}><h2 className="h1" style={{ flex: 1 }}>Jira</h2><Badge kind={s.connected ? 'success' : undefined}>{s.connected ? t('connected') : t('not connected')}</Badge></div>
      <p className="sec">{rich(t('Tickets become draft tasks in the open project, and their status stays in step: starting a task moves its ticket to <b>In Progress</b>, finishing it moves it to <b>Done</b> with a comment; moving a ticket to In Progress in Jira starts its task, closing it there cancels the task.'))}</p>
      {s.connected ? <>
        <div className="kv">
          <div><div className="k">{t('Site')}</div><div className="v">{s.sites.length > 1
            ? <select aria-label={t('Jira site')} value={s.site?.id} onChange={(e) => void ui.guard(() => api.patch('/jira', { siteId: e.target.value })).then(() => q.reload())}>{s.sites.map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}</select>
            : <a href={s.site?.url} target="_blank" rel="noreferrer">{s.site?.name}</a>}</div></div>
          <div><div className="k">{t('Account')}</div><div className="v">{s.account ?? '—'}</div></div>
          <div><div className="k">{t('Last sync')}</div><div className="v">{s.lastSync ? ago(s.lastSync) : t('never')}</div></div>
        </div>
        <label className="field" htmlFor="jql">{t('Tickets to pull (JQL)')}<Hint text={t('Empty: {jql}. Checked every 5 minutes; new tickets arrive as drafts you launch.', { jql: s.defaultJql })} /></label>
        <input id="jql" type="text" className="mono" placeholder={s.defaultJql} defaultValue={s.jql === s.defaultJql ? '' : s.jql} onBlur={(e) => void ui.guard(() => api.patch('/jira', { jql: e.target.value.trim() || null })).then(() => q.reload())} />
        <div style={{ display: 'flex', gap: 8, marginTop: 12 }}>
          <button className="btn primary" disabled={busy || !ui.project} onClick={() => void pull()}><IconDownload size={13} /> {t('Pull tickets now')}</button>
          <button className="btn" onClick={() => void ui.guard(() => api.post('/jira/sign-out')).then(() => q.reload())}>{t('Disconnect')}</button>
        </div>
      </> : <>
        <div className="panel-sub">{t('1. Your Atlassian OAuth app (once)')}</div>
        <div className="small muted">{t('developer.atlassian.com → Create → OAuth 2.0 integration → Permissions: Jira API (read:jira-work, write:jira-work, read:jira-user) and User identity API (read:me) → Authorization callback URL:')} <span className="mono">{s.redirectUri}</span> {t('→ Settings: copy the client ID and secret.')}</div>
        <label className="field" htmlFor="jci">{t('Client ID')}</label>
        <input id="jci" type="text" defaultValue={ui.settings?.jiraClientId ?? ''} onBlur={(e) => { const v = e.target.value.trim() || null; if (v !== (ui.settings?.jiraClientId ?? null)) void ui.patchSettings({ jiraClientId: v }).then(() => q.reload()); }} />
        <SecretViaTerminal slot="jira:client-secret" label={t('Client secret')} isSet={!!s.clientSecretSet} />
        <div className="panel-sub">{t('2. Connect')}</div>
        <button className="btn primary" disabled={busy || !s.clientIdSet || !s.clientSecretSet} onClick={() => void connect()}><IconPlugConnected size={13} /> {busy ? t('Opening…') : t('Connect Jira')}</button><Hint text={t('Opens the Atlassian sign-in page in your browser; you choose the site and approve. KOY never sees your password.')} />
      </>}
    </div>
  );
}

export function ConnectionsMain() {
  const ui = useUi(); const t = useT();
  const detail = useFetch<ModelDetail>(ui.connTab === 'models' && ui.connSel && ui.connSel !== OLLAMA_SEL ? `/models/${encodeURIComponent(ui.connSel)}` : null);
  const [pol, setPol] = useState('');
  useEffect(() => setPol(''), [ui.connSel]);
  if (ui.connTab === 'models' && ui.connSel === OLLAMA_SEL) return <OllamaManager />;
  if (ui.connTab === 'apps' && ui.connSel === JIRA_SEL) return <JiraDetail />;
  if (ui.connTab === 'apps') return ui.connSel ? <AppDetail appKey={ui.connSel} /> : <div className="empty" style={{ margin: 'auto' }}>{t('Select an app to review permissions and connect.')}</div>;
  const d = detail.data;
  if (!d) return <div className="empty" style={{ margin: 'auto' }}>{t('Select a model to see its details and policies.')}</div>;
  const mid = encodeURIComponent(d.id);

  const setActive = async (active: boolean) => {
    try { await api.put(`/models/${mid}/active`, { active }); }
    catch (e) {
      if (e instanceof ApiError && e.status === 409) { if ((await ui.confirm({ title: t('Turn off model?'), message: e.message, danger: true, confirmLabel: t('Turn off') })).ok) await ui.guard(() => api.put(`/models/${mid}/active`, { active, confirm: true })); }
      else ui.toast((e as Error).message, 'error');
    }
  };
  return (
    <div className="main-scroll">
      <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}><h2 className="h1" style={{ flex: 1 }}>{d.name}</h2><Switch on={d.active} label={t('Model {name} active', { name: d.name })} onChange={(v) => void setActive(v)} /></div>
      <div className="small muted mono">{d.remoteId ?? d.id}</div>
      <div className="kv">
        <div><div className="k">{t('Status')}</div><div className="v">{d.active ? t('Available') : t('Unavailable')}</div></div>
        <div><div className="k">{t('Provider')}</div><div className="v">{d.providerName}</div></div>
        <div><div className="k">{t('Workspace data')}</div><div className="v">{d.dataTransferAllowed === null ? t('Local — stays on device') : d.dataTransferAllowed ? t('Allowed') : t('Blocked')}</div></div>
        <div><div className="k">{t('Assigned agents')}</div><div className="v">{d.assignedAgents.join(', ') || t('none')}</div></div>
      </div>
      <h3 className="h1" style={{ marginTop: 18 }}>{t('Policies')}<Hint text={t('Rules narrow where this model may be used — e.g. “Allowed for: Coder only”.')} /></h3>
      {d.policies.map((p) => (
        <div key={p.id} className="row"><Switch on={p.enabled} label={t('Enable {rule}', { rule: p.text })} onChange={(v) => void ui.guard(() => api.patch(`/models/${mid}/policies/${p.id}`, { enabled: v }))} />
          <span className="label" style={{ whiteSpace: 'normal' }}>{p.text}</span>
          <button className="btn sm" onClick={async () => { const v = await ui.ask({ title: t('Edit policy'), message: t('Policy rule'), value: p.text, confirmLabel: t('Save') }); if (v) void ui.guard(() => api.patch(`/models/${mid}/policies/${p.id}`, { text: v })); }}>{t('Edit')}</button>
          <button className="icon-btn" aria-label={t('Delete policy')} onClick={() => void ui.guard(() => api.del(`/models/${mid}/policies/${p.id}`))}><IconTrash size={14} /></button></div>))}
      <div style={{ display: 'flex', gap: 8, marginTop: 10 }}>
        <input type="text" placeholder={t('Allowed for: Coder only')} value={pol} onChange={(e) => setPol(e.target.value)} aria-label={t('New policy')} />
        <button className="btn primary" disabled={!pol.trim()} onClick={async () => { if (await ui.guard(() => api.post(`/models/${mid}/policies`, { text: pol }))) setPol(''); }}>{t('Add')}</button></div>
    </div>
  );
}
