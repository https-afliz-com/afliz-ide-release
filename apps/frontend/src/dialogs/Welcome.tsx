import { useState } from 'react';
import { IconArrowRight, IconBrandGithub, IconChartBar, IconCheck, IconFolders, IconGitBranch, IconMessage, IconPlugConnected, IconSearch, IconShieldLock, IconTerminal2, IconUserCircle } from '@tabler/icons-react';
import { api, openSignInWindow } from '../api/client';
import { useFetch } from '../api/hooks';
import type { AccountStatus } from '@koy/shared';
import { COMMUNITY_EDITION } from '../components/Topbar';
import { useUi } from '../state';
import { Dialog } from '../components/ui';
import { AgentIcon } from '../components/AgentIcon';
import { tk, useT } from '../i18n';
import { rich } from '../i18n/rich';

const STEPS = [tk('Welcome'), tk('Your agent team'), tk('How work flows'), tk('Connect a model'), tk('Your account'), tk('Privacy')] as const;
const LEADS: [string, string, string][] = [
  ['orchestrator', 'Orchestrator', tk('talks with you in chat, plans the work and hands it out')],
  ['explore', 'Explore', tk('researches your project and keeps its requirements (PRD, TRD)')],
  ['implement', 'Implement', tk('writes the code and its tests')],
  ['troubleshoot', 'Troubleshooter', tk('finds and fixes what breaks')],
  ['quality', 'Quality', tk('proves it works: system tests, review, performance')],
  ['aiops', 'AIOps', tk('ships it: pull requests, CI, releases, monitoring')],
];

/**
 * The first launch: a short walkthrough of KOY — the team, how work flows, a model, the account — ending with the
 * choice about sharing usage events (nothing is shared until you choose). "Skip tour" jumps to that choice.
 * Help → Welcome tour shows it again.
 */
export function WelcomeDialog() {
  const ui = useUi(); const t = useT(); const [step, setStep] = useState(0);
  const community = useFetch<AccountStatus>('/account').data?.edition === 'community';
  const firstRun = ui.settings?.telemetryConsent === null;
  const finish = (share?: boolean) => {
    if (share !== undefined) void ui.patchSettings({ telemetryConsent: share });
    ui.setDialog(null);
    if (share !== undefined) ui.toast(share ? t('Thanks — usage events help make KOY better') : t('Nothing is shared — you can change this in Settings → Privacy'), 'info');
  };
  const signIn = async () => { const r = await ui.guard(() => api.post<{ url: string }>('/account/sign-in')); if (r) { openSignInWindow(r.url); ui.toast(t('Finish signing in in your browser — then come back'), 'info'); setStep(5); } };
  const last = step === STEPS.length - 1;
  return (
    <Dialog title={firstRun ? t('Welcome to KOY IDE 2') : t('Welcome tour')} wide onClose={() => (firstRun ? setStep(STEPS.length - 1) : finish())} footer={<>
      {!last && <button className="btn" onClick={() => setStep(STEPS.length - 1)}>{t('Skip tour')}</button>}
      {step > 0 && <button className="btn" onClick={() => setStep(step - 1)}>{t('Back')}</button>}
      <span style={{ flex: 1 }} />
      <div className="tour-dots" aria-label={t('Step {n} of {total}', { n: step + 1, total: STEPS.length })}>{STEPS.map((s, i) => <i key={s} className={i === step ? 'on' : i < step ? 'done' : ''} />)}</div>
      <span style={{ flex: 1 }} />
      {last ? <>
        <button className="btn" onClick={() => finish(false)}>{t('No thanks')}</button>
        <button className="btn primary" onClick={() => finish(true)}>{t('Share usage events')}</button>
      </> : <button className="btn primary" onClick={() => setStep(step + 1)}>{step === 0 ? t('Take the tour') : t('Next')} <IconArrowRight size={13} /></button>}
    </>}>
      <div className="tour">
        <div className="tour-step small muted">{step + 1} / {STEPS.length} · {t(STEPS[step]!)}</div>
        {step === 0 && <>
          <h2 className="tour-title">{t('A product team of AI agents, in your IDE')}</h2>
          <p className="sec">{rich(t("Describe what you want in chat. KOY's agents plan it, build it in their own Git branches, test it and get it ready to ship — and <b>every change waits for your review</b> before it lands."))}</p>
          <div className="tour-cards">
            <div><IconMessage size={18} /><b>{t('Chat')}</b><span>{t('Ask, plan and assign work in plain words')}</span></div>
            <div><IconGitBranch size={18} /><b>{t('Isolated work')}</b><span>{t('Each task runs in its own worktree and branch')}</span></div>
            <div><IconCheck size={18} /><b>{t('You decide')}</b><span>{t('Review the diff, then approve or decline')}</span></div>
          </div>
        </>}
        {step === 1 && <>
          <h2 className="tour-title">{t('Your agent team')}</h2>
          {LEADS.map(([k, name, what]) => <div key={k} className="tour-row"><AgentIcon k={k} size={18} /><b>{name}</b><span className="sec small">{t(what)}</span></div>)}
          <p className="small muted" style={{ marginTop: 10 }}>{rich(t('Leads have <b>sub-agents</b> — specialists that report to them: Product Owner, Business Analyst and UI/UX under Explore; Frontend, Backend and Database under Implement; GitHub, Monitor, Incident Manager and CyberSecurity under AIOps. See them all in <b>Manage Agents</b>.'))}</p>
        </>}
        {step === 2 && <>
          <h2 className="tour-title">{t('How work flows')}</h2>
          <ol className="tour-flow">
            <li>{rich(t('<b>Describe it</b> in chat — numbered requirements (1. 2. 3.) become separate tasks. Type <code>/</code> for commands and <code>@</code> to mention a file.'))}</li>
            <li>{rich(t('<b>The Orchestrator plans</b> and assigns each step to the right agent.'))}</li>
            <li>{rich(t('<b>Agents work</b> in their own branch — follow them live in <b>Tasks</b> and on the agent map.'))}</li>
            <li>{rich(t('<b>You review</b> the change and approve it; KOY commits it.'))}</li>
          </ol>
          <div className="tour-cards">
            <div><IconSearch size={18} /><b>⌘K</b><span>{t('Search files, branches and tasks')}</span></div>
            <div><IconTerminal2 size={18} /><b>{t('Terminal')}</b><span>{t('The button in the top bar — as many as you like')}</span></div>
            <div><IconChartBar size={18} /><b>/report</b><span>{t('How each agent is doing, and skills to add')}</span></div>
          </div>
        </>}
        {step === 3 && <>
          <h2 className="tour-title">{t('Connect a model')}</h2>
          <p className="sec">{rich(t("Agents need a model. Use a <b>local model</b> (Ollama — your code never leaves this computer) or a <b>cloud model</b> with your API key (Anthropic, OpenAI and others). KOY's routing picks the right one for each task."))}</p>
          <button className="btn" onClick={() => ui.setDialog({ kind: 'settings', section: 'connections' })}><IconPlugConnected size={14} /> {t('Open Settings → Connections')}</button>
          <p className="small muted" style={{ marginTop: 8 }}>{t('You can do this later. Right after this tour KOY checks what this computer can run and suggests a setup.')}</p>
        </>}
        {step === 4 && community && <>
          <h2 className="tour-title">{t('Community edition')}</h2>
          <p className="sec">{t(COMMUNITY_EDITION)}</p>
        </>}
        {step === 4 && !community && <>
          <h2 className="tour-title">{t('Your account — optional')}</h2>
          <div className="strip" style={{ marginBottom: 8 }}>{rich(t('Launch offer: sign in and <b>every feature is free for your first month</b> — all sub-agents, any number of folders and access tokens.'))}</div>
          <p className="sec">{t('KOY works without an account. Signing in (KOY ID) also keeps, for free after that month:')}</p>
          <div className="tour-cards">
            <div><AgentIcon k="ba" size={18} /><b>Business Analyst</b><span>{t('User stories, acceptance criteria and mockups')}</span></div>
            <div><IconBrandGithub size={18} /><b>GitHub Agent</b><span>{t('Issues, Dependabot alerts and CI, triaged')}</span></div>
            <div><IconFolders size={18} /><b>{t('One more folder')}</b><span>{t('Tasks in a second project at once')}</span></div>
          </div>
          <div style={{ display: 'flex', gap: 8, marginTop: 10 }}>
            <button className="signin-btn" onClick={() => void signIn()}><IconUserCircle size={14} style={{ verticalAlign: '-2px' }} /> {t('Sign in')}</button>
            <button className="btn" onClick={() => setStep(5)}>{t('Later')}</button>
          </div>
          <p className="small muted" style={{ marginTop: 8 }}>{t('After the first month, KOY Pro (coming soon) keeps every sub-agent, any number of folders and access tokens.')}</p>
        </>}
        {step === 5 && <>
          <h2 className="tour-title"><IconShieldLock size={20} style={{ verticalAlign: '-3px' }} /> {t('Help improve KOY?')}</h2>
          <p className="sec" style={{ lineHeight: 1.6 }}>{rich(t("KOY can send <b>usage events</b> to Google Analytics (through Afliz's Firebase project) — which views open and which buttons are clicked. We don't collect your data: your code, file contents, prompts, keys and anything you type are <b>never</b> included. Nothing is sent until you choose, and you can change it any time in Settings → Privacy."))}</p>
        </>}
      </div>
    </Dialog>
  );
}
