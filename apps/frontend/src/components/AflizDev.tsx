import { Suspense, lazy, type ComponentType } from 'react';

/**
 * Afliz's internal UI (the Analytics agent's click tracker and its Google Analytics setup) lives in src/afliz-dev/,
 * which is git-ignored: it exists only on Afliz developers' computers, and only the dev server (npm run dev) loads it —
 * a release build never contains it, whoever builds it. The gateway also requires the Afliz signature for it.
 */
const MODULES: Record<string, () => Promise<Record<string, ComponentType>>> = import.meta.env.DEV ? import.meta.glob<Record<string, ComponentType>>('../afliz-dev/*.tsx') : {};
const cache = new Map<string, ComponentType>();
function load(name: string): ComponentType | null {
  const key = Object.keys(MODULES).find((k) => k.endsWith(`/${name}.tsx`));
  if (!key) return null;
  if (!cache.has(name)) cache.set(name, lazy(() => MODULES[key]!().then((m) => ({ default: m[name] ?? (() => null) }))));
  return cache.get(name)!;
}
/** Renders src/afliz-dev/<name>.tsx's `<name>` component when it is there (dev server only); nothing otherwise. */
export function AflizDev({ name }: { name: string }) {
  const C = load(name);
  return C ? <Suspense fallback={null}><C /></Suspense> : null;
}
