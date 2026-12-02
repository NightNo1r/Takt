import { t, getLocale } from '../../lib/i18n';
import { useState } from 'react';
import type { ReminderOccurrence, ReminderPage, ReminderView, SnoozeDuration } from '../../../types/ipc';
import { getUntask } from '../../lib/untask';
import { SettingsSection } from './SettingsSection';
import { SettingsRow } from './SettingsRow';

const stateLabels: Record<ReminderOccurrence['state'], string> = {
  delivered: 'Delivery confirmed',
  planned: 'Planned',
  unconfirmed: 'Delivery unconfirmed',
  completed: 'Marked done',
  snoozed: 'Snoozed',
};
const snoozeTimes: [SnoozeDuration, string][] = [['30m', '30 min'], ['2h', '2 hours'], ['tomorrow', 'Tomorrow']];
const buttonStyle = 'rounded border border-border px-2 py-1 text-xs disabled:opacity-50';

type Props = { setError: (message: string | null) => void; setNotice: (message: string | null) => void };

export const ReminderHistory = ({ setError, setNotice }: Props) => {
  const [view, setView] = useState<ReminderView>('history');
  const [page, setPage] = useState<ReminderPage | null>(null);
  const [busy, setBusy] = useState(false);

  const readPage = async (target: ReminderView, cursor?: string) => {
    const next = await getUntask().notifications.occurrences({ view: target, cursor });
    setView(target);
    setPage(current => cursor && current ? { ...next, items: [...current.items, ...next.items] } : next);
  };

  const load = async (target: ReminderView, cursor?: string) => {
    setBusy(true);
    setError(null);
    try {
      await readPage(target, cursor);
    } catch (error) {
      setError(error instanceof Error ? error.message : t('Could not load reminders.'));
    } finally {
      setBusy(false);
    }
  };

  const defer = async (signal: string, duration: SnoozeDuration) => {
    setBusy(true);
    setError(null);
    try {
      const result = await getUntask().notifications.snooze(signal, duration);
      setNotice(result.applied ? t('Reminder snoozed.') : t('This reminder has already changed.'));
      await readPage(view);
    } catch (error) {
      setError(error instanceof Error ? error.message : t('Could not snooze the reminder.'));
    } finally {
      setBusy(false);
    }
  };

  const dateTime = new Intl.DateTimeFormat(getLocale(), { dateStyle: 'medium', timeStyle: 'short' });
  return <SettingsSection title={t('Task reminders')}>
    <SettingsRow label={t('Reminder activity')} hint={t('Check individual times and postpone a reminder.')}>
      <div className="flex gap-1">
        <button type="button" className={buttonStyle} disabled={busy} aria-pressed={!!page && view === 'history'}
          onClick={() => void load('history')}>{t('History')}</button>
        <button type="button" className={buttonStyle} disabled={busy} aria-pressed={!!page && view === 'upcoming'}
          onClick={() => void load('upcoming')}>{t('Upcoming')}</button>
      </div>
    </SettingsRow>
    {page && (page.items.length ? <ul className="space-y-2 px-2 py-2 text-xs">
      {page.items.map(row => <li key={row.signal} className="space-y-1">
        <div className="font-medium">{row.title}</div>
        <div className="text-muted-foreground">
          <time dateTime={new Date(row.at * 1000).toISOString()}>{dateTime.format(row.at * 1000)}</time>
          {' · '}{t(stateLabels[row.state])}
          {row.snoozeUntil !== null && <> {t('until {time}', { time: dateTime.format(row.snoozeUntil * 1000) })}</>}
          {!row.active && ' ' + t('· Inactive schedule')}
        </div>
        {row.actionable && <div className="flex items-center gap-1"><span>{t('Snooze')}</span>
          {snoozeTimes.map(([duration, label]) => <button key={duration} type="button" disabled={busy}
            className={buttonStyle} onClick={() => void defer(row.signal, duration)}>{t(label)}</button>)}
        </div>}
      </li>)}
    </ul> : <p className="px-2 py-2 text-xs text-muted-foreground">{view === 'upcoming' ? t('No upcoming task reminders.') : t('No past task reminders.')}</p>)}
    {page?.nextCursor && <button className={buttonStyle} type="button" disabled={busy}
      onClick={() => void load(view, page.nextCursor!)}>{t('Show more')}</button>}
  </SettingsSection>;
};
