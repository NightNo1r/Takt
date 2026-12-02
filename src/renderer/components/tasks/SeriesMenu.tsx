import { selectStatusLabel } from '../../stores/taskStatusConfigStore';
import { t, useT } from '../../lib/i18n';
import { useEffect, useState } from 'react';
import { isTerminalStatus, type Task, type TaskSeries } from '../../../types/models';
import { toErrorMessage } from '../../lib/errors';
import { SEGMENT } from '../../lib/taskConstants';
import { getUntask } from '../../lib/untask';
import { useAppStore } from '../../stores/appStore';
import { useTaskStore } from '../../stores/taskStore';
import { useToastStore } from '../../stores/toastStore';
import { Popover, PopoverContent } from '../ui';
import { deadlineValue, formatDueDateDisplay, localClock, seriesWallClock, toISODateTime } from './dueDate';

const ACTION = 'w-full rounded-sm px-2 py-1 text-left text-xs hover:bg-accent disabled:opacity-50';

function schedule(item: Pick<Task, 'plannedDate' | 'dueDate'>, zone?: string | null) {
  const display = (value: string) => {
    const parsed = deadlineValue(value);
    if (!parsed) { return value; }
    const local = formatDueDateDisplay(toISODateTime(parsed.date, parsed.timed ? localClock(parsed.date) : null));
    if (!parsed.timed || !zone) { return local; }
    const here = Intl.DateTimeFormat().resolvedOptions().timeZone;
    const original = `${formatDueDateDisplay(seriesWallClock(parsed.date, zone))} ${zone}`;
    return here === zone ? original : `${local} ${here} · ${original}`;
  };
  return [
    item.plannedDate && t('Plan {date}', { date: display(item.plannedDate) }),
    item.dueDate && t('Due {date}', { date: display(item.dueDate) }),
  ].filter(Boolean).join(' · ');
}

export function SeriesMenu({ task }: { task: Task }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [history, setHistory] = useState<TaskSeries | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const tasks = useTaskStore(state => state.tasks);
  const terminal = isTerminalStatus(task.status ?? 'inbox');

  useEffect(() => {
    if (!open) { return; }
    let live = true;
    setError('');
    getUntask().tasks.series(task.id)
      .then(result => { if (live) { setHistory(result); } })
      .catch(cause => { if (live) { setError(toErrorMessage(cause, 'Could not load series.')); } });
    return () => { live = false; };
  }, [open, task.id, tasks]);

  async function setZone(value: string) {
    setBusy(true);
    setError('');
    try {
      if (!await useTaskStore.getState().updateTask({ id: task.id, recurrenceZone: value || null })) {
        setError(useTaskStore.getState().error ?? t('Could not save the series time zone.'));
      }
    } finally { setBusy(false); }
  }

  async function change(action: 'skip' | 'standalone') {
    setBusy(true);
    setError('');
    try {
      if (action === 'skip') {
        await useTaskStore.getState().skipTask(task.id);
      } else {
        await getUntask().tasks.reopen(task.id, 'standalone');
        await useTaskStore.getState().refreshTasks();
        useToastStore.getState().showToast(t('Reopened as a separate task'), async () => {
          await getUntask().tasks.undoLastUserAction();
          await useTaskStore.getState().refreshTasks();
        });
      }
      setOpen(false);
    } catch (cause) {
      setError(toErrorMessage(cause, 'Could not change occurrence.'));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger asChild>
        <button type="button" className={SEGMENT} onClick={e => e.stopPropagation()}>{t('Series')}</button>
      </Popover.Trigger>
      <PopoverContent align="start" className="w-72 p-2" onClick={e => e.stopPropagation()} onKeyDown={e => e.stopPropagation()}>
        {error && <p role="alert" className="px-2 py-1 text-xs text-destructive">{t(error)}</p>}
        {history && <>
          <ul aria-label={t('Series history')} className="max-h-52 overflow-y-auto">
            {history.items.map(item => (
              <li key={item.id}>
                <button type="button" className={ACTION} aria-current={item.id === task.id ? 'true' : undefined}
                  onClick={() => { setOpen(false); useAppStore.getState().setFocusedTaskId(item.id); }}>
                  <span className="block truncate">{item.title} · {item.skippedAt ? t('Skipped') : selectStatusLabel(item.status ?? 'inbox')}</span>
                  <span className="text-muted-foreground">{schedule(item, item.recurrenceZone)}</span>
                </button>
              </li>
            ))}
          </ul>
          {history.next && <p className="border-t border-border/40 px-2 py-1 text-xs">{t('Next ·')} {schedule(history.next, history.items.find(item => !isTerminalStatus(item.status ?? 'inbox'))?.recurrenceZone)}</p>}
        </>}
        {!terminal && task.recurrence && <label className="block px-2 py-1 text-xs">{t('Series time zone')}
          <select aria-label={t('Series time zone')} value={task.recurrenceZone ?? ''} disabled={busy}
            className="mt-1 w-full rounded border border-border bg-background px-1 py-1"
            onChange={event => void setZone(event.target.value)}>
            <option value="">{t('Follow device time zone')}</option>
            {[...new Set(['UTC', ...(task.recurrenceZone ? [task.recurrenceZone] : []), ...Intl.supportedValuesOf('timeZone')])].sort()
              .map(zone => <option key={zone} value={zone}>{zone}</option>)}
          </select>
        </label>}
        {!terminal && task.recurrence && <button type="button" className={ACTION} disabled={busy}
          onClick={() => { void change('skip'); }}>{t('Skip this occurrence')}</button>}
        {terminal && <button type="button" className={ACTION} disabled={busy}
          onClick={() => { void change('standalone'); }}>{t('Reopen as a separate task')}</button>}
      </PopoverContent>
    </Popover.Root>
  );
}
