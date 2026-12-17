import { useEffect, useRef } from 'react';
import { api } from '../api/client';
import { useUi } from '../state';

/** Controls whose clicks are counted; anything inside these is never read (chat, code, file trees, what you type). */
const CONTROL = 'button, a[href], [role="button"], [role="tab"], [role="menuitem"], select, .rail-btn';
const PRIVATE = '.chat-body, .monaco-editor, [data-private], input, textarea, [contenteditable="true"]';

type UsageEvent = { name: 'app_open' | 'view_open' | 'ui_click'; target: string; view: string; ts: string };

/**
 * In-app usage, only while usage sharing is on (Settings → Privacy): the app opening, which view is opened, and which
 * control is clicked — its label, never text you typed, file names, chat or code. Sent in batches to this device's
 * gateway, which forwards them to Google Analytics through KOY's usage service (Firebase project koyide-6137b).
 */
export function UsageTracker() {
  const ui = useUi(); const on = ui.settings?.telemetryConsent === true;
  const queue = useRef<UsageEvent[]>([]);
  const opened = useRef(false);
  const view = useRef(ui.rail); view.current = ui.rail;
  const dialog = useRef(ui.dialog); dialog.current = ui.dialog;
  const push = (name: UsageEvent['name'], target: string, v: string) => queue.current.push({ name, target, view: v, ts: new Date().toISOString() });

  useEffect(() => {
    if (!on) { queue.current = []; return; }
    if (!opened.current) { opened.current = true; push('app_open', 'KOY IDE 2', 'app'); }
    const click = (e: MouseEvent) => {
      const el = (e.target as Element | null)?.closest?.(CONTROL);
      if (!el || el.closest(PRIVATE)) return;
      const label = (el.getAttribute('data-track') || el.getAttribute('aria-label') || (el.textContent ?? '')).replace(/\s+/g, ' ').trim();
      if (!label || label.length > 40) return; // long text is content (a suggestion, a task goal), not a control's name
      push('ui_click', label, dialog.current ? `dialog_${dialog.current.kind}` : view.current);
    };
    const flush = () => { const events = queue.current.splice(0); if (events.length) void api.post('/analytics/events', { events }).catch(() => {}); };
    document.addEventListener('click', click, true);
    const t = window.setInterval(flush, 10_000);
    return () => { document.removeEventListener('click', click, true); window.clearInterval(t); flush(); };
  }, [on]);

  useEffect(() => { if (on) push('view_open', ui.rail, ui.rail); }, [on, ui.rail]);
  return null;
}
