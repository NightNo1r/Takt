// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { TaskTrash } from './TaskTrash';

it('restores checked tasks together and refreshes the remaining rows', async () => {
  const rows = ['A', 'B', 'C'].map(id => ({ id, title: id, parentId: null, deletedAt: '2027-01-01T10:00:00Z' }));
  const restore = vi.fn(async () => ({ changed: 2 }));
  const trash = vi.fn().mockResolvedValueOnce(rows).mockResolvedValue([rows[1]]);
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('untask', { tasks: { trash, restore, onTaskDataChanged: () => () => {} } });
  const host = document.createElement('div');
  const root = createRoot(host);
  const click = async (label: string) => {
    const button = [...host.querySelectorAll('button')].find(item => item.textContent === label)!;
    await act(() => button.click());
  };
  try {
    await act(() => root.render(<TaskTrash />));
    await click('Open Trash');
    const boxes = host.querySelectorAll('input');
    await act(() => boxes[0].click());
    await act(() => boxes[2].click());
    await click('Restore selected (2)');
    expect(restore).toHaveBeenCalledWith(['A','C']);
    expect(host.querySelectorAll('input')).toHaveLength(1);
    expect(host.querySelector('label')?.textContent).toContain('B');
  } finally {
    await act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
