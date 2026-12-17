import { IconCloudComputing } from '@tabler/icons-react';
// The guide ships with the app (docs/free-compute.md): the repository isn't public, and the guide must work offline.
import guide from '../../../../docs/free-compute.md?raw';
import { useUi } from '../state';
import { useT } from '../i18n';
import { Dialog } from './ui';
import { Markdown } from './Updates';

/** Running bigger models on free GPU/TPU notebooks (Kaggle, Colab) — docs/free-compute.md, in English. */
export function FreeComputeDialog() {
  const ui = useUi(); const t = useT();
  return (
    <Dialog wide title={t('Free GPU notebooks (Kaggle, Colab)')} onClose={() => ui.setDialog(null)} footer={<button className="btn" onClick={() => ui.setDialog(null)}>{t('Close')}</button>}>
      <div data-testid="free-compute-guide" lang="en"><Markdown text={guide} links /></div>
    </Dialog>
  );
}

/** Where the local model ladder is shown: a way to bigger models than this computer runs. */
export function FreeComputeLink() {
  const ui = useUi(); const t = useT();
  return <button className="link-btn small" onClick={() => ui.setDialog({ kind: 'free-compute' })}><IconCloudComputing size={12} style={{ verticalAlign: -2 }} /> {t('Bigger models on free GPU notebooks (Kaggle, Colab)…')}</button>;
}
