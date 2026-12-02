import { useT } from '../lib/i18n';
import { useEffect, useState } from 'react';
import type { IntervalWindow } from '../../types/models';
import { ReminderWindow, validWindow } from './ReminderWindow';
import { getUntask } from '../lib/untask';

const MAX_MINUTES = 7 * 24 * 60;

export function ReminderInterval({ value, window, onChange, timing }: {
  timing: 'plan' | 'due' | 'unset';
  value?: number | null;
  window?: IntervalWindow | null;
  onChange: (minutes: number | null, window: IntervalWindow | null) => Promise<void>;
}) {
  const t = useT();
  const [draft, setDraft] = useState(String(value ?? ''));
  const [hours, setHours] = useState(window ?? undefined);
  const [saving, setSaving] = useState(false);
  const [message, setMessage] = useState('');
  useEffect(() => { setDraft(String(value ?? '')); }, [value]);
  useEffect(() => { setHours(window ?? undefined); }, [window]);
  const minutes = Number(draft);
  const valid = Number.isInteger(minutes) && minutes > 0 && minutes <= MAX_MINUTES && validWindow(hours);

  // Persist the schedule before asking macOS for permission.
  async function save(next: number | null) {
    setSaving(true);
    setMessage('');
    try {
      await onChange(next, next === null ? null : hours ?? null);
      if (next !== null && (await getUntask().notifications.requestPermission()).status !== 'granted') {
        setMessage(t('Saved. Enable notifications in Takt and macOS to receive reminders.'));
      }
    } catch (error) {
      setMessage(error instanceof Error ? error.message : t('Could not save reminder interval.'));
    } finally {
      setSaving(false);
    }
  }

  return (
    <fieldset className="space-y-1 px-2 py-2 text-xs" disabled={saving}>
      <legend className="px-1 pt-2">{t('Remind until done')}</legend>
      <div className="flex items-center gap-1">
        <label className="flex items-center gap-1">{t('Every')}
          <input aria-label={t('Reminder interval in minutes')} type="number" min={1} max={MAX_MINUTES}
            value={draft} placeholder="120" onChange={event => setDraft(event.target.value)}
            className="w-16 rounded border border-border bg-background px-1" /> {t('minutes')}
        </label>
        <button type="button" disabled={!valid || (minutes === value && JSON.stringify(hours) === JSON.stringify(window ?? undefined))} onClick={() => void save(minutes)}
          className="rounded border border-border px-1.5 disabled:opacity-40">{t('Save')}</button>
        {value != null && <button type="button" onClick={() => void save(null)} className="px-1">{t('Off')}</button>}
      </div>
      <ReminderWindow value={hours} onChange={setHours}/>
      <p className="text-muted-foreground">{t(hours ? 'Intervals start at the opening time on each selected day.' : timing === 'plan' ? 'First alert at the planned start (09:00 for a date without a time).'
        : timing === 'due' ? 'First alert at the deadline. Set a planned start to begin earlier.'
        : 'First alert after one interval.')}</p>
      {message && <p role="status" className="text-muted-foreground">{message}</p>}
    </fieldset>
  );
}
