import { api } from '../api/client';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { Hint } from './Tooltip';
import { Switch } from './ui';
import { useT } from '../i18n';

interface MemoryStatus { enabled: boolean; preferences: number; projectFacts: number; skills: number; lessons: number }

/**
 * Settings → Agent memory. The agents learn quietly while you work; what they learned stays encrypted on this device and
 * is never shown — only how much there is, an on/off switch and a way to forget it all.
 */
export function MemorySection() {
  const ui = useUi(); const t = useT(); const m = useFetch<MemoryStatus>('/memory');
  if (!ui.settings || !m.data) return null;
  const total = m.data.preferences + m.data.projectFacts + m.data.skills + m.data.lessons;
  const forget = async () => {
    if (!(await ui.confirm({ title: t('Forget what agents learned'), message: t("Delete everything the agents learned from working with you (preferences, project knowledge, skills and lessons)? This can't be undone."), danger: true, confirmLabel: t('Forget everything') })).ok) return;
    if (await ui.guard(() => api.post('/memory/forget'))) { ui.toast(t('The agents forgot what they learned'), 'ok'); m.reload(); }
  };
  return (
    <>
      <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
        <Switch on={ui.settings.agentMemory !== false} label={t('Agents learn from my work')} onChange={(v) => void ui.patchSettings({ agentMemory: v }).then(() => m.reload())} />
        <span className="small sec">{t('Agents learn from my work')}<Hint text={t("Your preferences, this project's conventions and what worked — the agents get better each time you use KOY. Stored encrypted on this device.")} /></span>
      </div>
      <div className="small muted" style={{ marginTop: 6 }}>
        {total ? t('{preferences} preferences · {notes} project notes · {skills} skills · {lessons} lessons', { preferences: m.data.preferences, notes: m.data.projectFacts, skills: m.data.skills, lessons: m.data.lessons }) : t('Nothing learned yet.')} {t("Stored encrypted on this device, never shown or sent anywhere except to your agents' models.")}
        {' '}{t('Say “remember …” or “forget …” in chat to steer it.')}
      </div>
      {!!total && <button className="btn sm danger" style={{ marginTop: 6 }} onClick={() => void forget()}>{t('Forget everything agents learned…')}</button>}
    </>
  );
}
