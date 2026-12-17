// MuJoCo's official WebAssembly build (@mujoco/mujoco, Apache-2.0), fetched once and only when the Robotics world
// opens. The .wasm (about 6 MB) is served as a separate asset; we point Emscripten at Vite's URL for it, which also
// works in dev where the package is pre-bundled and its own import.meta.url lookup would miss.
// Known gap (SIMULATION.md, spike E): the build's glue calls new Function, which the built app's CSP blocks on the main
// thread, so it loads in `npm run dev:web` only. The fix is to run SimSession in a module Worker.
import type { MainModule } from '@mujoco/mujoco';
import wasmUrl from '@mujoco/mujoco/mujoco.wasm?url';

export type Mujoco = MainModule;
let loading: Promise<Mujoco> | null = null;

export function loadMujoco(): Promise<Mujoco> {
  loading ??= import('@mujoco/mujoco')
    .then((m) => m.default({ locateFile: (f: string) => (f.endsWith('.wasm') ? wasmUrl : f) }))
    .catch((e: unknown) => { loading = null; throw e; });
  return loading;
}
