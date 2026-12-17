// A chat effect (open-robotics) asks the Robotics view to show a tab, and the robot builder to build for a goal.
// Kept outside React state so the request survives until the (lazily loaded) view mounts and takes it.
import { useSyncExternalStore } from 'react';

export type RoboticsView = 'status' | 'builder' | 'world' | 'check';
export interface RoboticsRequest { view: RoboticsView; goal?: string; n: number }

let current: RoboticsRequest | null = null; let n = 0;
const subs = new Set<() => void>();

export function requestRobotics(view: RoboticsView, goal?: string) {
  current = { view, goal: goal || undefined, n: ++n };
  subs.forEach((f) => f());
}
export function useRoboticsRequest(): RoboticsRequest | null {
  return useSyncExternalStore((f) => { subs.add(f); return () => { subs.delete(f); }; }, () => current);
}

/** Bumped after a robot is saved, so views showing robot.yaml fetch it again. */
let saved = 0;
const savedSubs = new Set<() => void>();
export function robotsSaved() { saved++; savedSubs.forEach((f) => f()); }
export function useRobotsSaved(): number {
  return useSyncExternalStore((f) => { savedSubs.add(f); return () => { savedSubs.delete(f); }; }, () => saved);
}

/** The Robotics tab, shared by the side panel and the main area. */
let tab: RoboticsView = 'builder';
const tabSubs = new Set<() => void>();
export function setRoboticsTab(v: RoboticsView) { tab = v; tabSubs.forEach((f) => f()); }
export function useRoboticsTab(): RoboticsView {
  return useSyncExternalStore((f) => { tabSubs.add(f); return () => { tabSubs.delete(f); }; }, () => tab);
}
