import { filterTasks } from './ListFilters';
import { expect, it } from 'vitest';
import type { Task } from '../../../types/models';
import { upcomingTasks } from './DeadlineView';

it('lists future calendar dates in deadline order, including dated subtasks', () => {
  const task = (id: string, dueDate: string | null, status: Task['status'] = 'active') =>
    ({ id, dueDate, status }) as Task;
  const rows = [
    task('next-month', '2027-01-01'), task('timed', '2026-12-03T11:00'),
    task('today', '2026-12-02T23:59'), task('past', '2026-12-01'), task('undated', null),
    task('done', '2026-12-04', 'done'), task('cancelled', '2026-12-04', 'cancelled'),
    task('invalid', '2026-12-40'), { ...task('subtask', '2026-12-03T09:30'), parentId: 'parent' },
    task('date-only', '2026-12-03'),
  ];
  expect(upcomingTasks(rows, '2026-12-03').map(t => t.id)).toEqual(['date-only', 'subtask', 'timed', 'next-month']);
});

it('includes a future plan even with an older due date and sorts the next applicable date', () => {
  const planned = { id: 'plan', status: 'active', dueDate: '2026-12-01', plannedDate: '2026-12-05' } as Task;
  const due = { ...planned, id: 'due', dueDate: '2026-12-04', plannedDate: '2026-12-06' };
  const closed = { ...planned, id: 'closed', status: 'done' } as Task;
  expect(upcomingTasks([planned, closed, due], '2026-12-03').map(t => t.id)).toEqual(['due', 'plan']);
});

it('combines status and priority before date sorting with empty dates last', () => {
  const a = { id: 'a', status: 'active', priority: 'high', plannedDate: null } as Task;
  const b = { ...a, id: 'b', plannedDate: '2040-03-02' };
  const c = { ...b, id: 'c', priority: 'low' } as Task;
  const d = { ...b, id: 'd', status: 'waiting' } as Task;
  expect(filterTasks([a, b, c, d], { status: 'active', priority: 'high', sort: 'plan' }).map(task => task.id)).toEqual(['b', 'a']);
});
