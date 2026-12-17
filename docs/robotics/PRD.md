# KOY IDE 2 Robotics — product requirements (PRD)

_Draft, 2026-11-07. Status: the first slice is built on branch `feat/robotics` (Robotics view, Pro only: robot builder,
virtual robots in the 3D world and 2D check, robot.yaml, `/robot`); the rest is not built. Mockup:
[docs/mockups/robotics.html](../mockups/robotics.html). Technical requirements (TRD) follow after approval._

## Overview and goals

KOY IDE 2 becomes a platform for building robots, not only software. A developer opens a robot project, and the same
agent team that writes and tests web code also writes firmware, builds it, tests it in a simulator, flashes the real
board and reads its logs. A person stays in charge of every moment the hardware can move.

The first two reference robots prove it from both ends:

- **AGV prototype**: an ESP32-S3 real-time controller (motor PID, odometry, safety supervisor), a downward camera reading
  an AprilTag floor grid, MQTT with VDA 5050 as the fleet target, and an optional ROS 2 computer over micro-ROS later.
- **Afliz desk robot**: an ESP32-S3 with voice, screen and servos, with KOY Agents as its brain.

**First purpose: the framework.** KOY Robotics is a framework others build on: the robot workspace, `robot.yaml`, the 3D
twin, the agents and the safety gates. It ships no courses or lessons; anyone can build those on top of it.

Goals:

0. **G0.** A developer with no robot can build and test on the framework: pick a virtual robot, write code, and run
   scenarios in the simulator, offline if needed.
1. **G1.** An agent can take a firmware change from code to "passes in the simulator" without anyone watching.
2. **G2.** Nothing that can move a robot (flash, motor command, mission start) runs without a person approving it, and
   the approval names the device, the firmware and who is watching.
3. **G3.** A new robot is described in one file (`robot.yaml`), so a board, a sensor or a safety limit lives in one place.
4. **G4.** A student or integrator can go from a template to a robot driving the floor grid in one afternoon.

## Users and personas

- **Firmware developer.** Writes ESP-IDF or Rust firmware and wants the agents to do the build, flash and debug loop.
- **Robotics student or lecturer.** Uses KOY IDE in a university course (the Lac Hong pilot is the first candidate).
  Needs templates, a simulator for when there are fewer robots than students, and safe defaults.
- **AGV integrator.** Builds small fleets for warehouses and factories and cares about VDA 5050, logs and repeatable
  tests.

## Features and scope

### Phase 0: harness prerequisites (must land first)

From the 2026-11-04 end-to-end audit. Robotics can't ship until these are fixed:

- **F0.1 Long-running jobs.** `limits.commandMinutes` (up to 240 min) already lets one command run longer. Serial
  monitors and simulator runs still need to be jobs an agent starts, reads while they run, and stops, not one blocking
  command.
- **F0.2 Enforced sandbox.** `access.network` and the container sandbox are enforced before agent code can reach a
  device.
- **F0.3 Device access is its own permission.** USB/serial ports and robot network addresses are listed in `robot.yaml`;
  an agent can open nothing else.

### Phase 1: the framework, with a robot real or virtual

Phase 1 works fully without hardware, so people can build on the framework before they own a robot. Sources and licences for everything below:
[SOURCES.md](SOURCES.md).

#### The robot workspace

- **F1.1 Robotics category.** A new rail item, "Robotics", below Explorer, Source control, Agents, Tasks and
  Connections. Its side panel lists the project's robots and the categories Overview, Simulator, Telemetry, Serial and
  Bench tests; the main area shows the chosen one, and the chat stays open on the right.
- **F1.1a Calm by default (UX rules).** Robotics has a lot of information; the screen shows little of it at once:
  1. **Four stages, not a list of views.** The side panel has the robots and four stages: **Build** (robot builder,
     virtual robots, add a real robot), **Test** (3D world, 2D check, places), **Run** (status, serial, telemetry, bench
     tests) and **Improve** (health and incidents, changes and agents, sim vs real). A stage's views are tabs in the
     header. Robot files stay in Explorer.
  2. **One place for decisions.** Everything waiting for a person (review a fix, flash while watching, approve a speed
     limit after a repair) appears under **Needs you** in the top bar, with one button each. Stages show a count only
     when something needs attention.
  3. **Stop is always one click away**, in the top bar, on every screen.
  4. **One main action per stage:** Run sim in Test, Flash in Run. Nothing else competes in the header.
  5. **Summary first, details folded.** Each view opens with what matters now (at most three cards, or a "Fix next"
     line); tables, layers, factors, diffs and evidence sit in folds that remember whether you opened them.
  6. **Show only what fits.** In the robot builder, clicking a slot shows only the parts that fit it, and a part's card
     lists the parts it can be swapped for.
  7. **Moving is not selecting.** Dragging a part or a robot only moves it; a click selects it and opens its card, and
     × closes the card. Nothing is selected when a view opens, so no card covers the view until you ask for one. After
     a move, the chat speaks only when the new spot raises a check; otherwise a short toast confirms it.
  8. **Focus mode for 3D views.** The 3D world and the robot builder have a **Focus** button: the view fills the window,
     the panels and chat hide, and only the tools for that view float over it (in the world: add a robot, layers; in the
     builder: the part card). **Stop motors** and **Needs you** stay in the top bar. Esc or **Exit focus** returns.
- **F1.2 `robot.yaml`.** One file per robot: board, pins, sensors, actuators, safety limits, how it connects and the
  build/flash commands. Agents read it; KOY refuses an action it doesn't list.
- **F1.3 Templates.** "ESP32-S3 AGV (ESP-IDF, FreeRTOS)" and "ESP32-S3 desk robot (Rust)". The AGV template gives the
  task layout (core 1: control, estimator, safety supervisor; core 0: vision, mission state machine, comms), queues, a
  hardware abstraction layer and a camera-plus-AprilTag test task. Both ship the `.gitignore` for large and personal
  files (see "Where the work is saved").
- **F1.4 Build and flash pipelines.** `koy.yaml` gets `build`, `sim` and `flash` pipelines. `flash` is always a hardware
  action (see Workflow logic).
- **F1.5 Serial monitor for agents.** The serial log is a stream agents can read, filter and wait on ("wait until
  `tag fix` appears"). Crashes are decoded to source lines.
- **F1.6 Robotics in the chat.** The chat drives Robotics the same way it drives tasks and Git. In a project with a
  `robot.yaml`, the Orchestrator treats plain requests ("make it look toward me when it hears Hey KOY") as robot work:
  it plans Firmware, simulator and Safety review steps, and offers `/robot` actions as buttons. A new `/robot` command
  sits next to `/task`, `/git` and `/pipeline` in the command menu:

  | Command | What it does |
  |---|---|
  | `/robot` | Robots in this project and their status |
  | `/robot status [robot]` | Connection, firmware, limits and the last test results |
  | `/robot new <template>` | Add a robot from a template (`esp32s3-agv`, `esp32s3-desk`) |
  | `/robot sim [scenario]` | Run the simulator; scenarios live in `sim/scenarios/` |
  | `/robot bench` | Run the bench tests on the real robot (hardware action) |
  | `/robot flash [robot]` | Build, then flash after approval (hardware action) |
  | `/robot serial [--wait <text>]` | Show the serial log, or wait until a line appears |
  | `/robot send <command>` | Send one command, checked against `robot.yaml` limits (hardware action if it moves) |
  | `/robot rollback` | Flash the previous firmware (hardware action) |
  | `/robot stop` | Stop the motors now (software stop, never needs approval) |

  A hardware action asked for in the chat opens the same approval card as the Flash button; a reply never counts as
  approval. The Robotics rail category and the chat show the same state.

#### Getting started

- **F1.7 Virtual robots.** Three kinds, each labelled with how far to trust it: **calibrated twins** of our own robots
  (desk robot, AGV), **library robots** from MuJoCo Menagerie, TurtleBot3 and permitted robot_descriptions models
  (unverified against reality), and **build your own** from an ESP32-S3 parts catalog (datasheet values only). A virtual
  robot appears as a virtual USB serial device, so detection, `/robot`, Serial, Telemetry and Health work the same as for
  hardware. Hardware approvals are skipped and marked "virtual, nothing moves".
  Virtual robots are built by direct manipulation, not forms: in the 3D world or the 2D check, pick a base (2-wheel,
  4-wheel, arm on a base) and click open floor to place it; click a robot to open its card; add sensors from the card
  and see each one's coverage at once, with live readings and blocked areas (a ToF cone turns red when something is
  close; lidar shows what racks hide); aim a sensor with a slider; drag the robot to move it, or drive it with the arrow
  keys and see what a bumper or ToF would have caught. The card writes the robot's `robot.yaml` entry as you go, saved as
  a change you review. Both views share the same robots and the same world.
- **F1.8 Add a robot (plug and detect).** Plug in by USB; KOY identifies the device in three levels, each safe: listen to
  what it prints (nothing changes); read the chip, flash size and partition table after approval (the robot restarts,
  `nvs` is never read, a full encrypted backup is offered first); probe buses from RAM without touching flash. Then
  guided checks (roll a wheel, press the bumper; a servo nudge or a tone only after approval), a list of every part with
  its source and confidence, and a written `robot.yaml` to review. Last, the chat asks what the robot should do and lists
  what's missing for that goal.
- **F1.9 Set up a place.** A place starts in the chat: a ready-made world (desk, home, classroom, small warehouse) or one
  generated from settings ("6 aisles, racks 4 m, a dock east"). Scanning a real place comes in Phase 2. Every change,
  from the chat, the 3D view or by hand, is a file change you review; measured values beat typed ones; loosening a
  safety zone needs approval.
- **F1.10 Robot builder.** Assemble a complete robot from parts, by drag and drop or by describing it:
  - **Parts catalog:** frames (by material), motors, wheels, drivers, batteries, power, brains, safety parts and
    sensors, each with datasheet values (voltage, current, torque, speed, mass, pins, I2C address) and a price.
  - **Plug and play:** drag a part onto its slot, or click it. Slots that a check flags turn red or amber.
  - **Checks as you build:** voltage between battery, motors and driver; driver current against motor stall current;
    BLDC against brushed; a 5 V supply for the electronics; pins against what the brain has free; I2C address
    clashes; e-stop and bumper present. A missing e-stop keeps motion locked.
  - **Estimates:** cost, weight, payload it can carry (motor torque and frame strength), runtime (battery energy and
    an estimate of power at cruise speed), top speed.
  - **Describe the goal:** "carry 20 kg between racks for 6 hours at 0.5 m/s" sets the targets. **Fill the gaps**
    completes empty slots; **Build for this goal** searches every combination of frame, motor, wheels, driver and
    battery and picks the best for lowest cost, lowest weight or longest runtime, with the sensors the goal implies.
    If nothing in the catalog meets the goal, it shows the closest and says so.
  - **Materials:** try each frame material side by side (cost, weight, payload, runtime) and swap with one click.
  - **Variants:** save builds as A, B, C and compare them; the best value in each column is marked.
  - **Test in the 3D world:** the build drops into the world as a virtual robot with its sensors fitted, for
    scenarios and randomized runs. **Save** writes `bom.csv` and the `robot.yaml` entry as a change you review.
  - **Assembled in 3D:** parts appear on a 3D model of the robot as they're added. Missing parts show as marked spots
    where they belong (required in colour, recommended in grey). Each part goes to a suggested spot with the reason
    (for example: ToF front-centre above the bumper; IMU on the wheel axis; battery low between the drive wheels; e-stop
    at the rear top). The part's card lists other spots, each with its trade-off, and a choice that adds risk becomes a
    check (an IMU off the turning axis, a battery at the rear). Parts can be dragged onto the model, clicked to select,
    and moved from the card or in the chat ("move the battery to the rear", "where should the e-stop go?").
  - **Free placement:** drag any fitted part anywhere on the deck (it stays fully on the deck, in 1 cm steps) and set
    its height on its card; "Back to the suggested spot" undoes it. Checks come from the actual position: IMU distance
    from the turning axis, front sensor set back from the edge or off centre, sensor height, e-stop reach, motor driver
    next to the brain, camera cable length, parts overlapping in 3D, parts hanging over the edge.
  - **Balance:** a centre-of-gravity marker (and its point on the floor) moves as parts move. Checks warn when weight
    sits toward the front or rear (less grip on the drive wheels) or to one side, loaded or empty, and when the robot is
    tall for its track width (may tip in fast turns).
  - **Deck size:** the frame's card sets length and width; frame weight and cost scale with area, wheels, casters, the
    bumper and suggested spots follow the size, and the size carries into the 3D world test.
  - Prices come from supplier price lists the user picks (region and currency); the estimates are first-order and
    are replaced by simulator results, then by sim-vs-real numbers once a real robot exists.

### Phase 2: the 3D twin (the core of the platform)

The platform succeeds if what passes in the simulator also works on the real floor. The goal is near-100% agreement
between simulator and reality, measured per scenario. How it is built: [SIMULATION.md](SIMULATION.md).

- **F2.1 Scan and map.** Turn a real place into a layered 3D world (`world/`): a phone LiDAR scan and video give the mesh;
  KOY proposes labels (racks, pallets, doors, dock) for a person to confirm; the robot surveys the floor tags; floor
  friction, light and surface reflectivity are measured. Each layer is a reviewed file.
- **F2.2 3D twin.** The robot built from `robot.yaml` in a physics engine, driven by the same control code as the
  firmware, with sensor models for the camera, ToF, IMU, encoders and the bumper, and the firmware's real delays.
- **F2.3 Calibrate inner factors.** `/robot calibrate` fits the twin to real recordings: motor and brake behaviour,
  sensor noise and bias, delays and battery sag.
- **F2.4 Randomize outer factors.** `/robot sim --randomize <n>` runs a scenario many times with light, friction, blur,
  payload, tag wear and people varied inside measured ranges. A change passes only if it passes across the range.
- **F2.5 Sim vs real.** Every real run is recorded; `/robot compare` replays it in the twin with the same inputs and
  scores each measure. Gaps go back into calibration, so the twin improves with use.
- **F2.6 Real-floor gate.** A robot may run a scenario on the real floor only when every safety measure of that
  scenario agrees ≥ 95% with reality and the randomized runs pass.
- **F2.7 Quick 2D check.** A fast top-down check of mission logic for every change, before the 3D runs.
- **F2.8 Telemetry.** A live view of MQTT topics with plots and recordings agents can read; recordings feed F2.5.
- **F2.9 Firmware and safety agents.** A **Firmware** sub-agent under Implement (files: `firmware/**`, `robot.yaml`) and
  a **Safety review** sub-agent under AIOps that checks every change to motor control, limits and the safety supervisor.
- **F2.10 Robot body scan.** The robot itself is scanned in 3D (phone or handheld scanner) as a baseline, with weight,
  centre of mass, wheel size and sensor positions measured by hand. `/robot scan body` rescans it on a schedule and after
  any collision, and marks every change over 0.5 mm (a bent bumper, a worn tyre, a moved sensor mount). Changes go into
  the twin and trigger recalibration.
- **F2.11 Health signals.** Each robot learns its own normal from telemetry and warns when a signal leaves it: motor
  current at a given speed, encoders against the IMU on turns, vibration, stuck ToF zones, image sharpness, battery sag,
  servo position against command. Each warning names the likely physical cause. A drop in sim-vs-real agreement is a
  warning too: when the real robot stops matching a calibrated twin, something has changed.
- **F2.12 Incidents.** Every failure or warning above a threshold becomes an incident with an ID (`/robot incident
  <id>`), classified by replay (see Workflow logic):
  - **Software or world map:** agents reproduce, fix and prove it; you approve the flash or the map change.
  - **Physical:** agents make the robot safe (stop or lower the speed limit; lowering is always allowed), open a repair
    ticket with the scan and plots, and after the repair rescan, recalibrate and drive the check route. Raising the
    limit again needs your approval.
  - Hardware-only timing bugs are narrowed down by agents from serial logs and traces; the final proof is on the bench
    with someone watching.

### Phase 3: bigger robots and fleets

- **F3.1 ROS 2 bridge.** micro-ROS link to a Raspberry Pi 5 or Jetson; topics show in Telemetry.
- **F3.2 VDA 5050 view.** Orders, states and the node graph of one or more AGVs.
- **F3.3 Hardware-in-the-loop rig.** A bench robot with its wheels off the floor that the `hil` pipeline can drive.

## User stories and acceptance criteria

- **US-R1 Start a robot project.** As a firmware developer, I pick the AGV template and get a project that builds.
  - The project has `robot.yaml`, `firmware/`, `sim/` and the `build`, `sim` and `flash` pipelines.
  - `build` passes on a fresh install with no hardware connected.
- **US-R2 Describe my robot.** As a developer, I edit `robot.yaml`, and the Robotics view shows my board, sensors and
  limits.
  - An invalid file is refused with the line and the reason.
  - A pin used twice is an error.
- **US-R3 Agent fixes firmware in the simulator.** As a developer, I ask "the robot drifts after 3 m", and the agents
  change the estimator and prove the fix in a simulator scenario before I see the change.
  - The change waits for my review, with the scenario's before and after plots.
  - No hardware action ran.
- **US-R4 Flash with approval.** As a developer, I approve a flash from a card that names the port, the robot, the
  firmware build and its tests.
  - Without approval nothing is written to the device.
  - The card says that someone must be watching the robot, and needs that ticked.
  - The previous firmware is kept so I can roll back in one click.
- **US-R5 Read the robot's log.** As a developer, I see the serial log, and an agent can wait for a line and report what
  it saw.
  - A crash backtrace shows the source file and line.
- **US-R6 Watch telemetry.** As an integrator, I see pose, speed, state and faults live, and can record a run.
- **US-R7 Stop now.** As anyone watching, I press Stop in the Robotics view and the robot's motors stop.
  - Stop is a software command and is labelled as such; the hardware e-stop remains the real safety.
- **US-R8 Safety review.** As a developer, every change to motor control, speed limits or the safety supervisor gets a
  Safety review before it can be flashed.
- **US-R9 Protected flash regions.** As the owner of the desk robot, an agent can only write the regions `robot.yaml`
  lists, so the stock firmware in `ota_0` and the `nvs` partition can't be overwritten by mistake.
  - A flash command with any other offset is refused before it reaches the port.
- **US-R10 Work from the chat.** As a developer, I type `/robot` and see the robot commands in the command menu, or
  ask in plain words, and the Orchestrator plans robot steps and offers `/robot` buttons.
  - `/robot send pan 140` on the desk robot is refused with the limit from `robot.yaml`; nothing is sent.
  - `/robot flash` from the chat opens the approval card; typing "yes" doesn't approve it.
- **US-R11 Teach with fewer robots.** As a lecturer, every student can pass the course scenarios in the simulator, and
  only the final test needs a robot.
- **US-R12 Physical or software.** As an integrator, when the AGV drifts, KOY tells me whether it's the code or the
  robot, with the evidence.
  - The incident shows the replay result, the telemetry warnings and the body scan difference.
  - A physical incident lowers the speed limit at once and opens a repair ticket; raising the limit needs my approval.
- **US-R13 Rescan the robot.** As a developer, after a collision I run `/robot scan body` and see every change over
  0.5 mm against the baseline.
- **US-R14 Build with no robot.** As a developer with no robot, I pick a virtual robot, write code, and run its
  scenarios in the simulator.
  - The robot is labelled calibrated, unverified or generic.
- **US-R15 Plug in and detect.** As a maker, I plug in my ESP32-S3 robot and get a list of its parts with where each
  came from, and a `robot.yaml` to review.
  - Nothing restarts the robot without my approval; `nvs` is never read.
- **US-R16 Review a robot change.** As a developer, a robot task's Changes tab shows the diff, the scenarios, the
  randomized pass rate, sim-vs-real before and after, and the Safety review.
  - `/robot flash` refuses a build that isn't from an applied commit, unless I confirm it for the bench.

## Workflow logic

```
you ─▶ Orchestrator ─▶ Firmware ─▶ Quality (sim scenarios) ─▶ Safety review ─▶ you: review the change
                                                                                │
                                                             hardware action ◀──┘  (flash, move, mission)
                                                             approval card: device · build · tests · "someone is watching"
                                                                                │
                                                             flash ─▶ serial log ─▶ Quality reads it ─▶ result
```

Hardware actions are `flash`, any command that drives an actuator, and starting a mission. Each one:

1. Needs a fresh approval from a person. An approval covers one action and expires after 5 minutes.
2. Shows the device (port or address from `robot.yaml`), the firmware build, its passing tests and its Safety review.
3. Is refused if the device isn't in `robot.yaml` or the build didn't pass `sim`.
4. Is logged with who approved it.

### Incidents: physical or software

```
warning or failure ─▶ replay the recorded inputs through the same firmware in the twin
                           │
          fails in the twin too                         runs clean in the twin
                           │                                   │
          software or world map                          physical change
          agents: reproduce, fix, prove,                 agents: make safe, diagnose, repair ticket
          Safety review                                  person: repairs
          you: approve the flash                         agents: rescan body, recalibrate, check route
                           └──────────────▶ verify ◀───────────┘ ──▶ close
```

## Source control, agents and the Task Composer

Robot work uses the same model as the rest of KOY IDE 2: one agent per job, each in its own Git worktree on an `agent/…`
branch, every change waiting for your review, and agents never committing, pushing or merging. Robotics adds three
things: a simulator report on every change, a rule that only reviewed code reaches a real robot, and robot files that
need the same review as code.

### What lives in the robot's repo

The robot project is the user's own repo (the IDE and each robot stay separate repos).

| In Git | Not in Git |
|---|---|
| `firmware/**`, `robot.yaml`, `koy.yaml` | Raw scans, flash backups, recordings (kept in `.koy/data/`, referenced by hash) |
| `world/**` text files; `visual.glb` and `collision.glb` through Git LFS when large | Secrets: `wifi.local.toml`, `nvs`, keys |
| `sim/scenarios/**`, `twin/calibration/<robot-serial>.yaml` | Build output (`firmware/target/`) |
| `docs/incidents/**` | |

Changes to `robot.yaml` limits, `world/zones.yaml` and the safety supervisor are **safety files**. Unlike other
documents, which KOY applies as soon as they're written, safety files always wait for your review and a Safety review.

### The robot agents

New sub-agents join the existing team (docs/AGENTS.md). The **Files** column is enforced, as today.

| Agent | Lead | Its job | Files it may change | Done means |
|---|---|---|---|---|
| **Firmware** | Implement | Writes firmware and its unit tests; never flashes | `firmware/**`, `robot.yaml` (except limits) | builds, unit tests pass |
| **World Builder** | Explore | Turns scans into worlds, proposes labels, writes scenarios from the chat | `world/**`, `sim/scenarios/**` | world loads, check route scored |
| **Calibration** | Quality | Fits the twin to recordings, replays real runs, scores sim vs real | `twin/calibration/**` | agreement report |
| **Safety review** | AIOps | Reviews every change to motion, limits, zones and the safety supervisor | none | findings, or approval |

Existing agents take on robot work too: **Quality** runs scenarios, randomized runs and (with your approval) bench
tests; the **Troubleshooter** fixes software incidents; **Monitor and Incident Manager** open and close robot incidents
in `docs/incidents/**`. Every hardware action is requested by an agent and approved by you; no agent can perform one.

### A robot change, end to end

```
you ─▶ Orchestrator ─▶ (World Builder) ─▶ Firmware ─▶ Quality ─▶ Safety review ─▶ you: review + Apply & commit
          plan          world/scenario     code +      sim +       findings          │
                        if needed          unit tests  randomized                    ▼
                                                                         flash gate: you, watching
                                                                                     │
                                          Calibration ◀── real or bench run ◀── Quality ◀┘
                                          sim vs real
```

Each step builds on the step before it, as today. The difference is what a step must show before the next one starts.

### The simulator report on every change

A robot task's **Changes** tab, and its card in Source Control, shows next to the diff:

- the scenarios run, pass or fail, and the randomized pass rate (for example 200/200);
- sim-vs-real agreement for the scenarios the change touches, before and after;
- the Safety review's findings;
- what it ran on: commit, world version (`bay-b@v3`) and twin calibration version.

A pull request opened by AIOps carries the same report.

### Only reviewed code reaches a real robot

1. `/robot flash` builds from a commit you have applied, never from an agent's worktree. The firmware's version string
   is that commit (`git describe`), and the robot reports it back, so "what's running" is always a commit.
2. An unreviewed task build can run in the simulator or on a virtual robot at any time. On a real robot it needs a
   second, explicit confirmation and only on the bench stage.
3. Every flash keeps the previous build; `/robot rollback` returns to it after approval.
4. A fleet release is a Git tag; over-the-air updates go to one robot first, then the rest.

### Where the work is saved

Everything a team needs to share is a file in the robot's own Git repo; everything personal stays on the engineer's
computer. Nothing is shared until it's applied, committed and pushed, as with any KOY IDE 2 project.

| What | Where | Shared with the team |
|---|---|---|
| Firmware, `robot.yaml`, `koy.yaml` | The robot's Git repo | Yes, by push and pull request |
| Robot builder: parts, positions, deck size, variants | `robot.yaml`, `bom.csv`, `build/variants.yaml` in the repo | Yes |
| Worlds, scenarios, twin calibration | `world/`, `sim/scenarios/`, `twin/calibration/` in the repo | Yes |
| PRD, TRD, incident reports | `docs/PRD.md`, `docs/TRD.md`, `docs/incidents/` in the repo | Yes |
| An agent's work in progress | A worktree at `<project>/.koy/worktrees/<task>` on branch `agent/<task>-…`, waiting for review | After **Apply & commit** and a push |
| Simulator report for a change | On the task, and in its pull request | Yes, through the pull request |
| Large files (see below) | Personal: on the engineer's computer, in `.gitignore`. Organisation: Git LFS on the org's Git host | Personal: no. Organisation: yes |
| Hardware approvals (who approved which flash or move) | The task's activity log on the engineer's computer, and the incident report | Personal: no. Organisation: decided in its solution design |
| Tasks, chat history, activity logs | KOY IDE 2's data on the engineer's computer | No |
| Agent memory | Encrypted on the engineer's computer | No |
| Secrets: Wi-Fi, keys, flash backups that hold `nvs` | Encrypted on the engineer's computer, never in Git | No, by design |

#### Large files

A file is large if it is over about 10 MB, is a binary that changes often, or can be regenerated (raw simulator runs
come back from the same commit, world version and seed). Code, YAML, scenarios, calibration, small meshes and docs stay
in Git.

| File | Typical size (estimate) | Rule |
|---|---|---|
| Raw scan of a place (LiDAR + 4K video) | 0.5–5 GB per place | Keep the versions a world still uses |
| Detailed mesh for camera images (`visual.glb`) | 20–300 MB | Large file |
| Physics mesh (`collision.glb`) | under 5 MB | Git |
| Camera recording, 160×120 grey at 15 fps | about 1 GB per hour | Large file; keep while an incident refers to it |
| Audio recording, 24 kHz 16-bit | about 170 MB per hour | Large file |
| Randomized simulator runs with sensor data | 100 MB to several GB | Large file; deleted after about 30 days; the summary stays in the pull request |
| Firmware image | 1–4 MB | Kept per flashed commit for rollback, outside Git |
| Flash backup (holds `nvs` with passwords) | 16 MB | Never shared, never in Git, encrypted on one computer |

**Where they go (owner decision, 2026-11-07):**

- **Personal projects:** large files stay on the engineer's computer. The robot templates ship a `.gitignore` that
  keeps them out of Git:

  ```gitignore
  # KOY Robotics: large and personal files stay on this computer
  # Worktrees, raw simulator runs, recordings, the approval log
  .koy/
  # Raw phone scans and recordings
  scans/
  recordings/
  *.mcap
  *.mp4
  *.mov
  *.wav
  *.ply
  *.e57
  *.usdz
  # Detailed mesh for camera images
  world/visual.glb
  # Build output
  firmware/target/
  # Flash backups hold nvs: passwords and tokens
  backups/
  # Wi-Fi and other local secrets
  *.local.toml
  ```

- **Organisations:** large files go to large-file storage (Git LFS) on the organisation's own Git host, set up as part
  of the solution design for that organisation. KOY writes a `.gitattributes` instead of ignoring those paths
  (`scans/** filter=lfs diff=lfs merge=lfs -text`, the same for recordings, `world/visual.glb` and the media types
  above). Firmware images, `.koy/` and secrets stay ignored either way. The host's LFS storage and bandwidth limits and
  costs are part of that design.
- `koy.yaml` records the choice: `storage: { large_files: local }` or `storage: { large_files: lfs }`.

#### Hardware approval records

**Owner decision (2026-11-07):** approval records stay on the engineer's computer, in the task's activity log and the
incident report. For an organisation, where its team-visible record lives is part of that organisation's solution
design. Points that design should cover:

- **Enforcement on the robot, not only a record:** signed firmware with ESP32-S3 Secure Boot, so a robot runs only
  approved builds. Enabling Secure Boot burns eFuses and can't be undone, so it is for new boards, by decision.
- **Proof that someone is there:** motors stay locked after a flash or restart until a button on the robot is pressed.
- **A record that matches the robot:** commit, firmware hash, robot serial or MAC, approver and time; the robot reports
  the running version back, and a mismatch opens an incident.
- **A record that can't be quietly edited:** append-only, hash-chained, signed with the approver's identity.
- **Offline robots:** approvals work locally and sync later.
- **Customer audits:** AGVs near people fall under machinery safety rules (ISO 3691-4 for driverless industrial trucks);
  check what the customer's auditors will ask for.

Two engineers work on the same robot the usual Git way: each task has its own branch, and conflicts in `robot.yaml` or
`world/` files are resolved in review. Safety files always need a person's review, whoever changed them.

### The Task Composer for robots

When the project has a `robot.yaml`, `/task compose` adds a **Robot** section to the existing fields (goal, agent,
acceptance criteria, approval, base branch, model, access, paths, limits):

| Field | Choices | Default |
|---|---|---|
| Robot | robots in `robot.yaml`, virtual robots | the selected robot |
| Stage | sim · bench · floor | sim |
| World | worlds in `world/`, with version | the robot's current world |
| Scenarios that must pass | from `sim/scenarios/` | those touching the changed code |
| Randomized runs | 0–1000 | 200 |
| Hardware actions | none · ask me each time | none |
| Device access | ports and addresses in `robot.yaml`, read-only or read-write | read-only serial |

The scenarios and randomized runs become the task's acceptance criteria. Approval is always "approve every change" for
safety files and motion code, whatever the task's approval setting.

## Business requirements

- **BR-R1.** Robotics needs a KOY account; which plan includes it is an open question.
- **BR-R2.** The templates and simulator work offline, so a classroom without good internet can use them.
- **BR-R3.** All new UI text ships in the 19 app languages.
- **BR-R4.** Releases follow the current platforms (macOS and Windows) until Linux is reopened. Many robotics developers
  use Linux and ROS 2 is Linux-first, so this limits Phase 3.

## Success metrics

- A new user reaches "AGV template builds and passes the sim scenarios" in under 30 minutes.
- At least 80% of firmware changes reach `sim` PASS before a person first looks at them.
- Zero hardware actions run without a recorded approval.
- The Lac Hong pilot runs one course module on it.
- Sim-vs-real agreement ≥ 95% on every safety measure of every scenario cleared for the real floor.
- At least 95% of real-world failures were shown first by the simulator (counted over the last 50 real failures).
- Physical wear (tyres, bumper, sensors) found by health signals or a body scan before it causes a failure, in at least
  80% of physical incidents.
- Every incident classified physical, software or world map within 15 minutes of detection.

## Out of scope

- Courses, lessons and tutoring. KOY Robotics is a framework; teaching content can be built on it by others.
- Safety certification of any kind. KOY Stop and the agents' checks are not safety functions; the hardware e-stop is.
- Photorealistic rendering for its own sake; rendering only needs to be close enough for the robot's camera tests.
- Boards other than ESP32-S3 in Phase 1.
- Running the robot's brain in the cloud.

## First project: afliz-robot in KOY IDE 2

The desk robot keeps its own repo (`afliz-robot`, Rust on ESP-IDF, runs from `ota_1`), separate from KOY IDE. How the
two map together is decided later with the owner; nothing moves between them until then. It already has most of what
the platform needs, written as scripts. Once mapped, the platform turns them into features:

| In afliz-robot today | Becomes in KOY IDE 2 |
|---|---|
| README hardware table (servos, mic, speaker, screen pins) | `robot.yaml` board section; the Robotics view's Overview |
| Pan 50-130, tilt 70-110 in firmware and README | `robot.yaml` limits; KOY refuses an agent command outside them |
| Build, elf2image and `write_flash` commands in the README | `build` and `flash` pipelines in `koy.yaml` |
| Flash offsets: `ota_1` 0x500000, assets 0x900000, otadata 0xe000 | `robot.yaml` flash regions; a write anywhere else (stock `ota_0`, `nvs`) is refused |
| `tools/robot.py` (one command, `ok`/`err` reply, exclusive port) | The device command layer: the Serial tab and the agents' robot tool, with one owner of the port |
| `wake_trial.sh` (30/30 wakes, 0/12 false), `measure_screen_cost.sh` (TLS about 2.6 s) | `bench` pipeline with those numbers as pass thresholds |
| `wifi.local.toml`, `backup/` (holds `nvs`), `recordings/` | `robot.yaml` secret paths; agents can't read them, and `firmware/target/` is never committed or shared |

Development happens in KOY IDE 2; the robot runs with KOY Agents as its brain through the robot connector (designed in
the KOY Agents repo, branch `docs/robot-connector`). The IDE builds the body; the Agents app runs it.

A virtual desk robot (the face renderer and servo pose on the computer) lets agents change faces and moods without the
board, the same way the floor-grid simulator does for the AGV.

## Open questions


1. **Language for the AGV firmware: C (ESP-IDF) or Rust?** The desk robot is Rust; micro-ROS, the AprilTag library and
   ESP-DL are C/C++, and micro-ROS from Rust is not really supported.
2. Which plan includes Robotics?
3. Does Linux come back for Robotics, given ROS 2?
4. Is the AGV its own board, separate from the desk robot?
5. Simulator: our own 2D simulator (small, offline, fast) or an existing one later for Phase 3?

## Reference robot: AGV notes to verify

Raised during review of the AGV spec. None are verified yet:

- The BTS7960's operating range may end below a fully charged 8S LiFePO4 pack (about 29.2 V). Check the datasheet.
- Wi-Fi runs on core 0, so vision there competes with comms. Consider vision on core 1 at low priority, below control
  and safety.
- Add a heartbeat watchdog that drops the motor driver's enable if firmware stops, alongside the bumper-wired e-stop.
- At 160×120, choose the tag family and size from the camera's height; timestamp frames so tag fixes apply at capture
  time.
- Keep camera buffers and VDA 5050 JSON in PSRAM; internal RAM fragments once Wi-Fi is up (seen on the desk robot).
