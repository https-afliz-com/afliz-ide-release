import { useState } from 'react';
import { IconFiles, IconGitBranch, IconRobot, IconChecklist, IconPlugConnected, IconCube } from '@tabler/icons-react';
import { RAIL_DESTINATIONS, type GitStatus, type RailKey, type TaskSummary } from '@koy/shared';
import { useFetch } from '../api/hooks';
import { useAccount } from '../dialogs/Account';
import { useUi } from '../state';
import { tk, useT } from '../i18n';

const META: Record<RailKey, { label: string; Icon: typeof IconFiles }> = {
  explorer: { label: tk('Explorer'), Icon: IconFiles }, scm: { label: tk('Source Control'), Icon: IconGitBranch }, agents: { label: tk('Manage Agents'), Icon: IconRobot },
  tasks: { label: tk('Tasks'), Icon: IconChecklist }, robotics: { label: tk('Robotics'), Icon: IconCube }, connections: { label: tk('Connections'), Icon: IconPlugConnected },
};

export function Rail() {
  const ui = useUi(); const t = useT(); const proRobotics = !!useAccount().data?.features.includes('robotics');
  const git = useFetch<GitStatus>(ui.project ? '/git/status' : null); const sum = useFetch<TaskSummary>(ui.project ? '/tasks/summary' : null);
  const saved = ui.settings?.railOrder?.filter((k): k is RailKey => (RAIL_DESTINATIONS as readonly string[]).includes(k)) ?? [];
  // Connections live in Settings now (Settings → Connections).
  const order: RailKey[] = [...saved, ...RAIL_DESTINATIONS.filter((k) => !saved.includes(k))].filter((k) => k !== 'connections');
  const [drag, setDrag] = useState<RailKey | null>(null); const [over, setOver] = useState<RailKey | null>(null);
  const badge = (k: RailKey) => k === 'scm' ? git.data?.files.length : k === 'tasks' ? sum.data?.needsDecision : 0;
  const drop = (to: RailKey) => {
    if (!drag || drag === to) return; const n = order.filter((k) => k !== drag); n.splice(n.indexOf(to), 0, drag); void ui.patchSettings({ railOrder: n }); setDrag(null); setOver(null);
  };
  return (
    <nav className="rail" aria-label={t('Primary')}>
      {order.map((k) => { const { Icon } = META[k]; const label = t(META[k].label); const b = badge(k);
        return <button key={k} className={`rail-btn ${ui.rail === k ? 'active' : ''} ${over === k ? 'drag-over' : ''}`} title={label} aria-label={label} aria-current={ui.rail === k}
          draggable onDragStart={() => setDrag(k)} onDragOver={(e) => { e.preventDefault(); setOver(k); }} onDragLeave={() => setOver(null)} onDrop={() => drop(k)} onClick={() => ui.go(k)}>
          <Icon size={19} />{!!b && <span className="badge-dot" aria-label={t('{n} pending', { n: b })}>{b}</span>}{k === 'robotics' && !proRobotics && <span className="rail-pro">Pro</span>}</button>; })}
    </nav>
  );
}
