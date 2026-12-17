/**
 * KOY Robotics (KOY Pro): the robot builder's model, shared by the app and the tests.
 *
 * A build is a set of parts in slots, where each part sits on the deck, and the deck's size. `evaluate` turns a build
 * and a goal into estimates (cost, weight, payload, runtime, speed, centre of gravity) and checks. Checks are codes
 * with values, never sentences: the app turns them into text in the user's language. `search` tries every
 * combination of frame, motors, wheels, driver and battery for a goal. `robotYaml` and `bomCsv` write what is saved.
 *
 * Numbers are first-order estimates from datasheet values; the simulator replaces them, and real-robot measurements
 * replace those (docs/robotics/PRD.md, F1.10).
 */

export const SLOT_KEYS = ['frame', 'battery', 'brain', 'motor', 'wheel', 'driver', 'buck', 'estop', 'bump', 'front', 'down', 'imu', 'extra'] as const;
export type SlotKey = typeof SLOT_KEYS[number];

export interface RobotPart {
  id: string; slot: SlotKey; name: string; costUsd: number; kg: number;
  /** frame */ strengthKg?: number; material?: 'aluminium' | 'steel' | 'plywood' | 'pla';
  /** motors (a pair) */ volt?: number; stallA?: number; torqueNm?: number; rpm?: number; hub?: boolean;
  /** wheels, or hub motors */ radiusM?: number;
  /** driver */ maxV?: number; maxA?: number; bldc?: boolean;
  /** battery */ nominalV?: number; chargedV?: number; wh?: number;
  /** pins on the brain it uses; for the brain, the pins it has free */ pins?: number;
  i2c?: string; watts?: number;
  /** the sensor this part becomes on a virtual robot */ sensor?: VirtualSensor;
}

/** Sample catalog: datasheet values, sample prices in USD. A real catalog comes from the user's suppliers. */
export const ROBOT_PARTS: RobotPart[] = [
  { id: 'f_al', slot: 'frame', name: 'Aluminium extrusion deck', costUsd: 45, kg: 2.1, strengthKg: 60, material: 'aluminium' },
  { id: 'f_st', slot: 'frame', name: 'Steel tube deck', costUsd: 30, kg: 4.8, strengthKg: 120, material: 'steel' },
  { id: 'f_ply', slot: 'frame', name: 'Plywood deck, 12 mm', costUsd: 15, kg: 2.6, strengthKg: 40, material: 'plywood' },
  { id: 'f_pla', slot: 'frame', name: '3D-printed PLA deck', costUsd: 20, kg: 1.4, strengthKg: 15, material: 'pla' },
  { id: 'm_12', slot: 'motor', name: '12 V gear motors + encoders (pair)', costUsd: 20, kg: 0.4, volt: 12, stallA: 5, torqueNm: 1, rpm: 110, pins: 4 },
  { id: 'm_24', slot: 'motor', name: '24 V 80 W gear motors + encoders (pair)', costUsd: 90, kg: 2.4, volt: 24, stallA: 16, torqueNm: 8, rpm: 120, pins: 4 },
  { id: 'm_hub', slot: 'motor', name: '24 V BLDC hub motors 6.5″ (pair)', costUsd: 160, kg: 3.2, volt: 24, stallA: 30, torqueNm: 12, rpm: 300, hub: true, radiusM: 0.0825, pins: 6 },
  { id: 'w_65', slot: 'wheel', name: '65 mm rubber wheels + caster', costUsd: 6, kg: 0.1, radiusM: 0.0325 },
  { id: 'w_125', slot: 'wheel', name: '125 mm polyurethane wheels + casters', costUsd: 18, kg: 0.5, radiusM: 0.0625 },
  { id: 'w_150', slot: 'wheel', name: '150 mm pneumatic wheels + casters', costUsd: 25, kg: 0.9, radiusM: 0.075 },
  { id: 'd_l298', slot: 'driver', name: 'Dual driver 2 A, up to 46 V', costUsd: 4, kg: 0.03, maxV: 46, maxA: 4 },
  { id: 'd_bts', slot: 'driver', name: '2× BTS7960 43 A, up to 27.5 V', costUsd: 12, kg: 0.1, maxV: 27.5, maxA: 86 },
  { id: 'd_h20', slot: 'driver', name: 'Dual H-bridge 20 A, 6–30 V', costUsd: 35, kg: 0.08, maxV: 30, maxA: 40 },
  { id: 'd_bldc', slot: 'driver', name: 'Dual BLDC driver 15 A, 24–48 V', costUsd: 70, kg: 0.3, maxV: 48, maxA: 30, bldc: true },
  { id: 'b_12', slot: 'battery', name: '12 V Li-ion 3S, 5 Ah (60 Wh)', costUsd: 35, kg: 0.35, nominalV: 11.1, chargedV: 12.6, wh: 60, maxA: 10 },
  { id: 'b_24s', slot: 'battery', name: '24 V LiFePO4 + BMS, 10 Ah (256 Wh)', costUsd: 120, kg: 2.6, nominalV: 25.6, chargedV: 29.2, wh: 256, maxA: 20 },
  { id: 'b_24l', slot: 'battery', name: '24 V LiFePO4 + BMS, 20 Ah (512 Wh)', costUsd: 200, kg: 5, nominalV: 25.6, chargedV: 29.2, wh: 512, maxA: 40 },
  { id: 'p_buck', slot: 'buck', name: '5 V 3 A buck converter', costUsd: 6, kg: 0.02 },
  { id: 'c_s3', slot: 'brain', name: 'ESP32-S3, 16 MB + 8 MB PSRAM', costUsd: 8, kg: 0.01, watts: 0.5, pins: 33 },
  { id: 'c_pi', slot: 'brain', name: 'ESP32-S3 + Raspberry Pi 5 (ROS 2)', costUsd: 90, kg: 0.1, watts: 6, pins: 33 },
  { id: 's_estop', slot: 'estop', name: 'Mushroom e-stop + contactor on motor power', costUsd: 20, kg: 0.3, pins: 1 },
  { id: 's_bump', slot: 'bump', name: 'Front bumper switches', costUsd: 5, kg: 0.1, pins: 2, sensor: 'bump' },
  { id: 's_tof', slot: 'front', name: 'ToF 8×8 (VL53L5CX)', costUsd: 15, kg: 0.005, i2c: '0x29', watts: 0.3, sensor: 'tof' },
  { id: 's_camf', slot: 'front', name: 'Camera forward (OV5640)', costUsd: 15, kg: 0.01, pins: 16, watts: 0.5, sensor: 'camf' },
  { id: 's_c2640', slot: 'down', name: 'Camera down (OV2640) + LED ring', costUsd: 12, kg: 0.02, pins: 16, watts: 1.5, sensor: 'camd' },
  { id: 's_c5640', slot: 'down', name: 'Camera down (OV5640) + LED ring', costUsd: 18, kg: 0.02, pins: 16, watts: 1.8, sensor: 'camd' },
  { id: 's_bno', slot: 'imu', name: 'IMU (BNO085)', costUsd: 25, kg: 0.005, i2c: '0x4A', watts: 0.1, sensor: 'imu' },
  { id: 's_lidar', slot: 'extra', name: '2D lidar, 360°', costUsd: 99, kg: 0.19, watts: 2.5, pins: 2, sensor: 'lidar' },
  { id: 's_tof2', slot: 'extra', name: 'Second ToF, rear (VL53L5CX)', costUsd: 15, kg: 0.005, i2c: '0x29', watts: 0.3, sensor: 'tof' },
];
export const partById = (id: string | undefined): RobotPart | undefined => ROBOT_PARTS.find((p) => p.id === id);

export type Vec3 = [number, number, number];
export interface Deck { lengthM: number; widthM: number }
export const DEFAULT_DECK: Deck = { lengthM: 0.6, widthM: 0.44 };
export const DECK_LIMITS = { lengthM: [0.4, 1.0], widthM: [0.3, 0.7] } as const;

export interface Build {
  parts: Partial<Record<SlotKey, string>>;
  /** A chosen mount spot per slot (the first spot is the suggested one). */
  mounts: Partial<Record<SlotKey, string>>;
  /** A position someone dragged a part to: metres forward, up from the deck top, right. Wins over the mount. */
  positions: Partial<Record<SlotKey, Vec3>>;
  deck: Deck;
}
export const emptyBuild = (): Build => ({ parts: {}, mounts: {}, positions: {}, deck: { ...DEFAULT_DECK } });

/** Mount spots: positions on the default 0.6 × 0.44 m deck (x forward, y up from the deck top, z right); they scale
 *  with the deck. The first spot of each slot is the suggested one. */
export const MOUNTS: Partial<Record<SlotKey, Record<string, Vec3>>> = {
  front: { 'front-center': [0.27, 0.06, 0], 'front-left': [0.26, 0.06, -0.15], 'top-mast': [0.05, 0.32, 0] },
  down: { 'under-front': [0.18, -0.045, 0], 'under-center': [0, -0.045, 0] },
  imu: { 'on-battery': [0, 0.085, 0], 'front-right': [0.2, 0.012, 0.12] },
  battery: { 'center-low': [0, 0.04, 0], rear: [-0.17, 0.04, 0] },
  brain: { 'front-right': [0.12, 0.012, 0.12], 'rear-right': [-0.15, 0.012, 0.12] },
  driver: { 'rear-left': [-0.15, 0.016, -0.13], 'front-left': [0.12, 0.016, -0.13] },
  buck: { 'by-battery': [-0.04, 0.01, -0.14] },
  estop: { 'rear-top': [-0.22, 0.06, 0.14], 'front-top': [0.2, 0.06, 0.14] },
  bump: { 'front-edge': [0.29, -0.02, 0] },
  extra: { 'top-mast': [0, 0.3, 0], 'front-low': [0.24, 0.05, 0], 'rear-center': [-0.28, 0.06, 0] },
};
/** Parts that can be dragged anywhere on the deck. */
export const MOVABLE: SlotKey[] = ['front', 'down', 'imu', 'battery', 'brain', 'driver', 'buck', 'estop', 'extra'];
/** Footprint (forward, across) and height of parts that sit on the deck, in metres. */
const FOOTPRINT: Partial<Record<SlotKey, [number, number, number]>> = {
  battery: [0.18, 0.13, 0.07], driver: [0.08, 0.06, 0.03], buck: [0.04, 0.03, 0.015], brain: [0.07, 0.05, 0.012],
  imu: [0.025, 0.025, 0.01], estop: [0.06, 0.06, 0.05], front: [0.03, 0.03, 0.02], extra: [0.08, 0.08, 0.04],
};
export const footprint = (k: SlotKey): [number, number, number] => FOOTPRINT[k] ?? [0.03, 0.03, 0.02];
export const REQUIRED_SLOTS: SlotKey[] = ['frame', 'motor', 'wheel', 'driver', 'battery', 'buck', 'brain', 'estop'];

/** The spots a slot can take: the extra slot's spots depend on what is fitted there. */
export function mountSpots(build: Build, k: SlotKey): Record<string, Vec3> | undefined {
  if (k === 'extra') {
    const m = MOUNTS.extra!;
    return build.parts.extra === 's_tof2' ? { 'rear-center': m['rear-center']! } : { 'top-mast': m['top-mast']!, 'front-low': m['front-low']! };
  }
  return MOUNTS[k];
}
export function mountOf(build: Build, k: SlotKey): string | undefined {
  const spots = mountSpots(build, k); if (!spots) return undefined;
  const chosen = build.mounts[k]; return chosen && chosen in spots ? chosen : Object.keys(spots)[0];
}

export interface Geometry { wheelRadiusM: number; deckTopM: number; deck: Deck; at(k: SlotKey): Vec3 | undefined }
export function geometry(build: Build): Geometry {
  const motor = partById(build.parts.motor), wheel = partById(build.parts.wheel);
  const r = motor?.hub ? motor.radiusM! : wheel?.radiusM ?? 0.05;
  const deckTopM = Math.max(r, 0.05) + 0.04; const { lengthM: L, widthM: W } = build.deck;
  return {
    wheelRadiusM: r, deckTopM, deck: build.deck,
    at(k) {
      const p = build.positions[k]; if (p) return [p[0], deckTopM + p[1], p[2]];
      const m = mountOf(build, k); const spot = m ? mountSpots(build, k)![m]! : undefined;
      return spot ? [spot[0] * L / DEFAULT_DECK.lengthM, deckTopM + spot[1], spot[2] * W / DEFAULT_DECK.widthM] : undefined;
    },
  };
}

export interface Goal { payloadKg: number; hours: number; speedMps: number; outdoor: boolean; floorTags: boolean; mapping: boolean }
/** "Carry 20 kg between racks for 6 hours at 0.5 m/s" → the goal. Missing numbers take defaults. */
export function parseGoal(text: string): Goal {
  const n = (re: RegExp, d: number) => { const m = text.match(re); return m ? parseFloat(m[1]!) : d; };
  return {
    payloadKg: n(/(\d+(?:\.\d+)?)\s*kg/i, 10), hours: n(/(\d+(?:\.\d+)?)\s*(?:h\b|hours?)/i, 4), speedMps: n(/(\d+(?:\.\d+)?)\s*m\/s/i, 0.5),
    outdoor: /outdoor|outside/i.test(text), floorTags: /tag|grid|rack|station|between|agv/i.test(text), mapping: /map|lidar|ros/i.test(text),
  };
}

export type CheckCode =
  | 'missing' | 'hub-has-wheels' | 'motor-overvolted' | 'motor-undervolted' | 'battery-current' | 'driver-voltage-margin' | 'driver-voltage'
  | 'hub-needs-bldc' | 'bldc-brushed' | 'driver-current' | 'no-5v' | 'no-estop' | 'no-bumper' | 'pins' | 'i2c-clash'
  | 'frame-strength' | 'motor-payload' | 'runtime' | 'speed' | 'outdoor-wheels' | 'outdoor-plywood'
  | 'imu-off-axis' | 'front-set-back' | 'front-off-center' | 'front-high' | 'down-late' | 'estop-reach' | 'driver-near-brain'
  | 'camera-cable' | 'lidar-low' | 'overlap' | 'overhang' | 'weight-forward' | 'weight-back' | 'weight-side' | 'tall';
export interface Check { code: CheckCode; level: 'fail' | 'warn'; slots: SlotKey[]; vars: Record<string, string | number> }
export interface Evaluation {
  costUsd: number; kg: number; payloadKg: number; runtimeH: number; speedMps: number;
  cg: { x: number; y: number; z: number }; checks: Check[]; fails: number; warns: number; goalsMet: number;
}

const cm = (m: number) => Math.round(m * 100);
const deckArea = (d: Deck) => (d.lengthM * d.widthM) / (DEFAULT_DECK.lengthM * DEFAULT_DECK.widthM);

/** Centre of gravity with `payloadKg` on the deck. */
export function centreOfGravity(build: Build, payloadKg: number) {
  const g = geometry(build); let m = 0, x = 0, y = 0, z = 0;
  const add = (kg: number, p: Vec3) => { m += kg; x += kg * p[0]; y += kg * p[1]; z += kg * p[2]; };
  for (const k of SLOT_KEYS) {
    const part = partById(build.parts[k]); if (!part) continue;
    const p: Vec3 = k === 'frame' ? [0, g.deckTopM - 0.015, 0] : k === 'motor' || k === 'wheel' ? [0, g.wheelRadiusM, 0] : g.at(k) ?? [0, g.deckTopM, 0];
    add(part.kg * (k === 'frame' ? deckArea(build.deck) : 1), p);
  }
  add(payloadKg, [0, g.deckTopM + 0.1, 0]);
  return m ? { x: x / m, y: y / m, z: z / m } : { x: 0, y: 0, z: 0 };
}

function placementChecks(build: Build, goal: Goal): Check[] {
  const g = geometry(build), out: Check[] = [], L = build.deck.lengthM, W = build.deck.widthM;
  const P = (k: SlotKey) => (build.parts[k] ? g.at(k) : undefined);
  const warn = (code: CheckCode, slots: SlotKey[], vars: Record<string, string | number> = {}) => out.push({ code, level: 'warn', slots, vars });
  const imu = P('imu'); if (imu && Math.hypot(imu[0], imu[2]) > 0.06) warn('imu-off-axis', ['imu'], { cm: cm(Math.hypot(imu[0], imu[2])) });
  const fr = P('front');
  if (fr) {
    if (L / 2 - fr[0] > 0.06) warn('front-set-back', ['front'], { cm: cm(L / 2 - fr[0]) });
    if (Math.abs(fr[2]) > 0.08) warn('front-off-center', ['front'], { cm: cm(Math.abs(fr[2])) });
    if (fr[1] - g.deckTopM > 0.25) warn('front-high', ['front']);
  }
  const dn = P('down'); if (dn && dn[0] < 0.08) warn('down-late', ['down']);
  const es = P('estop'); if (es) { const edge = Math.min(L / 2 - Math.abs(es[0]), W / 2 - Math.abs(es[2])); if (edge > 0.08) warn('estop-reach', ['estop'], { cm: cm(edge) }); }
  const br = P('brain'), dr = P('driver');
  if (br && dr) { const d = Math.hypot(br[0] - dr[0], br[2] - dr[2]); if (d < 0.12) warn('driver-near-brain', ['driver'], { cm: cm(d) }); }
  if (br) for (const k of ['front', 'down'] as const) {
    const q = P(k); if (!q || build.parts[k] === 's_tof') continue;
    const d = Math.hypot(br[0] - q[0], br[1] - q[1], br[2] - q[2]); if (d > 0.25) warn('camera-cable', [k], { cm: cm(d) });
  }
  const ex = P('extra'); if (ex && build.parts.extra === 's_lidar' && ex[1] - g.deckTopM < 0.15) warn('lidar-low', ['extra']);
  const onDeck = MOVABLE.filter((k) => k !== 'down' && !(k === 'extra' && build.parts.extra === 's_lidar') && P(k) && P(k)![1] - g.deckTopM < 0.2);
  for (let i = 0; i < onDeck.length; i++) for (let j = i + 1; j < onDeck.length; j++) {
    const a = onDeck[i]!, b = onDeck[j]!, pa = P(a)!, pb = P(b)!, fa = footprint(a), fb = footprint(b);
    if (Math.abs(pa[0] - pb[0]) < (fa[0] + fb[0]) / 2 - 0.005 && Math.abs(pa[2] - pb[2]) < (fa[1] + fb[1]) / 2 - 0.005 && Math.abs(pa[1] - pb[1]) < (fa[2] + fb[2]) / 2)
      warn('overlap', [a, b], { a, b });
  }
  for (const k of MOVABLE) {
    const q = P(k), f = footprint(k);
    if (q && k !== 'down' && (Math.abs(q[0]) + f[0] / 2 > L / 2 + 0.01 || Math.abs(q[2]) + f[1] / 2 > W / 2 + 0.01)) warn('overhang', [k], { slot: k });
  }
  const loaded = centreOfGravity(build, goal.payloadKg), empty = centreOfGravity(build, 0);
  const wx = Math.abs(empty.x) > Math.abs(loaded.x) ? empty : loaded, wz = Math.abs(empty.z) > Math.abs(loaded.z) ? empty : loaded;
  const when = (c: typeof empty) => (c === empty && empty !== loaded ? 'empty' : 'loaded');
  if (Math.abs(wx.x) > 0.06) warn(wx.x > 0 ? 'weight-forward' : 'weight-back', ['battery'], { cm: cm(Math.abs(wx.x)), when: when(wx) });
  if (Math.abs(wz.z) > 0.03) warn('weight-side', ['battery'], { cm: cm(Math.abs(wz.z)), side: wz.z > 0 ? 'right' : 'left', when: when(wz) });
  const track = W + 0.06; if (loaded.y > 0 && track / 2 / loaded.y < 1.2) warn('tall', ['frame'], { cgCm: cm(loaded.y), trackCm: cm(track) });
  return out;
}

export function evaluate(build: Build, goal: Goal): Evaluation {
  const get = (k: SlotKey) => partById(build.parts[k]);
  const parts = SLOT_KEYS.map(get).filter((p): p is RobotPart => !!p);
  const frame = get('frame'), motor = get('motor'), wheel = get('wheel'), driver = get('driver'), battery = get('battery'), brain = get('brain');
  const checks: Check[] = [];
  const fail = (code: CheckCode, slots: SlotKey[], vars: Record<string, string | number> = {}) => checks.push({ code, level: 'fail', slots, vars });
  const warn = (code: CheckCode, slots: SlotKey[], vars: Record<string, string | number> = {}) => checks.push({ code, level: 'warn', slots, vars });

  let costUsd = parts.reduce((a, p) => a + p.costUsd, 0), kg = parts.reduce((a, p) => a + p.kg, 0);
  if (frame) { costUsd = Math.round(costUsd + frame.costUsd * (deckArea(build.deck) - 1)); kg += frame.kg * (deckArea(build.deck) - 1); }

  const need: SlotKey[] = ['frame', 'motor', 'driver', 'battery', 'brain', ...(motor?.hub ? [] : ['wheel' as SlotKey])];
  const missing = need.filter((k) => !build.parts[k]); if (missing.length) fail('missing', missing, { slots: missing.join(',') });
  if (motor?.hub && build.parts.wheel) warn('hub-has-wheels', ['wheel']);
  if (motor && battery) {
    if (motor.volt! < battery.nominalV! * 0.8) fail('motor-overvolted', ['motor', 'battery'], { motorV: motor.volt!, batteryV: battery.nominalV! });
    else if (motor.volt! > battery.nominalV! * 1.3) warn('motor-undervolted', ['motor', 'battery'], { motorV: motor.volt!, batteryV: battery.nominalV! });
    if (motor.stallA! > battery.maxA!) warn('battery-current', ['battery'], { motorA: motor.stallA!, batteryA: battery.maxA! });
  }
  if (driver && battery && battery.chargedV! > driver.maxV!) {
    if (driver.id === 'd_bts') warn('driver-voltage-margin', ['driver'], { driverV: driver.maxV!, chargedV: battery.chargedV! });
    else fail('driver-voltage', ['driver'], { driverV: driver.maxV!, chargedV: battery.chargedV! });
  }
  if (driver && motor) {
    if (!!motor.hub !== !!driver.bldc) fail(motor.hub ? 'hub-needs-bldc' : 'bldc-brushed', ['driver']);
    else if (driver.maxA! < motor.stallA!) fail('driver-current', ['driver'], { driverA: driver.maxA!, motorA: motor.stallA! });
  }
  if (brain && battery && !build.parts.buck) fail('no-5v', ['buck']);
  if (!build.parts.estop) fail('no-estop', ['estop']);
  if (!build.parts.bump) warn('no-bumper', ['bump']);
  const pins = parts.filter((p) => p.slot !== 'brain').reduce((a, p) => a + (p.pins ?? 0), 0) + (driver ? 4 : 0);
  if (brain && pins > brain.pins!) fail('pins', ['front', 'down', 'extra'], { need: pins, have: brain.pins! });
  const i2c = new Map<string, number>(); parts.forEach((p) => { if (p.i2c) i2c.set(p.i2c, (i2c.get(p.i2c) ?? 0) + 1); });
  for (const [address, count] of i2c) if (count > 1) warn('i2c-clash', ['extra'], { address, count });

  const r = motor?.hub ? motor.radiusM! : wheel?.radiusM ?? 0, half = !!(motor && battery && motor.volt! > battery.nominalV! * 1.3);
  const speedMps = motor && r ? (motor.rpm! / 60) * 2 * Math.PI * r * (half ? 0.5 : 1) : 0;
  const movableKg = motor && r ? motor.torqueNm! / r / (9.81 * 0.12) : 0;
  const payloadKg = Math.max(0, Math.min(movableKg - kg, frame?.strengthKg ?? 0));
  const cruise = Math.min(speedMps || goal.speedMps, goal.speedMps);
  const electronicsW = parts.reduce((a, p) => a + (p.watts ?? 0), 0) + 2;
  const runtimeH = battery ? (battery.wh! * 0.8) / (((kg + goal.payloadKg) * 9.81 * 0.03 * cruise) / 0.55 + 4 + electronicsW) : 0;
  if (frame && goal.payloadKg > frame.strengthKg!) fail('frame-strength', ['frame'], { ratedKg: frame.strengthKg!, goalKg: goal.payloadKg });
  if (motor && r && goal.payloadKg > movableKg - kg) fail('motor-payload', ['motor'], { canKg: Math.max(0, Math.round(movableKg - kg)), goalKg: goal.payloadKg });
  if (battery && runtimeH < goal.hours) warn('runtime', ['battery'], { hours: runtimeH.toFixed(1), goalHours: goal.hours });
  if (speedMps && speedMps < goal.speedMps * 0.95) warn('speed', ['wheel'], { speed: speedMps.toFixed(2), goalSpeed: goal.speedMps });
  if (goal.outdoor && wheel && wheel.radiusM! < 0.07) warn('outdoor-wheels', ['wheel']);
  if (goal.outdoor && frame?.material === 'plywood') warn('outdoor-plywood', ['frame']);
  for (const c of placementChecks(build, goal)) if (!checks.some((d) => d.code === c.code && d.slots.join() === c.slots.join())) checks.push(c);

  const fails = checks.filter((c) => c.level === 'fail').length, warns = checks.length - fails;
  const goalsMet = [payloadKg >= goal.payloadKg, runtimeH >= goal.hours, speedMps >= goal.speedMps * 0.95].filter(Boolean).length;
  return { costUsd, kg, payloadKg, runtimeH, speedMps, cg: centreOfGravity(build, goal.payloadKg), checks, fails, warns, goalsMet };
}

export type Objective = 'cost' | 'weight' | 'runtime';
/**
 * Build for a goal. 'gaps' keeps every fitted part and fills empty slots; 'all' re-picks frame, motors, wheels, driver
 * and battery. Every combination is evaluated; the best one meets the goal with no failing check, then follows the
 * objective. If none meets the goal, the closest is returned.
 */
export function search(build: Build, goal: Goal, objective: Objective, mode: 'gaps' | 'all'): Build {
  const core: SlotKey[] = ['frame', 'motor', 'wheel', 'driver', 'battery'];
  const base: Build = { ...build, parts: { ...build.parts }, mounts: { ...build.mounts }, positions: { ...build.positions } };
  if (mode === 'all') for (const k of core) delete base.parts[k];
  const defaults: Partial<Record<SlotKey, string>> = { buck: 'p_buck', estop: 's_estop', bump: 's_bump', imu: 's_bno', front: 's_tof', brain: goal.mapping ? 'c_pi' : 'c_s3' };
  if (goal.floorTags) defaults.down = 's_c2640';
  if (goal.mapping) defaults.extra = 's_lidar';
  for (const [k, v] of Object.entries(defaults) as [SlotKey, string][]) if (!base.parts[k] || (mode === 'all' && k === 'brain')) base.parts[k] = v;
  const options = (k: SlotKey) => (base.parts[k] ? [base.parts[k]!] : ROBOT_PARTS.filter((p) => p.slot === k).map((p) => p.id));
  let best: Build | undefined, bestScore: number[] | undefined;
  const less = (a: number[], b: number[]) => { for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return a[i]! < b[i]!; return false; };
  for (const f of options('frame')) for (const m of options('motor')) {
    const wheels = partById(m)?.hub && !base.parts.wheel ? [undefined] : options('wheel');
    for (const w of wheels) for (const d of options('driver')) for (const b of options('battery')) {
      const parts = { ...base.parts, frame: f, motor: m, driver: d, battery: b, wheel: w }; if (!w) delete parts.wheel;
      const cand: Build = { ...base, parts }, e = evaluate(cand, goal);
      const objectiveValue = objective === 'cost' ? e.costUsd : objective === 'weight' ? e.kg : -e.runtimeH;
      const score = [e.fails === 0 && e.goalsMet === 3 ? 0 : 1, e.fails, -e.goalsMet, objectiveValue + (goal.outdoor && f === 'f_ply' ? 50 : 0), e.warns];
      if (!bestScore || less(score, bestScore)) { bestScore = score; best = cand; }
    }
  }
  return best ?? base;
}

// ---- Virtual robots ----

export type VirtualSensor = 'tof' | 'camf' | 'camd' | 'lidar' | 'imu' | 'bump' | 'enc';
export const VIRTUAL_SENSORS: Record<VirtualSensor, { rangeM?: number; fovDeg?: number }> = {
  tof: { rangeM: 1.4, fovDeg: 45 }, camf: { rangeM: 3, fovDeg: 60 }, camd: {}, lidar: { rangeM: 4, fovDeg: 360 }, imu: {}, bump: {}, enc: {},
};
export type VirtualBase = 'two-wheel' | 'four-wheel' | 'arm';
export const VIRTUAL_BASES: Record<VirtualBase, { lengthM: number; widthM: number }> = {
  'two-wheel': { lengthM: 0.6, widthM: 0.45 }, 'four-wheel': { lengthM: 0.9, widthM: 0.6 }, arm: { lengthM: 0.6, widthM: 0.6 },
};
export interface VirtualRobot {
  id: string; base: VirtualBase; lengthM: number; widthM: number;
  x: number; z: number; heading: number;
  sensors: { type: VirtualSensor; aimDeg: number }[];
}
/** The virtual robot a build becomes in the 3D world. */
export function virtualFromBuild(id: string, build: Build): Omit<VirtualRobot, 'x' | 'z' | 'heading'> {
  const sensors = SLOT_KEYS.map((k) => partById(build.parts[k])).filter((p): p is RobotPart => !!p?.sensor)
    .map((p) => ({ type: p.sensor!, aimDeg: p.id === 's_tof2' ? 180 : 0 }));
  if (build.parts.motor) sensors.push({ type: 'enc', aimDeg: 0 });
  return { id, base: (partById(build.parts.motor)?.volt ?? 12) > 12 ? 'four-wheel' : 'two-wheel', lengthM: build.deck.lengthM, widthM: build.deck.widthM, sensors };
}

/** Obstacles of the sample bay (metres; x across 20 m, z across 12 m): racks and pallets. */
export const SAMPLE_BAY = {
  sizeM: [20, 12] as [number, number],
  obstacles: [[-6, -2.6, 4, 1], [-6, 2.6, 4, 1], [0, 2.6, 4, 1], [6, 2.6, 4, 1], [2, -2, 1.2, 1], [-3, -5.2, 1.2, 1]].map(([x, z, w, d]) => ({ x: x!, z: z!, w: w!, d: d! })),
  route: [[-8.5, 0], [-3, 0], [-3, -4.2], [3, -4.2], [3, 0], [8.6, 0]] as [number, number][],
  slowZone: { x: -8.6, z: 4.3, w: 2.4, d: 3 }, noGo: { x: 4.5, z: -5, w: 3, d: 1.6 }, dock: { x: 8.6, z: 0, w: 1.6, d: 1.6 },
};
export const bayBlocked = (x: number, z: number) =>
  Math.abs(x) > SAMPLE_BAY.sizeM[0] / 2 - 0.05 || Math.abs(z) > SAMPLE_BAY.sizeM[1] / 2 - 0.05 || SAMPLE_BAY.obstacles.some((o) => Math.abs(x - o.x) < o.w / 2 && Math.abs(z - o.z) < o.d / 2);
/** Distance a ray travels from (x, z) at angle a (radians; 0 = +x, counter-clockwise seen from above) before it hits something. */
export function rayDistance(x: number, z: number, a: number, maxM: number): number {
  for (let d = 0.05; d < maxM; d += 0.04) if (bayBlocked(x + Math.cos(a) * d, z - Math.sin(a) * d)) return d;
  return maxM;
}
export function sensorAngles(r: VirtualRobot, s: { type: VirtualSensor; aimDeg: number }): number[] {
  const spec = VIRTUAL_SENSORS[s.type], n = s.type === 'lidar' ? 72 : 15, base = r.heading + (s.aimDeg * Math.PI) / 180;
  if (!spec.fovDeg) return [];
  return Array.from({ length: n }, (_, i) => (spec.fovDeg === 360 ? base + (i / n) * 2 * Math.PI : base + (i / (n - 1) - 0.5) * (spec.fovDeg! * Math.PI) / 180));
}
/** The nearest thing a sensor sees, in metres, or undefined for sensors without range. */
export function sensorReading(r: VirtualRobot, s: { type: VirtualSensor; aimDeg: number }): number | undefined {
  const spec = VIRTUAL_SENSORS[s.type]; if (!spec.rangeM) return undefined;
  return Math.min(...sensorAngles(r, s).map((a) => rayDistance(r.x, r.z, a, spec.rangeM!)));
}

// ---- What is saved ----

const yamlNum = (n: number) => Number(n.toFixed(3)).toString();
const round3 = (n: number) => Number(n.toFixed(3));
/** The robot's entry as saved in robot.yaml (the gateway merges it by id): virtual, deck, parts, mounts, positions. */
export function robotEntry(build: Build): Record<string, unknown> {
  const slots = SLOT_KEYS.filter((k) => build.parts[k]);
  const entry: Record<string, unknown> = { virtual: true, deck_m: [round3(build.deck.lengthM), round3(build.deck.widthM)], parts: Object.fromEntries(slots.map((k) => [k, build.parts[k]])) };
  const mounts = slots.filter((k) => build.mounts[k] && !build.positions[k]);
  if (mounts.length) entry.mounts = Object.fromEntries(mounts.map((k) => [k, build.mounts[k]]));
  const pos = slots.filter((k) => build.positions[k]);
  if (pos.length) entry.positions_m = Object.fromEntries(pos.map((k) => [k, build.positions[k]!.map(round3)]));
  return entry;
}
/** A virtual robot's entry as saved in robot.yaml. */
export function virtualRobotEntry(r: VirtualRobot): Record<string, unknown> {
  return { virtual: true, base: r.base, deck_m: [round3(Math.min(1, Math.max(0.4, r.lengthM))), round3(Math.min(0.7, Math.max(0.3, r.widthM)))], sensors: r.sensors.map((s) => ({ type: s.type, aim_deg: s.aimDeg })) };
}
/** The robot's entry in robot.yaml (KOY Robotics). */
export function robotYaml(name: string, build: Build, opts: { virtual: boolean }): string {
  const slots = SLOT_KEYS.filter((k) => build.parts[k]);
  const lines = [
    '# robot.yaml: the robots in this project (KOY Robotics). Review changes like code.',
    'robots:',
    `  - id: ${name}`,
    `    virtual: ${opts.virtual}`,
    `    deck_m: [${yamlNum(build.deck.lengthM)}, ${yamlNum(build.deck.widthM)}]`,
    '    parts:',
    ...slots.map((k) => `      ${k}: ${build.parts[k]}`),
  ];
  const mounts = slots.filter((k) => build.mounts[k] && !build.positions[k]);
  if (mounts.length) lines.push('    mounts:', ...mounts.map((k) => `      ${k}: ${build.mounts[k]}`));
  const pos = slots.filter((k) => build.positions[k]);
  if (pos.length) lines.push('    positions_m:  # forward, up from the deck top, right', ...pos.map((k) => `      ${k}: [${build.positions[k]!.map(yamlNum).join(', ')}]`));
  return lines.join('\n') + '\n';
}
/** The bill of materials as CSV. */
export function bomCsv(build: Build): string {
  const rows = SLOT_KEYS.filter((k) => build.parts[k]).map((k) => { const p = partById(build.parts[k])!; return `${k},"${p.name.replace(/"/g, '""')}",1,${p.costUsd}`; });
  const frame = partById(build.parts.frame);
  const total = rows.length ? SLOT_KEYS.reduce((a, k) => a + (partById(build.parts[k])?.costUsd ?? 0), 0) + (frame ? Math.round(frame.costUsd * (deckArea(build.deck) - 1)) : 0) : 0;
  return ['slot,part,qty,unit_usd', ...rows, `total,,,${total}`].join('\n') + '\n';
}
