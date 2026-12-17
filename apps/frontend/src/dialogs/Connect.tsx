import { useEffect, useState } from 'react';
import { IconBrandGithub, IconBuilding, IconCopy, IconDownload, IconExternalLink, IconLink, IconLock, IconUser } from '@tabler/icons-react';
import { ProviderTypeSchema, type App, type AppTestResult, type GitHubAuth, type GitHubRepo, type Provider, type ProviderType, type ProviderTypeInfo } from '@koy/shared';
import { api, ApiError, bridge, openSignInWindow } from '../api/client';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { Dialog, Switch } from '../components/ui';
import { SecretViaTerminal, useSetInTerminal } from '../components/SecretViaTerminal';
import { rich, tk, useT } from '../i18n';

/** Form metadata per provider type (mirrors the gateway's PROVIDER_TYPES). */
const TYPES: Record<ProviderType, { label: string; local?: boolean; noKey?: boolean; endpoint?: string; key?: string; help?: string }> = {
  anthropic: { label: 'Anthropic', key: 'sk-ant-…', help: tk('Create a key at console.anthropic.com → API keys.') },
  openai: { label: 'OpenAI', key: 'sk-…', help: tk('platform.openai.com → API keys.') },
  google: { label: 'Google Gemini', key: 'AIza…', help: tk("Free to start: sign in at aistudio.google.com/app/apikey, choose Create API key, and paste the key here. On the free tier, Google may use what you send to improve its products, so don't send personal data.") },
  azure: { label: 'Azure OpenAI', endpoint: 'https://<resource>.openai.azure.com', key: tk('Azure key'), help: tk('Add each deployment name as a model after connecting.') },
  bedrock: { label: 'AWS Bedrock', endpoint: 'us-east-1', key: tk('Bedrock API key'), help: tk('Endpoint is the AWS region. Uses a Bedrock API key (bearer token).') },
  deepseek: { label: 'DeepSeek', key: 'sk-…', help: tk('platform.deepseek.com → API keys. Adds DeepSeek Chat (V3) and Reasoner (R1).') },
  groq: { label: 'Groq', key: 'gsk_…', help: tk("Free to start: sign in at console.groq.com/keys, choose Create API Key, and paste the key here. Copy it right away, because Groq shows it only once.") },
  ollama: { label: tk('Ollama (local)'), local: true, endpoint: 'http://127.0.0.1:11434' },
  lmstudio: { label: tk('LM Studio (local)'), local: true, endpoint: 'http://127.0.0.1:1234/v1', help: tk('Start the server in LM Studio → Developer.') },
  mlx: { label: tk('MLX (local, Apple silicon)'), local: true, endpoint: 'http://127.0.0.1:8080/v1', help: tk('Start the server first: pip install mlx-lm, then mlx_lm.server --model <model>. It listens on port 8080.') },
  'claude-code': { label: tk('Claude Code (your Claude plan)'), noKey: true, help: tk('Runs on the claude CLI signed in with your Claude Pro, Max, Team or Enterprise plan — no API key. KOY checks the install, sign-in and plan automatically.') },
  custom: { label: tk('Custom OpenAI-compatible'), endpoint: 'https://host/v1', key: tk('API key'), help: tk("Any server implementing /v1/models and /v1/chat/completions — llama.cpp's llama-server too: endpoint http://127.0.0.1:8080/v1, any key unless you started it with --api-key.") },
};
/** A translated sentence with {name} slots filled by elements. */
export function AddProviderDialog({ providerType }: { providerType?: string }) {
  const ui = useUi(); const t = useT();
  // what this computer can add (MLX only on macOS on Apple silicon)
  const offered = useFetch<ProviderTypeInfo[]>('/providers/types');
  const types = ProviderTypeSchema.options.filter((x) => x !== 'mlx' || !!offered.data?.some((o) => o.type === 'mlx'));
  const [type, setType] = useState<ProviderType>(providerType && (ProviderTypeSchema.options as readonly string[]).includes(providerType) ? providerType as ProviderType : 'anthropic');
  const [name, setName] = useState(''); const [endpoint, setEndpoint] = useState(''); const [allow, setAllow] = useState(false);
  const setInTerminal = useSetInTerminal();
  const [busy, setBusy] = useState(false);
  const ty = TYPES[type]; const local = !!ty.local; const needsEndpoint = !!ty.endpoint && type !== 'anthropic';
  const save = async () => {
    if (allow && !(await ui.confirm({ message: t('Allow KOY to send workspace data (code, file contents, prompts) to this provider?'), danger: true, confirmLabel: t('Allow') })).ok) return;
    setBusy(true);
    const p = await ui.guard(() => api.post<Provider>('/providers', { type, name: name || undefined, endpoint: endpoint || undefined, dataTransferAllowed: local ? undefined : allow }));
    setBusy(false);
    if (!p) return;
    // The key goes in the terminal (hidden, into the system keychain); KOY tests the connection as soon as it's set.
    if (!local && !ty.noKey) return setInTerminal(`provider:${p.id}`);
    ui.setDialog(null);
    ui.toast(p.lastError ? t('{name} added, but the connection test failed: {error}', { name: p.name, error: p.lastError }) : t('{name} connected', { name: p.name }), p.lastError ? 'error' : 'ok');
  };
  return (
    <Dialog title={t('Add provider')} onClose={() => ui.setDialog(null)} footer={<><button className="btn" onClick={() => ui.setDialog(null)}>{t('Cancel')}</button><button className="btn primary" disabled={busy} onClick={() => void save()}>{busy ? t('Connecting…') : local || ty.noKey ? t('Add & test') : t('Add & set key in terminal')}</button></>}>
      <label className="field" htmlFor="pt">{t('Provider')}</label>
      <select id="pt" value={type} onChange={(e) => setType(e.target.value as ProviderType)}>{types.map((x) => <option key={x} value={x}>{t(TYPES[x].label)}</option>)}</select>
      {ty.help && <div className="small muted" style={{ marginTop: 4 }}>{t(ty.help)}</div>}
      <label className="field" htmlFor="pn">{t('Display name (optional)')}</label><input id="pn" type="text" value={name} onChange={(e) => setName(e.target.value)} />
      {!local && !ty.noKey && <div className="strip" style={{ marginTop: 10 }}><span>{t("Next, KOY opens a terminal for the API key ({key}): paste it there — it isn't shown, never typed into KOY, and kept in your system keychain.", { key: t(ty.key ?? '') })}</span></div>}
      {needsEndpoint && <><label className="field" htmlFor="pe">{type === 'bedrock' ? t('Region') : t('Endpoint')}</label><input id="pe" type="text" placeholder={ty.endpoint} value={endpoint} onChange={(e) => setEndpoint(e.target.value)} /></>}
      {!local && <div style={{ display: 'flex', gap: 8, alignItems: 'center', marginTop: 12 }}><Switch on={allow} label={t('Allow workspace data')} onChange={setAllow} /><span className="small sec">{t('Allow sending workspace data to this provider (default: blocked)')}</span></div>}
    </Dialog>
  );
}

/** Change a provider's API key / endpoint, and register deployments by name where listing doesn't show them. */
export function ProviderKeyDialog({ providerId }: { providerId: string }) {
  const ui = useUi(); const t = useT(); const providers = useFetch<Provider[]>('/providers'); const p = providers.data?.find((x) => x.id === providerId);
  const [endpoint, setEndpoint] = useState<string | null>(null); const [model, setModel] = useState(''); const [busy, setBusy] = useState(false);
  if (!p) return null;
  const ty = TYPES[p.type]; const ep = endpoint ?? p.endpoint ?? '';
  const save = async (clear = false) => {
    setBusy(true);
    const body: Record<string, string> = {};
    if (clear) body.apiKey = '';
    if (ty.endpoint && ep !== (p.endpoint ?? '')) body.endpoint = ep;
    const r = await ui.guard(() => api.patch<Provider>(`/providers/${p.id}`, body));
    setBusy(false);
    if (!r) return;
    ui.setDialog(null);
    ui.toast(clear ? t('Key removed') : r.lastError ? t('Saved, but the test failed: {error}', { error: r.lastError }) : t('{name} saved and verified', { name: r.name }), r.lastError && !clear ? 'error' : 'ok');
  };
  const addModel = async () => { if (await ui.guard(() => api.post(`/providers/${p.id}/models`, { id: model.trim() }))) { setModel(''); ui.toast(t('Added {name}', { name: model.trim() }), 'ok'); } };
  return (
    <Dialog title={t('{name} — credentials', { name: p.name })} onClose={() => ui.setDialog(null)} footer={<>
      {p.hasKey && <button className="btn danger" disabled={busy} onClick={() => void save(true)}>{t('Remove key')}</button>}<span style={{ flex: 1 }} />
      <button className="btn" onClick={() => ui.setDialog(null)}>{t('Cancel')}</button><button className="btn primary" disabled={busy} onClick={() => void save()}>{busy ? t('Testing…') : t('Save & test')}</button></>}>
      {ty.help && <div className="small muted">{t(ty.help)}</div>}
      {p.kind === 'cloud' && !ty.noKey && <SecretViaTerminal slot={`provider:${p.id}`} label={t('API key')} isSet={!!p.hasKey} />}
      {ty.endpoint && <><label className="field" htmlFor="ke">{p.type === 'bedrock' ? t('Region') : t('Endpoint')}</label><input id="ke" type="text" placeholder={ty.endpoint} value={ep} onChange={(e) => setEndpoint(e.target.value)} /></>}
      {(p.type === 'azure' || p.type === 'custom' || p.type === 'bedrock') && <>
        <div className="panel-sub">{t('Add a model by name')}</div>
        <div className="small muted">{p.type === 'azure' ? t('Azure calls deployments by name — add each deployment here.') : t('For models the provider does not list.')}</div>
        <div style={{ display: 'flex', gap: 8, marginTop: 6 }}><input type="text" placeholder={p.type === 'azure' ? 'my-gpt-deployment' : 'model-id'} value={model} onChange={(e) => setModel(e.target.value)} aria-label={t('Model name')} />
          <button className="btn" disabled={!model.trim()} onClick={() => void addModel()}>{t('Add')}</button></div></>}
    </Dialog>
  );
}

/** "Sign in with GitHub": OAuth device flow (preferred) or a personal access token. */
export function GitHubSignInDialog() {
  const ui = useUi(); const t = useT(); const auth = useFetch<GitHubAuth>('/github/auth'); const a = auth.data;
  const [showPat, setShowPat] = useState(false); const [busy, setBusy] = useState(false);
  // Close once the background poll reports success.
  const [waiting, setWaiting] = useState(false);
  // Who owns KOY's GitHub App. A private app can only be installed on its owner, so organization repositories need an app owned by the organization.
  const [owner, setOwner] = useState<'me' | 'org'>('me'); const [org, setOrg] = useState(''); const [other, setOther] = useState(false);
  const orgOk = /^[A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?$/.test(org.trim());
  useEffect(() => { if (a?.state === 'signed-in') { if (!waiting) { ui.setDialog(null); return; } void bridge?.focusWindow?.(); ui.toast(t('Signed in to GitHub as @{login}', { login: a.user!.login }), 'ok'); ui.setDialog({ kind: 'github-repos' }); } }, [a?.state, waiting]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => { if (a?.state === 'error') setWaiting(false); }, [a?.state]);
  if (!a) return null;
  const setup = !a.app || other;
  /** Always opens the KOY sign-in window: first-run GitHub App setup, browser sign-in, or a device code (copied for you). */
  const start = async () => {
    setBusy(true);
    const r = await ui.guard(() => api.post<{ url: string; mode: 'web' | 'device' | 'setup'; userCode?: string }>('/github/auth/begin',
      !setup ? {} : owner === 'org' ? { org: org.trim() } : a.app ? { newApp: true } : {}));
    setBusy(false);
    if (!r) return;
    if (r.userCode) { await navigator.clipboard?.writeText(r.userCode).catch(() => {}); ui.toast(t('Code {code} copied — paste it on the GitHub page', { code: r.userCode }), 'info'); }
    openSignInWindow(r.url); setWaiting(true); auth.reload();
  };
  const cancel = async () => { await api.del('/github/auth').catch(() => {}); ui.setDialog(null); };
  return (
    <Dialog title={t('Sign in with GitHub')} onClose={() => (a.state === 'pending' ? void cancel() : ui.setDialog(null))} footer={<button className="btn" onClick={() => void cancel()}>{a.state === 'pending' ? t('Cancel sign-in') : t('Close')}</button>}>
      {a.state === 'pending' && a.userCode ? <>
        <p className="sec">{t('Enter this code on GitHub to authorize KOY. This window updates by itself once you approve.')}</p>
        <div className="device-code" aria-label={t('Device code')}>{a.userCode}</div>
        <div className="btn-row" style={{ justifyContent: 'center' }}>
          <button className="btn" onClick={() => { void navigator.clipboard?.writeText(a.userCode!); ui.toast(t('Code copied'), 'ok'); }}><IconCopy size={13} /> {t('Copy code')}</button>
          <button className="btn primary" onClick={() => openSignInWindow(a.verificationUri!)}><IconExternalLink size={13} /> {t('Open {url}', { url: a.verificationUri?.replace(/^https:\/\//, '') ?? '' })}</button></div>
        <div className="small muted" style={{ textAlign: 'center', marginTop: 8 }}>{a.expiresAt ? t('Waiting for approval… (code expires {time})', { time: new Date(a.expiresAt).toLocaleTimeString() }) : t('Waiting for approval… (code expires soon)')}</div>
      </> : <>
        {a.error && <div className="strip danger">{a.error}</div>}
        <p className="sec">{t('KOY uses your GitHub account to fetch, pull and push, and to list remote branches.')} {rich(t('It asks for the {repo} and {org} scopes.'), { repo: <span className="mono">repo</span>, org: <span className="mono">read:org</span> })}</p>
        {waiting && <div className="strip" style={{ justifyContent: 'center' }}><span className="thinking"><i /><i /><i /></span> {t('Finish signing in in your browser — KOY updates by itself.')}</div>}
        {setup && a.signInMode === 'setup' || other ? <div style={{ margin: '6px 0 10px' }}>
          <div className="small sec" style={{ marginBottom: 6 }}>{t('Which repositories should KOY work with?')}</div>
          <div className="btn-row">
            <button className={`btn ${owner === 'me' ? 'primary' : ''}`} style={{ flex: 1 }} onClick={() => setOwner('me')} aria-pressed={owner === 'me'}><IconUser size={13} /> {t('My account')}</button>
            <button className={`btn ${owner === 'org' ? 'primary' : ''}`} style={{ flex: 1 }} onClick={() => setOwner('org')} aria-pressed={owner === 'org'}><IconBuilding size={13} /> {t('An organization')}</button></div>
          {owner === 'org' && <>
            <label className="field" htmlFor="gh-org">{rich(t('Organization (as in github.com/{name})'), { name: <b>name</b> })}</label>
            <input id="gh-org" type="text" autoComplete="off" placeholder="my-company" value={org} onChange={(e) => setOrg(e.target.value)} />
            <div className="small muted">{t("KOY's app is created inside the organization, then installed on the repositories you pick. You need to be an organization owner or GitHub App manager — otherwise ask one to set it up, or use a token below.")}</div></>}
        </div> : null}
        <button className="btn primary block" disabled={busy || (setup && owner === 'org' && !orgOk)} onClick={() => void start()}><IconBrandGithub size={14} /> {busy ? t('Opening GitHub…') : waiting ? t('Open GitHub again') : t('Sign in with GitHub')}</button>
        <div className="small muted" style={{ marginTop: 6 }}>{a.signInMode === 'setup'
          ? t("Opens GitHub in your browser (works with Google, Apple and passkeys). First time: create KOY's private GitHub App (one click), choose the repositories it may use, and authorize.")
          : a.signInMode === 'web' ? t('Opens GitHub in your browser — authorize, then come back to KOY.')
          : t('Opens GitHub in your browser with a one-time code (copied for you).')}</div>
        {a.app && !other && <div className="small muted" style={{ marginTop: 4 }}>{rich(t('Using the GitHub App {app}'), { app: <a href={a.app.htmlUrl} target="_blank" rel="noreferrer">{a.app.name}</a> })}{a.app.owner ? <> {rich(t('owned by {owner}'), { owner: <b>{a.app.owner}</b> })}{a.app.ownerType === 'Organization' ? ` ${t('(organization)')}` : ''}</> : null}. <a href={a.app.installUrl} target="_blank" rel="noreferrer">{t('Choose repositories')}</a>
          {' · '}<a href="#" onClick={(e) => { e.preventDefault(); setOther(true); setOwner('org'); }}>{t('Set up for an organization or another account…')}</a></div>}
        {other && <div className="small muted" style={{ marginTop: 4 }}><a href="#" onClick={(e) => { e.preventDefault(); setOther(false); }}>{t('Keep using {name}', { name: a.app?.name ?? '' })}</a></div>}
        <button className="btn sm" style={{ marginTop: 10 }} onClick={() => setShowPat((v) => !v)}>{showPat ? t('Hide') : t('Use a personal access token instead')}</button>
        {showPat && <>
          <SecretViaTerminal slot="github:token" label={t('Personal access token (ghp_… or github_pat_…)')} isSet={false} />
          <div className="small muted">{rich(t("Classic token with {repo} scope, or a fine-grained token with Contents: read & write. KOY signs in as soon as it's set."), { repo: <span className="mono">repo</span> })}</div></>}
      </>}
    </Dialog>
  );
}

/** Pick an existing GitHub repository (yours or an organization's): connect the open project to it, or clone it and open it. */
export function GitHubReposDialog() {
  const ui = useUi(); const t = useT(); const auth = useFetch<GitHubAuth>('/github/auth');
  const [q, setQ] = useState(''); const [query, setQuery] = useState('');
  useEffect(() => { const timer = setTimeout(() => setQuery(q.trim()), 250); return () => clearTimeout(timer); }, [q]);
  const repos = useFetch<GitHubRepo[]>(auth.data?.state === 'signed-in' ? `/github/repos?q=${encodeURIComponent(query)}` : null);
  const [busy, setBusy] = useState<string | null>(null);
  const a = auth.data; if (!a) return null;
  if (a.state !== 'signed-in') return (
    <Dialog title={t('Connect a GitHub repository')} onClose={() => ui.setDialog(null)} footer={<button className="btn" onClick={() => ui.setDialog(null)}>{t('Close')}</button>}>
      <p className="sec">{t('Sign in to GitHub first.')}</p>
      <button className="btn primary block" onClick={() => ui.setDialog({ kind: 'github-signin' })}><IconBrandGithub size={14} /> {t('Sign in with GitHub')}</button>
    </Dialog>);
  const connect = async (r: GitHubRepo) => {
    setBusy(r.fullName); const ok = await ui.guard(() => api.post('/git/remote', { fullName: r.fullName })); setBusy(null);
    if (ok) { ui.toast(t('This project now uses {repo}', { repo: r.fullName }), 'ok'); ui.setDialog(null); }
  };
  const clone = async (r: GitHubRepo) => {
    const parent = bridge ? await bridge.pickFolder() : await ui.ask({ title: t('Clone {repo}', { repo: r.fullName }), message: t('Folder to clone into (a new folder is created inside it)'), placeholder: '/Users/me/code', confirmLabel: t('Clone') });
    if (!parent) return;
    setBusy(r.fullName); const res = await ui.guard(() => api.post<{ path: string }>('/github/clone', { fullName: r.fullName, parentDir: parent })); setBusy(null);
    if (!res) return;
    ui.toast(t('Cloned {repo}', { repo: r.fullName }), 'ok'); ui.setDialog(null);
    if (ui.project && bridge) await bridge.openWindow(res.path); else await ui.openProject(res.path, true);
  };
  const list = repos.data ?? [];
  return (
    <Dialog title={t('Connect a GitHub repository')} onClose={() => ui.setDialog(null)} footer={<>
      {a.app && <a className="btn" href={a.app.installUrl} target="_blank" rel="noreferrer"><IconExternalLink size={13} /> {t('Add repositories on GitHub')}</a>}
      <span style={{ flex: 1 }} /><button className="btn" onClick={() => ui.setDialog(null)}>{t('Close')}</button></>}>
      <input type="search" aria-label={t('Search repositories')} placeholder={t('Search repositories (owner/name)…')} value={q} onChange={(e) => setQ(e.target.value)} autoFocus />
      <div className="repo-list" style={{ maxHeight: 340, overflow: 'auto', marginTop: 8 }}>
        {!repos.data && !repos.error && <div className="muted small">{t('Loading repositories…')}</div>}
        {repos.error && <div className="strip danger">{repos.error.message}</div>}
        {repos.data && !list.length && <div className="muted small">{query ? t('No repository matches.') : t('No repositories yet.')} {a.app ? rich(t("Repositories appear here once KOY's app is installed on them — {link}, then come back."), { link: <a href={a.app.installUrl} target="_blank" rel="noreferrer">{t('choose repositories')}</a> }) : null}</div>}
        {list.map((r) => (
          <div key={r.fullName} className="row" style={{ alignItems: 'center', gap: 6 }} title={r.description ?? r.htmlUrl}>
            {r.ownerType === 'Organization' ? <IconBuilding size={13} aria-label={t('organization')} /> : <IconUser size={13} aria-label={t('personal')} />}
            <span className="label mono small" style={{ flex: 1 }}>{r.fullName}</span>
            {r.private && <IconLock size={12} aria-label={t('private')} />}{!r.pushable && <span className="badge">{t('read-only')}</span>}
            {ui.project && <button className="btn sm" disabled={!!busy} onClick={() => void connect(r)} title={t("Set as this project's origin and fetch")}><IconLink size={12} /> {busy === r.fullName ? t('Connecting…') : t('Use here')}</button>}
            <button className="btn sm primary" disabled={!!busy} onClick={() => void clone(r)} title={t('Clone into a folder and open it')}><IconDownload size={12} /> {t('Clone')}</button>
          </div>))}
      </div>
      <div className="small muted" style={{ marginTop: 8 }}>{ui.project ? `${t('"Use here" makes the repository this project\'s origin.')} ` : ''}{ui.project ? t('"Clone" downloads it into a folder you choose and opens it in a new window.') : t('"Clone" downloads it into a folder you choose and opens it.')}</div>
    </Dialog>);
}

export function AppConnectDialog({ appKey }: { appKey: string }) {
  const ui = useUi(); const t = useT(); const apps = useFetch<App[]>('/apps'); const a = apps.data?.find((x) => x.key === appKey);
  const gh = useFetch<GitHubAuth>(appKey === 'github' ? '/github/auth' : null);
  const [granted, setGranted] = useState<string[] | null>(null);
  const [vals, setVals] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  useEffect(() => { if (a && granted === null) { setGranted(a.connected ? a.grantedPerms : a.perms.filter((p) => p.required).map((p) => p.key)); setVals(a.config); } }, [a, granted]);
  if (!a || !granted) return null;
  const connect = async () => {
    setBusy(true);
    const r = await ui.guard(() => api.post<App>(`/apps/${a.key}/connect`, { grantedPerms: granted, credentials: vals }));
    setBusy(false);
    if (r) { ui.setDialog(null); ui.toast(r.account ? t('{name} connected as {account}', { name: a.name, account: r.account }) : t('{name} connected', { name: a.name }), 'ok'); }
  };
  const test = async () => { setBusy(true); const r = await ui.guard(() => api.post<AppTestResult>(`/apps/${a.key}/test`)); setBusy(false); if (r) ui.toast(r.message, r.ok ? 'ok' : 'error'); };
  const disconnect = async () => {
    try { await api.del(`/apps/${a.key}`); ui.setDialog(null); }
    catch (e) { if (e instanceof ApiError && e.status === 409) { if ((await ui.confirm({ title: t('Disconnect {name}?', { name: a.name }), message: `${e.message} ${t('Stored credentials will be deleted.')}`, danger: true, confirmLabel: t('Disconnect') })).ok) { await ui.guard(() => api.del(`/apps/${a.key}?confirm=true`)); ui.setDialog(null); } } else ui.toast((e as Error).message, 'error'); }
  };
  const signedIn = gh.data?.state === 'signed-in';
  return (
    <Dialog title={a.name} onClose={() => ui.setDialog(null)} footer={<>
      {a.connected && <button className="btn danger" onClick={() => void disconnect()}>{t('Disconnect')}</button>}
      {a.connected && a.auth !== 'github' && <button className="btn" disabled={busy} onClick={() => void test()}>{t('Test')}</button>}<span style={{ flex: 1 }} />
      <button className="btn" onClick={() => ui.setDialog(null)}>{t('Close')}</button>
      {(a.auth !== 'github' || signedIn) && <button className="btn primary" disabled={busy} onClick={() => void connect()}>{busy ? t('Verifying…') : a.connected ? t('Save') : t('Connect')}</button>}</>}>
      <div className="sec">{t('Used in: {list}', { list: a.usedIn })}</div>
      {a.account && <div className="small" style={{ marginTop: 4 }}>{rich(t('Connected as {account}'), { account: <b>{a.account}</b> })}</div>}
      {a.lastError && <div className="strip danger">{a.lastError}</div>}
      {a.osScope && <div className="small muted">{a.osScope === 'win32' ? t('Windows PowerShell integration') : t('macOS / Linux shell integration')}</div>}

      {a.auth === 'github' && (signedIn
        ? <div className="row" style={{ marginTop: 8 }}><img className="avatar" src={gh.data!.user!.avatarUrl} alt="" /><span className="label">@{gh.data!.user!.login}{gh.data!.method === 'token' ? ` ${t('(token)')}` : ''}</span>
          <button className="btn sm" onClick={() => ui.setDialog({ kind: 'github-repos' })}>{t('Repositories…')}</button>
          <button className="btn sm" onClick={() => void ui.guard(() => api.del('/github/auth'))}>{t('Sign out')}</button></div>
        : <button className="btn primary block" style={{ marginTop: 10 }} onClick={() => ui.setDialog({ kind: 'github-signin' })}><IconBrandGithub size={14} /> {t('Sign in with GitHub')}</button>)}

      {!!a.fields.length && <div className="panel-sub">{t('Credentials')}</div>}
      {a.fields.map((f) => {
        const stored = f.secret && a.secretsSet.includes(f.key);
        // Secret fields are set in the terminal (then come back here and Connect); KOY never has a field for them.
        if (f.secret) return <SecretViaTerminal key={f.key} slot={`app:${a.key}:${f.key}`} label={`${f.label}${!f.required ? ` ${t('(optional)')}` : ''}`} isSet={!!stored} />;
        return <div key={f.key}>
          <label className="field" htmlFor={`f-${f.key}`}>{f.label}{!f.required && ` ${t('(optional)')}`}</label>
          <input id={`f-${f.key}`} type={f.secret ? 'password' : 'text'} autoComplete="off" value={vals[f.key] ?? ''}
            placeholder={stored ? `•••••••• ${t('(saved — leave blank to keep)')}` : f.placeholder ?? ''} onChange={(e) => setVals((v) => ({ ...v, [f.key]: e.target.value }))} />
        </div>;
      })}
      {a.auth === 'credentials' && <div className="small muted" style={{ marginTop: 6 }}>{t('KOY checks these with {name} when you connect. Secrets are entered in the terminal and kept in your system keychain.', { name: a.name })}</div>}

      <div className="panel-sub">{t('Review permissions')}</div>
      {a.perms.map((p) => <label key={p.key} className="row" style={{ cursor: p.required ? 'default' : 'pointer' }}><input type="checkbox" disabled={p.required} checked={granted.includes(p.key) || p.required} onChange={(e) => setGranted((g) => (e.target.checked ? [...(g ?? []), p.key] : (g ?? []).filter((x) => x !== p.key)))} /><span className="label">{p.label}</span>{p.required && <span className="badge">{t('required')}</span>}</label>)}
      {!!a.attachments.length && <div className="small muted" style={{ marginTop: 8 }}>{t('Attached to: {list}', { list: a.attachments.join(', ') })}</div>}
    </Dialog>
  );
}
