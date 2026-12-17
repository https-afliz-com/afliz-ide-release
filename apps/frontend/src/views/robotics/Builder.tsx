// The robot builder (KOY Pro): parts by drag and drop or by goal, assembled in 3D with a suggested spot for each part.
// Dragging moves a part anywhere on the deck; a click selects it and opens its card. Checks and estimates come from the
// shared model (@koy/shared robotics). Saving writes robot.yaml and bom/<id>.csv for review in Source Control.
import { useEffect, useMemo, useRef, useState } from 'react';
import * as THREE from 'three';
import { IconArrowsMaximize, IconArrowsMinimize, IconX } from '@tabler/icons-react';
import {
  DECK_LIMITS, MOVABLE, REQUIRED_SLOTS, ROBOT_PARTS, bomCsv, emptyBuild, evaluate, footprint, geometry, mountOf, mountSpots,
  parseGoal, partById, robotEntry, search, virtualFromBuild, type Build, type Evaluation, type Objective, type SlotKey,
} from '@koy/shared';
import { api } from '../../api/client';
import { useUi } from '../../state';
import { tk, useT } from '../../i18n';
import type { RoboticsRequest } from '../roboticsRequest';
import { robotsSaved, setRoboticsTab } from '../roboticsRequest';
import { MATERIAL_NOTE, MOUNT_TEXT, SLOT_TEXT, checkText } from './text';
import { addVirtualRobot } from './World';

const GROUPS: [string, SlotKey[]][] = [[tk('Frame and drive'), ['frame', 'motor', 'wheel', 'driver']], [tk('Power'), ['battery', 'buck']], [tk('Brain'), ['brain']], [tk('Safety'), ['estop', 'bump']], [tk('Sensors'), ['front', 'down', 'imu', 'extra']]];
const OBJECTIVES: [Objective, string][] = [['cost', tk('Lowest cost')], ['weight', tk('Lightest')], ['runtime', tk('Longest runtime')]];
const css = (n: string) => getComputedStyle(document.documentElement).getPropertyValue(n).trim() || '#888';
const cm = (m: number) => Math.round(m * 100);

interface Saved { build: Build; goal: string; objective: Objective; variants: { name: string; build: Build; goal: string }[] }
const storeKey = (p?: string) => `koy.robotics.builder.${p ?? 'none'}`;
function load(p?: string): Saved | null { try { const v = localStorage.getItem(storeKey(p)); return v ? JSON.parse(v) as Saved : null; } catch { return null; } }
function save(p: string | undefined, s: Saved) { try { localStorage.setItem(storeKey(p), JSON.stringify(s)); } catch { /* private window */ } }

export default function Builder({ request }: { request: RoboticsRequest | null }) {
  const ui = useUi(); const t = useT(); const pid = ui.project?.id;
  const first = useMemo(() => load(pid), [pid]);
  const [build, setBuild] = useState<Build>(first?.build ?? { ...emptyBuild(), parts: { frame: 'f_ply', motor: 'm_12', wheel: 'w_65', driver: 'd_l298', battery: 'b_12', brain: 'c_s3', front: 's_tof' } });
  const [goalText, setGoalText] = useState(first?.goal ?? 'Carry 20 kg totes between racks for 6 hours indoors at 0.5 m/s');
  const [objective, setObjective] = useState<Objective>(first?.objective ?? 'cost');
  const [variants, setVariants] = useState(first?.variants ?? []);
  const [sel, setSel] = useState<SlotKey | null>(null);
  const [focus, setFocus] = useState(false);
  const goal = useMemo(() => parseGoal(goalText), [goalText]);
  const ev = useMemo(() => evaluate(build, goal), [build, goal]);
  useEffect(() => save(pid, { build, goal: goalText, objective, variants }), [pid, build, goalText, objective, variants]);
  // /robot build <goal> from the chat
  useEffect(() => { if (request?.view === 'builder' && request.goal) { setGoalText(request.goal); setBuild((b) => search(b, parseGoal(request.goal!), objective, 'all')); } }, [request?.n]);
  useEffect(() => { if (!focus) return; const k = (e: KeyboardEvent) => { if (e.key === 'Escape') setFocus(false); }; window.addEventListener('keydown', k); return () => window.removeEventListener('keydown', k); }, [focus]);

  const put = (slot: SlotKey, id: string | undefined) => setBuild((b) => {
    const parts = { ...b.parts }; if (id) parts[slot] = id; else delete parts[slot];
    if (id && partById(id)?.hub) delete parts.wheel;
    return { ...b, parts };
  });
  const fit = (id: string) => { const p = partById(id)!; put(p.slot, id); setSel(p.slot); };
  const moveTo = (slot: SlotKey, at: [number, number, number] | null) => setBuild((b) => { const positions = { ...b.positions }; if (at) positions[slot] = at; else delete positions[slot]; return { ...b, positions }; });
  const snap = (slot: SlotKey, spot: string) => setBuild((b) => { const positions = { ...b.positions }; delete positions[slot]; return { ...b, mounts: { ...b.mounts, [slot]: spot }, positions }; });
  const setDeck = (k: 'lengthM' | 'widthM', v: number) => setBuild((b) => ({ ...b, deck: { ...b.deck, [k]: v } }));

  const doSave = async () => {
    const id = (await ui.ask({ title: t('Save to robot.yaml'), message: t('Robot id (lowercase letters, digits and -)'), value: `build-${String.fromCharCode(97 + variants.length)}` }))?.trim();
    if (!id) return;
    const r = await ui.guard(() => api.put<{ written: string[] }>(`/robotics/robots/${encodeURIComponent(id)}`, { robot: robotEntry(build), bom: bomCsv(build) }));
    if (r) { robotsSaved(); ui.toast(t('Saved {files}. Review them in Source Control.', { files: r.written.join(', ') }), 'ok'); }
  };
  const testIn3D = () => { addVirtualRobot(virtualFromBuild(`build-${String.fromCharCode(97 + variants.length)}`, build)); setRoboticsTab('world'); };

  const first0 = ev.checks[0];
  return (
    <div className="main-scroll robo">
      <div className="robo-goal">
        <label className="sr-only" htmlFor="robo-goal">{t('What is it for?')}</label>
        <input id="robo-goal" value={goalText} onChange={(e) => setGoalText(e.target.value)} placeholder={t('What is it for?')} />
        <select aria-label={t('Optimise for')} value={objective} onChange={(e) => setObjective(e.target.value as Objective)}>{OBJECTIVES.map(([k, l]) => <option key={k} value={k}>{t(l)}</option>)}</select>
        <button className="btn" onClick={() => setBuild((b) => search(b, goal, objective, 'gaps'))}>{t('Fill the gaps')}</button>
        <button className="btn primary" onClick={() => setBuild((b) => search(b, goal, objective, 'all'))}>{t('Build for this goal')}</button>
      </div>
      <div className="robo-goal-tags small">
        {[`${goal.payloadKg} kg`, `${goal.hours} h`, `${goal.speedMps} m/s`, goal.outdoor ? t('outdoor') : t('indoor')].concat(goal.floorTags ? [t('floor tags')] : []).concat(goal.mapping ? [t('mapping')] : []).map((x) => <span key={x} className="pill">{x}</span>)}
        <span className="muted">{t('sample prices')}</span>
      </div>

      <div className="robo-builder">
        <aside className="robo-lib" aria-label={t('Parts')}>
          {sel ? <div className="row" style={{ justifyContent: 'space-between' }}><b className="small">{t('For {slot}', { slot: t(SLOT_TEXT[sel]) })}</b><button className="btn sm" onClick={() => setSel(null)}>{t('All parts')}</button></div>
            : <div className="small muted">{t('Click a part on the robot, or a marked spot, to see only what fits.')}</div>}
          {GROUPS.filter(([, ks]) => !sel || ks.includes(sel)).map(([g, ks]) => <div key={g}>
            <div className="panel-sub">{t(g)}</div>
            {ROBOT_PARTS.filter((p) => ks.includes(p.slot) && (!sel || p.slot === sel)).map((p) =>
              <button key={p.id} className={`robo-part ${build.parts[p.slot] === p.id ? 'used' : ''}`} draggable onDragStart={(e) => e.dataTransfer.setData('text/koy-part', p.id)} onClick={() => fit(p.id)} title={t('Drag onto the robot, or click to fit')}>
                <span>{p.name}</span><span className="mono muted">${p.costUsd} · {p.kg} kg</span></button>)}
          </div>)}
        </aside>
        <div className={`robo-view ${focus ? 'robo-full' : ''}`} onDragOver={(e) => e.preventDefault()} onDrop={(e) => { const id = e.dataTransfer.getData('text/koy-part'); if (id) { e.preventDefault(); fit(id); } }}>
          <Assembly build={build} ev={ev} goalTags={goal.floorTags} selected={sel} onSelect={setSel} onMove={moveTo} />
          <button className="btn sm robo-focus-btn" onClick={() => setFocus(!focus)}>{focus ? <><IconArrowsMinimize size={13} /> {t('Exit focus')}</> : <><IconArrowsMaximize size={13} /> {t('Focus')}</>}</button>
          <div className="robo-hint small">{t('Drag to orbit · scroll to zoom')}{focus ? ` · ${t('Esc exits focus')}` : ''}</div>
          {sel && <PartCard build={build} slot={sel} onClose={() => setSel(null)} onFit={fit} onRemove={() => { put(sel, undefined); }} onSnap={snap} onMove={moveTo} onDeck={setDeck} />}
        </div>
      </div>

      <div className="robo-tiles">
        <Tile label={t('Cost · weight')} value={`$${ev.costUsd} · ${ev.kg.toFixed(0)} kg`} />
        <Tile label={t('Payload vs goal')} value={`${Math.round(ev.payloadKg)} / ${goal.payloadKg} kg`} cls={ev.payloadKg >= goal.payloadKg ? 'ok' : 'bad'} />
        <Tile label={t('Runtime vs goal')} value={`${ev.runtimeH.toFixed(1)} / ${goal.hours} h`} cls={ev.runtimeH >= goal.hours ? 'ok' : 'warn'} />
        <Tile label={t('Speed vs goal')} value={`${ev.speedMps.toFixed(2)} / ${goal.speedMps} m/s`} cls={ev.speedMps >= goal.speedMps * 0.95 ? 'ok' : 'warn'} />
        <Tile label={t('Checks')} value={ev.fails ? t('{n} fail', { n: ev.fails }) : ev.warns ? t('{n} warn', { n: ev.warns }) : t('all pass')} cls={ev.fails ? 'bad' : ev.warns ? 'warn' : 'ok'} />
      </div>
      <div className={`robo-next ${!first0 ? 'ok' : first0.level === 'fail' ? 'bad' : ''}`}>
        <b>{first0 ? t('Fix next:') : t('Ready:')}</b><span style={{ flex: 1 }}>{first0 ? checkText(t, first0) : t('Every part fits and the goal is met.')}</span>
        <button className={`btn sm ${first0 ? '' : 'primary'}`} onClick={testIn3D}>{t('Test in the 3D world')}</button>
      </div>
      {ev.checks.length > 1 && <details className="robo-more"><summary>{t('All {n} checks', { n: ev.checks.length })}</summary>
        <div className="robo-checks">{ev.checks.map((c, i) => <div key={i}><span className={`pill ${c.level === 'fail' ? 'danger' : 'warn'}`}>{c.level === 'fail' ? t('fail') : t('warn')}</span><span>{checkText(t, c)}</span></div>)}</div></details>}
      <details className="robo-more"><summary>{t('Try frame materials')}</summary>
        <table className="robo-table"><thead><tr><th>{t('Material')}</th><th>{t('Cost')}</th><th>{t('Weight')}</th><th>{t('Payload')}</th><th>{t('Runtime')}</th><th /></tr></thead><tbody>
          {ROBOT_PARTS.filter((p) => p.slot === 'frame').map((f) => { const m = evaluate({ ...build, parts: { ...build.parts, frame: f.id } }, goal); return (
            <tr key={f.id}><td>{f.name}<div className="small muted">{t(MATERIAL_NOTE[f.material!]!)}</div></td><td className="mono">${m.costUsd}</td><td className="mono">{m.kg.toFixed(1)}</td>
              <td className="mono">{Math.round(m.payloadKg)}</td><td className="mono">{m.runtimeH.toFixed(1)} h</td>
              <td>{build.parts.frame === f.id ? <span className="pill">{t('in use')}</span> : <button className="btn sm" onClick={() => put('frame', f.id)}>{t('Use')}</button>}</td></tr>); })}
        </tbody></table></details>
      <details className="robo-more"><summary>{t('Variants and saving')}{variants.length ? ` (${variants.length})` : ''}</summary>
        <div className="row" style={{ gap: 8, margin: '8px 0' }}>
          <button className="btn" onClick={() => setVariants((v) => [...v, { name: String.fromCharCode(65 + v.length), build, goal: goalText }])}>{t('Save as variant {name}', { name: String.fromCharCode(65 + variants.length) })}</button>
          <button className="btn primary" onClick={() => void doSave()}>{t('Save to robot.yaml')}</button>
        </div>
        {!!variants.length && <Variants variants={variants} onLoad={(v) => { setBuild(v.build); setGoalText(v.goal); }} />}
      </details>
    </div>);
}

function Tile({ label, value, cls }: { label: string; value: string; cls?: string }) {
  return <div className={`robo-tile ${cls ?? ''}`}><b>{value}</b><span>{label}</span></div>;
}

function Variants({ variants, onLoad }: { variants: Saved['variants']; onLoad: (v: Saved['variants'][number]) => void }) {
  const t = useT(); const rows = variants.map((v) => ({ v, e: evaluate(v.build, parseGoal(v.goal)) }));
  const best = (k: keyof Evaluation, min: boolean) => { const xs = rows.map((r) => r.e[k] as number); return min ? Math.min(...xs) : Math.max(...xs); };
  return (
    <table className="robo-table"><thead><tr><th>{t('Variant')}</th><th>{t('Cost')}</th><th>{t('Weight')}</th><th>{t('Payload')}</th><th>{t('Runtime')}</th><th>{t('Speed')}</th><th>{t('Checks')}</th><th /></tr></thead><tbody>
      {rows.map(({ v, e }) => <tr key={v.name}><td><b>{v.name}</b> <span className="small muted">{v.goal.slice(0, 36)}</span></td>
        <td className={`mono ${e.costUsd === best('costUsd', true) ? 'best' : ''}`}>${e.costUsd}</td><td className={`mono ${e.kg === best('kg', true) ? 'best' : ''}`}>{e.kg.toFixed(1)} kg</td>
        <td className={`mono ${e.payloadKg === best('payloadKg', false) ? 'best' : ''}`}>{Math.round(e.payloadKg)} kg</td><td className={`mono ${e.runtimeH === best('runtimeH', false) ? 'best' : ''}`}>{e.runtimeH.toFixed(1)} h</td>
        <td className="mono">{e.speedMps.toFixed(2)}</td><td>{e.fails ? t('{n} fail', { n: e.fails }) : e.warns ? t('{n} warn', { n: e.warns }) : t('all pass')}</td>
        <td><button className="btn sm" onClick={() => onLoad(v)}>{t('Load')}</button></td></tr>)}
    </tbody></table>);
}

function PartCard({ build, slot, onClose, onFit, onRemove, onSnap, onMove, onDeck }: {
  build: Build; slot: SlotKey; onClose(): void; onFit(id: string): void; onRemove(): void; onSnap(slot: SlotKey, spot: string): void;
  onMove(slot: SlotKey, at: [number, number, number] | null): void; onDeck(k: 'lengthM' | 'widthM', v: number): void;
}) {
  const t = useT(); const part = partById(build.parts[slot]); const spots = mountSpots(build, slot); const chosen = mountOf(build, slot);
  const g = geometry(build); const at = part ? g.at(slot) : undefined;
  return (
    <div className="robo-card" role="dialog" aria-label={t(SLOT_TEXT[slot])}>
      <div className="row"><b style={{ flex: 1 }}>{t(SLOT_TEXT[slot])}</b><button className="icon-btn" aria-label={t('Close')} onClick={onClose}><IconX size={14} /></button></div>
      {part ? <div className="small">{part.name} <span className="mono muted">${part.costUsd} · {part.kg} kg</span></div>
        : <div className="small muted">{t('Empty: pick a part on the left, or drag one onto the robot.')}</div>}
      <div className="panel-sub">{part ? t('Swap for') : t('Parts that fit')}</div>
      <div className="robo-chips">{ROBOT_PARTS.filter((p) => p.slot === slot && p.id !== build.parts[slot]).map((p) => <button key={p.id} className="chip" onClick={() => onFit(p.id)}>{p.name} · ${p.costUsd}</button>)}</div>
      {part && slot === 'frame' && <>
        <div className="panel-sub">{t('Deck size')}</div>
        {(['lengthM', 'widthM'] as const).map((k) => <label key={k} className="robo-slider"><span>{k === 'lengthM' ? t('Length') : t('Width')}</span>
          <input type="range" min={DECK_LIMITS[k][0]} max={DECK_LIMITS[k][1]} step={0.02} value={build.deck[k]} onChange={(e) => onDeck(k, +e.target.value)} /><b className="mono">{cm(build.deck[k])} cm</b></label>)}
      </>}
      {part && at && MOVABLE.includes(slot) && <>
        <div className="panel-sub">{t('Position')}{build.positions[slot] ? ` · ${t('moved by you')}` : ''}</div>
        <div className="small mono">{t('{fwd} cm forward · {left} cm left · {up} cm up', { fwd: cm(at[0]), left: cm(-at[2]), up: cm(at[1] - g.deckTopM) })}</div>
        {slot !== 'down' && <label className="robo-slider"><span>{t('Height')}</span><input type="range" min={0} max={0.35} step={0.01} value={(at[1] - g.deckTopM).toFixed(2)} onChange={(e) => onMove(slot, [at[0], +e.target.value, at[2]])} /><b className="mono">{cm(at[1] - g.deckTopM)} cm</b></label>}
        {build.positions[slot] && <button className="btn sm" onClick={() => onMove(slot, null)}>{t('Back to the suggested spot')}</button>}
      </>}
      {spots && <>
        <div className="panel-sub">{part ? t('Spots to snap to') : t('Suggested spot')}</div>
        {Object.keys(spots).map((s, i) => { const txt = MOUNT_TEXT[`${slot}:${s}`]; return (
          <button key={s} className={`robo-spot ${chosen === s && !build.positions[slot] ? 'on' : ''}`} disabled={!part} onClick={() => onSnap(slot, s)}>
            <b>{txt ? t(txt[0]) : s}</b>{i === 0 && <span className="pill">{t('suggested')}</span>}<small>{txt ? t(txt[1]) : ''}</small></button>); })}
      </>}
      {part && <button className="btn sm" onClick={onRemove}>{t('Remove')}</button>}
    </div>);
}

/** The robot in 3D: parts at their spots, marked spots for missing parts, the centre of gravity. */
function Assembly({ build, ev, goalTags, selected, onSelect, onMove }: {
  build: Build; ev: Evaluation; goalTags: boolean; selected: SlotKey | null; onSelect(s: SlotKey | null): void; onMove(s: SlotKey, at: [number, number, number]): void;
}) {
  const t = useT(); const host = useRef<HTMLDivElement>(null); const ghostsEl = useRef<HTMLDivElement>(null);
  const live = useRef({ build, selected, onSelect, onMove }); live.current = { build, selected, onSelect, onMove };
  const three = useRef<{ scene: THREE.Scene; group: THREE.Group; cam: THREE.PerspectiveCamera; ghosts: [SlotKey, THREE.Vector3][]; meshes: THREE.Object3D[] } | null>(null);
  const need = REQUIRED_SLOTS.filter((k) => !build.parts[k] && !(k === 'wheel' && partById(build.parts.motor)?.hub));
  const rec = (['bump', 'front', 'imu', ...(goalTags ? ['down'] : [])] as SlotKey[]).filter((k) => !build.parts[k]);
  const ghostSlots = [...need, ...rec].filter((k) => k !== 'frame');

  useEffect(() => {
    const el = host.current!; const W = el.clientWidth, H = el.clientHeight;
    const ren = new THREE.WebGLRenderer({ antialias: true }); ren.setPixelRatio(Math.min(2, devicePixelRatio)); ren.setSize(W, H); el.prepend(ren.domElement);
    const scene = new THREE.Scene(); scene.background = new THREE.Color(css('--surface-2'));
    const cam = new THREE.PerspectiveCamera(40, W / H, 0.01, 50);
    scene.add(new THREE.HemisphereLight(0xffffff, 0x555555, 0.9)); const sun = new THREE.DirectionalLight(0xffffff, 0.6); sun.position.set(2, 4, 3); scene.add(sun);
    scene.add(new THREE.GridHelper(1.6, 16, new THREE.Color(css('--border-strong')), new THREE.Color(css('--border'))));
    const group = new THREE.Group(); scene.add(group);
    three.current = { scene, group, cam, ghosts: [], meshes: [] };
    const orbit = { th: 0.75, ph: 1.0, rad: 1.9 };
    const ray = (e: PointerEvent) => { const b = ren.domElement.getBoundingClientRect(); const rc = new THREE.Raycaster(); rc.setFromCamera(new THREE.Vector2(((e.clientX - b.left) / b.width) * 2 - 1, -((e.clientY - b.top) / b.height) * 2 + 1), cam); return rc; };
    let down: [number, number] | null = null, drag: [number, number] | null = null;
    let part: { k: SlotKey; objs: THREE.Object3D[]; start: THREE.Vector3[]; p0: THREE.Vector3; plane: THREE.Plane; cur: THREE.Vector3 } | null = null;
    const cv = ren.domElement; cv.style.cursor = 'grab';
    cv.addEventListener('pointerdown', (e) => {
      down = [e.clientX, e.clientY];
      const hit = ray(e).intersectObjects(three.current!.meshes, false)[0]; const k = hit?.object.userData.slot as SlotKey | undefined;
      const b = live.current.build;
      if (k && MOVABLE.includes(k) && b.parts[k]) {
        const objs = group.children.filter((o) => o.userData.slot === k); const p = geometry(b).at(k)!;
        part = { k, objs, start: objs.map((o) => o.position.clone()), p0: new THREE.Vector3(...p), plane: new THREE.Plane(new THREE.Vector3(0, 1, 0), -p[1]), cur: new THREE.Vector3(...p) };
        cv.style.cursor = 'grabbing';
      } else drag = [e.clientX, e.clientY];
    });
    cv.addEventListener('pointermove', (e) => {
      if (part) {
        const q = new THREE.Vector3(); if (!ray(e).ray.intersectPlane(part.plane, q)) return;
        const d = live.current.build.deck, f = footprint(part.k);
        const nx = Math.round(Math.max(-d.lengthM / 2 + f[0] / 2, Math.min(d.lengthM / 2 - f[0] / 2, q.x)) * 100) / 100;
        const nz = Math.round(Math.max(-d.widthM / 2 + f[1] / 2, Math.min(d.widthM / 2 - f[1] / 2, q.z)) * 100) / 100;
        part.objs.forEach((o, i) => o.position.set(part!.start[i]!.x + nx - part!.p0.x, part!.start[i]!.y, part!.start[i]!.z + nz - part!.p0.z));
        part.cur.set(nx, part.p0.y, nz); return;
      }
      if (!drag) return;
      orbit.th -= (e.clientX - drag[0]) * 0.01; orbit.ph = Math.max(0.3, Math.min(1.5, orbit.ph - (e.clientY - drag[1]) * 0.008)); drag = [e.clientX, e.clientY];
    });
    cv.addEventListener('pointerup', (e) => {
      const moved = !!down && Math.hypot(e.clientX - down[0], e.clientY - down[1]) >= 5; drag = null; cv.style.cursor = 'grab';
      if (part) { const p = part; part = null; down = null; if (moved) { live.current.onMove(p.k, [p.cur.x, p.cur.y - geometry(live.current.build).deckTopM, p.cur.z]); return; } live.current.onSelect(p.k); return; }
      if (down && !moved) { const hit = ray(e).intersectObjects(three.current!.meshes, false)[0]; live.current.onSelect((hit?.object.userData.slot as SlotKey | undefined) ?? null); }
      down = null;
    });
    cv.addEventListener('wheel', (e) => { e.preventDefault(); orbit.rad = Math.max(0.6, Math.min(3, orbit.rad * (1 + e.deltaY * 0.001))); }, { passive: false });
    const ro = new ResizeObserver(() => { const w = el.clientWidth, h = el.clientHeight; if (w && h) { ren.setSize(w, h); cam.aspect = w / h; cam.updateProjectionMatrix(); } }); ro.observe(el);
    let raf = 0;
    const loop = () => {
      const deckTop = geometry(live.current.build).deckTopM;
      cam.position.set(orbit.rad * Math.sin(orbit.ph) * Math.sin(orbit.th), 0.05 + orbit.rad * Math.cos(orbit.ph), orbit.rad * Math.sin(orbit.ph) * Math.cos(orbit.th)); cam.lookAt(0, deckTop * 0.6, -0.12);
      ren.render(scene, cam);
      const gl = ghostsEl.current; if (gl) three.current!.ghosts.forEach(([, v], i) => { const el2 = gl.children[i] as HTMLElement | undefined; if (!el2) return; const p = v.clone().project(cam); el2.style.left = `${((p.x + 1) / 2) * el.clientWidth}px`; el2.style.top = `${((1 - p.y) / 2) * el.clientHeight}px`; });
      raf = requestAnimationFrame(loop);
    };
    loop();
    return () => { cancelAnimationFrame(raf); ro.disconnect(); ren.dispose(); cv.remove(); three.current = null; };
  }, []);

  // Rebuild the model whenever the build changes.
  useEffect(() => {
    const th = three.current; if (!th) return;
    const { group } = th; group.clear(); const meshes: THREE.Object3D[] = [];
    const col = (n: string) => new THREE.Color(css(n));
    const mat = (n: string, o?: number) => new THREE.MeshStandardMaterial({ color: col(n), roughness: 0.7, transparent: o !== undefined, opacity: o ?? 1, depthWrite: o === undefined });
    const add = (m: THREE.Object3D, slot: SlotKey) => { m.userData.slot = slot; group.add(m); meshes.push(m); return m; };
    const box = (w: number, h: number, d: number, m: THREE.Material, p: [number, number, number], slot: SlotKey) => { const b = new THREE.Mesh(new THREE.BoxGeometry(w, h, d), m); b.position.set(...p); return add(b, slot); };
    const g = geometry(build), r = g.wheelRadiusM, top = g.deckTopM, L = build.deck.lengthM, W = build.deck.widthM;
    const frame = partById(build.parts.frame), motor = partById(build.parts.motor), wheel = partById(build.parts.wheel);
    const fcol: Record<string, string> = { aluminium: '--text-muted', steel: '--text-secondary', plywood: '--warning', pla: '--accent' };
    box(L, 0.03, W, frame ? mat(fcol[frame.material!]!) : mat('--accent', 0.18), [0, top - 0.015, 0], 'frame');
    if (wheel || motor?.hub) {
      for (const sd of [-1, 1]) { const w = new THREE.Mesh(new THREE.CylinderGeometry(r, r, motor?.hub ? 0.06 : 0.035, 28), mat('--text-primary')); w.rotation.x = Math.PI / 2; w.position.set(0, r, sd * (W / 2 + 0.03)); add(w, motor?.hub ? 'motor' : 'wheel'); }
      for (const x of [L / 2 - 0.06, -(L / 2 - 0.06)]) { const c = new THREE.Mesh(new THREE.SphereGeometry(0.022, 14, 10), mat('--text-secondary')); c.position.set(x, 0.022, 0); add(c, 'wheel'); }
    }
    if (motor && !motor.hub) for (const sd of [-1, 1]) { const m = new THREE.Mesh(new THREE.CylinderGeometry(0.024, 0.024, 0.09, 18), mat('--warning')); m.rotation.x = Math.PI / 2; m.position.set(0, r, sd * (W / 2 - 0.05)); add(m, 'motor'); }
    const SOLID: Partial<Record<SlotKey, [number, number, number, string]>> = { battery: [0.18, 0.07, 0.13, '--text-primary'], driver: [0.08, 0.03, 0.06, '--warning'], buck: [0.04, 0.015, 0.03, '--success'], brain: [0.07, 0.012, 0.05, '--accent'], imu: [0.025, 0.01, 0.025, '--warning'], bump: [0.025, 0.045, W, '--danger'] };
    for (const [k, d] of Object.entries(SOLID) as [SlotKey, [number, number, number, string]][]) { if (build.parts[k]) { const p = g.at(k)!; box(d[0], d[1], d[2], mat(d[3]), [p[0], p[1] - (k === 'battery' ? 0.01 : 0), p[2]], k); } }
    if (build.parts.estop) { const p = g.at('estop')!; const b = new THREE.Mesh(new THREE.CylinderGeometry(0.018, 0.022, 0.04, 16), mat('--warning')); b.position.set(p[0], p[1] - 0.01, p[2]); add(b, 'estop'); const h = new THREE.Mesh(new THREE.CylinderGeometry(0.03, 0.03, 0.02, 20), mat('--danger')); h.position.set(p[0], p[1] + 0.02, p[2]); add(h, 'estop'); }
    const cone = (k: SlotKey, len: number, fov: number, dir: 1 | -1 | 'down', c: string, sides = 20) => { const p = g.at(k)!; const m = new THREE.Mesh(new THREE.ConeGeometry(Math.tan((fov * Math.PI) / 360) * len, len, sides, 1, true), new THREE.MeshBasicMaterial({ color: col(c), transparent: true, opacity: 0.16, side: THREE.DoubleSide, depthWrite: false }));
      if (dir === 'down') m.position.set(p[0], p[1] - len / 2, p[2]); else { m.rotation.z = dir > 0 ? Math.PI / 2 : -Math.PI / 2; m.position.set(p[0] + (len / 2) * dir, p[1], p[2]); }
      m.userData.slot = k; group.add(m); };
    if (build.parts.front) { const f = partById(build.parts.front)!, p = g.at('front')!; box(0.03, 0.02, 0.03, mat(f.sensor === 'tof' ? '--warning' : '--accent'), p, 'front'); if (mountOf(build, 'front') === 'top-mast' && !build.positions.front) box(0.015, 0.3, 0.015, mat('--text-secondary'), [p[0], top + 0.15, p[2]], 'front'); cone('front', 0.5, f.sensor === 'tof' ? 45 : 60, 1, f.sensor === 'tof' ? '--warning' : '--accent', f.sensor === 'tof' ? 20 : 4); }
    if (build.parts.down) { const p = g.at('down')!; box(0.03, 0.02, 0.03, mat('--success'), p, 'down'); const ring = new THREE.Mesh(new THREE.TorusGeometry(0.035, 0.006, 8, 24), mat('--warning')); ring.rotation.x = Math.PI / 2; ring.position.set(p[0], p[1] - 0.01, p[2]); add(ring, 'down'); cone('down', Math.max(0.01, p[1]), 70, 'down', '--success', 4); }
    if (build.parts.extra) { const x = partById(build.parts.extra)!, p = g.at('extra')!;
      if (x.id === 's_lidar') { if (mountOf(build, 'extra') === 'top-mast' && !build.positions.extra) box(0.015, 0.28, 0.015, mat('--text-secondary'), [p[0], top + 0.14, p[2]], 'extra'); const pk = new THREE.Mesh(new THREE.CylinderGeometry(0.04, 0.04, 0.04, 20), mat('--text-primary')); pk.position.set(...p); add(pk, 'extra'); const ring = new THREE.Mesh(new THREE.RingGeometry(0.55, 0.57, 64), new THREE.MeshBasicMaterial({ color: col('--text-muted'), side: THREE.DoubleSide, transparent: true, opacity: 0.6 })); ring.rotation.x = -Math.PI / 2; ring.position.set(...p); group.add(ring); }
      else { box(0.03, 0.02, 0.03, mat('--warning'), p, 'extra'); cone('extra', 0.5, 45, -1, '--warning'); } }
    const ghosts: [SlotKey, THREE.Vector3][] = [];
    for (const k of ghostSlots) {
      const p = mountSpots(build, k) ? g.at(k)! : k === 'motor' ? [0, r, W / 2 - 0.05] as const : k === 'wheel' ? [0, r, W / 2 + 0.03] as const : [0, top + 0.05, 0] as const;
      const gm = new THREE.Mesh(new THREE.BoxGeometry(0.05, 0.05, 0.05), new THREE.MeshBasicMaterial({ color: col('--accent'), transparent: true, opacity: 0.35, depthWrite: false })); gm.position.set(p[0], p[1], p[2]); gm.userData.slot = k; group.add(gm); meshes.push(gm);
      ghosts.push([k, new THREE.Vector3(p[0], p[1], p[2])]);
    }
    if (selected && build.parts[selected]) meshes.filter((m) => m.userData.slot === selected).forEach((m) => group.add(new THREE.BoxHelper(m, col('--accent'))));
    const cg = ev.cg; const s1 = new THREE.Mesh(new THREE.SphereGeometry(0.018, 16, 12), new THREE.MeshBasicMaterial({ color: col('--accent') })); s1.position.set(cg.x, cg.y, cg.z); group.add(s1);
    const ln = new THREE.Line(new THREE.BufferGeometry().setFromPoints([new THREE.Vector3(cg.x, cg.y, cg.z), new THREE.Vector3(cg.x, 0, cg.z)]), new THREE.LineDashedMaterial({ color: col('--accent'), dashSize: 0.01, gapSize: 0.008 })); ln.computeLineDistances(); group.add(ln);
    th.ghosts = ghosts; th.meshes = meshes;
  }, [build, ev, selected, ghostSlots.join()]);

  return (
    <div ref={host} className="robo-canvas">
      <div ref={ghostsEl} className="robo-ghosts">{ghostSlots.map((k) => <button key={k} className={`robo-ghost ${need.includes(k) ? '' : 'rec'} ${selected === k ? 'on' : ''}`} onClick={() => onSelect(k)}>+ {t(SLOT_TEXT[k])}</button>)}</div>
    </div>);
}

