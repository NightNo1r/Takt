import { useState } from 'react';
import { getLocale, useT } from '../lib/i18n';

export function ReminderPause({ until, onChange }: {
  until?: string | null;
  onChange: (until: string | null) => Promise<void>;
}) {
  const t = useT();
  const [draft, setDraft] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const paused = until && Date.parse(until) > Date.now();
  async function save(value: string | null) {
    setSaving(true);
    setError('');
    try {
      await onChange(value);
      setDraft('');
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : t('Could not update reminders.'));
    } finally { setSaving(false); }
  }
  return <details className="border-t border-border p-2 text-xs">
    <summary className="cursor-pointer">{paused
      ? t('Reminders paused until {time}', { time: new Date(until).toLocaleString(getLocale(), { dateStyle: 'short', timeStyle: 'short' }) })
      : t('Pause task reminders')}</summary>
    <fieldset disabled={saving} className="mt-1 flex flex-wrap items-center gap-2">
      <input type="datetime-local" aria-label={t('Pause until')} value={draft} onChange={e => setDraft(e.target.value)}/>
      <button type="button" disabled={!(Date.parse(draft) > Date.now())}
        onClick={() => void save(new Date(draft).toISOString())}>{t('Pause')}</button>
      {paused && <button type="button" onClick={() => void save(null)}>{t('Resume reminders')}</button>}
      {error && <p role="alert">{error}</p>}
    </fieldset>
  </details>;
}
