// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { QuickAddApp } from './QuickAddApp';
import type { QuickAddWindowPayload } from '../../../types/ipc';

it('restores manual entry after Escape and restart and transfers its original time into Capture', async () => {
  localStorage.clear();
  vi.useFakeTimers({ toFake: ['Date'] });
  vi.setSystemTime(new Date(2026, 11, 1, 23, 55));
  let open!: (payload: QuickAddWindowPayload) => void;
  const api = { onPayload: (f: typeof open) => { open = f; return () => {}; }, loadCapture: async () => null,
    openMain: vi.fn(async () => {}), getTags: async () => [], getStatuses: async () => [], saveCapture: vi.fn(async () => {}), resize: vi.fn(), hide: vi.fn() };
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('quickAdd', api);
  const el = document.createElement('div');
  let root = createRoot(el);
  const show = () => open({ text: '', theme: 'dark', source: 'empty' });
  try {
    await act(() => root.render(<QuickAddApp />));
    await act(show);
    const input = el.querySelector('input')!;
    const start = Date.now();
    await act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, 'Позвонить завтра');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(() => el.querySelector<HTMLButtonElement>('[aria-label="Open Takt"]')!.click());
    expect(api.openMain).toHaveBeenCalledOnce();
    await act(show);
    expect(input.value).toBe('Позвонить завтра');
    vi.setSystemTime(new Date(2026, 11, 2, 0, 5));
    await act(() => input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })));
    await act(() => root.unmount());
    root = createRoot(el);
    await act(() => root.render(<QuickAddApp />));
    await act(show);
    expect(el.querySelector('input')!.value).toBe('Позвонить завтра');
    await act(() => el.querySelector<HTMLButtonElement>('[aria-label="AI Quick Capture"]')!.click());
    const [[saved]] = api.saveCapture.mock.calls as unknown as [[{anchor: string}]];
    expect(Date.parse(saved.anchor)).toBe(start);
  } finally { await act(() => root.unmount()); localStorage.clear(); vi.useRealTimers(); vi.unstubAllGlobals(); }
});
