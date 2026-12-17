import { useEffect, useRef, useState } from 'react';
import { UiProvider, useUi } from './state';
import { Chat } from './components/Chat';
import { Rail } from './components/Rail';
import { Topbar, useMenuCommands } from './components/Topbar';
import { Handle, Logo } from './components/ui';
import { UpdateBanner, WhatsNewDialog, useAppInfo } from './components/Updates';
import { FeedbackDialog } from './components/Integrations';
import { bridge, GATEWAY } from './api/client';
import { API_PREFIX } from '@koy/shared';
import { useT } from './i18n';

/** Which gateway environment this window talks to (development | sandbox | production). */
function useGatewayEnv() {
  const [env, setEnv] = useState<string | null>(null);
  useEffect(() => { fetch(`${GATEWAY}${API_PREFIX}/health`).then((r) => r.json()).then((h) => setEnv(h.env ?? null)).catch(() => {}); }, []);
  return env;
}
import { AgentsMain, AgentsPanel } from './views/Agents';
import { ConnectionsMain, ConnectionsPanel } from './views/Connections';
import { ExplorerMain, ExplorerPanel } from './views/Explorer';
import { ScmMain, ScmPanel } from './views/Scm';
import { TasksMain, TasksPanel } from './views/Tasks';
import { DeskPairPrompt } from './views/Desk';
import { BranchSwitchDialog, ComposerDialog, ConfirmDialog, SettingsDialog, TelemetryDialog, TrustDialog, DeviceSetupDialog } from './dialogs/Dialogs';
import { TooltipLayer } from './components/Tooltip';
import { AflizDev } from './components/AflizDev';
import { UsageTracker } from './components/UsageTracker';
import { AddProviderDialog, AppConnectDialog, GitHubReposDialog, GitHubSignInDialog, ProviderKeyDialog } from './dialogs/Connect';
import { AccountDialog, UpgradeDialog } from './dialogs/Account';
import { IconLayoutSidebarRightExpand } from '@tabler/icons-react';
import { TerminalPanel } from './components/Terminals';
import { WelcomeDialog } from './dialogs/Welcome';
import { PrivacyPill } from './components/Privacy';
import { CostMeter } from './components/CostMeter';
import { FreeComputeDialog } from './components/FreeCompute';

import { RoboticsMain, RoboticsPanel } from './views/Robotics';
const PANELS = { explorer: ExplorerPanel, scm: ScmPanel, agents: AgentsPanel, tasks: TasksPanel, robotics: RoboticsPanel, connections: ConnectionsPanel };
const MAINS = { explorer: ExplorerMain, scm: ScmMain, agents: AgentsMain, tasks: TasksMain, robotics: RoboticsMain, connections: ConnectionsMain };

function Shell() {
  const ui = useUi(); const run = useMenuCommands(); const env = useGatewayEnv(); const t = useT(); // also re-renders the app on a language change
  useEffect(() => bridge?.onMenu(run), [run]); // native macOS menu → same commands as the in-window menu
  // Focus mode: Cmd/Ctrl+Shift+F (on macOS the native View menu has the same shortcut and sends 'focus').
  useEffect(() => {
    const k = (e: KeyboardEvent) => { if ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === 'f') { e.preventDefault(); run('focus'); } };
    window.addEventListener('keydown', k); return () => window.removeEventListener('keydown', k);
  }, [run]);
  // First launch after an update: show what changed, once the first-run dialogs are out of the way.
  const info = useAppInfo(); const shownNew = useRef(false);
  useEffect(() => {
    if (info?.updatedFrom && ui.settings?.deviceCheckDone && !ui.dialog && !ui.needsTrust && !shownNew.current) { shownNew.current = true; ui.setDialog({ kind: 'updates' }); void bridge?.whatsNewShown?.(); }
  }, [info, ui.settings, ui.dialog, ui.needsTrust]);
  if (!ui.settings) return <div className="boot"><Logo size={56} spin /><div className="muted">{t('Starting KOY…')}</div></div>;
  const Panel = PANELS[ui.rail]; const Main = MAINS[ui.rail]; const d = ui.dialog;
  return (
    <div className={`app${ui.focus ? ' focus' : ''}`}>
      <Topbar />
      <div className="body">
        {!ui.focus && <>
          <Rail />
          <aside className="panel" style={{ width: ui.panelW }} aria-label={t('Side panel')} {...(['explorer', 'scm'].includes(ui.rail) ? { 'data-private': '' } : {})}><Panel /></aside>
          <Handle value={ui.panelW} min={180} max={480} onChange={ui.setPanelW} dir={1} />
        </>}
        <div className="main-col">
          <main className="main"><Main /></main>
          {ui.termOpen && <TerminalPanel />}
        </div>
        {ui.chatOpen ? <>
          <Handle value={ui.chatW} min={260} max={560} onChange={ui.setChatW} dir={-1} />
          <section className="chat" style={{ width: ui.chatW }} aria-label={t('Chat')}><Chat /></section>
        </> : <button className="chat-collapsed" aria-label={t('Expand chat')} data-tip={t('Show chat')} onClick={() => ui.setChatOpen(true)}><IconLayoutSidebarRightExpand size={17} /><span>{t('Chat')}</span></button>}
      </div>
      <TooltipLayer />
      {/* Release builds: usage → Google Analytics (with consent). The dev server uses Afliz's own click tracker. */}
      {import.meta.env.DEV ? <AflizDev name="ClickTracker" /> : <UsageTracker />}
      {!ui.focus && <footer className="statusbar">
        <span>{ui.project ? ui.project.path : t('No folder open')}</span>
        {env === 'sandbox' && <span className="env-badge" title={t('Isolated stub data and the deterministic stub model — nothing here touches your real projects or providers')}>{t('SANDBOX · stub data')}</span>}
        {env === 'development' && <span className="small muted">dev</span>}
        <span className="right" style={{ display: 'flex', gap: 14, alignItems: 'center' }}><CostMeter /><PrivacyPill /><span>{t('Gateway connected')}</span></span>
      </footer>}
      {d?.kind === 'composer' && <ComposerDialog goal={d.goal} requestId={d.requestId} projectId={d.projectId} />}
      {d?.kind === 'branch-switch' && <BranchSwitchDialog target={d.target} />}
      {d?.kind === 'add-provider' && <AddProviderDialog providerType={d.providerType} />}
      {d?.kind === 'app-connect' && <AppConnectDialog appKey={d.appKey} />}
      {d?.kind === 'provider-key' && <ProviderKeyDialog providerId={d.providerId} />}
      {d?.kind === 'github-signin' && <GitHubSignInDialog />}
      {d?.kind === 'github-repos' && <GitHubReposDialog />}
      {d?.kind === 'device-setup' && <DeviceSetupDialog />}
      {d?.kind === 'settings' && <SettingsDialog section={d.section} />}
      {d?.kind === 'account' && <AccountDialog />}
      {d?.kind === 'upgrade' && <UpgradeDialog feature={d.feature} />}
      {d?.kind === 'updates' && <WhatsNewDialog />}
      {d?.kind === 'feedback' && <FeedbackDialog />}
      {d?.kind === 'free-compute' && <FreeComputeDialog />}
      {d?.kind === 'telemetry' && !ui.needsTrust && <TelemetryDialog />}
      {d?.kind === 'welcome' && !ui.needsTrust && <WelcomeDialog />}
      {ui.needsTrust && <TrustDialog />}
      <ConfirmDialog />
      {!ui.focus && <UpdateBanner />}
      <DeskPairPrompt />
      {/* Focus mode is quiet: only errors interrupt. */}
      <div className="toasts" role="status">{ui.toasts.filter((x) => !ui.focus || x.kind === 'error').map((x) => <div key={x.id} className={`toast ${x.kind}`}>{x.text}</div>)}</div>
    </div>
  );
}
export const App = () => <UiProvider><Shell /></UiProvider>;
