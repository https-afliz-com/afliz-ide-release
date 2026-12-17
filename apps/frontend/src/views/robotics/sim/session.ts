// One running simulation of the bay: compiles the MJCF, steps it in real time and reports body poses. MuJoCo objects
// live on the WASM heap and are not garbage-collected, so dispose() frees them.
import type { MjData, MjModel } from '@mujoco/mujoco';
import type { VirtualRobot } from '@koy/shared';
import { TIMESTEP, bayMjcf, viewPose, wheelSpeeds, type BayLayout } from './bay';
import type { Mujoco } from './mujoco';

export interface SimStats { stepsPerSec: number; stepMs: number; frameMs: number; simTime: number }
export interface Pose { x: number; y: number; z: number; heading: number; quat: [number, number, number, number] }

/** The parts of the robots that the physics model is built from (not their poses). */
export const modelKey = (robots: VirtualRobot[]) => JSON.stringify(robots.map((r) => [r.id, r.base, r.lengthM, r.widthM]));

export class SimSession {
  readonly key: string;
  readonly layout: BayLayout;
  private model: MjModel; private data: MjData;
  private robotBody: number[]; private parcelBody: number[]; private act: { left: number[]; right: number[] }[];
  private owed = 0; private win = { t0: performance.now(), steps: 0, stepMs: 0, frames: 0, frameMs: 0 };
  stats: SimStats = { stepsPerSec: 0, stepMs: 0, frameMs: 0, simTime: 0 };

  constructor(private mj: Mujoco, robots: VirtualRobot[]) {
    const { xml, layout } = bayMjcf(robots); this.layout = layout; this.key = modelKey(robots);
    this.model = mj.MjModel.from_xml_string(xml); this.data = new mj.MjData(this.model);
    const body = mj.mjtObj.mjOBJ_BODY.value, actuator = mj.mjtObj.mjOBJ_ACTUATOR.value;
    this.robotBody = layout.robots.map((_, i) => mj.mj_name2id(this.model, body, `r${i}`));
    this.parcelBody = layout.parcels.map((n) => mj.mj_name2id(this.model, body, n));
    const id = (n: string) => mj.mj_name2id(this.model, actuator, n);
    this.act = layout.robots.map((r) => ({ left: r.left.map(id), right: r.right.map(id) }));
    mj.mj_forward(this.model, this.data);
  }

  /** Advance by `realDt` seconds of wall time in fixed steps; a slow frame never asks for more than 50 ms. */
  advance(realDt: number, frameMs: number) {
    this.owed = Math.min(this.owed + realDt, 0.05);
    const n = Math.floor(this.owed / TIMESTEP); this.owed -= n * TIMESTEP;
    const t0 = performance.now(); for (let i = 0; i < n; i++) this.mj.mj_step(this.model, this.data); const ms = performance.now() - t0;
    const w = this.win; w.steps += n; w.stepMs += ms; w.frames++; w.frameMs += frameMs;
    const now = performance.now();
    if (now - w.t0 >= 1000) {
      this.stats = { stepsPerSec: (w.steps * 1000) / (now - w.t0), stepMs: w.steps ? w.stepMs / w.steps : 0, frameMs: w.frames ? w.frameMs / w.frames : 0, simTime: this.data.time };
      this.win = { t0: now, steps: 0, stepMs: 0, frames: 0, frameMs: 0 };
    }
  }

  /** Steps as fast as possible (no real-time pacing): steps per second this machine can compute for the model. */
  bench(steps: number): number {
    const t0 = performance.now(); for (let i = 0; i < steps; i++) this.mj.mj_step(this.model, this.data);
    return (steps * 1000) / (performance.now() - t0);
  }

  /** Drive robot `i`: forward in m/s, turn in rad/s (positive turns left). */
  drive(i: number, forward: number, turn: number) {
    const a = this.act[i], r = this.layout.robots[i]; if (!a || !r) return;
    const [l, rt] = wheelSpeeds(forward, turn, r.track), ctrl = this.data.ctrl as Float64Array;
    for (const k of a.left) ctrl[k] = l;
    for (const k of a.right) ctrl[k] = rt;
  }

  private pose(b: number): Pose {
    const p = (this.data.xpos as Float64Array).subarray(b * 3, b * 3 + 3), q = (this.data.xquat as Float64Array).subarray(b * 4, b * 4 + 4);
    return { ...viewPose(p, q), quat: [q[0]!, q[1]!, q[2]!, q[3]!] };
  }
  robotPose(i: number): Pose | null { const b = this.robotBody[i]; return b === undefined || b < 0 ? null : this.pose(b); }
  parcelPose(i: number): Pose | null { const b = this.parcelBody[i]; return b === undefined || b < 0 ? null : this.pose(b); }

  /** Put a free body at a pose (view coordinates; `quat` is MuJoCo's w x y z), at rest. */
  private place(b: number, x: number, y: number, z: number, quat: readonly number[]) {
    const j = (this.model.body_jntadr as Int32Array)[b]!, qa = (this.model.jnt_qposadr as Int32Array)[j]!, va = (this.model.jnt_dofadr as Int32Array)[j]!;
    (this.data.qpos as Float64Array).set([x, -z, y, ...quat], qa); (this.data.qvel as Float64Array).fill(0, va, va + 6);
  }
  /** Move robot `i` to where the user put it (dragged or nudged while paused). */
  setRobotPose(i: number, x: number, z: number, heading: number) {
    const b = this.robotBody[i]; if (b === undefined || b < 0) return;
    this.place(b, x, 0.002, z, [Math.cos(heading / 2), 0, 0, Math.sin(heading / 2)]); this.mj.mj_forward(this.model, this.data);
  }
  /** Carry the loose parcels over from another session (after the robots changed and the model was rebuilt). */
  copyParcels(from: SimSession) {
    this.parcelBody.forEach((b, i) => { const p = from.parcelPose(i); if (p && b >= 0) this.place(b, p.x, p.y, p.z, p.quat); });
    this.mj.mj_forward(this.model, this.data);
  }

  dispose() { this.data.delete(); this.model.delete(); }
}
