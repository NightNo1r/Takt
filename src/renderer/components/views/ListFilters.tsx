import { useT } from '../../lib/i18n';
import { useState } from 'react';
import { PREDEFINED_STATUSES, isTerminalStatus, type Task } from '../../../types/models';
import { useToastStore } from '../../stores/toastStore';
import { deadlineValue } from '../tasks/dueDate';

export type InboxScope = 'inbox' | 'unscheduled' | 'withoutNextReminder' | 'coverage';
export type ListFilters = { status: string; priority: string; sort: Sort; inboxScope?: InboxScope; started?: boolean };
export const DEFAULT_FILTERS: ListFilters = { status: '', priority: '', sort: 'default' };

type Sort = 'default' | 'due' | 'plan' | 'created' | 'priority';
const priorityOrder = { high: 0, medium: 1, low: 2, none: 3 };

type Scope = 'today' | 'inbox' | 'upcoming' | 'overdue';

// Each profile generation has its own persistent WebKit data store.
export function useListFilters(scope: Scope) {
  const t = useT();
  const key = 'takt.list-filters.' + scope;
  const [value, setValue] = useState<ListFilters>(() => {
    try {
      const saved = JSON.parse(localStorage.getItem(key) ?? 'null');
      if (!saved) { return DEFAULT_FILTERS; }
      return {
        priority: Object.hasOwn(priorityOrder, saved.priority) ? saved.priority : '',
        status: PREDEFINED_STATUSES.some(item => item.id === saved.status) ? saved.status : '',
        sort: ['default', 'due', 'plan', 'created', 'priority'].includes(saved.sort) ? saved.sort : 'default',
        inboxScope: scope === 'inbox' && ['unscheduled', 'withoutNextReminder', 'coverage'].includes(saved.inboxScope)
          ? saved.inboxScope : scope === 'inbox' && saved.unscheduled === true ? 'unscheduled' : undefined,
        started: scope === 'today' && saved.started === true,
      };
    } catch { return DEFAULT_FILTERS; }
  });
  const save = (next: ListFilters) => {
    setValue(next);
    try {
      localStorage.setItem(key, JSON.stringify(next));
    } catch {
      useToastStore.getState().showToast(t('Could not save list filters.'));
    }
  };
  return [value, save] as const;
}

export function filterTasks(tasks: Task[], { status, priority, sort, inboxScope }: ListFilters): Task[] {
  const filtered = tasks.filter(task => (!status || (task.status ?? 'inbox') === status)
    && (inboxScope !== 'unscheduled' || (!task.dueDate && !task.plannedDate && !isTerminalStatus(task.status ?? 'inbox')))
    && (!priority || (task.priority ?? 'none') === priority));
  if (sort === 'default') { return filtered; }
  const key = (task: Task): number => {
    if (sort === 'priority') { return priorityOrder[task.priority ?? 'none']; }
    if (sort === 'created') { return task.createdAt ? -new Date(task.createdAt).getTime() : Infinity; }
    return deadlineValue(sort === 'plan' ? task.plannedDate : task.dueDate)?.date.getTime() ?? Infinity;
  };
  return filtered.sort((a,b) => key(a) - key(b) || a.id.localeCompare(b.id));
}

type Props = {
  scope: Scope;
  filters: ListFilters;
  onChange: (filters: ListFilters) => void;
};

export function TaskListFilters({ scope, filters, onChange }: Props) {
  const t = useT();
  const { status, priority, sort } = filters;
  return (
    <div className="mb-2 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
      {scope === 'inbox' && <select aria-label={t('Task scope')} className="rounded border border-border bg-background px-1 py-0.5"
        value={filters.inboxScope ?? 'inbox'}
        onChange={event => onChange({ ...filters, status: '', inboxScope: event.target.value as InboxScope })}>
        <option value="inbox">{t('Inbox')}</option><option value="unscheduled">{t('All unscheduled')}</option>
        <option value="withoutNextReminder">{t('Without a next reminder')}</option>
        <option value="coverage">{t('Reminders after Quit')}</option>
      </select>}
      {(scope !== 'inbox' || (filters.inboxScope && filters.inboxScope !== 'inbox')) && <select aria-label={t('Filter by status')} value={status} onChange={event => onChange({ ...filters, status: event.target.value })} className="rounded border border-border bg-background px-1 py-0.5">
        <option value="">{t('All statuses')}</option>
        {PREDEFINED_STATUSES.filter(item => (scope === 'today' && !filters.started) || !item.terminal).map(item => <option key={item.id} value={item.id}>{t(item.label)}</option>)}
      </select>}
      <select aria-label={t('Filter by priority')} value={priority} onChange={event => onChange({ ...filters, priority: event.target.value })} className="rounded border border-border bg-background px-1 py-0.5">
        <option value="">{t('All priorities')}</option>
        {Object.keys(priorityOrder).map(item => <option key={item} value={item}>{t(item[0].toUpperCase() + item.slice(1))}</option>)}
      </select>
      <select aria-label={t('Sort tasks')} value={sort} onChange={event => onChange({ ...filters, sort: event.target.value as Sort })} className="rounded border border-border bg-background px-1 py-0.5">
        <option value="default">{scope === 'upcoming' ? t('Next date') : scope === 'overdue' ? t('Oldest overdue') : t('Manual order')}</option>
        <option value="due">{t('Due date')}</option><option value="plan">{t('Planned date')}</option>
        <option value="priority">{t('Highest priority')}</option><option value="created">{t('Newest first')}</option>
      </select>
      {scope === 'today' && <label className="flex items-center gap-1">
        <input type="checkbox" checked={!!filters.started} onChange={event => onChange({
          ...filters, started: event.target.checked, status: PREDEFINED_STATUSES.some(item => item.id === status && item.terminal) ? '' : status,
        })} />{t('Already started')}
      </label>}
      {(status || priority || (filters.inboxScope && filters.inboxScope !== 'inbox') || filters.started || sort !== 'default') &&
        <button type="button" className="rounded px-1 hover:text-foreground" onClick={() => onChange(DEFAULT_FILTERS)}>{t('Reset filters')}</button>}
    </div>
  );
}
