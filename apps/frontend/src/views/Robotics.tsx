// Robotics (KOY Pro): build robots from parts in 3D, try them as virtual robots, save them to robot.yaml.
// docs/robotics/PRD.md. Free plans see the view with a Pro badge and an upgrade offer; the gateway refuses robotics
// calls with PLAN_REQUIRED. The 3D parts (three.js) load the first time a Pro user opens them.
import { lazy, Suspense, useEffect } from 'react';
import { IconAlertTriangle, IconCube, IconFileCode } from '@tabler/icons-react';
import { useFetch } from '../api/hooks';
import { useAccount } from '../dialogs/Account';
import { useUi } from '../state';
import { tk, useT } from '../i18n';
import { setRoboticsTab, useRoboticsRequest, useRoboticsTab, useRobotsSaved, type RoboticsView } from './roboticsRequest';

const Builder = lazy(() => import('./robotics/Builder'));
const World = lazy(() => import('./robotics/World'));

interface RobotsStatus { file: string; exists: boolean; robots: { id: string; virtual?: boolean; parts?: Record<string, string> }[]; errors: { line: number | null; message: string }[] }
const TABS: [RoboticsView, string][] = [['builder', tk('Robot builder')], ['world', tk('3D world')], ['check', tk('2D check')], ['status', tk('robot.yaml')]];

function usePro() { const a = useAccount().data; return { known: !!a, pro: !!a?.features.includes('robotics') }; }

export function RoboticsPanel() {
  const ui = useUi(); const t = useT(); const { pro } = usePro(); const tab = useRoboticsTab();
  const saved = useRobotsSaved(); const robots = useFetch<RobotsStatus>(pro && ui.project ? '/robotics' : null, [saved]);
  return (<>
    <div className="panel-title"><IconCube size={15} />{t('Robotics')}{!pro && <span className="rail-pro inline">Pro</span>}</div>
    {pro ? <>
      <div className="robo-tabs" role="tablist" aria-label={t('Robotics')}>
        {TABS.map(([k, label]) => <button key={k} role="tab" aria-selected={tab === k} className={`robo-tab ${tab === k ? 'active' : ''}`} onClick={() => setRoboticsTab(k)}>{t(label)}</button>)}
      </div>
      <div className="panel-sub">{t('Robots in robot.yaml')}</div>
      {!ui.project ? <div className="small muted">{t('Open a project to see its robots.')}</div>
        : !robots.data?.exists ? <div className="small muted">{t('No robot.yaml in this project yet. Save a robot from the robot builder to create it.')}</div>
        : <>
          {robots.data.robots.map((r) => <div key={r.id} className="row small" style={{ gap: 6 }}><b className="mono">{r.id}</b><span className="muted">{r.virtual ? t('virtual') : t('real')} · {t('{n} parts', { n: Object.keys(r.parts ?? {}).length })}</span></div>)}
          {!!robots.data.errors.length && <button className="link-btn small" style={{ color: 'var(--danger)' }} onClick={() => setRoboticsTab('status')}><IconAlertTriangle size={12} /> {t('{n} problems in robot.yaml', { n: robots.data.errors.length })}</button>}
        </>}
    </> : <div className="small muted">{t('Robotics is part of KOY Pro.')}</div>}
  </>);
}

function Locked() {
  const ui = useUi(); const t = useT();
  return (
    <div className="main-scroll"><div className="robo-locked">
      <IconCube size={34} className="benefit-icon" />
      <h2 className="h1">{t('Robotics is part of KOY Pro')}</h2>
      <p className="sec">{t('Build robots in 3D from parts, try them as virtual robots in a 3D world, and save them to robot.yaml.')}</p>
      <ul className="sec small">
        <li>{t('A robot builder that suggests where each part goes and checks voltage, current, pins, balance and cost.')}</li>
        <li>{t('Virtual robots with live sensors, in a 3D world and a 2D check.')}</li>
        <li>{t('Everything is saved as files you review in Source Control.')}</li>
      </ul>
      <button className="btn primary" onClick={() => ui.setDialog({ kind: 'upgrade', feature: 'robotics' })}>{t('Upgrade to Pro')}</button>
    </div></div>);
}

function Status() {
  const ui = useUi(); const t = useT(); const saved = useRobotsSaved(); const s = useFetch<RobotsStatus>(ui.project ? '/robotics' : null, [saved]);
  if (!s.data) return null;
  return (
    <div className="main-scroll robo-status">
      <div className="row" style={{ gap: 8 }}><h2 className="h1" style={{ margin: 0, flex: 1 }}>robot.yaml</h2>
        {s.data.exists && <button className="btn sm" onClick={() => ui.openFile(s.data!.file)}><IconFileCode size={13} /> {t('Open robot.yaml')}</button>}</div>
      {!s.data.exists ? <p className="sec">{t('No robot.yaml in this project yet. Save a robot from the robot builder to create it.')}</p> : <>
        {s.data.errors.length ? <div className="strip danger">{t('{n} problems in robot.yaml', { n: s.data.errors.length })}</div> : <div className="strip">{t('robot.yaml is valid.')}</div>}
        {s.data.errors.map((e, i) => <div key={i} className="small" style={{ marginTop: 4 }}>{e.line != null && <b>{t('line {n}', { n: e.line })}: </b>}{e.message}</div>)}
        <div className="panel-sub">{t('Robots in robot.yaml')}</div>
        {s.data.robots.map((r) => <div key={r.id} className="row small" style={{ gap: 6 }}><b className="mono">{r.id}</b><span className="muted">{r.virtual ? t('virtual') : t('real')} · {t('{n} parts', { n: Object.keys(r.parts ?? {}).length })}</span></div>)}
      </>}
    </div>);
}

export function RoboticsMain() {
  const t = useT(); const { known, pro } = usePro(); const tab = useRoboticsTab(); const req = useRoboticsRequest();
  useEffect(() => { if (req) setRoboticsTab(req.view === 'status' ? 'status' : req.view); }, [req?.n]);
  if (!known) return null;
  if (!pro) return <Locked />;
  return (
    <Suspense fallback={<div className="main-scroll muted">{t('Loading…')}</div>}>
      {tab === 'builder' && <Builder request={req} />}
      {tab === 'world' && <World mode="world" />}
      {tab === 'check' && <World mode="check" />}
      {tab === 'status' && <Status />}
    </Suspense>);
}
