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
    expect(input.closest('[data-tauri-drag-region="deep"]')).toBeTruthy();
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
    expect(api.hide).toHaveBeenCalledOnce();
    expect(api.openMain).toHaveBeenCalledTimes(1); // Only the earlier icon click opens the board.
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

it('requires choosing an ambiguous date and saves the rest of the title', async () => {
  localStorage.clear();
  localStorage.setItem('takt.quick-add.manual', JSON.stringify({
    title: 'Отчёт /due в четверг или в пятницу для клиента', anchor: '2026-12-02T10:00:00+03:00',
  }));
  const api = { onPayload: () => () => {}, resize: vi.fn(), hide: vi.fn(),
    createTask: vi.fn(async () => ({id:'new'})), navigateToTask: vi.fn() };
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('quickAdd', api);
  const el = document.createElement('div');
  const root = createRoot(el);
  try {
    await act(() => root.render(<QuickAddApp />));
    const enter = () => { el.querySelector('input')!.dispatchEvent(new KeyboardEvent('keydown', { key:'Enter', bubbles:true })); };
    await act(enter);
    expect(api.createTask).not.toHaveBeenCalled();
    await act(() => el.querySelectorAll<HTMLButtonElement>('[role="group"] button')[1].click());
    await act(enter);
    expect(api.createTask).toHaveBeenCalledWith(expect.objectContaining({title:'Отчёт для клиента',dueDate:'2026-12-04'}));
    expect(api.navigateToTask).toHaveBeenCalledWith('new');
    expect(api.hide).not.toHaveBeenCalled();
  } finally { await act(() => root.unmount()); localStorage.clear(); vi.unstubAllGlobals(); }
});
