# KOY Robotics: 3D simulation and world mapping

_Draft, 2026-11-07, part of the [Robotics PRD](PRD.md) (Phase 2). Only spike E (MuJoCo in the browser) is built; the rest
needs the spikes at the end before the TRD. Mockup: [docs/mockups/robotics.html](../mockups/robotics.html) → 3D world, Scan and map, Sim
vs real._

## Goal: close to 100%, measured

A simulator can't match reality exactly: floors get dirty, batteries sag, light changes by the hour. So "near 100%" is
two numbers we measure and push up, per scenario:

1. **Agreement.** For each measure (stop distance, final position, tag read rate, motor current, delays):
   `agreement = 1 − |sim − real| ÷ real`, over the last 20 real runs of that scenario. Safety measures must reach ≥ 95%
   before the robot may run that scenario on the real floor.
2. **Prediction rate.** Of the failures that happened on the real robot, how many the simulator showed first. This is
   the number that reduces risk, and the one we aim to bring to 100%.

## The loop

```
scan the place ─▶ build the 3D world ─▶ calibrate the twin (inner factors)
                                              │
     ┌────────────────────────────────────────┘
     ▼
randomized runs (outer factors) ─▶ real-floor gate ─▶ real run, recorded
     ▲                                                     │
     └──── recalibrate ◀── compare: replay the run in sim ◀┘
```

Every real run makes the twin better. That loop, run by agents with a person approving each hardware step, is what
sets KOY apart from a simulator alone.

## 1. Scanning a place

| Way to capture | Good for | Accuracy (to verify) | When |
|---|---|---|---|
| Phone or tablet LiDAR walk-through | Rooms, aisles, racks, the collision mesh | about 1–2 cm | Default: minutes, no special kit |
| Video → photogrammetry or Gaussian splats | What the robot's camera sees: textures, light | depends on coverage | When camera tests need realistic images |
| Robot-mounted LiDAR SLAM | Large sites, keeping the map current | a few cm | Phase 3, with a Pi 5 or Jetson |
| Floor plan or CAD | Sites you can't visit yet | as drawn | A first rough world |

Steps, each a reviewed result in `world/`:

1. **Capture.** Walk the place with the phone: scan plus 4K video. Upload with `/robot world scan`.
2. **Clean.** Remove noise and moving people, flatten the floor, and simplify the mesh into collision shapes (boxes,
   planes) the physics engine handles quickly. The detailed mesh stays for camera images.
3. **Label.** An agent proposes objects (rack, pallet, door, dock, charger) and zones from the mesh and photos. A person
   confirms or fixes each one. Common objects come from a library with real sizes, for example a EUR pallet
   1200 × 800 × 144 mm. Objects that matter and aren't in the library are scanned on their own with the phone.
4. **Survey the tags.** `/robot world survey` drives the robot slowly (0.2 m/s) over the grid, a hardware action. Every
   tag sighting plus odometry goes into one least-squares solve (a pose graph), giving each tag's real position with an
   uncertainty. It also finds tags that were placed wrong, moved or worn.
5. **Measure materials and light.** A push test per floor type for friction; lux readings at a dozen points, morning and
   evening; ToF readings on dark, shiny and transparent surfaces.
6. **Verify.** The robot drives a known check route. KOY replays it and scores agreement before the world is used.

A world goes stale when the place changes. When real tag fixes disagree with `tags.yaml`, or ToF sees an obstacle the
map doesn't have, KOY flags the world for a partial rescan.

## 2. How the 3D world is structured

Coordinates follow the ROS convention: metres, right-handed, z up, origin at a surveyed corner tag.

```
world/
├─ world.yaml        layers, origin, units, version, which robot models it was checked with
├─ visual.glb        textured mesh, for camera images
├─ collision.glb     simple shapes, for physics
├─ objects.yaml      each object: class, pose, size, mass, material, movable or fixed
├─ tags.yaml         tag id → pose and uncertainty (from the survey)
├─ materials.yaml    friction per floor area, reflectivity per surface, lux map
├─ zones.yaml        no-go, slow and people areas, with speed limits
├─ actors.yaml       people and forklifts: routes, speeds, how often
└─ layout.lif.json   the VDA 5050 route: nodes and edges (VDA's layout format, LIF)
```

The raw scan stays out of git (it's large). Everything above is text or a small binary, versioned, and reviewed like
code, so a change to the world shows up in a diff.

| Layer | Feeds |
|---|---|
| Geometry | Collisions, ToF ranges, camera images |
| Semantics | Scenarios ("pallet left in the aisle"), object detection tests |
| Fiducials | Tag fixes for the estimator, including real placement error |
| Materials and light | Wheel slip, ToF dropouts, blur and exposure |
| Zones and route | Mission planning, speed limits, VDA 5050 orders |
| Actors | People crossing, forklifts, blocked aisles |

## 3. Inner factors: the robot

Measured on the real robot, then fitted by `/robot calibrate` from recordings.

| Part | How it's measured | What the twin models |
|---|---|---|
| Motors and brakes | Step tests at several loads | Torque, friction, braking distance, current |
| Wheels and encoders | Drive straight on each floor type | Counts per metre, slip by floor and payload |
| Camera | Checkerboard; recordings at speed under each light | Lens, rolling-shutter readout, exposure vs lux, blur, noise |
| ToF VL53L5CX | Fixed targets at known distances and surfaces | Per-zone noise, dropouts, multipath |
| IMU BNO085 | Two-hour still recording | Bias, noise, drift |
| Firmware timing | ESP32 traces | Capture-to-fix delay, control-loop jitter, MQTT latency |
| Battery | Discharge under load | Voltage sag by charge and current |
| Desk robot servos and mic | Step tests; recordings at 15 cm and 1 m | Speed, overshoot; room noise and gain |

## 4. Outer factors: the world around it

Each randomized run picks values inside ranges measured on site, not invented ones.

| Factor | Example range | Why it matters |
|---|---|---|
| Light | 50–1000 lx, flicker | Tag detection and blur |
| Floor friction | μ 0.3–0.9, wet patches | Slip, braking distance |
| Speed and payload | 0.2–1.0 m/s, 0–50 kg | Blur, stopping, motor current |
| Tag wear | 0–60% | Missed or wrong fixes |
| People and forklifts | Routes, speed, sudden steps out | Safety stops |
| Wi-Fi | Dropouts, latency | Mission and VDA 5050 behaviour |

## 5. Running the real code in the simulator

The closer the simulated code is to the flashed firmware, the more the result can be trusted:

1. **Software in the loop (first).** The control, estimator, mission and safety code is compiled for the computer, with
   the hardware abstraction layer swapped for simulated sensors. FreeRTOS's POSIX port keeps the task structure. The sim
   and the code advance together in 1 ms steps, so runs repeat exactly.
2. **Emulated chip (to check).** Espressif's QEMU fork runs the real binary. ESP32-S3 support and peripheral coverage
   need checking.
3. **Hardware in the loop (Phase 3).** The real board on a bench, with the simulator feeding its sensors.

## 6. The robot's own body and incidents

The robot is scanned like the place: a baseline 3D scan plus hand measurements (weight, centre of mass, wheel size,
sensor positions), then rescans on a schedule and after collisions. Differences over 0.5 mm update the twin. Health
signals from telemetry catch wear between scans. When something goes wrong, the recorded inputs are replayed through
the same firmware in the twin: a failure that repeats there is software or the map, and agents fix it; a clean replay
means something physical changed, and a person repairs it. Details: PRD F2.10–F2.12.

## 7. Engine

The engine must run on macOS and Windows (Linux releases are paused):

| Engine | Strengths | Problems for us |
|---|---|---|
| MuJoCo | Accurate contacts, fast, runs on Mac and Windows, has a WebAssembly build | Camera rendering is basic |
| Gazebo | ROS 2 native, sensors built in | Weak on macOS |
| NVIDIA Isaac Sim | Best rendering and sensors | Needs an NVIDIA GPU, no macOS |
| Webots | Cross-platform, robot library | Less accurate contacts |

Proposal: MuJoCo for physics, camera images rendered from `visual.glb`, and the IDE's 3D view in WebGL. Revisit Gazebo
when ROS 2 and Linux come back in Phase 3.

## 8. Risks

- **Overfitting.** A twin tuned to past runs can look perfect and still miss new failures. Hold back some real runs
  from calibration and score on those.
- **Camera realism.** Rolling-shutter blur at 160×120 decides tag detection. It's the hardest sensor to get right.
- **People.** Real behaviour is varied; use recorded walking patterns where possible.
- **Compute.** Hundreds of randomized runs per change: run them in parallel on the developer's machine or an office
  machine, never only one at a time.
- **Stale worlds.** Places change; the rescan trigger in step 6 above has to work.

## Spikes before the TRD

- **A.** Camera images from MuJoCo at 160×120: tag read rate compared with the real camera at the same speeds and light.
- **B.** The AGV's tasks on FreeRTOS's POSIX port, stepped in lockstep with the simulator.
- **C.** A phone scan of one room: collision mesh error against tape measurements.
- **D.** Tag survey on a 4 × 4 m grid: solved positions against measured ones.
- **E.** MuJoCo's WebAssembly build stepping the 3D world in the IDE. **Done 2026-12-02**, results below.

### E. MuJoCo in the browser: results (2026-12-02)

**What was built.** `apps/frontend/src/views/robotics/sim/`: `mujoco.ts` loads the official build
([`@mujoco/mujoco`](https://github.com/google-deepmind/mujoco/tree/main/wasm) 4.1.0, Apache-2.0, published by Google
DeepMind) when the 3D world opens; `bay.ts` writes the sample bay and the virtual robots as MJCF; `session.ts` compiles
it, steps it and reads body poses. The 3D world has **Run sim**, **Pause** / **Resume** and **Reset sim**. While the sim
runs, held arrow keys drive the selected robot's wheels through velocity servos, the robots push three loose parcels,
racks and walls stop them, and ToF readings, the 2D check and the robot card follow the physics. Reset puts every robot
back where the run started. Adding or removing a robot mid-run rebuilds the model and keeps everything where it was.
When the sim is idle, step-driving and dragging work as before.

**Model.** Our own MJCF, no third-party asset: floor, walls, racks as solid boxes, pallets 0.74 m tall, three 3 kg
parcels. Each robot is a free body with a chassis box. The 2-wheel base and the arm base have two driven wheels and two
frictionless ball casters. The 4-wheel base is skid-steered. Timestep 2 ms (500 Hz), `implicitfast` integrator. Masses
and motor torques are datasheet-style guesses, not calibrated. The MuJoCo licence text is in `sim/LICENSE-MUJOCO.txt`
because the npm package ships none.

**Numbers (MacBook with Apple M3, Chromium 156 via Playwright, WebGL on Metal, 1440 × 900):**

| Robots in the bay | Physics steps/s, flat out (browser) | Same in Node 22 | Cost of one step | Frame time, sim running |
|---|---|---|---|---|
| 0 (bay + parcels) | | 77,400 | | |
| 1 | 56,000–61,700 | 56,800 | 0.024 ms | 16.7 ms (60 fps, p95 16.8) |
| 3 | 35,800–37,100 | 32,300 | 0.038 ms | 16.7 ms (60 fps, p95 16.8) |
| 10 | 11,500–14,300 | 8,900 | 0.090 ms | 16.7 ms (60 fps, p95 16.8) |

- Real time needs 500 steps/s; it held exactly 500 in every case. With 10 robots the physics uses under 1 ms of each
  16.7 ms frame, so a single thread has roughly 25× headroom for real time, or that much speed-up for batch runs.
- Our per-frame JS (stepping, pose write-back, the three.js loop) took under 1 ms. No long tasks.
- Download: `mujoco.wasm` is 5.9 MB (1.66 MB gzipped) plus a 107 kB loader chunk, fetched only when the 3D world opens.
  Compile plus first model took 73–380 ms on a cold browser.
- The Claude app's built-in browser pane throttled frames to 33–66 ms while hidden, idle or running alike. Measure frame
  time in a visible window or headless Chromium, not a hidden pane.

**What didn't work, or needs work:**

1. **The built app's CSP blocks it (blocker for shipping).** Embind's generated glue in the official build calls
   `new Function`. The built `index.html` sets `script-src 'self'`, so loading fails with an `EvalError` and **Run sim**
   shows "Physics couldn't start". Adding `'wasm-unsafe-eval'` is not enough, and dev mode has no CSP, so it only shows
   in a build. Checked: the same build runs in a **module Web Worker** on the built page, because the page's meta CSP
   doesn't apply to a worker script and neither the Tauri shell (`csp: null`) nor the server sends a CSP header.
   **Recommendation: move `SimSession` into a worker** that posts pose arrays each frame. That also takes physics off
   the UI thread, which batch runs need anyway. Other options: allow `'unsafe-eval'` (weakens the CSP for the whole app),
   or build MuJoCo ourselves with `-sDYNAMIC_EXECUTION=0` (we'd maintain an Emscripten build).
2. **Skid-steer turns poorly.** The 4-wheel base drives straight well but turns at only about 0.2 rad/s of the 1.5 asked,
   even with 2.5× torque: MuJoCo's isotropic wheel friction resists the sideways scrub. Fix with a calibrated friction
   model (for example lower lateral friction through `condim` and `priority`, or mecanum-style rollers), measured on the
   real robot.
3. **Wheel–caster balance is touchy.** With the casters exactly at wheel height, the casters carried the weight and the
   wheels slipped (0.2 m in 3 s instead of 1.8 m). Raising the casters 6 mm fixed it. Calibrated twins need measured
   ride heights.
4. **The 3D view's robot meshes are still the old boxes.** Two-wheel bases show four wheels and the wheels don't spin.
   Fine for a spike; the twin's `visual.glb` replaces them later.
5. **Memory is manual.** MuJoCo objects live on the WASM heap; `SimSession.dispose()` frees model and data. Any new
   wrapper must do the same or it leaks.
6. **The package is marked WIP** by DeepMind ("Windows support remains experimental" in its README). Re-test on
   Windows before relying on it there.

