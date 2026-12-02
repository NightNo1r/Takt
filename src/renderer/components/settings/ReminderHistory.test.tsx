// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { ReminderHistory } from './ReminderHistory';

it('paginates two signals of one task and snoozes the selected instant', async () => {
  const occurrence = { taskId:'id', title:'Return call', at:1, signal:'morning', state:'unconfirmed',
    active:true, actionable:true, snoozeUntil:null };
  const notices = vi.fn();
  const api = {
    occurrences: vi.fn()
      .mockResolvedValueOnce({items:[occurrence],nextCursor:'morning'})
      .mockResolvedValueOnce({items:[{...occurrence,at:2,signal:'evening'}],nextCursor:null})
      .mockResolvedValueOnce({items:[{...occurrence,state:'snoozed',actionable:false,snoozeUntil:100}],nextCursor:null}),
    snooze: vi.fn().mockResolvedValue({applied:false}),
  };
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('untask', {notifications:api});
  const host = document.createElement('div');
  const root = createRoot(host);
  const click = async (container: Element, label: string) => {
    const button = [...container.querySelectorAll('button')].find(item => item.textContent === label)!;
    await act(() => button.click());
  };
  try {
    await act(() => root.render(<ReminderHistory setNotice={notices} setError={vi.fn()} />));
    await click(host,'History');
    await click(host,'Show more');
    expect(api.occurrences).toHaveBeenLastCalledWith({view:'history',cursor:'morning'});
    const rows = host.querySelectorAll('li');
    expect(rows).toHaveLength(2);
    await click(rows[1], '30 min');
    expect(api.snooze).toHaveBeenCalledWith('evening','30m');
    expect(notices).toHaveBeenCalledWith('This reminder has already changed.');
    expect(host.querySelector('li')?.textContent).toContain('Snoozed until');
    expect(host.querySelector('li button')).toBeNull();
  } finally {
    await act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
