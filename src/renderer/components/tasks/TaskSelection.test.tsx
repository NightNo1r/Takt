// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import type { Task } from '../../../types/models';
import { useToastStore } from '../../stores/toastStore';
import { TaskSelection, TaskSelectionMark } from './TaskSelection';

const task = (id: string, parentId: string | null = null, status: Task['status'] = 'active'): Task => ({
  id, parentId, title: id, status, today: false, body: null, priority: 'none', tags: [],
  dueDate: null, dueType: null, recurrence: null, recurrenceSourceId: null, reminderOffset: null,
  createdAt: '', completedAt: null, cancelledAt: null, order: 0,
});

it('keeps bulk selection visible, commits one confirmed request and preserves selection on failure', async () => {
  const parent = task('Parent');
  const child = task('Child', parent.id);
  const old = task('Finished', parent.id, 'done');
  const other = task('Other');
  const bulkChange = vi.fn(async () => ({ changed: 1 }));
  const undoLastUserAction = vi.fn(async () => {});
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('untask', { tasks: { bulkChange, undoLastUserAction, list: async () => [] } });
  const host = document.body.appendChild(document.createElement('div'));
  const root = createRoot(host);
  const button = (label: string) => [...host.querySelectorAll('button')].find(el => el.textContent === label)!;
  const row = (label: string) => host.querySelector<HTMLButtonElement>(`[role="checkbox"][aria-label="${label}"]`)!;
  async function render(visible: Task[], subtaskCandidates?: Task[]) {
    await act(() => root.render(
      <TaskSelection allTasks={[parent, child, old, other]} visibleTasks={visible} subtaskCandidates={subtaskCandidates}>
        <h2>Inbox</h2>
        {visible.flatMap(task => task === parent ? [task, ...(subtaskCandidates ?? [child, old]).filter(t => t.parentId === task.id)] : [task]).map(task =>
          <div key={task.id} data-task-row={task.id}>{task.title}<TaskSelectionMark task={task} /></div>)}
      </TaskSelection>,
    ));
  }
  async function click(el: HTMLElement, modifiers: MouseEventInit = {}) {
    await act(() => { el.dispatchEvent(new MouseEvent('click', { bubbles: true, ...modifiers })); });
  }
  try {
    await render([parent, other]);
    const first = host.querySelector<HTMLElement>('[data-task-row]')!;
    await click(first, { metaKey: true });
    expect(host.querySelector('[data-task-row]')).toBe(first);
    expect(host.querySelector('h2')?.textContent).toBe('Inbox');
    expect(row('Parent').getAttribute('aria-checked')).toBe('true');
    await click(button('Delete'));
    expect(button('Confirm deletion').disabled).toBe(true);
    await click(row('Child'), { shiftKey: true });
    await click(button('Delete'));
    expect(host.textContent).toContain('Unselected subtasks will become separate tasks');
    bulkChange.mockRejectedValueOnce('Profile restoring');
    await click(button('Confirm deletion'));
    expect(host.querySelector('[role="alert"]')?.textContent).toBe('Profile restoring');
    expect(host.querySelectorAll('[aria-checked="true"]')).toHaveLength(2);
    expect(bulkChange).toHaveBeenLastCalledWith({ ids: ['Parent', 'Child'], delete: true });

    await click(row('Other'), { shiftKey: true });
    expect(host.querySelectorAll('[aria-checked="true"]')).toHaveLength(4);
    await click(button('Delete'));
    await render([other]);
    expect(button('Confirm deletion')).toBeUndefined();
    expect(host.querySelectorAll('[aria-checked="true"]')).toHaveLength(1);
    expect(bulkChange).toHaveBeenCalledTimes(1);

    const move = host.querySelector('select')!;
    await act(() => { move.value = 'waiting'; move.dispatchEvent(new Event('change', { bubbles: true })); });
    await click(button('Confirm move'));
    expect(bulkChange).toHaveBeenCalledTimes(2);
    expect(bulkChange).toHaveBeenLastCalledWith({ ids: ['Other'], status: 'waiting' });
    expect(host.querySelector('[role="checkbox"]')).toBeNull();
    await useToastStore.getState().toast?.onUndo?.();
    expect(undoLastUserAction).toHaveBeenCalledOnce();

    await render([parent, other]);
    await click(button('Select tasks'));
    await act(() => { row('Parent').click(); row('Other').click(); });
    expect(host.querySelectorAll('[aria-checked="true"]')).toHaveLength(2);
    await click(button('Add reminders'));
    expect(button('Apply reminders').disabled).toBe(true);
    await click(button('Add rule'));
    await click(button('Apply reminders'));
    expect(bulkChange).toHaveBeenLastCalledWith({
      ids: ['Parent', 'Other'], addReminderRules: [{ kind: 'daily', time: '09:00' }],
    });
    await click(button('Select tasks'));
    await act(() => { row('Parent').click(); row('Other').click(); });
    await render([parent], [parent, old]);
    expect(row('Child')).toBeNull();
    await click(button('Delete'));
    expect(button('Confirm deletion').disabled).toBe(true);
  } finally {
    await act(() => root.unmount());
    host.remove();
    useToastStore.getState().clearToast();
    vi.unstubAllGlobals();
  }
});
