// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import type { Task } from '../../../types/models';
import { ipcRenderer } from '../../../preload/transport';
import { setLanguage } from '../../lib/i18n';
import { recurrenceLabel } from '../../lib/recurrenceLabel';
import { selectStatusLabel } from '../../stores/taskStatusConfigStore';
import { DEFAULT_FILTERS, TaskListFilters, filterTasks, useListFilters } from './ListFilters';

it('restores a tab selection after remount without applying it to other tabs', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  function Filters({ scope }: { scope: 'overdue' | 'upcoming' }) {
    const [value, save] = useListFilters(scope);
    return <button onClick={() => save({ ...value, priority: 'high', sort: 'priority' })}>{value.priority}/{value.sort}</button>;
  }
  const host = document.createElement('div');
  const root = createRoot(host);
  try {
    await act(() => root.render(<Filters key="a" scope="overdue" />));
    await act(() => host.querySelector('button')!.click());
    await act(() => root.render(<Filters key="b" scope="upcoming" />));
    expect(host.textContent).toBe('/default');
    await act(() => root.render(<Filters key="c" scope="overdue" />));
    expect(host.textContent).toBe('high/priority');
  } finally {
    await act(() => root.unmount());
    localStorage.clear();
    vi.unstubAllGlobals();
  }
});

it('includes open tasks and subtasks without either date regardless of workflow status', () => {
  const tasks: Partial<Task>[] = [
    { id: 'plain', status: 'active' }, { id: 'child', status: 'waiting', parentId: 'p' },
    { id: 'planned', plannedDate: '2027-01-01' }, { id: 'dated', dueDate: '2027-01-02' },
    { id: 'complete', status: 'done' }, { id: 'cancelled', status: 'cancelled' },
  ];
  expect(filterTasks(tasks as Task[], { ...DEFAULT_FILTERS, inboxScope: 'unscheduled' }).map(t => t.id)).toEqual(['plain', 'child']);
});

it('switches visible task labels while preserving status and recurrence values', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  const ipc = vi.spyOn(ipcRenderer, 'invoke');
  const host = document.createElement('div');
  const root = createRoot(host);
  const onChange = vi.fn();
  const filters = { ...DEFAULT_FILTERS, status: 'in_progress' };
  try {
    await act(() => root.render(<TaskListFilters scope="today" filters={filters} onChange={onChange} />));
    expect(host.querySelector('option:checked')?.textContent).toBe('In Progress');
    ipc.mockResolvedValueOnce('ru');
    await act(() => setLanguage('ru'));
    const status = host.querySelector<HTMLSelectElement>('[aria-label="Фильтр по статусу"]')!;
    expect(status.value).toBe('in_progress');
    expect(status.selectedOptions[0].textContent).toBe('В работе');
    expect(recurrenceLabel('every 3 weeks')).toBe('каждые 3 нед.');
    expect(selectStatusLabel('Today')).toBe('Today');
    await act(() => {
      status.value = 'waiting';
      status.dispatchEvent(new Event('change', { bubbles: true }));
    });
    expect(onChange).toHaveBeenLastCalledWith({ ...filters, status: 'waiting' });
  } finally {
    ipc.mockResolvedValueOnce('en');
    await act(() => setLanguage('en'));
    await act(() => root.unmount());
    ipc.mockRestore();
    vi.unstubAllGlobals();
  }
});
