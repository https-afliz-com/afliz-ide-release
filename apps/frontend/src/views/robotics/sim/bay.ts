// The sample bay and its virtual robots as a MuJoCo model (MJCF), written here rather than taken from a library, so it
// carries no third-party licence. Plain functions with no MuJoCo import: the model text can be checked without WASM.
//
// Frames: the 3D view is three.js (y up; a robot faces (cos h, −sin h) on the x–z floor). MuJoCo follows the ROS
// convention of SIMULATION.md §2 (z up). So MuJoCo (X, Y, Z) = view (x, −z, y), and a heading h is a yaw of h about Z.
import { SAMPLE_BAY, type VirtualRobot } from '@koy/shared';

export const WHEEL_R = 0.08;
/** Fixed physics step: 2 ms (500 Hz). */
export const TIMESTEP = 0.002;
/** Loose boxes to push around: [x, z, height of the bottom face] in view coordinates, sizes in metres. */
export const PARCELS: { x: number; z: number; y: number; size: [number, number, number] }[] = [
  { x: -1, z: -1.2, y: 0, size: [0.4, 0.3, 0.3] }, { x: -1, z: -0.7, y: 0, size: [0.4, 0.3, 0.3] }, { x: -1, z: -0.95, y: 0.3, size: [0.4, 0.3, 0.3] },
];

/** What the model was built from: its robots (by id, in order) and their drive actuators. */
export interface BayLayout { robots: { id: string; track: number; left: string[]; right: string[] }[]; parcels: string[] }

const f = (n: number) => (Math.abs(n) < 1e-9 ? '0' : +n.toFixed(4)).toString();
const v = (...n: number[]) => n.map(f).join(' ');
/** MJCF names may hold anything but quotes and angle brackets; robot ids are user-typed, so index them instead. */
const rn = (i: number) => `r${i}`;

function robotXml(r: VirtualRobot, i: number): { xml: string; track: number; act: string; left: string[]; right: string[] } {
  const L = r.lengthM, W = r.widthM, n = rn(i), track = W + 0.06;
  const mass = r.base === 'four-wheel' ? 25 : r.base === 'arm' ? 15 : 8;
  const rgba = r.base === 'four-wheel' ? '0.95 0.7 0.2 1' : r.base === 'arm' ? '0.3 0.75 0.45 1' : '0.35 0.5 0.95 1';
  const wheelXs = r.base === 'four-wheel' ? [L / 3, -L / 3] : [0];
  const wheels = wheelXs.flatMap((x, k) => (['L', 'R'] as const).map((s) => {
    const y = s === 'L' ? track / 2 : -track / 2;
    return `<body name="${n}/w${s}${k}" pos="${v(x, y, WHEEL_R)}"><joint name="${n}/j${s}${k}" type="hinge" axis="0 1 0" damping="0.05"/>`
      + `<geom type="cylinder" size="${v(WHEEL_R, 0.025)}" quat="0.7071 0.7071 0 0" mass="0.4" friction="1.2 0.01 0.001" rgba="0.15 0.15 0.15 1"/></body>`;
  })).join('');
  // Two-wheel bases (and the arm, on a two-wheel base) rest on a frictionless ball caster at each end.
  const casters = r.base === 'four-wheel' ? '' : [1, -1].map((s) => `<geom type="sphere" size="0.04" pos="${v((s * L) / 2 * 0.75, 0, 0.046)}" condim="1" mass="0.1" rgba="0.5 0.5 0.5 1"/>`).join('');
  const arm = r.base === 'arm' ? `<geom type="box" size="0.025 0.025 0.275" pos="0 0 0.555" mass="1" rgba="0.6 0.6 0.6 1"/><geom type="box" size="0.2 0.025 0.025" pos="0.18 0 0.82" mass="0.5" rgba="0.6 0.6 0.6 1"/>` : '';
  const half = r.heading / 2;
  const xml = `<body name="${n}" pos="${v(r.x, -r.z, 0.002)}" quat="${v(Math.cos(half), 0, 0, Math.sin(half))}"><freejoint name="${n}/free"/>`
    + `<geom type="box" size="${v(L / 2, W / 2, 0.11)}" pos="0 0 0.17" mass="${mass}" rgba="${rgba}"/>${casters}${arm}${wheels}</body>`;
  // A velocity servo on every wheel. The torque limit lets the motors accelerate the robot at about 0.6 g, the kind of
  // figure a datasheet-only twin starts from before /robot calibrate measures it. The 4-wheel base is skid-steered: it
  // turns by dragging its wheels sideways, which takes about 2.5 times that torque.
  const total = mass + (r.base === 'arm' ? 1.5 : 0), maxT = ((r.base === 'four-wheel' ? 1.25 : 0.5) * total) / (wheelXs.length * 2);
  const side = (s: 'L' | 'R') => wheelXs.map((_, k) => `${n}/${s}${k}`);
  const act = [...side('L'), ...side('R')].map((a) => `<velocity name="${a}" joint="${a.replace('/', '/j')}" kv="${f(maxT / 2)}" forcerange="${v(-maxT, maxT)}" ctrlrange="-20 20"/>`).join('');
  return { xml, track, act, left: side('L'), right: side('R') };
}

/** The bay, its parcels and `robots` as one MJCF document. */
export function bayMjcf(robots: VirtualRobot[]): { xml: string; layout: BayLayout } {
  const [BW, BD] = SAMPLE_BAY.sizeM;
  const walls = [[0, -BD / 2, BW, 0.05], [0, BD / 2, BW, 0.05], [-BW / 2, 0, 0.05, BD], [BW / 2, 0, 0.05, BD]]
    .map(([x, z, w, d]) => `<geom type="box" size="${v(w! / 2, d! / 2, 0.3)}" pos="${v(x!, -z!, 0.3)}" rgba="0.5 0.5 0.5 0.3"/>`).join('');
  // Racks are solid blocks to the physics (simple shapes, as §1 step 2 asks); pallets with their load are 0.74 m tall.
  const obstacles = SAMPLE_BAY.obstacles.map((o, i) => { const h = i < 4 ? 1.5 : 0.74; return `<geom type="box" size="${v(o.w / 2, o.d / 2, h / 2)}" pos="${v(o.x, -o.z, h / 2)}"/>`; }).join('');
  const parcels = PARCELS.map((p, i) => `<body name="p${i}" pos="${v(p.x, -p.z, p.y + p.size[1] / 2 + 0.001)}"><freejoint/><geom type="box" size="${v(p.size[0] / 2, p.size[2] / 2, p.size[1] / 2)}" mass="3" rgba="0.8 0.6 0.4 1"/></body>`).join('');
  const built = robots.map(robotXml);
  const xml = `<mujoco model="koy-sample-bay">
<option timestep="${TIMESTEP}" integrator="implicitfast"/>
<default><geom friction="0.8 0.005 0.0001"/></default>
<worldbody>
<geom name="floor" type="plane" size="${v(BW / 2, BD / 2, 0.1)}"/>
${walls}${obstacles}
${parcels}
${built.map((b) => b.xml).join('\n')}
</worldbody>
${built.length ? `<actuator>${built.map((b) => b.act).join('')}</actuator>` : ''}
</mujoco>`;
  return { xml, layout: { robots: robots.map((r, i) => ({ id: r.id, track: built[i]!.track, left: built[i]!.left, right: built[i]!.right })), parcels: PARCELS.map((_, i) => `p${i}`) } };
}

/** Wheel speeds (rad/s, left then right) for a forward speed (m/s) and a turn rate (rad/s, positive = left). */
export function wheelSpeeds(forward: number, turn: number, track: number): [number, number] {
  return [(forward - (turn * track) / 2) / WHEEL_R, (forward + (turn * track) / 2) / WHEEL_R];
}

/** A MuJoCo body pose (position, quaternion w x y z) back in view terms. */
export function viewPose(p: ArrayLike<number>, q: ArrayLike<number>): { x: number; y: number; z: number; heading: number } {
  const [w, qx, qy, qz] = [q[0]!, q[1]!, q[2]!, q[3]!];
  return { x: p[0]!, y: p[2]!, z: -p[1]!, heading: Math.atan2(2 * (w * qz + qx * qy), 1 - 2 * (qy * qy + qz * qz)) };
}
