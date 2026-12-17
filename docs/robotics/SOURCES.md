# KOY Robotics: sources and licences

_Checked 2026-11-07 against each source's own licence files (GitHub API, raw LICENSE files, the Gazebo Fuel API, the
publishers' licence pages). Not legal advice; re-check before each release, since licences and repos change. Part of the
[Robotics PRD](PRD.md)._

**Rule:** build on a source only if its licence lets us ship it inside a commercial product: Apache-2.0, BSD, MIT,
MIT-0, zlib, CC0, or CC-BY with a credit line. Anything non-commercial, research-only, ShareAlike, no-derivatives or
vendor-only is out, and we build our own instead. GPL tools may run beside KOY as separate programs, never linked or
bundled into it.

## Verdicts

### Build on it

| Source | What we use it for | Licence (checked) | Notes |
|---|---|---|---|
| [MuJoCo](https://github.com/google-deepmind/mujoco) | Physics engine | Apache-2.0 | Active |
| [MuJoCo Menagerie](https://github.com/google-deepmind/mujoco_menagerie) | Robot models: arms, legged, humanoids, hands | Per model. All 71 permissive: 32 Apache-2.0, 23 BSD-3-Clause, 13 MIT, 3 BSD-2-Clause text (`robotiq_2f85`, `robotiq_2f85_v4`, `wonik_allegro`) | Ship each model's own LICENSE. Few small wheeled robots, so our AGV twin is built from scratch |
| [robot_descriptions](https://github.com/robot-descriptions/robot_descriptions.py) | Loader for 100+ URDF and MJCF models | Apache-2.0 (the loader); each model has its own | Use only models not on the excluded list below |
| [TurtleBot3](https://github.com/ROBOTIS-GIT/turtlebot3), [simulations](https://github.com/ROBOTIS-GIT/turtlebot3_simulations) | Small two-wheeled robot, the closest open model to a small AGV | Apache-2.0 | Closest open model to a small AGV |
| [AprilTag](https://github.com/AprilRobotics/apriltag), [tag images](https://github.com/AprilRobotics/apriltag-imgs) | Tag detection and printable tags | BSD-2-Clause | Keep the copyright notice |
| [Google Scanned Objects](https://app.gazebosim.org/GoogleResearch) | 1,033 scanned household objects | All 1,033 models on Fuel are CC-BY 4.0 | Credit Google Research in the app's credits |
| [Poly Haven](https://polyhaven.com/license) | Light (HDRIs), textures, models | CC0 | No credit needed |
| [ambientCG](https://docs.ambientcg.com/license/) | Materials, textures | CC0 1.0 | No credit needed |
| [three.js](https://github.com/mrdoob/three.js) | 3D view in the IDE | MIT | |
| [Genesis](https://github.com/Genesis-Embodied-AI/Genesis) | A second engine to compare against | Apache-2.0 | Newer; evaluate only |
| [Gazebo](https://github.com/gazebosim/gz-sim), [Webots](https://github.com/cyberbotics/webots) | Phase 3, with ROS 2 | Apache-2.0 | |
| [Bullet](https://github.com/bulletphysics/bullet3) | Fallback engine | zlib, except `Extras/` and `examples/ThirdPartyLibs` | Don't take files from those two folders |

### Use with care

| Source | Licence (checked) | Why care |
|---|---|---|
| [AWS RoboMaker Small Warehouse](https://github.com/aws-robotics/aws-robomaker-small-warehouse-world), [Small House](https://github.com/aws-robotics/aws-robomaker-small-house-world) | MIT-0 on the `ros1` and `ros2` branches | Archived: RoboMaker reached end of support on 2025-09-10, and the default branch now holds only a README. Copy once, convert from Gazebo to MuJoCo, and check each model folder for its own terms before shipping (not done yet) |
| [Espressif QEMU](https://github.com/espressif/qemu) | GPL-2.0 | Run as a separate tool the user installs; don't bundle a modified copy |
| [Wokwi](https://wokwi.com/club) | CLI is MIT; the simulator is a paid service for commercial use | Optional: the user brings their own Wokwi account |
| [AI2-THOR](https://github.com/allenai/ai2thor), [ProcTHOR](https://github.com/allenai/procthor) | Code Apache-2.0 | 3D assets not checked; check them before using any |
| Other [Gazebo Fuel](https://app.gazebosim.org) models | Per model | Read each model's licence field; accept only the allowed list |

### Don't use: build our own

| Source | Licence (checked) | Instead |
|---|---|---|
| [Habitat-Matterport 3D (HM3D)](https://github.com/matterport/habitat-matterport-3dresearch) | Academic, non-commercial use only | Our scans, ready-made worlds and world generator |
| [Replica](https://github.com/facebookresearch/Replica-Dataset) | Research terms, non-commercial | Same |
| YCB objects | No licence stated on the official site | Google Scanned Objects |
| robot_descriptions models marked ✖️: `iiwa7_epfl`, `poppy_ergo_jr`, `poppy_torso`, `so_arm101_parallel_gripper`, `gr1`, `microban_mj` (GPL-3.0); `talos` (LGPL-3.0); `aero_hand_open`, `icub`, `jaxon` (CC-BY-SA-4.0); `stretch_description` (CC-BY-NC-SA-4.0); `gene01` (CC-BY-NC-4.0); `tiago` in example-robot-data (CC-BY-NC-ND-3.0); `r2`, `valkyrie` (NASA-1.3); `ur15`, `ur18`, `ur20`, `ur30`, `ur8long` (Universal Robots graphical terms) | As listed | Menagerie's versions where they exist (Menagerie's TIAGo and Stretch 3 are Apache-2.0), otherwise skip |

## What we build ourselves

No open source covers these, or none we can ship:

- **Our calibrated twins:** the Afliz desk robot and the AGV, measured against the real hardware.
- **ESP32-S3 parts catalog:** sensor and actuator models for the parts our robots use (OV2640/OV5640 camera, VL53L5CX,
  BNO085, encoders, BTS7960, servos, INMP441, MAX98357A, ST7789), from datasheets plus our bench measurements.
- **World generator and ready-made worlds:** desk, home, classroom and small warehouse, built from CC0 materials and
  CC-BY objects.

## Shipping rules

1. Large libraries are downloaded when a user picks an item, with its licence file, not bundled into the installer.
2. A **Credits** screen lists every CC-BY and BSD item in use, generated from the licence files.
3. A licence check runs in the `ci` pipeline: every model or asset under `assets/` must have a licence on the allowed
   list, or the check fails.
4. Re-run this check before each release; the date at the top must be newer than the last release.
