// @vitest-environment jsdom
import { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { ReminderTimes } from './ReminderTimes';

it('adds distinct times in order and removes one without asking permission again', async () => {
  const requestPermission = vi.fn().mockResolvedValue({ status: 'granted' });
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('untask', { notifications: { requestPermission } });
  const host = document.createElement('div');
  const root = createRoot(host);
  function Form() {
    const [times, setTimes] = useState<string[]>([]);
    return <ReminderTimes label="Daily times" times={times} onChange={async next => setTimes(next)} />;
  }
  try {
    await act(() => root.render(<Form />));
    const input = host.querySelector('input')!;
    const add = host.querySelector('button')!;
    const setTime = async (value: string) => {
      // Bypass React's value tracker to simulate an edit from the native time input.
      await act(() => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, value);
        input.dispatchEvent(new Event('input', { bubbles: true }));
      });
    };
    for (const time of ['18:30', '09:15']) {
      await setTime(time);
      expect(add.disabled).toBe(false);
      await act(() => add.click());
    }
    const times = () => [...host.querySelectorAll('button[aria-label]')].map(button => button.textContent);
    expect(times()).toEqual(['09:15', '18:30']);
    await setTime('09:15');
    expect(add.disabled).toBe(true);
    await act(() => host.querySelector<HTMLButtonElement>('[aria-label="Remove 18:30"]')!.click());
    expect(times()).toEqual(['09:15']);
    expect(requestPermission).toHaveBeenCalledTimes(2);
  } finally {
    await act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it('saves a two-hour interval on an undated task and lets the user disable it', async () => {
  const { ReminderInterval } = await import('./ReminderInterval');
  const onChange = vi.fn(async (_value: number | null) => {});
  const requestPermission = vi.fn().mockResolvedValue({status:'denied'});
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('untask', { notifications: { requestPermission } });
  const host = document.createElement('div');
  const root = createRoot(host);
  function Form() {
    const [minutes, setMinutes] = useState<number | null>(null);
    return <ReminderInterval timing="unset" value={minutes} onChange={async next => { await onChange(next); setMinutes(next); }} />;
  }
  try {
    await act(() => root.render(<Form />));
    const input = host.querySelector('input')!;
    await act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, '120');
      input.dispatchEvent(new Event('input',{bubbles:true}));
    });
    await act(() => host.querySelector('button')!.click());
    expect(onChange).toHaveBeenLastCalledWith(120);
    expect(host.querySelector('[role=status]')?.textContent).toContain('Saved.');
    await act(() => [...host.querySelectorAll('button')].find(button => button.textContent === 'Off')!.click());
    expect(onChange).toHaveBeenLastCalledWith(null);
    expect(requestPermission).toHaveBeenCalledOnce();
  } finally {
    await act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
