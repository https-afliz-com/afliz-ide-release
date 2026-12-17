import {
  IconActivity, IconUrgent, IconDatabase, IconFolder, IconLayout, IconPalette, IconServer, IconShieldLock,
  IconBrandGithub, IconBrandWindows, IconChartBar, IconCircleCheck, IconCode, IconFileDescription, IconListNumbers, IconMail,
  IconRobot, IconRocket, IconSearch, IconSettings, IconTarget, IconTerminal2, IconTool, IconWorld, IconWorldSearch, IconBrandJira,
} from '@tabler/icons-react';
import { useSyncExternalStore } from 'react';
import { api } from '../api/client';

/** Line icons for agents and connected apps (the API's emoji `icon` stays for the CLI and older clients). */
const AGENTS: Record<string, typeof IconRobot> = {
  orchestrator: IconTarget, explore: IconSearch, implement: IconCode, troubleshoot: IconTool, quality: IconCircleCheck, aiops: IconRocket,
  configure: IconSettings, analytics: IconChartBar, research: IconWorldSearch, po: IconListNumbers, ba: IconFileDescription, github: IconBrandGithub,
  uiux: IconPalette, frontend: IconLayout, backend: IconServer, database: IconDatabase, monitor: IconActivity, cybersecurity: IconShieldLock, incident: IconUrgent,
};
const APPS: Record<string, typeof IconRobot> = { github: IconBrandGithub, mail: IconMail, browser: IconWorld, terminal: IconTerminal2, powershell: IconBrandWindows, filesystem: IconFolder, jira: IconBrandJira };

export function AgentIcon({ k, size = 15 }: { k: string; size?: number }) {
  const I = AGENTS[k] ?? IconRobot;
  return <I size={size} stroke={1.6} aria-hidden style={{ flexShrink: 0, color: 'var(--text-secondary)' }} />;
}
/** The installed apps' own icons, as macOS draws them (GET /apps/icons, crates/koy-gateway/src/appicons.rs) — asked
 *  for once, then shared by every AppIcon. */
let macIcons: Record<string, string> = {};
let asked = false;
const subs = new Set<() => void>();
function useMacIcon(k: string): string | undefined {
  const icon = useSyncExternalStore((cb) => (subs.add(cb), () => subs.delete(cb)), () => macIcons[k]);
  if (!asked) {
    asked = true;
    api.get<Record<string, string>>('/apps/icons').then((v) => { macIcons = v ?? {}; subs.forEach((f) => f()); }).catch(() => {});
  }
  return icon;
}

/** A connected app: its own icon from this Mac when it is installed, else a line icon. */
export function AppIcon({ k, size = 18 }: { k: string; size?: number }) {
  const mac = useMacIcon(k);
  if (mac) return <img src={mac} width={size + 2} height={size + 2} alt="" draggable={false} style={{ flexShrink: 0, verticalAlign: '-4px', margin: '-1px 0' }} />;
  const I = APPS[k] ?? IconWorld;
  return <I size={size} stroke={1.6} aria-hidden style={{ flexShrink: 0, color: 'var(--text-secondary)', verticalAlign: '-3px' }} />;
}
