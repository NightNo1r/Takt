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

it('edits the local window of one interval and pauses all reminders until an instant', async () => {
  const { ReminderPause } = await import('./ReminderPause');
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  const host = document.createElement('div');
  const root = createRoot(host);
  const changed = vi.fn();
  const pause = vi.fn();
  function Form() {
    const [rules, setRules] = useState<ReminderRule[]>([{ kind: 'interval', minutes: 120 }, {kind: 'daily', time: '09:00'}]);
    const [until, setUntil] = useState<string | null>(null);
    return <><ReminderRulesEditor rules={rules} hasDue={false} onChange={next => { changed(next); setRules(next); }}/>
      <ReminderPause until={until} onChange={async next => { pause(next); setUntil(next); }}/></>;
  }
  const button = (name: string) => [...host.querySelectorAll('button')].find(el => (el.getAttribute('aria-label') ?? el.textContent) === name)!;
  try {
    await act(() => root.render(<Form/>));
    await act(() => button('Edit Every 120 min until done').click());
    await act(() => host.querySelector<HTMLInputElement>('input[type=checkbox]')!.click());
    await act(() => button('Save rule').click());
    expect(changed).toHaveBeenLastCalledWith([{ kind: 'interval', minutes: 120,
      window: {start:'10:00',end:'18:00',weekdays:[1,2,3,4,5]} }, {kind:'daily',time:'09:00'}]);
    const input = host.querySelector<HTMLInputElement>('input[aria-label="Pause until"]')!;
    await act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, '2040-06-11T13:00');
      input.dispatchEvent(new Event('input',{bubbles:true}));
    });
    await act(() => button('Pause').click());
    expect(pause).toHaveBeenLastCalledWith(new Date('2040-06-11T13:00').toISOString());
    await act(() => button('Resume reminders').click());
    expect(pause).toHaveBeenLastCalledWith(null);
  } finally { await act(() => root.unmount()); vi.unstubAllGlobals(); }
});
