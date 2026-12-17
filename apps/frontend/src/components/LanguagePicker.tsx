import { useEffect, useRef, useState } from 'react';
import { IconCheck, IconChevronDown } from '@tabler/icons-react';
import { LOCALES, automaticLocale, setLanguage, tNow, useLanguageSetting, useT, type Locale } from '../i18n';
import { unsavedFiles, useUi } from '../state';

const CODES = Object.keys(LOCALES) as Locale[];

/** Settings › Appearance › Language: a button showing the choice that opens a list — Automatic, then each language in its own name. */
export function LanguagePicker({ id, labelledBy }: { id?: string; labelledBy?: string }) {
  const t = useT(); const ui = useUi(); const [setting] = useLanguageSetting();
  const [open, setOpen] = useState(false); const [hl, setHl] = useState(0);
  const box = useRef<HTMLDivElement>(null); const btn = useRef<HTMLButtonElement>(null); const list = useRef<HTMLDivElement>(null);
  const opts = ['', ...CODES]; // "" = Automatic
  const auto = LOCALES[automaticLocale()].name;
  const label = setting ? LOCALES[setting as Locale].name : t('Automatic — {language}', { language: auto });
  useEffect(() => {
    if (!open) return;
    const down = (e: MouseEvent) => { if (!box.current?.contains(e.target as Node)) setOpen(false); };
    window.addEventListener('mousedown', down); return () => window.removeEventListener('mousedown', down);
  }, [open]);
  useEffect(() => { if (open) list.current?.querySelector('[data-hl="1"]')?.scrollIntoView({ block: 'nearest' }); }, [open, hl]);
  const show = () => { setHl(Math.max(0, opts.indexOf(setting))); setOpen(true); requestAnimationFrame(() => list.current?.focus()); };
  // a new language reloads the window, so every text — also what was built at start — comes up in it; with unsaved
  // files it asks first, and without the reload the language still applies to what's on screen
  const choose = async (v: string) => {
    setOpen(false); btn.current?.focus();
    if (v === setting) return;
    setLanguage(v);
    if (unsavedFiles.size && !(await ui.confirm({ message: tNow('Reload KOY IDE to show it in the new language? Unsaved changes in {files} will be lost.', { files: [...unsavedFiles].join(', ') }), confirmLabel: tNow('Reload'), danger: true })).ok) return;
    location.reload();
  };
  const key = (e: React.KeyboardEvent) => {
    if (e.key === 'ArrowDown') { e.preventDefault(); if (!open) show(); else setHl((h) => Math.min(opts.length - 1, h + 1)); }
    else if (e.key === 'ArrowUp') { e.preventDefault(); if (!open) show(); else setHl((h) => Math.max(0, h - 1)); }
    else if (e.key === 'Home' && open) { e.preventDefault(); setHl(0); }
    else if (e.key === 'End' && open) { e.preventDefault(); setHl(opts.length - 1); }
    else if ((e.key === 'Enter' || e.key === ' ') && open) { e.preventDefault(); void choose(opts[hl]!); }
    else if (e.key === 'Escape' && open) { e.preventDefault(); e.stopPropagation(); setOpen(false); btn.current?.focus(); }
    else if (e.key === 'Tab' && open) setOpen(false);
  };
  return (
    <div className="lang-picker" ref={box} onKeyDown={key}>
      <button ref={btn} id={id} type="button" className="lang-btn" aria-haspopup="listbox" aria-expanded={open} aria-labelledby={labelledBy && `${labelledBy} ${id ?? ''}`.trim()}
        onClick={() => (open ? setOpen(false) : show())}><span>{label}</span><IconChevronDown size={14} className="muted" /></button>
      {open && (
        <div className="dropdown lang-list" role="listbox" ref={list} tabIndex={-1} aria-labelledby={labelledBy} aria-activedescendant={`lang-opt-${opts[hl] || 'auto'}`}>
          {opts.map((v, i) => {
            const sel = v === setting;
            return (
              <div key={v || 'auto'} id={`lang-opt-${v || 'auto'}`} role="option" aria-selected={sel} data-hl={i === hl ? '1' : undefined}
                className={`dd-item ${i === hl ? 'hl' : ''}`} onMouseEnter={() => setHl(i)} onMouseDown={(e) => e.preventDefault()} onClick={() => void choose(v)}>
                <span className="lang-tick">{sel && <IconCheck size={14} />}</span>
                {v ? <><span lang={v} dir={LOCALES[v as Locale].dir} style={{ flex: 1 }}>{LOCALES[v as Locale].name}</span>{v !== 'en' && <span className="small muted">{LOCALES[v as Locale].english}</span>}</>
                  : <span style={{ flex: 1 }}>{t('Automatic')} <span className="small muted">{t('follows the system language ({language})', { language: auto })}</span></span>}
              </div>);
          })}
        </div>)}
    </div>
  );
}
