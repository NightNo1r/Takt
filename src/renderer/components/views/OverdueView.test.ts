import { expect, it } from 'vitest';
import type { Task } from '../../../types/models';
import { deadlineList } from './DeadlineView';
import { isDueDateOverdue, toISODate } from '../tasks/dueDate';

const task = (id: string, dueDate: string | null, status: Task['status'] = 'active') =>
  ({ id, dueDate, status }) as Task;

it('lists only open, expired deadlines, oldest first, including subtasks and explicit offsets', () => {
  const now = Date.parse('2026-12-02T10:01:00Z');
  const tasks = [
    task('no-date', null), task('done', '2026-11-28', 'done'), task('cancelled', '2026-11-29', 'cancelled'),
    task('today', toISODate(new Date(now))), task('bad-date', '2026-02-31'), task('bad-time', '2026-12-01T28:00'),
    task('not-yet', '2026-12-02T09:00:00-03:00'), task('old', '2026-11-29'),
    { ...task('subtask', '2026-12-02T12:55:00+03:00'), parentId: 'parent' },
    task('recent', '2026-12-02T10:00:30Z'),
  ];
  expect(deadlineList('overdue', tasks, now).tasks.map(row => row.id)).toEqual(['old', 'subtask', 'recent']);
});

it('keeps an all-day task current through the entire local day and refreshes at midnight', () => {
  const due = '2026-12-02';
  const midnight = new Date(2026, 11, 3).getTime();
  const tasks = [task('all-day', due)];
  expect(isDueDateOverdue(due, midnight - 1)).toBe(false);
  expect(deadlineList('overdue', tasks, midnight - 1)).toMatchObject({ tasks: [], nextRefresh: midnight });
  expect(isDueDateOverdue(due, midnight)).toBe(true);
  expect(deadlineList('overdue', tasks, midnight).tasks).toEqual(tasks);
});

it('refreshes when a timed deadline passes and removes completed or rescheduled tasks', () => {
  const due = new Date(2026, 11, 2, 15, 30, 45).getTime();
  const row = task('call', '2026-12-02T15:30:45');
  expect(deadlineList('overdue', [row], due - 1000)).toMatchObject({ tasks: [], nextRefresh: due + 1 });
  expect(deadlineList('overdue', [row], due + 1).tasks).toEqual([row]);
  expect(deadlineList('overdue', [{ ...row, status: 'done' }], due + 1).tasks).toEqual([]);
  expect(deadlineList('overdue', [{ ...row, dueDate: '2026-12-04' }], due + 1).tasks).toEqual([]);
});
