import { useT } from '../lib/i18n';
import { useState } from 'react';
import { X } from 'lucide-react';
import { getUntask } from '../lib/untask';

type Props = {
  label: string;
  times: readonly string[];
  onChange: (times: string[]) => Promise<void>;
};

export function ReminderTimes({ label, times, onChange }: Props) {
  const t = useT();
  const [draft, setDraft] = useState('');
  const [saving, setSaving] = useState(false);
  const [message, setMessage] = useState('');

  // Save first so declining notification permission preserves the user's schedule.
  async function save(next: string[]) {
    setSaving(true);
    setMessage('');
    try {
      await onChange(next);
      if (next.length > times.length) {
        setDraft('');
        const permission = await getUntask().notifications.requestPermission();
        if (permission.status !== 'granted') {
          setMessage(t('Times saved. Enable notifications in Takt and macOS to receive them.'));
        }
      }
    } catch (error) {
      setMessage(error instanceof Error ? error.message : t('Could not update reminders.'));
    } finally {
      setSaving(false);
    }
  }

  const canAdd = Boolean(draft) && !saving && !times.includes(draft);
  return (
    <fieldset className="min-w-0 space-y-1.5" disabled={saving}>
      <legend className="text-xs text-foreground">{label}</legend>
      {times.length > 0 && (
        <div className="flex flex-wrap gap-1">
          {times.map(time => (
            <button key={time} type="button" aria-label={t('Remove {label}', { label: time })}
              onClick={() => void save(times.filter(item => item !== time))}
              className="inline-flex items-center gap-1 rounded border border-border px-1.5 py-0.5 text-xs">
              {time}<X className="size-3" aria-hidden="true" />
            </button>
          ))}
        </div>
      )}
      <div className="flex items-center gap-2">
        <input aria-label={t('{label} time', { label })} type="time" value={draft} onChange={event => setDraft(event.target.value)}
          className="rounded border border-border bg-background px-1 text-xs" />
        <button type="button" disabled={!canAdd} onClick={() => void save([...times, draft].sort())}
          className="rounded border border-border px-2 py-1 text-xs disabled:opacity-40">{t('Add time')}</button>
      </div>
      {message && <p role="status" className="text-[11px] text-muted-foreground">{message}</p>}
    </fieldset>
  );
}
