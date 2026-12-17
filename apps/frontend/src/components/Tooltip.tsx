import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { IconInfoCircle } from '@tabler/icons-react';
import { useT } from '../i18n';

/** What shows a tooltip: anything with data-tip, and icon-only buttons (their accessible name). */
const TARGET = '[data-tip], .icon-btn[aria-label], .rail-btn[aria-label], .btn.icon-only[aria-label]';
const textOf = (el: Element) => el.getAttribute('data-tip') || el.getAttribute('aria-label') || '';

/**
 * One tooltip for the whole app (mounted once in App): hover or focus an element with `data-tip` — or any icon-only
 * button — and its text appears next to it after a short delay. Positioned on the page (never clipped by a scrolling
 * panel) and flipped to stay on screen. Lets the UI show icons and short labels and keep the explanations one hover away.
 */
export function TooltipLayer() {
  const [tip, setTip] = useState<{ text: string; x: number; y: number; below: boolean } | null>(null);
  useEffect(() => {
    let timer: number | undefined; let current: Element | null = null;
    const show = (el: Element) => {
      const text = textOf(el); if (!text) return;
      const r = el.getBoundingClientRect();
      const below = r.top < 48;
      setTip({ text, x: r.left + r.width / 2, y: below ? r.bottom + 8 : r.top - 8, below });
    };
    const enter = (e: Event) => {
      // A data-tip (the richer text, e.g. on a wrapper) wins over an icon button's bare label.
      const t = e.target as Element | null;
      const el = t?.closest?.('[data-tip]') ?? t?.closest?.(TARGET) ?? null;
      if (el === current) return;
      current = el; window.clearTimeout(timer); setTip(null);
      if (el) timer = window.setTimeout(() => show(el), e.type === 'focusin' ? 0 : 350);
    };
    const leave = (e: Event) => { const to = (e as MouseEvent).relatedTarget as Element | null; if (current && to && current.contains(to)) return; current = null; window.clearTimeout(timer); setTip(null); };
    const hide = () => { current = null; window.clearTimeout(timer); setTip(null); };
    document.addEventListener('mouseover', enter); document.addEventListener('focusin', enter);
    document.addEventListener('mouseout', leave); document.addEventListener('focusout', hide);
    document.addEventListener('mousedown', hide); window.addEventListener('scroll', hide, true);
    return () => {
      document.removeEventListener('mouseover', enter); document.removeEventListener('focusin', enter);
      document.removeEventListener('mouseout', leave); document.removeEventListener('focusout', hide);
      document.removeEventListener('mousedown', hide); window.removeEventListener('scroll', hide, true);
    };
  }, []);
  // Centred on the element, then kept inside the window by its real width (a hint at the panel's edge stays readable).
  const ref = useRef<HTMLDivElement>(null);
  const [left, setLeft] = useState<number | null>(null);
  useLayoutEffect(() => {
    if (!tip || !ref.current) return setLeft(null);
    const w = ref.current.offsetWidth;
    setLeft(Math.min(Math.max(tip.x - w / 2, 8), window.innerWidth - w - 8));
  }, [tip]);
  if (!tip) return null;
  return <div ref={ref} className={`tooltip ${tip.below ? 'below' : ''}`} role="tooltip" style={{ left: left ?? tip.x, top: tip.y, visibility: left === null ? 'hidden' : undefined }}>{tip.text}</div>;
}

/** A small ⓘ whose explanation shows on hover or focus — instead of a paragraph of help text. */
export function Hint({ text, label }: { text: string; label?: string }) {
  const t = useT();
  // A short accessible name (so labels stay unambiguous); the explanation is read as its description.
  return <span className="hint" tabIndex={0} role="note" aria-label={label ?? t('More info')} data-tip={text}><IconInfoCircle size={13} aria-hidden /><span className="sr-only">{text}</span></span>;
}
