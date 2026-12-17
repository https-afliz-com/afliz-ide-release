import { useEffect, useRef, useState, type ReactNode } from 'react';
import { IconX } from '@tabler/icons-react';
import { tNow, useT } from '../i18n';

export function Logo({ size = 22, spin = false }: { size?: number; spin?: boolean }) {
  return (
    <svg width={size} height={size} viewBox="0 0 48 48" className={spin ? 'koy-loader' : ''} aria-hidden>
      <circle cx="24" cy="24" r="20" fill="none" stroke="var(--koy-ring-1)" strokeWidth="5" strokeDasharray="70 56" />
      <circle cx="24" cy="24" r="12" fill="none" stroke="var(--koy-ring-2)" strokeWidth="5" strokeDasharray="38 38" strokeDashoffset="10" />
      <circle cx="24" cy="24" r="4" fill="var(--koy-ring-3)" />
    </svg>
  );
}

export const Switch = ({ on, onChange, label, disabled }: { on: boolean; onChange(v: boolean): void; label: string; disabled?: boolean }) => (
  <button className="switch" role="switch" aria-checked={on} aria-label={label} disabled={disabled} onClick={() => onChange(!on)} />
);

export const Badge = ({ kind, children }: { kind?: 'success' | 'danger' | 'warning' | 'accent'; children: ReactNode }) => <span className={`badge ${kind ?? ''}`}>{children}</span>;

const STATUS_KIND: Record<string, 'success' | 'danger' | 'warning' | 'accent' | undefined> = {
  done: 'success', running: 'accent', queued: undefined, drafted: undefined, 'awaiting-approval': 'warning', paused: 'warning',
  failed: 'danger', cancelled: undefined, 'recovery-required': 'danger',
};
export const StatusBadge = ({ status }: { status: string }) => <Badge kind={STATUS_KIND[status]}>{status}</Badge>;

export function Dialog({ title, onClose, children, footer, wide, size }: { title: string; onClose(): void; children: ReactNode; footer?: ReactNode; wide?: boolean; size?: 'xl' }) {
  const ref = useRef<HTMLDivElement>(null);
  // Callers pass inline onClose handlers (a new function every render); keep the latest in a ref so the
  // effects below run once per open. Re-running them used to pull focus off inputs on every keystroke.
  const close = useRef(onClose); close.current = onClose; const t = useT();
  useEffect(() => {
    const k = (e: KeyboardEvent) => { if (e.key === 'Escape') close.current(); };
    window.addEventListener('keydown', k); return () => window.removeEventListener('keydown', k);
  }, []);
  // Take focus once when opened — unless a field inside already has it (autoFocus).
  useEffect(() => { if (!ref.current?.contains(document.activeElement)) ref.current?.focus(); }, []);
  return (
    <div className="overlay" onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div className={`dialog ${wide ? 'wide' : ''} ${size ?? ''}`} role="dialog" aria-modal aria-label={title} ref={ref} tabIndex={-1}>
        <div className="dialog-h"><span>{title}</span><button className="icon-btn" aria-label={t('Close')} onClick={onClose}><IconX size={16} /></button></div>
        <div className="dialog-b">{children}</div>
        {footer && <div className="dialog-f">{footer}</div>}
      </div>
    </div>
  );
}

export function Diff({ patch }: { patch: string }) {
  const t = useT();
  return (
    <div className="diff" role="region" aria-label={t('Diff')} dir="ltr">
      {patch.split('\n').map((l, i) => (
        <div key={i} className={l.startsWith('+++') || l.startsWith('---') || l.startsWith('@@') || l.startsWith('diff') || l.startsWith('index') ? 'meta' : l.startsWith('+') ? 'add' : l.startsWith('-') ? 'del' : ''}>{l || ' '}</div>
      ))}
    </div>
  );
}

/** Vertical drag handle that resizes a neighbouring column. `dir` = which way growth goes as the pointer moves right. */
export function Handle({ value, min, max, onChange, dir }: { value: number; min: number; max: number; onChange(n: number): void; dir: 1 | -1 }) {
  const [drag, setDrag] = useState(false);
  const start = (e: React.PointerEvent) => {
    e.preventDefault(); const x0 = e.clientX; const v0 = value; setDrag(true);
    const d = document.documentElement.dir === 'rtl' ? -dir : dir; // right-to-left: the columns are mirrored
    const mv = (m: PointerEvent) => onChange(Math.min(max, Math.max(min, v0 + d * (m.clientX - x0))));
    const up = () => { setDrag(false); window.removeEventListener('pointermove', mv); window.removeEventListener('pointerup', up); };
    window.addEventListener('pointermove', mv); window.addEventListener('pointerup', up);
  };
  return <div className={`handle ${drag ? 'dragging' : ''}`} role="separator" aria-orientation="vertical" aria-valuenow={value} aria-valuemin={min} aria-valuemax={max} tabIndex={0}
    onPointerDown={start} onKeyDown={(e) => { if (e.key === 'ArrowLeft') onChange(Math.max(min, value - dir * 12)); if (e.key === 'ArrowRight') onChange(Math.min(max, value + dir * 12)); }} />;
}

export const ago = (iso: string) => {
  const s = (Date.now() - new Date(iso).getTime()) / 1000;
  return s < 60 ? tNow('just now') : s < 3600 ? tNow('{n}m ago', { n: Math.floor(s / 60) }) : s < 86400 ? tNow('{n}h ago', { n: Math.floor(s / 3600) }) : tNow('{n}d ago', { n: Math.floor(s / 86400) });
};
