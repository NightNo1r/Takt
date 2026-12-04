import { t, useT, getLocale } from '../lib/i18n';
import { useState } from 'react';
import { Pencil, X } from 'lucide-react';
import { ReminderWindow, validWindow, weekdays } from './ReminderWindow';
import type { ReminderRule } from '../../types/models';

type Props = {
  rules: readonly ReminderRule[];
  hasDue: boolean;
  hasPlan?: boolean;
  expanded?: boolean;
  onChange: (rules: ReminderRule[]) => void | Promise<void>;
};


const kinds = { planned: 'At planned start', before: 'Before deadline', interval: 'Repeat every', absolute: 'On a date', daily: 'Daily', weekly: 'Weekly', monthly: 'Monthly' };
const field = 'rounded border border-border bg-background px-1.5 py-1 text-xs';

function label(rule: ReminderRule) {
  switch (rule.kind) {
    case 'planned': return t('At planned start');
    case 'interval': {
      const interval = t('Every {minutes} min until done', { minutes: rule.minutes });
      return rule.window ? `${interval} · ${rule.window.weekdays.map(d => t(weekdays[d-1])).join(', ')} ${rule.window.start}–${rule.window.end}` : interval;
    }
    case 'before': return rule.minutes ? t('{minutes} min before deadline', { minutes: rule.minutes }) : t('At deadline');
    case 'absolute': return new Date(rule.at).toLocaleString(getLocale(), { dateStyle: 'medium', timeStyle: 'short' });
    case 'daily': return rule.until
      ? t('Daily at {time} until {end}', { time: rule.time, end: new Date(rule.until).toLocaleString(getLocale(), { dateStyle: 'medium', timeStyle: 'short' }) })
      : t('Daily at {time}', { time: rule.time });
    case 'weekly': return t('{days} at {time}', { days: rule.weekdays.map(day => t(weekdays[day - 1])).join(', '), time: rule.time });
    case 'monthly': return t('Day {day} at {time}', { day: rule.day, time: rule.time });
  }
}

function blank(kind: ReminderRule['kind']): ReminderRule {
  switch (kind) {
    case 'planned': return { kind };
    case 'before': return { kind, minutes: 60 };
    case 'interval': return { kind, minutes: 120 };
    case 'absolute': return { kind, at: '' };
    case 'daily': return { kind, time: '09:00' };
    case 'weekly': return { kind, time: '09:00', weekdays: [1] };
    case 'monthly': return { kind, time: '09:00', day: 1 };
  }
}

export function ReminderRulesEditor({ rules, hasDue, hasPlan = false, expanded, onChange }: Props) {
  const t = useT();
  const [index, setIndex] = useState<number | null>(null);
  const [draft, setDraft] = useState<ReminderRule>(blank(hasDue ? 'before' : 'daily'));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  async function save(next: ReminderRule[]) {
    setSaving(true);
    setError('');
    try {
      await onChange(next);
      setIndex(null);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : t('Could not save reminders.'));
    } finally { setSaving(false); }
  }
  function edit(rule: ReminderRule, position: number) {
    // datetime-local uses the local wall clock even when a CLI supplied a zoned instant.
    if (rule.kind === 'absolute') {
      const date = new Date(rule.at);
      const local = new Date(+date - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 19);
      setDraft({ ...rule, at: local });
    } else { setDraft(rule); }
    setIndex(position);
  }
  const valid = draft.kind === 'planned' ? hasPlan : draft.kind === 'interval' ? Number.isInteger(draft.minutes) && draft.minutes >= 1 && draft.minutes <= 10080 && validWindow(draft.window) :
    draft.kind === 'before' ? hasDue && Number.isInteger(draft.minutes) && draft.minutes >= 0 :
    draft.kind === 'absolute' ? Number.isFinite(Date.parse(draft.at)) :
    !!draft.time && (draft.kind !== 'weekly' || draft.weekdays.length > 0) &&
      (draft.kind !== 'monthly' || (Number.isInteger(draft.day) && draft.day >= 1 && draft.day <= 31));
  return (
    <details open={expanded} className="space-y-2 p-2 text-xs">
      <summary className="cursor-pointer">{t('Reminder rules')}{rules.length > 0 && ` · ${rules.length}`}</summary>
      <fieldset disabled={saving} className="space-y-2">
        {rules.map((rule, position) => (
          <div className="flex items-center gap-1" key={JSON.stringify(rule)}>
            <span className="flex-1">{label(rule)}</span>
            <button type="button" aria-label={t('Edit {label}', { label: label(rule) })} onClick={() => edit(rule, position)}><Pencil size={12}/></button>
            <button type="button" aria-label={t('Remove {label}', { label: label(rule) })} onClick={() => void save(rules.filter((_, n) => n !== position))}><X size={14}/></button>
          </div>
        ))}
        <select aria-label={t('Rule type')} className={field} value={draft.kind} onChange={e => setDraft(blank(e.target.value as ReminderRule['kind']))}>
          {Object.entries(kinds).map(([key, text]) => <option key={key} value={key} disabled={(key === 'before' && !hasDue) || (key === 'planned' && !hasPlan)}>{t(text)}</option>)}
        </select>
        <div className="flex flex-wrap items-center gap-1.5">
          {draft.kind === 'absolute' && <input type="datetime-local" step="1" aria-label={t('Reminder date and time')} className={field}
            value={draft.at} onChange={e => setDraft({ ...draft, at: e.target.value })}/>}
          {(draft.kind === 'before' || draft.kind === 'interval') && <label><input type="number" min={draft.kind === 'before' ? 0 : 1} aria-label={draft.kind === 'before' ? t('Minutes before deadline') : t('Interval minutes')} className={`${field} w-20`}
            value={Number.isFinite(draft.minutes) ? draft.minutes : ''} onChange={e => setDraft({ ...draft, minutes: e.target.valueAsNumber })}/> {draft.kind === 'before' ? t('min before') : t('min until done')}</label>}
          {draft.kind === 'interval' && <ReminderWindow value={draft.window} onChange={window => setDraft({ ...draft, window })}/>}
          {draft.kind === 'monthly' && <label>{t('Day')} <input type="number" min="1" max="31" aria-label={t('Day of month')} className={`${field} w-12`}
            value={Number.isFinite(draft.day) ? draft.day : ''} onChange={e => setDraft({ ...draft, day: e.target.valueAsNumber })}/></label>}
          {draft.kind === 'weekly' && <div className="flex flex-wrap gap-1">{weekdays.map((day, i) => <label key={day}>
            <input type="checkbox" checked={draft.weekdays.includes(i + 1)} onChange={e => setDraft({ ...draft,
              weekdays: e.target.checked ? [...draft.weekdays, i + 1].sort() : draft.weekdays.filter(n => n !== i + 1) })}/> {t(day)}
          </label>)}</div>}
          {'time' in draft && <input type="time" aria-label={t('Local time')} className={field} value={draft.time} onChange={e => setDraft({ ...draft, time: e.target.value })}/>}
        </div>
        <button type="button" className={field} disabled={!valid} onClick={() => void save(index === null ? [...rules, draft] : rules.map((r, i) => i === index ? draft : r))}>
          {index === null ? t('Add rule') : t('Save rule')}
        </button>
        {index !== null && <button type="button" className="ml-2" onClick={() => setIndex(null)}>{t('Cancel edit')}</button>}
        {error && <p role="alert">{error}</p>}
      </fieldset>
    </details>
  );
}
