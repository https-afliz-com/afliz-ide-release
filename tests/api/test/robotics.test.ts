/**
 * Robotics (KOY Pro): the robot builder's model (@koy/shared robotics) and the gateway's robot.yaml (docs/robotics/PRD.md).
 * The model checks are codes with values; the app turns them into sentences.
 */
import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import {
  bomCsv, centreOfGravity, emptyBuild, evaluate, geometry, parseGoal, robotEntry, robotYaml, search, sensorReading, virtualFromBuild,
  type Build,
} from '@koy/shared';
import { COMMUNITY, startServer, type RunningServer } from '../gateway';
import { license } from './signing';

const goal = parseGoal('Carry 20 kg totes between racks for 6 hours indoors at 0.5 m/s');
const codes = (b: Build) => evaluate(b, goal).checks.map((c) => c.code);
const starter = (): Build => ({ ...emptyBuild(), parts: { frame: 'f_ply', motor: 'm_12', wheel: 'w_65', driver: 'd_l298', battery: 'b_12', brain: 'c_s3', front: 's_tof' } });

describe('robot builder model', () => {
  it('reads a goal from plain words', () => {
    expect(goal).toEqual({ payloadKg: 20, hours: 6, speedMps: 0.5, outdoor: false, floorTags: true, mapping: false });
    expect(parseGoal('map the hall outdoors')).toMatchObject({ payloadKg: 10, hours: 4, outdoor: true, mapping: true });
  });

  it('checks a starter build: weak driver, no 5 V supply, no e-stop', () => {
    const c = codes(starter());
    expect(c).toEqual(expect.arrayContaining(['driver-current', 'no-5v', 'no-estop', 'no-bumper', 'runtime', 'speed']));
    expect(evaluate(starter(), goal).fails).toBeGreaterThanOrEqual(3);
  });

  it('builds for the goal: every combination, best first', () => {
    const cheap = search(starter(), goal, 'cost', 'all'); const e = evaluate(cheap, goal);
    expect(e.fails).toBe(0); expect(e.goalsMet).toBe(3);
    expect(cheap.parts).toMatchObject({ estop: 's_estop', buck: 'p_buck', bump: 's_bump', down: 's_c2640' });
    const long = search(starter(), goal, 'runtime', 'all');
    expect(evaluate(long, goal).runtimeH).toBeGreaterThan(e.runtimeH);
    // Outdoors, heavy and fast: hub motors with a BLDC driver
    const out = search(emptyBuild(), parseGoal('Carry 60 kg outdoors for 4 hours at 1 m/s'), 'cost', 'all');
    expect(out.parts).toMatchObject({ motor: 'm_hub', driver: 'd_bldc' }); expect(out.parts.wheel).toBeUndefined();
  });

  it('knows parts that do not go together', () => {
    const b = search(starter(), goal, 'cost', 'all');
    expect(codes({ ...b, parts: { ...b.parts, motor: 'm_hub' } })).toContain('hub-needs-bldc');
    expect(codes({ ...b, parts: { ...b.parts, motor: 'm_12' } })).toContain('motor-overvolted');
    expect(codes({ ...b, parts: { ...b.parts, extra: 's_tof2' } })).toContain('i2c-clash');
    expect(codes({ ...b, parts: { ...b.parts, front: 's_camf', down: 's_c2640', extra: 's_lidar' } })).toContain('pins');
  });

  it('checks where parts sit, and the balance loaded or empty', () => {
    const b = search(starter(), goal, 'cost', 'all');
    expect(codes(b).filter((c) => ['imu-off-axis', 'overlap', 'weight-back'].includes(c))).toEqual([]);
    expect(codes({ ...b, positions: { imu: [0.2, 0.01, 0.12] } })).toContain('imu-off-axis');
    const corner: Build = { ...b, positions: { battery: [-0.2, 0.04, -0.13] } };
    expect(evaluate(corner, goal).checks.find((c) => c.code === 'weight-back')?.vars.when).toBe('empty');
    expect(centreOfGravity(corner, 0).x).toBeLessThan(-0.06);
    expect(codes({ ...b, mounts: { estop: 'front-top' }, positions: { estop: [0, 0.06, 0] } })).toContain('estop-reach');
  });

  it('scales with the deck: spots, cost and weight', () => {
    const b = search(starter(), goal, 'cost', 'all'); const big: Build = { ...b, deck: { lengthM: 0.9, widthM: 0.44 } };
    expect(geometry(big).at('front')![0]).toBeCloseTo(0.27 * 1.5, 3);
    expect(evaluate(big, goal).costUsd).toBeGreaterThan(evaluate(b, goal).costUsd);
    expect(evaluate(big, goal).kg).toBeGreaterThan(evaluate(b, goal).kg);
  });

  it('writes the robot.yaml entry and the bill of materials', () => {
    const b: Build = { ...search(starter(), goal, 'cost', 'all'), positions: { battery: [-0.1, 0.04, 0] } };
    expect(robotEntry(b)).toMatchObject({ virtual: true, deck_m: [0.6, 0.44], positions_m: { battery: [-0.1, 0.04, 0] } });
    expect(robotYaml('build-a', b, { virtual: true })).toContain('  - id: build-a\n    virtual: true\n');
    const csv = bomCsv(b).trim().split('\n');
    expect(csv[0]).toBe('slot,part,qty,unit_usd'); expect(csv.at(-1)).toBe(`total,,,${evaluate(b, goal).costUsd}`);
  });

  it('turns a build into a virtual robot whose sensors read the bay', () => {
    const v = { ...virtualFromBuild('build-a', search(starter(), goal, 'cost', 'all')), x: -1, z: 1.5, heading: 0 };
    expect(v.sensors.map((s) => s.type)).toEqual(expect.arrayContaining(['tof', 'camd', 'imu', 'bump', 'enc']));
    // A rack sits 1.1 m ahead (its face at z = 2.1 is beside, the rack at x = 0 spans −2…2): facing +x, the ToF sees open floor.
    expect(sensorReading(v, v.sensors.find((s) => s.type === 'tof')!)).toBeGreaterThan(1);
    expect(sensorReading({ ...v, heading: -Math.PI / 2 }, { type: 'tof', aimDeg: 0 })).toBeLessThan(1);
  });
});

describe('robotics in the gateway (KOY Pro)', () => {
  let srv: RunningServer; let pid = ''; let repo = '';
  const api = async (method: string, url: string, body?: unknown) => {
    const r = await fetch(`${srv.url}/api/v1${url}`, { method, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: body ? JSON.stringify(body) : undefined });
    const text = await r.text(); return { status: r.status, json: text ? JSON.parse(text) : null };
  };
  beforeAll(async () => {
    repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-robotics-repo-'));
    execSync('git init -q -b main && git config user.email t@t && git config user.name t && git commit -q --allow-empty -m init', { cwd: repo });
    srv = await startServer({ dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-robotics-')), port: 0, token: 't', stubLlm: true });
    pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).json.project.id;
  });
  afterAll(async () => { await srv?.close(); });

  it.skipIf(COMMUNITY)('free plan: robotics is refused with PLAN_REQUIRED, and /robot offers the upgrade', async () => {
    const r = await api('GET', '/robotics');
    expect(r.status).toBe(403); expect(r.json.error).toMatchObject({ code: 'PLAN_REQUIRED', details: { feature: 'robotics' } });
    expect((await api('PUT', '/robotics/robots/a', { robot: {} })).json.error.code).toBe('PLAN_REQUIRED');
    expect((await api('GET', '/account')).json.features).not.toContain('robotics');
  });

  it('with Pro: reads robot.yaml, saves robots by id with their bill of materials, reports problems', async () => {
    if (!COMMUNITY) expect((await api('POST', '/account/license', { license: license({ features: ['subagents', 'access-tokens', 'multi-folder', 'robotics'] }) })).json).toMatchObject({ plan: 'pro' });
    expect((await api('GET', '/robotics')).json).toEqual({ file: 'robot.yaml', exists: false, robots: [], errors: [] });
    const b = search(starter(), goal, 'cost', 'all');
    const saved = await api('PUT', '/robotics/robots/build-a', { robot: robotEntry(b), bom: bomCsv(b) });
    expect(saved.status).toBe(200); expect(saved.json.written).toEqual(['robot.yaml', 'bom/build-a.csv']);
    await api('PUT', '/robotics/robots/build-b', { robot: { virtual: true, base: 'two-wheel', sensors: [{ type: 'tof', aim_deg: 0 }] } });
    await api('PUT', '/robotics/robots/build-a', { robot: { ...robotEntry(b), deck_m: [0.8, 0.5] } });
    const s = (await api('GET', '/robotics')).json;
    expect(s.robots.map((r: any) => r.id)).toEqual(['build-a', 'build-b']); expect(s.robots[0].deck_m).toEqual([0.8, 0.5]); expect(s.errors).toEqual([]);
    expect(fs.readFileSync(path.join(repo, 'robot.yaml'), 'utf8')).toMatch(/^# robot\.yaml/);
    expect(fs.readFileSync(path.join(repo, 'bom/build-a.csv'), 'utf8')).toContain('slot,part,qty,unit_usd');
    // A broken robot is refused; a hand-edited file with clashing pins is reported.
    expect((await api('PUT', '/robotics/robots/x', { robot: { deck_m: [3, 3] } })).json.error.code).toBe('INVALID_ROBOT');
    fs.writeFileSync(path.join(repo, 'robot.yaml'), 'robots:\n  - id: desk\n    pins: { pan: 11, tilt: 11 }\n');
    expect((await api('GET', '/robotics')).json.errors[0].message).toContain('GPIO 11 is used by both pan and tilt');
  });

  it('/robot lists the robots and opens the robot builder for a goal', async () => {
    const sid = (await api('POST', '/chat/sessions', {})).json.id;
    const st = await api('POST', `/chat/sessions/${sid}/messages`, { text: '/robot' });
    expect(st.json.session.messages.at(-1).text).toContain('Robots in `robot.yaml`: 1');
    expect(st.json.effects).toContainEqual({ type: 'open-robotics', view: 'status' });
    const b = await api('POST', `/chat/sessions/${sid}/messages`, { text: '/robot build carry 20 kg for 6 hours' });
    expect(b.json.effects).toContainEqual({ type: 'open-robotics', view: 'builder', goal: 'carry 20 kg for 6 hours' });
  });
});
