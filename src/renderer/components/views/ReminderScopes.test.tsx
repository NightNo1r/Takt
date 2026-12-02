// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';
import type { Task } from '../../../types/models';
import type { ReminderCoverage } from '../../../types/ipc';
import { TodayView } from './TodayView';
import { InboxView } from './InboxView';

const { coverage } = vi.hoisted(() => ({ coverage: new Map<string, ReminderCoverage>() }));
vi.mock('../../stores/reminderStatus', () => ({ useReminderCoverage: () => coverage }));
vi.mock('../tasks/TaskDetailPage', () => ({ TaskDetailPage: () => null }));
vi.mock('../tasks/SectionGroup', () => ({ SectionGroup: ({ children }: { children: React.ReactNode }) => children }));
vi.mock('../tasks/TaskList', () => ({ TaskList: ({ tasks }: { tasks: Task[] }) =>
  <ul>{tasks.map(task => <li key={task.id}>{task.title}</li>)}</ul> }));

const task = (id: string, fields: Partial<Task> = {}) => ({ id, title: id, status: 'active', parentId: null, ...fields } as Task);
const host = document.createElement('div');
afterEach(() => {
  coverage.clear();
  localStorage.clear();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it('shows a running span and refreshes the started list at the next planned instant', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.useFakeTimers();
  vi.setSystemTime(new Date('2026-02-02T10:00:00'));
  const root = createRoot(host);
  const items = [task('span', { plannedDate: '2026-02-01', dueDate: '2026-02-07' }),
    task('child', { parentId: 'span', plannedDate: '2026-01-30' }),
    task('soon', { plannedDate: '2026-02-02T10:00:05' }), task('bookmark', { today: true }),
    task('closed', { status: 'done', plannedDate: '2026-01-30' })];
  const titles = () => Array.from(host.querySelectorAll('li'), el => el.textContent);
  try {
    await act(() => root.render(<TodayView allTasks={items} error={null} />));
    expect(titles()).toEqual(['soon', 'bookmark']);
    await act(() => host.querySelector<HTMLInputElement>('input[type=checkbox]')!.click());
    expect(titles()).toEqual(['span', 'child']);
    await act(() => vi.advanceTimersByTime(5100));
    expect(titles()).toEqual(['span', 'child', 'soon']);
  } finally { await act(() => root.unmount()); }
});

it('lists open tasks with no computed next slot and groups native registration separately', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  const root = createRoot(host);
  const items = [task('plain'), task('expired', { dueDate: '2020-01-01' }), task('future'), task('unavailable'), task('unread')];
  for (const [taskId, state, at] of [['plain', 'noRule', null], ['expired', 'noNext', null],
    ['future', 'missing', 1900000000], ['unavailable', 'unknown', 1900001000]] as const) {
    coverage.set(taskId, { taskId, title: taskId, state, at, generation: at ? 'active' : null });
  }
  async function scope(value: string) {
    const input = host.querySelector<HTMLSelectElement>('[aria-label="Task scope"]')!;
    await act(() => { input.value = value; input.dispatchEvent(new Event('change', { bubbles: true })); });
  }
  try {
    await act(() => root.render(<InboxView allTasks={items} error={null} />));
    await scope('withoutNextReminder');
    expect(Array.from(host.querySelectorAll('li'), el => el.textContent)).toEqual(['plain', 'expired']);
    await scope('coverage');
    expect(host.querySelector('[data-task-row=future]')?.parentElement?.querySelector('h3')?.textContent).toContain('Next reminder missing');
    expect(host.querySelector('[data-task-row=unavailable]')?.parentElement?.querySelector('h3')?.textContent).toContain('unknown');
    expect(host.querySelector('[data-task-row=expired]')?.parentElement?.querySelector('h3')?.textContent).toContain('No future signal');
  } finally { await act(() => root.unmount()); }
});
