import { useCallback, useEffect, useRef, useState } from 'react';

const reduceMotion = () => typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;

/**
 * Smooth display of a streamed reply. Tokens arrive in bursts (a local model pauses, a cloud model sends a paragraph
 * at once); the text on screen instead waits for the first few words, then grows a little every frame — at least one
 * character, and a share of the backlog, so it keeps pace without jumping. `drain()` lets the reveal finish before the
 * saved message replaces it.
 */
export function useSmoothStream() {
  const target = useRef(''); const shownRef = useRef(''); const firstAt = useRef(0); const raf = useRef(0);
  const [shown, setShown] = useState('');

  const tick = useCallback(() => {
    raf.current = 0;
    const t = target.current; const s = shownRef.current;
    if (s.length >= t.length) return;
    // Hold the first words briefly so the reply starts with a phrase, not a single token.
    const holding = !s && t.length < 24 && performance.now() - firstAt.current < 350;
    if (!holding) {
      const backlog = t.length - s.length;
      const next = reduceMotion() ? t : t.slice(0, s.length + Math.max(1, Math.ceil(backlog * 0.1)));
      shownRef.current = next; setShown(next);
    }
    raf.current = requestAnimationFrame(tick);
  }, []);

  const push = useCallback((d: string) => {
    if (!target.current) firstAt.current = performance.now();
    target.current += d;
    if (!raf.current) raf.current = requestAnimationFrame(tick);
  }, [tick]);

  const reset = useCallback(() => {
    if (raf.current) cancelAnimationFrame(raf.current);
    raf.current = 0; target.current = ''; shownRef.current = ''; setShown('');
  }, []);

  /** Resolves once everything received is on screen (at most ~0.8 s, e.g. when the window is hidden). */
  const drain = useCallback(() => new Promise<void>((resolve) => {
    const start = performance.now();
    const check = () => (shownRef.current.length >= target.current.length || performance.now() - start > 800 ? resolve() : setTimeout(check, 30));
    check();
  }), []);

  useEffect(() => () => { if (raf.current) cancelAnimationFrame(raf.current); }, []);
  return { shown, push, reset, drain };
}
