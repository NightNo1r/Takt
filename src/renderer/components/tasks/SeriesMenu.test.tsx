// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import type { Task } from '../../../types/models';
import { useTaskStore } from '../../stores/taskStore';
import { useAppStore } from '../../stores/appStore';
import { PlannedSegment } from './TaskBody';
import { SeriesMenu } from './SeriesMenu';

const task: Task = {
  id: 'one', title: 'Book', status: 'active', parentId: null, body: null, priority: 'none',
  today: false, tags: [], dueDate: null, plannedDate: '2040-01-03T11:00', dueType: null,
  recurrence: 'weekly', recurrenceSourceId: null, reminderOffset: null, order: 0,
  createdAt: null, completedAt: null, cancelledAt: null,
};

it('edits a planned repeat and clears only the date', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  const host = document.body.appendChild(document.createElement('div'));
  const root = createRoot(host);
  const update = vi.fn(async () => task);
  const button = (text: string) => Array.from(document.querySelectorAll('button')).find(b => b.textContent === text)!;
  try {
    await act(() => root.render(<PlannedSegment task={task} onUpdate={update} />));
    await act(() => host.querySelector('button')!.click());
    await act(() => button('Daily').click());
    expect(update).toHaveBeenLastCalledWith({ id: task.id, recurrence: 'daily' });
    await act(() => button('Clear planned date').click());
    expect(update.mock.calls).toEqual([[{ id: task.id, recurrence: 'daily' }], [{ id: task.id, plannedDate: null }]]);
  } finally {
    await act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});

it('sets the IANA zone from the series card and shows the original clock', async () => {
  const zoned: Task = { ...task, dueDate: '2040-03-30T09:00:00+02:00', recurrenceZone: 'Europe/Berlin' };
  const update = vi.fn(async () => zoned);
  const previous = useTaskStore.getState().tasks;
  useTaskStore.setState({ tasks: [zoned] });
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('untask', { tasks: { series: async () => ({ items: [zoned], next: null }), update } });
  const host = document.body.appendChild(document.createElement('div'));
  const root = createRoot(host);
  try {
    await act(() => root.render(<SeriesMenu task={zoned} />));
    await act(() => host.querySelector('button')!.click());
    expect(document.body.textContent).toMatch(/09:00.*Europe\/Berlin/);
    const zone = document.querySelector<HTMLSelectElement>('select[aria-label="Series time zone"]')!;
    expect(zone.value).toBe('Europe/Berlin');
    await act(() => { zone.value = 'Asia/Tokyo'; zone.dispatchEvent(new Event('change', { bubbles: true })); });
    expect(update).toHaveBeenCalledWith({ id: task.id, recurrenceZone: 'Asia/Tokyo' });
  } finally {
    useTaskStore.setState({ tasks: previous });
    await act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});

it('opens an occurrence, skips an open slot and offers separate reopen for skipped slots', async () => {
  const skipped: Task = { ...task, id: 'old', title: 'First slot', status: 'cancelled', skippedAt: '2040-01-02T11:00Z' };
  const series = vi.fn(async () => ({ items: [skipped, task], next: { plannedDate: '2040-01-10', dueDate: null } }));
  const skip = vi.fn(async () => skipped);
  const reopen = vi.fn(async () => task);
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('untask', { tasks: { series, skip, reopen, list: async () => [skipped, task] } });
  const host = document.body.appendChild(document.createElement('div'));
  const root = createRoot(host);
  const button = (text: string) => Array.from(document.querySelectorAll('button')).find(b => b.textContent?.includes(text))!;
  try {
    await act(() => root.render(<SeriesMenu task={task} />));
    await act(() => button('Series').click());
    expect(series).toHaveBeenCalledWith(task.id);
    expect(document.body.textContent).toContain('Next · Plan');
    await act(() => button('Skipped').click());
    expect(useAppStore.getState().focusedTaskId).toBe(skipped.id);
    await act(() => button('Series').click());
    await act(() => button('Skip this occurrence').click());
    expect(skip).toHaveBeenCalledWith(task.id);
    await act(() => root.render(<SeriesMenu task={skipped} />));
    await act(() => button('Series').click());
    await act(() => button('Reopen as a separate task').click());
    expect(reopen).toHaveBeenCalledWith(skipped.id, 'standalone');
  } finally {
    await act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});
