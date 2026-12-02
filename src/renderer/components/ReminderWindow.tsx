import type { IntervalWindow } from '../../types/models';
import { useT } from '../lib/i18n';

export const weekdays = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

export function validWindow(window?: IntervalWindow | null) {
  return !window || Boolean(window.start && window.end && window.start < window.end && window.weekdays.length);
}

export function ReminderWindow({ value, onChange }: {
  value?: IntervalWindow | null;
  onChange: (window?: IntervalWindow) => void;
}) {
  const t = useT();
  return <div className="space-y-1">
    <label><input type="checkbox" checked={!!value} onChange={event => {
      onChange(event.target.checked ? { start: '10:00', end: '18:00', weekdays: [1,2,3,4,5] } : undefined);
    }}/> {t('Limit to working hours')}</label>
    {value && <>
      <div className="flex items-center gap-1">
        <input type="time" aria-label={t('Window start')} value={value.start}
          onChange={event => onChange({ ...value, start: event.target.value })}/> –
        <input type="time" aria-label={t('Window end')} value={value.end}
          onChange={event => onChange({ ...value, end: event.target.value })}/>
      </div>
      <div className="flex flex-wrap gap-1">{weekdays.map((day, i) => <label key={day}>
        <input type="checkbox" checked={value.weekdays.includes(i+1)} onChange={event => onChange({ ...value,
          weekdays: event.target.checked ? [...value.weekdays, i+1].sort() : value.weekdays.filter(n => n !== i+1) })}/> {t(day)}
      </label>)}</div>
    </>}
  </div>;
}
