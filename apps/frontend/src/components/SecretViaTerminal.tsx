import { IconTerminal2 } from '@tabler/icons-react';
import { useUi } from '../state';
import { runInTerminal } from './Terminals';
import { useT } from '../i18n';

const secretCommand = (slot: string) => `afliz secret set ${slot}`;

/** Open KOY's terminal with `afliz secret set <slot>` running: it asks for the value there, hidden. */
export function useSetInTerminal() {
  const ui = useUi(); const t = useT();
  return (slot: string, closeDialog = true) => {
    if (closeDialog) ui.setDialog(null); // the terminal is under the dialog
    runInTerminal(secretCommand(slot), ui.setTermOpen);
    ui.toast(t("Paste it in the terminal — it isn't shown, and it's kept in your system keychain"), 'info');
  };
}

/**
 * Where a password field used to be. Secrets (API keys, tokens, client secrets) are never typed into KOY's screens:
 * this shows whether one is set and the terminal command that sets it — one click runs it in KOY's terminal.
 */
export function SecretViaTerminal({ slot, label, isSet, closeDialog = true }: { slot: string; label: string; isSet?: boolean; closeDialog?: boolean }) {
  const set = useSetInTerminal(); const t = useT();
  return (
    <div className="secret-term">
      <div className="field">{label}</div>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
        {isSet !== undefined && <span className={`badge ${isSet ? 'success' : ''}`}>{isSet ? t('set') : t('not set')}</span>}
        <code className="mono small" style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis' }}>{secretCommand(slot)}</code>
        <button className="btn sm" onClick={() => set(slot, closeDialog)}><IconTerminal2 size={13} /> {isSet ? t('Change in terminal') : t('Set in terminal')}</button>
      </div>
      <div className="small muted" style={{ marginTop: 3 }}>{t("Typed in the terminal, never in KOY — it isn't shown, and it's kept in your system keychain.")}</div>
    </div>
  );
}
