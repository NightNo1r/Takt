// @vitest-environment jsdom
import { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import type { ReminderRule } from '../../types/models';
import { ReminderRulesEditor } from './ReminderRulesEditor';

it('adds weekdays to an undated task and preserves other rules when editing', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  const host = document.createElement('div');
  const root = createRoot(host);
  const changed = vi.fn();
  function Form() {
    const [rules, set] = useState<ReminderRule[]>([{ kind: 'interval', minutes: 120 }]);
    return <ReminderRulesEditor rules={rules} hasDue={false} onChange={next => { changed(next); set(next); }} />;
  }
  try {
    await act(() => root.render(<Form/>));
    const select = host.querySelector('select')!;
    const click = async (label: string) => {
      const button = [...host.querySelectorAll('button')].find(el => (el.getAttribute('aria-label') ?? el.textContent) === label)!;
      await act(() => button.click());
    };
    expect(select.querySelector<HTMLOptionElement>('option[value=before]')!.disabled).toBe(true);
    await act(() => { select.value = 'weekly'; select.dispatchEvent(new Event('change', { bubbles: true })); });
    const days = host.querySelectorAll<HTMLInputElement>('input[type=checkbox]');
    await act(() => days[2].click());
    await act(() => days[4].click());
    await click('Add rule');
    expect(changed).toHaveBeenLastCalledWith([{ kind: 'interval', minutes: 120 }, { kind: 'weekly', time: '09:00', weekdays: [1,3,5] }]);
    await click('Edit Mon, Wed, Fri at 09:00');
    await act(() => host.querySelectorAll<HTMLInputElement>('input[type=checkbox]')[2].click());
    await click('Save rule');
    expect(changed).toHaveBeenLastCalledWith([{ kind: 'interval', minutes: 120 }, { kind: 'weekly', time: '09:00', weekdays: [1,5] }]);
    await click('Remove Every 120 min until done');
    expect(changed).toHaveBeenLastCalledWith([{ kind: 'weekly', time: '09:00', weekdays: [1,5] }]);
  } finally { await act(() => root.unmount()); vi.unstubAllGlobals(); }
});
