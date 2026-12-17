import type { Agent, LoopRun, Task } from '@koy/shared';
import { useT } from '../i18n';

/** What the map needs from a task (compact list items are enough). */
type MapTask = Pick<Task, 'id' | 'role' | 'status' | 'dependsOn'>;

const ACTIVE: Task['status'][] = ['queued', 'running', 'awaiting-approval', 'paused', 'recovery-required'];
const ORCH_Y = 44; const ROW_Y = 176; const SUB_Y = 270; const SUB_GAP = 64; const NODE_H = 54;

interface Link { from: string; to: string; ids: string[] }

/**
 * Hand-offs between agents in this project: a plan step after another (dependsOn) and consecutive loop steps. A
 * sub-agent's work counts as its parent's (it reports to it), so hand-offs are drawn between the top-level agents.
 */
function handoffs(tasks: MapTask[], runs: LoopRun[], keys: string[], parentOf: (k: string) => string = (k) => k): Link[] {
  const byId = new Map(tasks.map((t) => [t.id, t]));
  const links = new Map<string, Link>();
  const add = (a: MapTask | undefined, b: MapTask | undefined) => {
    if (!a || !b) return;
    const from = parentOf(a.role); const to = parentOf(b.role);
    if (from === to || !keys.includes(from) || !keys.includes(to)) return;
    const k = `${from}>${to}`; const l = links.get(k) ?? { from, to, ids: [] };
    if (!l.ids.includes(b.id)) l.ids.push(b.id); links.set(k, l);
  };
  for (const t of tasks) for (const d of t.dependsOn) add(byId.get(d), t);
  for (const r of runs) {
    const steps = r.steps.filter((s) => s.taskId).map((s) => byId.get(s.taskId!));
    for (let i = 1; i < steps.length; i++) add(steps[i - 1], steps[i]);
  }
  return [...links.values()];
}

/**
 * Manage Agents → the map: the Orchestrator hands work to each agent (line = tasks it got); sub-agents sit under the
 * agent they report to (Explore's Analytics, Researcher, Product Owner, Business Analyst; AIOps' GitHub Agent); agents
 * hand results on to each other (arcs = plan steps and loop steps), and the agents working right now glow.
 */
export function AgentMap({ agents, tasks, runs, onPick, onTasks, ghosts = {}, onUpgrade }: { agents: Agent[]; tasks: MapTask[]; runs: LoopRun[]; onPick(key: string): void; onTasks(id?: string): void;
  /** Sub-agents this plan doesn't include, by lead: shown locked under it (KOY Pro). */
  ghosts?: Record<string, string[]>; onUpgrade?(): void }) {
  const t = useT();
  const orch = agents.find((a) => a.key === 'orchestrator');
  const all = agents.filter((a) => a.key !== 'orchestrator');
  const team = all.filter((a) => !a.parent || !all.some((p) => p.key === a.parent));
  if (!orch || !team.length) return null;
  const subsOf = (k: string) => all.filter((a) => a.parent === k);
  const parentOf = (k: string) => all.find((a) => a.key === k)?.parent ?? k;
  const keys = team.map((a) => a.key);
  // One column per agent; its sub-agents stack under it (the map stays as wide as the team, so names stay readable).
  const n = team.length; const W = Math.max(760, n * 152 + 24); const nodeW = Math.min(140, (W - 24) / n - 12);
  const x = (i: number) => (n === 1 ? W / 2 : 12 + nodeW / 2 + i * ((W - 24 - nodeW) / (n - 1)));
  const pos = new Map(team.map((a, i) => [a.key, x(i)]));
  const subPos = new Map<string, number>(); const subY = new Map<string, number>();
  for (const a of team) subsOf(a.key).forEach((s, j) => { subPos.set(s.key, pos.get(a.key)!); subY.set(s.key, SUB_Y + j * SUB_GAP); });
  // Locked sub-agents (not in this plan): one placeholder per lead, under its unlocked ones.
  const locked = team.filter((a) => ghosts[a.key]?.length).map((a) => ({ lead: a.key, names: ghosts[a.key]!, y: SUB_Y + subsOf(a.key).length * SUB_GAP }));
  const hasSubs = subPos.size > 0 || locked.length > 0;
  const deepest = Math.max(0, ...team.map((a) => subsOf(a.key).length + (ghosts[a.key]?.length ? 1 : 0)));
  const mine = (k: string) => tasks.filter((t) => t.role === k);
  const family = (k: string) => tasks.filter((t) => t.role === k || parentOf(t.role) === k);
  const links = handoffs(tasks, runs, keys, parentOf);
  const span = Math.max(1, ...links.map((l) => Math.abs(keys.indexOf(l.from) - keys.indexOf(l.to))));
  const BASE = (hasSubs ? SUB_Y + (deepest - 1) * SUB_GAP : ROW_Y) + NODE_H / 2;
  const H = BASE + (links.length ? 34 + 14 * span : 0) + 24;
  const orchBusy = agents.some((a) => a.state === 'working');
  const counts = (ts: MapTask[]) => {
    const running = ts.filter((x) => ACTIVE.includes(x.status)).length, done = ts.filter((x) => x.status === 'done').length, failed = ts.filter((x) => x.status === 'failed').length;
    return ts.length ? [running && `▶ ${running}`, done && `✓ ${done}`, failed && `✖ ${failed}`].filter(Boolean).join('  ') || (ts.length === 1 ? t('{n} task', { n: ts.length }) : t('{n} tasks', { n: ts.length })) : t('no tasks yet');
  };

  return (
    <div className="card agent-map">
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label={t('How the agents in this project work together')} style={{ width: '100%', height: 'auto', display: 'block' }}>
        <defs>
          <marker id="map-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
            <path d="M0,0 L10,5 L0,10 z" fill="var(--gold)" />
          </marker>
        </defs>
        {/* Orchestrator → each agent */}
        {team.map((a) => {
          const ts = family(a.key); const live = ts.some((x) => ACTIVE.includes(x.status));
          const x2 = pos.get(a.key)!;
          return (
            <g key={`d-${a.key}`}>
              <line x1={W / 2} y1={ORCH_Y + NODE_H / 2} x2={x2} y2={ROW_Y - NODE_H / 2} stroke={live ? 'var(--accent)' : 'var(--border-strong)'} strokeWidth={live ? 2 : 1.2} className={live ? 'map-live' : undefined} />
              {!!ts.length && <text x={(W / 2 + x2) / 2 + (x2 < W / 2 ? -6 : 6)} y={(ORCH_Y + ROW_Y) / 2} textAnchor={x2 < W / 2 ? 'end' : 'start'} fontSize="10.5" fill="var(--text-muted)">{ts.length === 1 ? t('{n} task', { n: ts.length }) : t('{n} tasks', { n: ts.length })}</text>}
            </g>
          );
        })}
        {/* Agent ⟵ its sub-agents, stacked under it (they report their results to it) */}
        {team.map((a) => {
          const subs = subsOf(a.key); const g = locked.find((x) => x.lead === a.key); if (!subs.length && !g) return null;
          const px = pos.get(a.key)!; const lastY = g ? g.y : subY.get(subs.at(-1)!.key)!;
          const live = subs.some((s) => mine(s.key).some((x) => ACTIVE.includes(x.status)));
          return (
            <g key={`s-${a.key}`}>
              <line x1={px - nodeW / 2 + 8} y1={ROW_Y + NODE_H / 2} x2={px - nodeW / 2 + 8} y2={lastY} stroke={live ? 'var(--accent)' : 'var(--border-strong)'} strokeWidth={live ? 2 : 1.2} className={live ? 'map-live' : undefined} />
              {subs.map((s) => <line key={s.key} x1={px - nodeW / 2 + 8} y1={subY.get(s.key)!} x2={px - nodeW / 2 + 16} y2={subY.get(s.key)!} stroke="var(--border-strong)" strokeWidth={1.2} />)}
            </g>
          );
        })}
        {/* Columns without sub-agents reach down to the hand-off line */}
        {hasSubs && !!links.length && team.filter((a) => !subsOf(a.key).length && links.some((l) => l.from === a.key || l.to === a.key)).map((a) => (
          <line key={`v-${a.key}`} x1={pos.get(a.key)!} y1={ROW_Y + NODE_H / 2} x2={pos.get(a.key)!} y2={BASE} stroke="var(--gold)" strokeWidth={1} strokeDasharray="3 3" opacity={0.6} />
        ))}
        {/* Agent → agent hand-offs */}
        {links.map((l) => {
          const a = pos.get(l.from)!; const b = pos.get(l.to)!; const y = BASE;
          const depth = 30 + 14 * Math.abs(keys.indexOf(l.from) - keys.indexOf(l.to));
          const live = l.ids.some((id) => ACTIVE.includes(tasks.find((x) => x.id === id)!.status));
          return (
            <g key={`h-${l.from}-${l.to}`} style={{ cursor: 'pointer' }} onClick={() => onTasks(l.ids.at(-1))}>
              <title>{`${l.from} → ${l.to}: ${l.ids.join(', ')}`}</title>
              <path d={`M${a},${y + 2} Q${(a + b) / 2},${y + depth * 2} ${b},${y + 2}`} fill="none" stroke="var(--gold)" strokeWidth={live ? 2.2 : 1.4} markerEnd="url(#map-arrow)" className={live ? 'map-live' : undefined} />
              <text x={(a + b) / 2} y={y + depth + 16} textAnchor="middle" fontSize="10.5" fill="var(--gold)">{l.ids.length}×</text>
            </g>
          );
        })}
        <Node x={W / 2} y={ORCH_Y} w={200} a={orch} live={orchBusy} sub={t('talks with you · assigns work')} onClick={() => onPick(orch.key)} />
        {team.map((a) => <Node key={a.key} x={pos.get(a.key)!} y={ROW_Y} w={nodeW} a={a} live={a.state === 'working'} sub={counts(mine(a.key))} onClick={() => onPick(a.key)} />)}
        {locked.map((g) => { const px = pos.get(g.lead)!; return (
          <g key={`lock-${g.lead}`} transform={`translate(${px - nodeW / 2 + 16},${g.y - NODE_H / 2})`} style={{ cursor: 'pointer' }} role="button" aria-label={t('Unlock {names} (KOY Pro)', { names: g.names.join(', ') })}
            data-tip={t('KOY Pro: {names} — specialists that report to this agent', { names: g.names.join(', ') })} onClick={onUpgrade}>
            <line x1={-8} y1={NODE_H / 2} x2={0} y2={NODE_H / 2} stroke="var(--border-strong)" strokeDasharray="3 3" />
            <rect width={nodeW - 16} height={NODE_H} rx="8" fill="var(--surface-2)" stroke="var(--accent)" strokeDasharray="4 4" />
            <text x={(nodeW - 16) / 2} y={22} textAnchor="middle" fontSize="11.5" fontWeight="600" fill="var(--accent)">{g.names.length === 1 ? t('Pro · {n} sub-agent', { n: g.names.length }) : t('Pro · {n} sub-agents', { n: g.names.length })}</text>
            <text x={(nodeW - 16) / 2} y={40} textAnchor="middle" fontSize="10.5" fill="var(--text-secondary)">{fitText(g.names.join(', '), nodeW - 28, 10.5).text}</text>
          </g>); })}
        {all.filter((a) => subPos.has(a.key)).map((a) => <Node key={a.key} x={subPos.get(a.key)! + 8} y={subY.get(a.key)!} w={nodeW - 16} a={a} live={a.state === 'working'} sub={counts(mine(a.key))} onClick={() => onPick(a.key)} />)}
      </svg>
      <div className="small muted map-legend">
        <span><i className="map-key" style={{ background: 'var(--border-strong)' }} /> {t('Orchestrator assigns work · sub-agents report to the agent above them')}</span>
        <span><i className="map-key" style={{ background: 'var(--gold)' }} /> {t('hands its results to (plan and loop steps)')}</span>
        <span><i className="map-key" style={{ background: 'var(--accent)' }} /> {t('working now')}</span>
        {!tasks.length && <span>{t('Hand-offs appear here as agents work on tasks.')}</span>}
      </div>
    </div>
  );
}

/** Font size that fits `text` in `width` (≈0.6 em per character), never below 9 px; longer text is shortened with "…". */
function fitText(text: string, width: number, base = 12): { text: string; size: number } {
  const per = 0.6; const size = Math.max(9, Math.min(base, width / (text.length * per)));
  const max = Math.floor(width / (size * per));
  return { text: text.length > max ? `${text.slice(0, Math.max(1, max - 1))}…` : text, size };
}

function Node({ x, y, w, a, live, sub, onClick }: { x: number; y: number; w: number; a: Agent; live: boolean; sub: string; onClick(): void }) {
  const t = useT();
  const stroke = a.state === 'blocked' ? 'var(--danger)' : live ? 'var(--accent)' : 'var(--border-strong)';
  const name = fitText(a.name, w - 14);
  const line2 = fitText(sub, w - 14, 10.5);
  return (
    <g transform={`translate(${x - w / 2},${y - NODE_H / 2})`} style={{ cursor: 'pointer' }} onClick={onClick} role="button" aria-label={`${a.name}: ${sub}`}
      data-tip={`${a.role}${a.currentAction ? `\n\n${t('Now: {action}', { action: a.currentAction })}` : ''}`}>
      <rect width={w} height={NODE_H} rx="8" fill={live ? 'var(--accent-bg)' : 'var(--surface-2)'} stroke={stroke} strokeWidth={live ? 2 : 1} className={live ? 'map-glow' : undefined} />
      <text x={w / 2} y={22} textAnchor="middle" fontSize={name.size} fontWeight="600" fill="var(--text-primary)">{name.text}</text>
      <text x={w / 2} y={40} textAnchor="middle" fontSize={line2.size} fill={a.state === 'blocked' ? 'var(--danger)' : 'var(--text-secondary)'}>{line2.text}</text>
    </g>
  );
}
