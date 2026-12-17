// Virtual robots (KOY Pro) in the sample bay: the same robots in a 3D world and a 2D check. Pick a base, click open
// floor to place it; click a robot to open its card, where sensors are added and aimed with live readings; drag it to
// move it (dragging never opens the card); drive it with the arrow keys. Nothing real moves.
import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import * as THREE from 'three';
import { IconArrowsMaximize, IconArrowsMinimize, IconPlayerPause, IconPlayerPlay, IconRotate, IconX } from '@tabler/icons-react';
import {
  SAMPLE_BAY, VIRTUAL_BASES, VIRTUAL_SENSORS, bayBlocked, rayDistance, sensorAngles, sensorReading, virtualRobotEntry,
  type VirtualBase, type VirtualRobot, type VirtualSensor,
} from '@koy/shared';
import { api } from '../../api/client';
import { useUi } from '../../state';
import { useT } from '../../i18n';
import { BASE_TEXT, SENSOR_TEXT } from './text';
import { robotsSaved } from '../roboticsRequest';
import { loadMujoco, type Mujoco } from './sim/mujoco';
import { SimSession, modelKey, type Pose, type SimStats } from './sim/session';
import { PARCELS } from './sim/bay';

// ---- The virtual robots, shared by both views and kept on this device ----
const KEY = 'koy.robotics.virtual';
let robots: VirtualRobot[] = (() => { try { return JSON.parse(localStorage.getItem(KEY) ?? '[]') as VirtualRobot[]; } catch { return []; } })();
let selected: string | null = null;
const subs = new Set<() => void>();
const emit = () => { try { localStorage.setItem(KEY, JSON.stringify(robots)); } catch { /* private window */ } subs.forEach((f) => f()); };
const useStore = () => useSyncExternalStore((f) => { subs.add(f); return () => { subs.delete(f); }; }, () => robots);
const useSelected = () => useSyncExternalStore((f) => { subs.add(f); return () => { subs.delete(f); }; }, () => selected);
const update = (id: string, f: (r: VirtualRobot) => VirtualRobot) => { robots = robots.map((r) => (r.id === id ? f(r) : r)); emit(); };
const select = (id: string | null) => { selected = id; emit(); };
function freeSpot(): [number, number] { for (let i = 0; i < 40; i++) { const z = -4 + (i % 8) * 1.1, x = -8.8 + Math.floor(i / 8) * 1.2; if (!bayBlocked(x, z) && !robots.some((r) => Math.hypot(r.x - x, r.z - z) < 0.9)) return [x, z]; } return [-8.8, 0]; }
/** Put a robot (from the builder, or a base) into the bay, selected. */
export function addVirtualRobot(r: Omit<VirtualRobot, 'x' | 'z' | 'heading'>, at?: [number, number]) {
  let id = r.id; let n = 2; while (robots.some((x) => x.id === id)) id = `${r.id}-${n++}`;
  const [x, z] = at ?? freeSpot(); robots = [...robots, { ...r, id, x, z, heading: 0 }]; selected = id; emit(); return id;
}
const baseRobot = (base: VirtualBase): Omit<VirtualRobot, 'x' | 'z' | 'heading'> => ({
  id: `vbot-${robots.length + 1}`, base, ...VIRTUAL_BASES[base], sensors: base === 'two-wheel' ? [{ type: 'imu', aimDeg: 0 }, { type: 'enc', aimDeg: 0 }] : base === 'four-wheel' ? [{ type: 'enc', aimDeg: 0 }] : [],
});
// ---- Physics: MuJoCo (WASM) steps the bay while the sim runs; both views draw its poses ----
type SimStatus = 'idle' | 'loading' | 'running' | 'paused';
let sim: { status: SimStatus; session: SimSession | null; stats: SimStats | null } = { status: 'idle', session: null, stats: null };
/** Where each robot stood when the run started; Reset puts them back. */
let home: Map<string, Pick<VirtualRobot, 'x' | 'z' | 'heading'>> | null = null;
const simSubs = new Set<() => void>();
const simSet = (s: Partial<typeof sim>) => { sim = { ...sim, ...s }; simSubs.forEach((f) => f()); };
const useSim = () => useSyncExternalStore((f) => { simSubs.add(f); return () => { simSubs.delete(f); }; }, () => sim);
/** Arrow keys held while the sim runs: forward −1…1, turn −1…1 (positive turns left). */
const held = { forward: 0, turn: 0 };
let raf = 0, last = 0, lastNotify = 0, lastSave = 0, mujoco: Mujoco | null = null;
/** The sim's pose of a robot (with tilt), or null when no sim is loaded. */
function simPose(id: string): Pose | null {
  const s = sim.session; if (!s) return null;
  const i = s.layout.robots.findIndex((r) => r.id === id); return i < 0 ? null : s.robotPose(i);
}
/** Copy the sim's robot poses into the shared list. Readers get them every frame; React and storage less often. */
function writeBack(now: number, force = false) {
  const s = sim.session; if (!s) return;
  robots = robots.map((r) => { const p = simPose(r.id); return p ? { ...r, x: p.x, z: p.z, heading: p.heading } : r; });
  if (force || now - lastSave > 2000) { lastSave = now; lastNotify = now; emit(); }
  else if (now - lastNotify > 66) { lastNotify = now; subs.forEach((f) => f()); }
}
function tick(now: number) {
  const s = sim.session; if (sim.status !== 'running' || !s) return;
  const dt = last ? (now - last) / 1000 : 0, frameMs = last ? now - last : 0; last = now;
  if (modelKey(robots) !== s.key) { // a robot was added or removed: rebuild, keeping where everything is
    const n = new SimSession(mujoco!, robots); n.copyParcels(s); s.dispose(); simSet({ session: n }); raf = requestAnimationFrame(tick); return;
  }
  s.layout.robots.forEach((r, i) => { const me = r.id === selected && driving; s.drive(i, me ? held.forward * 0.6 : 0, me ? held.turn * 1.5 : 0); });
  s.advance(dt, frameMs); writeBack(now);
  if (s.stats !== sim.stats) simSet({ stats: s.stats });
  raf = requestAnimationFrame(tick);
}
let driving = false;
const DRIVE_KEYS: Record<string, ['forward' | 'turn', number]> = {
  ArrowUp: ['forward', 1], w: ['forward', 1], W: ['forward', 1], ArrowDown: ['forward', -1], s: ['forward', -1], S: ['forward', -1],
  ArrowLeft: ['turn', 1], a: ['turn', 1], A: ['turn', 1], ArrowRight: ['turn', -1], d: ['turn', -1], D: ['turn', -1],
};
async function simPlay(toast: (msg: string) => void, t: (k: string, v?: Record<string, string | number>) => string) {
  if (sim.status === 'paused' && sim.session) {
    const s = sim.session; // robots moved by hand while paused start from where they were put
    s.layout.robots.forEach((lr, i) => { const r = robots.find((x) => x.id === lr.id), p = s.robotPose(i); if (r && p && Math.hypot(r.x - p.x, r.z - p.z) + Math.abs(r.heading - p.heading) > 1e-3) s.setRobotPose(i, r.x, r.z, r.heading); });
  } else {
    simSet({ status: 'loading' });
    try { mujoco = await loadMujoco(); sim.session?.dispose(); sim.session = new SimSession(mujoco, robots); }
    catch (e) { simSet({ status: 'idle', session: null }); toast(t("Physics couldn't start: {error}", { error: e instanceof Error ? e.message : String(e) })); return; }
    home = new Map(robots.map((r) => [r.id, { x: r.x, z: r.z, heading: r.heading }]));
    if (import.meta.env.DEV) (window as unknown as { koySim?: () => SimSession | null }).koySim = () => sim.session; // for measuring in the console
  }
  last = 0; simSet({ status: 'running' }); cancelAnimationFrame(raf); raf = requestAnimationFrame(tick);
}
function simPause() { cancelAnimationFrame(raf); writeBack(performance.now(), true); held.forward = held.turn = 0; simSet({ status: 'paused' }); }
function simReset() {
  cancelAnimationFrame(raf); sim.session?.dispose(); held.forward = held.turn = 0;
  if (home) robots = robots.map((r) => ({ ...r, ...(home!.get(r.id) ?? {}) }));
  home = null; simSet({ status: 'idle', session: null, stats: null }); emit();
}

const SENSOR_ORDER: VirtualSensor[] =['tof', 'camf', 'camd', 'lidar', 'imu', 'bump', 'enc'];
const css = (n: string) => getComputedStyle(document.documentElement).getPropertyValue(n).trim() || '#888';

export default function World({ mode }: { mode: 'world' | 'check' }) {
  const t = useT(); const ui = useUi(); const list = useStore(); const sel = useSelected(); const s = useSim();
  const [placing, setPlacing] = useState<VirtualBase | null>(null); const [drive, setDrive] = useState(false); const [focus, setFocus] = useState(false);
  const r = list.find((x) => x.id === sel) ?? null;
  const live = useRef({ placing, drive }); live.current = { placing, drive };
  // Keys: Esc cancels placing, then leaves focus; arrows / WASD drive the selected robot.
  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      if (e.key === 'Escape') { if (live.current.placing) setPlacing(null); else setFocus(false); return; }
      if (!live.current.drive || !selected || /INPUT|TEXTAREA|SELECT/.test((document.activeElement as HTMLElement | null)?.tagName ?? '')) return;
      const me = robots.find((x) => x.id === selected); if (!me) return;
      if (sim.status === 'running') { // the physics drives the wheels: hold a key to drive
        const k = DRIVE_KEYS[e.key]; if (!k) return; e.preventDefault(); held[k[0]] = k[1]; return;
      }
      let f = 0, turn = 0;
      if (['ArrowUp', 'w', 'W'].includes(e.key)) f = 0.1; else if (['ArrowDown', 's', 'S'].includes(e.key)) f = -0.08;
      else if (['ArrowLeft', 'a', 'A'].includes(e.key)) turn = 0.14; else if (['ArrowRight', 'd', 'D'].includes(e.key)) turn = -0.14; else return;
      e.preventDefault(); const h = me.heading + turn;
      if (!f) return update(me.id, (x) => ({ ...x, heading: h }));
      const nx = me.x + Math.cos(h) * f, nz = me.z - Math.sin(h) * f, edge = (Math.sign(f) * me.lengthM) / 2;
      if (bayBlocked(nx + Math.cos(h) * edge, nz - Math.sin(h) * edge)) { ui.toast(me.sensors.some((s) => s.type === 'bump') ? t('Bumper hit: virtual motors off') : t('Collision: a bumper or ToF would have caught this'), 'info'); return update(me.id, (x) => ({ ...x, heading: h })); }
      update(me.id, (x) => ({ ...x, heading: h, x: nx, z: nz }));
    };
    const up = (e: KeyboardEvent) => { const k = DRIVE_KEYS[e.key]; if (k && held[k[0]] === k[1]) held[k[0]] = 0; };
    window.addEventListener('keydown', k); window.addEventListener('keyup', up);
    return () => { window.removeEventListener('keydown', k); window.removeEventListener('keyup', up); };
  }, []);
  useEffect(() => { driving = drive; if (!drive) held.forward = held.turn = 0; }, [drive]);
  const place = (x: number, z: number) => {
    if (!placing) return false;
    if (bayBlocked(x, z)) { ui.toast(t('That spot is taken: pick open floor'), 'info'); return true; }
    addVirtualRobot(baseRobot(placing), [x, z]); setPlacing(null); return true;
  };
  const saveRobot = async (me: VirtualRobot) => {
    const res = await ui.guard(() => api.put<{ written: string[] }>(`/robotics/robots/${encodeURIComponent(me.id)}`, { robot: virtualRobotEntry(me) }));
    if (res) { robotsSaved(); ui.toast(t('Saved {files}. Review them in Source Control.', { files: res.written.join(', ') }), 'ok'); }
  };

  return (
    <div className={`main-scroll robo ${focus ? 'robo-world-full' : ''}`}>
      <div className="robo-palette">
        <span className="panel-sub" style={{ margin: 0 }}>{t('Add a robot')}</span>
        {(Object.keys(VIRTUAL_BASES) as VirtualBase[]).map((b) => <button key={b} className={`btn sm ${placing === b ? 'primary' : ''}`} onClick={() => setPlacing(placing === b ? null : b)}>+ {t(BASE_TEXT[b])}</button>)}
        <span className="small muted">{placing ? t('Click open floor to place it · Esc cancels') : t('Click a robot to select it · drag to move it')}</span>
        <span style={{ flex: 1 }} />
        {s.status === 'running'
          ? <button className="btn sm" onClick={simPause}><IconPlayerPause size={13} /> {t('Pause')}</button>
          : <button className="btn sm primary" disabled={s.status === 'loading'} onClick={() => void simPlay((m) => ui.toast(m, 'error'), t)}><IconPlayerPlay size={13} /> {s.status === 'loading' ? t('Loading physics…') : s.status === 'paused' ? t('Resume') : t('Run sim')}</button>}
        {s.status !== 'idle' && s.status !== 'loading' && <button className="btn sm" onClick={simReset}><IconRotate size={13} /> {t('Reset sim')}</button>}
      </div>
      <div className="robo-view robo-world">
        {mode === 'world' ? <World3D robots={list} selected={sel} onPlace={place} /> : <Check2D robots={list} selected={sel} placing={placing} onPlace={place} />}
        <button className="btn sm robo-focus-btn" onClick={() => setFocus(!focus)}>{focus ? <><IconArrowsMinimize size={13} /> {t('Exit focus')}</> : <><IconArrowsMaximize size={13} /> {t('Focus')}</>}</button>
        <div className="robo-hint small">{t('Virtual: nothing real moves')}{mode === 'world' ? ` · ${t('Drag to orbit · scroll to zoom')}` : ''}{s.stats && s.status !== 'idle' ? ` · ${t('{steps} physics steps/s · {ms} ms a frame', { steps: Math.round(s.stats.stepsPerSec), ms: s.stats.frameMs.toFixed(1) })}` : ''}</div>
        {r && <RobotCard r={r} drive={drive} onDrive={() => setDrive(!drive)} onSave={() => void saveRobot(r)} />}
      </div>
    </div>);
}

function RobotCard({ r, drive, onDrive, onSave }: { r: VirtualRobot; drive: boolean; onDrive(): void; onSave(): void }) {
  const t = useT(); const have = new Set(r.sensors.map((s) => s.type));
  return (
    <div className="robo-card" role="dialog" aria-label={r.id}>
      <div className="row"><b className="mono" style={{ flex: 1 }}>{r.id}</b><span className="pill">{t(BASE_TEXT[r.base])}</span><button className="icon-btn" aria-label={t('Close')} onClick={() => select(null)}><IconX size={14} /></button></div>
      <div className="panel-sub">{t('Sensors')}</div>
      {r.sensors.map((s, i) => { const v = sensorReading(r, s); const spec = VIRTUAL_SENSORS[s.type]; return (
        <div key={i} className="robo-sensor"><span style={{ flex: 1 }}>{t(SENSOR_TEXT[s.type])}</span>
          {v !== undefined && <b className={`mono ${v < spec.rangeM! - 0.05 ? 'near' : ''}`}>{v.toFixed(2)} m</b>}
          {spec.fovDeg && spec.fovDeg < 360 && <input type="range" min={-180} max={180} step={15} value={s.aimDeg} aria-label={t('Aim')} onChange={(e) => update(r.id, (x) => ({ ...x, sensors: x.sensors.map((y, j) => (j === i ? { ...y, aimDeg: +e.target.value } : y)) }))} />}
          <button className="icon-btn" aria-label={t('Remove')} onClick={() => update(r.id, (x) => ({ ...x, sensors: x.sensors.filter((_, j) => j !== i) }))}><IconX size={12} /></button></div>); })}
      <div className="panel-sub">{t('Add a sensor')}</div>
      <div className="robo-chips">{SENSOR_ORDER.filter((k) => !have.has(k) || k === 'tof' || k === 'camf').map((k) => <button key={k} className="chip" onClick={() => update(r.id, (x) => ({ ...x, sensors: [...x.sensors, { type: k, aimDeg: 0 }] }))}>+ {t(SENSOR_TEXT[k])}</button>)}</div>
      <div className="row" style={{ gap: 6, marginTop: 6 }}>
        <button className={`btn sm ${drive ? 'primary' : ''}`} onClick={onDrive}>{drive ? t('Stop driving') : t('Drive with arrow keys')}</button>
        <button className="btn sm" onClick={onSave}>{t('Save to robot.yaml')}</button>
        <button className="btn sm" onClick={() => { robots = robots.filter((x) => x.id !== r.id); selected = null; emit(); }}>{t('Remove')}</button>
      </div>
    </div>);
}

/** The bay in 3D. Clicks select robots (or place one); dragging orbits. */
function World3D({ robots: list, selected: sel, onPlace }: { robots: VirtualRobot[]; selected: string | null; onPlace(x: number, z: number): boolean }) {
  const host = useRef<HTMLDivElement>(null); const live = useRef({ list, sel, onPlace }); live.current = { list, sel, onPlace };
  useEffect(() => {
    const el = host.current!; const W = el.clientWidth, H = el.clientHeight;
    const ren = new THREE.WebGLRenderer({ antialias: true }); ren.setPixelRatio(Math.min(2, devicePixelRatio)); ren.setSize(W, H); el.prepend(ren.domElement);
    const scene = new THREE.Scene(); scene.background = new THREE.Color(css('--surface-2'));
    const cam = new THREE.PerspectiveCamera(45, W / H, 0.05, 200);
    scene.add(new THREE.HemisphereLight(0xffffff, 0x444444, 0.85)); const sun = new THREE.DirectionalLight(0xffffff, 0.6); sun.position.set(5, 12, 6); scene.add(sun);
    const col = (n: string) => new THREE.Color(css(n)); const mat = (n: string, o?: number) => new THREE.MeshStandardMaterial({ color: col(n), roughness: 0.85, transparent: o !== undefined, opacity: o ?? 1 });
    const box = (w: number, h: number, d: number, m: THREE.Material, x: number, y: number, z: number, g: THREE.Object3D) => { const b = new THREE.Mesh(new THREE.BoxGeometry(w, h, d), m); b.position.set(x, y, z); g.add(b); return b; };
    const [BW, BD] = SAMPLE_BAY.sizeM; const floor = new THREE.Mesh(new THREE.PlaneGeometry(BW, BD), mat('--surface-3')); floor.rotation.x = -Math.PI / 2; scene.add(floor);
    for (const [x, z, w, d] of [[0, -BD / 2, BW, 0.05], [0, BD / 2, BW, 0.05], [-BW / 2, 0, 0.05, BD], [BW / 2, 0, 0.05, BD]] as const) box(w, 0.6, d, mat('--text-muted', 0.35), x, 0.3, z, scene);
    SAMPLE_BAY.obstacles.forEach((o, i) => { if (i < 4) { for (const y of [0.05, 0.75, 1.45]) box(o.w, 0.06, o.d, mat('--text-muted'), o.x, y, o.z, scene); for (const [a, b] of [[-1, -1], [1, -1], [-1, 1], [1, 1]] as const) box(0.06, 1.5, 0.06, mat('--text-secondary'), o.x + (a * (o.w - 0.1)) / 2, 0.75, o.z + (b * (o.d - 0.1)) / 2, scene); } else { box(o.w, 0.14, o.d, mat('--warning'), o.x, 0.07, o.z, scene); box(o.w - 0.2, 0.6, o.d - 0.1, mat('--surface-1'), o.x, 0.44, o.z, scene); } });
    for (let x = -9; x <= 9; x += 1.5) for (let z = -4.5; z <= 4.5; z += 1.5) { const tg = new THREE.Mesh(new THREE.PlaneGeometry(0.22, 0.22), mat('--text-primary')); tg.rotation.x = -Math.PI / 2; tg.position.set(x, 0.006, z); scene.add(tg); }
    const zone = (zn: { x: number; z: number; w: number; d: number }, c: string, o: number) => { const m = new THREE.Mesh(new THREE.PlaneGeometry(zn.w, zn.d), mat(c, o)); m.rotation.x = -Math.PI / 2; m.position.set(zn.x, 0.012, zn.z); scene.add(m); };
    zone(SAMPLE_BAY.slowZone, '--danger', 0.22); zone(SAMPLE_BAY.noGo, '--danger', 0.35); zone(SAMPLE_BAY.dock, '--success', 0.45);
    scene.add(new THREE.Line(new THREE.BufferGeometry().setFromPoints(SAMPLE_BAY.route.map(([x, z]) => new THREE.Vector3(x, 0.03, z))), new THREE.LineBasicMaterial({ color: col('--accent') })));
    const robotsG = new THREE.Group(); scene.add(robotsG); let key = '';
    // Loose parcels: only the physics moves them, so they stand still until the sim runs.
    const parcels = PARCELS.map((p) => { const m = box(p.size[0], p.size[1], p.size[2], mat('--warning'), p.x, p.y + p.size[1] / 2, p.z, scene); return m; });
    void loadMujoco().catch(() => { /* reported when Run sim is pressed */ }); // fetch the engine while the view opens
    const q = new THREE.Quaternion();
    /** MuJoCo's quaternion (w x y z, z up) as the view's (y up): a MuJoCo axis (a, b, c) is the view's (a, c, −b). */
    const setPose = (o: THREE.Object3D, p: Pose) => { o.position.set(p.x, p.y, p.z); o.quaternion.copy(q.set(p.quat[1], p.quat[3], -p.quat[2], p.quat[0])); };
    const build = () => {
      robotsG.clear();
      for (const r of live.current.list) {
        const g = new THREE.Group(); g.userData.vr = r.id; g.position.set(r.x, 0, r.z); g.rotation.y = r.heading;
        box(r.lengthM, 0.22, r.widthM, mat(r.base === 'four-wheel' ? '--warning' : r.base === 'arm' ? '--success' : '--accent'), 0, 0.17, 0, g);
        if (r.base === 'arm') { box(0.05, 0.55, 0.05, mat('--text-secondary'), 0, 0.55, 0, g); box(0.4, 0.05, 0.05, mat('--text-secondary'), 0.18, 0.82, 0, g); }
        const enc = r.sensors.some((s) => s.type === 'enc');
        for (const [a, b] of [[-1, 1], [1, 1], [-1, -1], [1, -1]] as const) { const w = new THREE.Mesh(new THREE.CylinderGeometry(0.08, 0.08, 0.05, 14), mat(enc ? '--success' : '--text-primary')); w.rotation.x = Math.PI / 2; w.position.set((a * r.lengthM) / 3, 0.08, b * (r.widthM / 2 + 0.03)); g.add(w); }
        if (r.id === live.current.sel) { const R = Math.max(r.lengthM, r.widthM) * 0.8; const ring = new THREE.Mesh(new THREE.RingGeometry(R, R + 0.05, 48), new THREE.MeshBasicMaterial({ color: col('--accent'), side: THREE.DoubleSide })); ring.rotation.x = -Math.PI / 2; ring.position.y = 0.02; g.add(ring); }
        for (const s of r.sensors) {
          const spec = VIRTUAL_SENSORS[s.type];
          if (s.type === 'tof' || s.type === 'camf') { const near = (sensorReading(r, s) ?? 9) < spec.rangeM! - 0.05; const h = new THREE.Group(); const c = new THREE.Mesh(new THREE.ConeGeometry(Math.tan((spec.fovDeg! * Math.PI) / 360) * spec.rangeM!, spec.rangeM!, s.type === 'tof' ? 20 : 4, 1, true), new THREE.MeshBasicMaterial({ color: col(near ? '--danger' : s.type === 'tof' ? '--warning' : '--accent'), transparent: true, opacity: 0.2, side: THREE.DoubleSide, depthWrite: false })); c.rotation.z = Math.PI / 2; c.position.x = r.lengthM / 2 + spec.rangeM! / 2; h.add(c); h.rotation.y = (s.aimDeg * Math.PI) / 180; h.position.y = 0.24; g.add(h); }
          else if (s.type === 'camd') { const m = new THREE.Mesh(new THREE.PlaneGeometry(0.35, 0.26), new THREE.MeshBasicMaterial({ color: col('--success'), transparent: true, opacity: 0.55 })); m.rotation.x = -Math.PI / 2; m.position.set(r.lengthM / 4, 0.015, 0); g.add(m); }
          else if (s.type === 'lidar') { box(0.14, 0.08, 0.14, mat('--text-primary'), 0, 0.33, 0, g); const m = new THREE.Mesh(new THREE.RingGeometry(spec.rangeM! - 0.03, spec.rangeM!, 72), new THREE.MeshBasicMaterial({ color: col('--text-muted'), transparent: true, opacity: 0.6, side: THREE.DoubleSide })); m.rotation.x = -Math.PI / 2; m.position.y = 0.03; g.add(m); }
          else if (s.type === 'imu') box(0.09, 0.04, 0.09, mat('--warning'), 0, 0.3, 0, g);
          else if (s.type === 'bump') box(0.04, 0.09, r.widthM + 0.08, mat('--danger'), r.lengthM / 2 + 0.03, 0.1, 0, g);
        }
        robotsG.add(g);
      }
    };
    const orbit = { th: 0.7, ph: 0.95, rad: 19 };
    const cv = ren.domElement; let down: [number, number] | null = null, drag: [number, number] | null = null; cv.style.cursor = 'grab';
    cv.addEventListener('pointerdown', (e) => { down = drag = [e.clientX, e.clientY]; });
    cv.addEventListener('pointermove', (e) => { if (!drag) return; orbit.th -= (e.clientX - drag[0]) * 0.008; orbit.ph = Math.max(0.25, Math.min(1.45, orbit.ph - (e.clientY - drag[1]) * 0.006)); drag = [e.clientX, e.clientY]; });
    cv.addEventListener('pointerup', (e) => {
      const click = down && Math.hypot(e.clientX - down[0], e.clientY - down[1]) < 5; drag = null; down = null; if (!click) return;
      const b = cv.getBoundingClientRect(); const rc = new THREE.Raycaster(); rc.setFromCamera(new THREE.Vector2(((e.clientX - b.left) / b.width) * 2 - 1, -((e.clientY - b.top) / b.height) * 2 + 1), cam);
      const pt = new THREE.Vector3(); const onFloor = rc.ray.intersectPlane(new THREE.Plane(new THREE.Vector3(0, 1, 0), 0), pt);
      if (onFloor && live.current.onPlace(pt.x, pt.z)) return;
      const hit = rc.intersectObjects(robotsG.children, true)[0]; let o: THREE.Object3D | null = hit?.object ?? null;
      while (o && o.userData.vr === undefined) o = o.parent;
      select((o?.userData.vr as string | undefined) ?? null);
    });
    cv.addEventListener('wheel', (e) => { e.preventDefault(); orbit.rad = Math.max(5, Math.min(35, orbit.rad * (1 + e.deltaY * 0.001))); }, { passive: false });
    const ro = new ResizeObserver(() => { const w = el.clientWidth, h = el.clientHeight; if (w && h) { ren.setSize(w, h); cam.aspect = w / h; cam.updateProjectionMatrix(); } }); ro.observe(el);
    let raf = 0;
    const loop = () => {
      // Rebuild the meshes only when what they show changes: robots, sensors, the selection, a ToF turning red. Poses are
      // set every frame below, from the physics while it is loaded.
      const near = robots.flatMap((r) => r.sensors.map((x) => (sensorReading(r, x) ?? 9) < (VIRTUAL_SENSORS[x.type].rangeM ?? 0) - 0.05));
      const k = JSON.stringify([live.current.list.map((r) => ({ ...r, x: 0, z: 0, heading: 0 })), live.current.sel, near]); if (k !== key) { key = k; build(); }
      for (const g of robotsG.children) {
        const id = g.userData.vr as string, p = simPose(id), r = robots.find((x) => x.id === id);
        if (p) setPose(g, p); else if (r) { g.position.set(r.x, 0, r.z); g.quaternion.setFromEuler(new THREE.Euler(0, r.heading, 0)); }
      }
      parcels.forEach((m, i) => { const p = sim.session?.parcelPose(i), h = PARCELS[i]!; if (p) setPose(m, p); else { m.position.set(h.x, h.y + h.size[1] / 2, h.z); m.quaternion.identity(); } });
      cam.position.set(orbit.rad * Math.sin(orbit.ph) * Math.sin(orbit.th), orbit.rad * Math.cos(orbit.ph), orbit.rad * Math.sin(orbit.ph) * Math.cos(orbit.th)); cam.lookAt(0, 0, 0);
      ren.render(scene, cam); raf = requestAnimationFrame(loop);
    };
    loop();
    return () => { cancelAnimationFrame(raf); ro.disconnect(); ren.dispose(); cv.remove(); };
  }, []);
  return <div ref={host} className="robo-canvas" />;
}

/** The same bay from above: sensor coverage with what blocks it. Drag a robot to move it; a click selects it. */
function Check2D({ robots: list, selected: sel, placing, onPlace }: { robots: VirtualRobot[]; selected: string | null; placing: VirtualBase | null; onPlace(x: number, z: number): boolean }) {
  const t = useT(); const cvRef = useRef<HTMLCanvasElement>(null); const live = useRef({ list, sel, placing, onPlace }); live.current = { list, sel, placing, onPlace };
  useEffect(() => {
    const cv = cvRef.current!, g = cv.getContext('2d')!, W = cv.width, H = cv.height, k = 30, ox = 20, oy = 30;
    const X = (x: number) => ox + (x + 10) * k, Y = (z: number) => oy + (z + 6) * k;
    const toW = (e: PointerEvent): [number, number] => { const b = cv.getBoundingClientRect(); return [(((e.clientX - b.left) * W) / b.width - ox) / k - 10, (((e.clientY - b.top) * H) / b.height - oy) / k - 6]; };
    let mouse: [number, number] | null = null, dragging: VirtualRobot | null = null, moved = false;
    const pick = ([x, z]: [number, number]) => [...live.current.list].reverse().find((r) => Math.hypot(x - r.x, z - r.z) < Math.max(r.lengthM, r.widthM) * 0.7);
    const bot = (r: Pick<VirtualRobot, 'x' | 'z' | 'heading' | 'lengthM' | 'widthM' | 'base' | 'sensors'> & { id?: string }, ghost = false) => {
      g.save(); g.translate(X(r.x), Y(r.z)); g.rotate(-r.heading); g.globalAlpha = ghost ? 0.45 : 1;
      g.fillStyle = css(r.base === 'four-wheel' ? '--warning' : r.base === 'arm' ? '--success' : '--accent'); g.fillRect((-r.lengthM * k) / 2, (-r.widthM * k) / 2, r.lengthM * k, r.widthM * k);
      if (!ghost && r.sensors.some((s) => s.type === 'bump')) { g.fillStyle = css('--danger'); g.fillRect((r.lengthM * k) / 2, (-r.widthM * k) / 2, 3, r.widthM * k); }
      if (!ghost && r.id === live.current.sel) { g.strokeStyle = css('--accent'); g.lineWidth = 2; g.strokeRect((-r.lengthM * k) / 2 - 4, (-r.widthM * k) / 2 - 4, r.lengthM * k + 8, r.widthM * k + 8); }
      g.restore(); g.globalAlpha = 1;
      if (!ghost && r.id) { g.fillStyle = css('--text-secondary'); g.font = '10px monospace'; g.fillText(r.id, X(r.x) - 14, Y(r.z) + (r.widthM * k) / 2 + 13); }
    };
    let raf = 0;
    const frame = () => {
      g.clearRect(0, 0, W, H); g.fillStyle = css('--surface-3'); g.fillRect(X(-10), Y(-6), 20 * k, 12 * k);
      g.fillStyle = css('--text-muted'); for (let x = -9; x <= 9; x += 1.5) for (let z = -4.5; z <= 4.5; z += 1.5) g.fillRect(X(x) - 2, Y(z) - 2, 4, 4);
      const zone = (zn: { x: number; z: number; w: number; d: number }, c: string, o: number) => { g.globalAlpha = o; g.fillStyle = css(c); g.fillRect(X(zn.x - zn.w / 2), Y(zn.z - zn.d / 2), zn.w * k, zn.d * k); g.globalAlpha = 1; };
      zone(SAMPLE_BAY.slowZone, '--danger', 0.25); zone(SAMPLE_BAY.noGo, '--danger', 0.25); zone(SAMPLE_BAY.dock, '--success', 0.45);
      SAMPLE_BAY.obstacles.forEach((o, i) => { g.fillStyle = css(i < 4 ? '--text-secondary' : '--warning'); g.fillRect(X(o.x - o.w / 2), Y(o.z - o.d / 2), o.w * k, o.d * k); });
      g.strokeStyle = css('--border-strong'); g.lineWidth = 2; g.strokeRect(X(-10), Y(-6), 20 * k, 12 * k);
      g.strokeStyle = css('--accent'); g.lineWidth = 1.5; g.setLineDash([4, 4]); g.beginPath(); SAMPLE_BAY.route.forEach(([x, z], i) => (i ? g.lineTo(X(x), Y(z)) : g.moveTo(X(x), Y(z)))); g.stroke(); g.setLineDash([]);
      for (const r of live.current.list) for (const s of r.sensors) {
        const spec = VIRTUAL_SENSORS[s.type]; if (!spec.rangeM) continue;
        g.beginPath(); if (spec.fovDeg! < 360) g.moveTo(X(r.x), Y(r.z));
        sensorAngles(r, s).forEach((a, i) => { const d = rayDistance(r.x, r.z, a, spec.rangeM!), px = X(r.x + Math.cos(a) * d), py = Y(r.z - Math.sin(a) * d); if (i || spec.fovDeg! < 360) g.lineTo(px, py); else g.moveTo(px, py); });
        g.closePath(); const near = s.type !== 'lidar' && (sensorReading(r, s) ?? 9) < spec.rangeM! - 0.05; g.globalAlpha = 0.2; g.fillStyle = css(near ? '--danger' : s.type === 'tof' ? '--warning' : s.type === 'camf' ? '--accent' : '--text-muted'); g.fill(); g.globalAlpha = 1;
      }
      for (const r of live.current.list) bot(r);
      const pl = live.current.placing; if (pl && mouse) bot({ x: mouse[0], z: mouse[1], heading: 0, base: pl, ...VIRTUAL_BASES[pl], sensors: [] }, true);
      raf = requestAnimationFrame(frame);
    };
    cv.addEventListener('pointermove', (e) => { mouse = toW(e); if (dragging) { const [x, z] = mouse; if (!bayBlocked(x, z)) { if (Math.hypot(x - dragging.x, z - dragging.z) > 0.02) moved = true; const id = dragging.id; update(id, (r) => ({ ...r, x, z })); dragging = robots.find((r) => r.id === id) ?? null; } } cv.style.cursor = live.current.placing ? 'crosshair' : pick(mouse) ? 'grab' : 'default'; });
    cv.addEventListener('pointerleave', () => { mouse = null; });
    cv.addEventListener('pointerdown', (e) => { const w = toW(e); if (live.current.onPlace(w[0], w[1])) return; const r = pick(w); if (r) { dragging = r; moved = false; } else select(null); });
    cv.addEventListener('pointerup', () => { if (dragging && !moved && live.current.sel !== dragging.id) select(dragging.id); dragging = null; });
    frame(); return () => cancelAnimationFrame(raf);
  }, []);
  return <div className="robo-canvas robo-2d"><canvas ref={cvRef} width={640} height={420} aria-label={t("2D check")} /></div>;
}
