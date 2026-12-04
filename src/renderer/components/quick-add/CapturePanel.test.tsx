// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import type { CaptureDraft, CaptureProposal } from '../../../types/capture';
import { CapturePanel } from './CapturePanel';

it('keeps the original and anchor after cancel or error, then applies the reviewed selection', async () => {
  const initial: CaptureDraft = { id: crypto.randomUUID(), revision: 1,
    text: 'Позвонить завтра\nКупить хлеб', anchor: null, rows: [] };
  const proposal: CaptureProposal = { title: 'Позвонить', evidence: 'Позвонить завтра', duePhrase: 'завтра',
    reminderOffset: null, reminderIntervalMinutes: null, question: null };
  let saved = initial;
  let finish!: (value: { tasks: CaptureProposal[] }) => void;
  const generate = vi.fn<() => Promise<{ tasks: CaptureProposal[] }>>()
    .mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }))
    .mockRejectedValueOnce(new Error('Offline'))
    .mockResolvedValueOnce({ tasks: [proposal, { ...proposal, title: 'Купить хлеб', evidence: 'Купить хлеб', duePhrase: null }] });
  const api = { saveCapture: vi.fn(async (draft: CaptureDraft) => { saved = draft; }), generateCapture: generate,
    cancelCapture: vi.fn(), applyCapture: vi.fn(async () => ['task-id']), resize: vi.fn(), navigateToTask: vi.fn() };
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('quickAdd', api);
  const host = document.body.appendChild(document.createElement('div'));
  const root = createRoot(host);
  const button = (label: string) => [...host.querySelectorAll('button')].find(el => el.textContent?.includes(label))!;
  const onManual = vi.fn();
  try {
    await act(() => root.render(<CapturePanel initial={initial} openCount={0} onManual={onManual} />));
    await act(() => button('Preview tasks').click());
    const anchor = saved.anchor;
    expect(anchor).toBeTruthy();
    await act(() => button('Cancel').click());
    await act(() => finish({ tasks: [proposal] }));
    expect(saved.rows).toHaveLength(0);
    expect(saved.text).toEqual(initial.text);
    await act(() => button('Preview tasks').click());
    expect(host.querySelector('[role=alert]')?.textContent).toContain('Offline');
    await act(() => button('Preview tasks').click());
    expect(saved.anchor).toBe(anchor);
    expect(api.applyCapture).not.toHaveBeenCalled();
    await act(() => host.querySelectorAll<HTMLInputElement>('[type=checkbox]')[1].click());
    expect(saved.rows.map(r => r.selected)).toEqual([true, false]);
    await act(() => button('Create selected (1)').click());
    expect(api.applyCapture).toHaveBeenCalledWith({ id: initial.id, revision: saved.revision });
    expect(api.navigateToTask).toHaveBeenCalledWith('task-id');
  } finally {
    await act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});

it('requires a decision on omitted text, retains sources by choice and erases saved sources', async () => {
  const initial: CaptureDraft = { id: crypto.randomUUID(), revision: 1, text: 'Tea. Coffee.', anchor: null,
    rows: [{ selected: true, title: 'Tea', evidence: 'Tea', date: '', time: '', interval: '', offset: '', question: '' }],
    uncovered: ['Coffee'] };
  const tracked = { current: initial };
  const api = { saveCapture: vi.fn(async draft => { tracked.current = draft; }), resize: vi.fn(),
    getCaptureHistory: vi.fn(async () => [{ id: 'one', at: new Date().toISOString(), text: 'Opted-in source', cursor: 1, tasks: [] }]),
    forgetCaptureSource: vi.fn(async () => {}) };
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('quickAdd', api);
  const host = document.createElement('div');
  const root = createRoot(host);
  const button = (label: string) => [...host.querySelectorAll('button')].find(el => el.textContent?.includes(label))!;
  try {
    await act(() => root.render(<CapturePanel initial={initial} openCount={0} onManual={() => {}} />));
    expect(host.querySelector('h1')?.closest('[data-tauri-drag-region="deep"]')).toBeTruthy();
    expect(button('Create selected').disabled).toBe(true);
    await act(() => button('Add as task').click());
    expect(tracked.current.rows[1].title).toBe('Coffee');
    expect(button('Create selected (2)').disabled).toBe(false);
    const keep = [...host.querySelectorAll('label')].find(l => l.textContent?.includes('Keep original'))!.querySelector('input')!;
    expect(keep.checked).toBe(false);
    await act(() => keep.click());
    expect(tracked.current.retainSource).toBe(true);
    await act(() => button('Saved sources').click());
    expect(host.querySelector('h1')?.closest('[data-tauri-drag-region="deep"]')).toBeTruthy();
    expect(host.textContent).toContain('Opted-in source');
    await act(() => button('Delete source').click());
    expect(api.forgetCaptureSource).toHaveBeenCalledWith('one');
    expect(host.textContent).toContain('No saved sources.');
  } finally { await act(() => root.unmount()); vi.unstubAllGlobals(); }
});

it.each(['before analysis', 'after an empty proposal', 'after an offline error'])('saves the original alone %s', async mode => {
  const initial: CaptureDraft = { id: crypto.randomUUID(), revision: 1, text: 'Just context', anchor: null, rows: [] };
  const generate = vi.fn(async () => {
    if (mode === 'after an offline error') { throw new Error('Offline'); }
    return { tasks: [], uncovered: [initial.text] };
  });
  const api = { generateCapture: generate, saveCapture: vi.fn(), saveSourceOnly: vi.fn(async () => []),
    applyCapture: vi.fn(), hide: vi.fn(), resize: vi.fn() };
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('quickAdd', api);
  const host = document.createElement('div');
  const root = createRoot(host);
  const button = (text: string) => [...host.querySelectorAll('button')].find(el => el.textContent === text)!;
  try {
    await act(() => root.render(<CapturePanel initial={initial} openCount={0} onManual={() => {}} />));
    if (mode !== 'before analysis') { await act(() => button('Preview tasks').click()); }
    if (mode === 'after an empty proposal') { expect(host.textContent).toContain('Unprocessed text · Just context'); }
    await act(() => button('Save source only').click());
    expect(api.saveSourceOnly).toHaveBeenCalledWith({ id: initial.id, revision: mode === 'before analysis' ? 1 : mode === 'after an offline error' ? 2 : 3 });
    expect(generate).toHaveBeenCalledTimes(mode === 'before analysis' ? 0 : 1);
    expect(api.applyCapture).not.toHaveBeenCalled();
    expect(api.hide).toHaveBeenCalled();
  } finally { await act(() => root.unmount()); vi.unstubAllGlobals(); }
});

it('reopens a retained source with its input time and navigates to linked tasks', async () => {
  const initial: CaptureDraft = { id: crypto.randomUUID(), revision: 0, text: '', anchor: null, rows: [] };
  const source = { id: crypto.randomUUID(), at:'2026-12-01T23:55:00+03:00', text:'Позвонить завтра', cursor: 1,
    tasks: [{ id:'linked', title:'Existing task' }] };
  const api = { saveCapture: vi.fn(async (_draft: CaptureDraft) => {}), resize: vi.fn(), navigateToTask: vi.fn(),
    getCaptureHistory: vi.fn(async () => [source]) };
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('quickAdd', api);
  const el = document.createElement('div');
  const root = createRoot(el);
  const button = (label: string) => [...el.querySelectorAll('button')].find(b => b.textContent === label)!;
  try {
    await act(() => root.render(<CapturePanel initial={initial} openCount={0} onManual={() => {}} />));
    await act(() => button('Saved sources').click());
    await act(() => button('Existing task').click());
    expect(api.navigateToTask).toHaveBeenCalledWith('linked');
    await act(() => button('Open in Capture').click());
    expect(el.querySelector('textarea')?.value).toBe(source.text);
    expect(api.saveCapture).toHaveBeenLastCalledWith(expect.objectContaining({ sourceId:source.id,anchor:source.at }));
  } finally { await act(() => root.unmount()); vi.unstubAllGlobals(); }
});

it('anchors tomorrow to typing before midnight when preview happens the next day', async () => {
  const initial: CaptureDraft = { id:crypto.randomUUID(), revision:0, text:'', anchor:null, rows:[] };
  let saved = initial;
  const api = { saveCapture: vi.fn(async (v: CaptureDraft) => { saved = v; }), resize:vi.fn(),
    generateCapture: vi.fn(async () => ({tasks:[{ title:'Call', evidence:'Call tomorrow', duePhrase:'tomorrow' }]})) };
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('quickAdd', api);
  vi.useFakeTimers({toFake:['Date']});
  vi.setSystemTime(new Date(2026,11,1,23,55));
  const el = document.createElement('div');
  const root = createRoot(el);
  try {
    await act(() => root.render(<CapturePanel initial={initial} openCount={0} onManual={() => {}} />));
    await act(() => {
      const area = el.querySelector('textarea')!;
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype,'value')!.set!.call(area,'Call tomorrow');
      area.dispatchEvent(new Event('input',{bubbles:true}));
    });
    vi.setSystemTime(new Date(2026,11,2,0,5));
    await act(() => [...el.querySelectorAll('button')].find(b => b.textContent === 'Preview tasks')!.click());
    expect(saved.rows[0].date).toBe('2026-12-02');
  } finally { await act(() => root.unmount()); vi.useRealTimers(); vi.unstubAllGlobals(); }
});

it('switches an open capture between English and Russian without changing the user draft', async () => {
  const { setLanguage } = await import('../../lib/i18n');
  const { ipcRenderer } = await import('../../../preload/transport');
  const invoke = vi.spyOn(ipcRenderer, 'invoke').mockResolvedValueOnce('ru').mockResolvedValueOnce('en');
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('quickAdd', { resize: vi.fn() });
  const host = document.body.appendChild(document.createElement('div'));
  const root = createRoot(host);
  const draft: CaptureDraft = { id: 'test', revision: 1, text: 'Notes', anchor: null, rows: [] };

  try {
    await act(() => root.render(<CapturePanel initial={draft} openCount={0} onManual={() => undefined} />));
    expect(host.querySelector('h1')?.textContent).toBe('AI Quick Capture');
    await act(() => setLanguage('ru'));
    expect(host.querySelector('h1')?.textContent).toBe('Быстрый ввод с ИИ');
    expect(host.querySelector('textarea')?.value).toBe('Notes');
    expect(host.querySelector('textarea')?.placeholder).toContain('завтра');
    const { displayQuestion } = await import('./captureDates');
    expect(displayQuestion('Choose the planned date for “This Week”.')).toBe('Укажите дату в плане для «This Week».');
  } finally {
    await act(() => setLanguage('en'));
    await act(() => root.unmount());
    host.remove();
    invoke.mockRestore();
    vi.unstubAllGlobals();
  }
});

it('previews daily times and the event cutoff while leaving the planned start empty', async () => {
  const base = { selected: true, title: 'Exam', evidence: 'Exam', date: '2026-12-08', time: '11:45', interval: '', offset: '', question: '' };
  const draft: CaptureDraft = { id: crypto.randomUUID(), revision: 1, text: 'Exam. Study.', anchor: null,
    rows: [base, { ...base, title: 'Study', evidence: 'Study', date: '', time: '', reminderUntilTask: 1,
      reminderRules: [{ kind: 'daily', time: '10:00' }, { kind: 'daily', time: '20:00' }] }] };
  const saveCapture = vi.fn();
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('quickAdd', { resize: vi.fn(), saveCapture });
  const host = document.createElement('div');
  const root = createRoot(host);
  try {
    await act(() => root.render(<CapturePanel initial={draft} openCount={0} onManual={() => undefined} />));
    const cutoff = host.querySelector<HTMLSelectElement>('select[aria-label="Stop daily reminders"]')!;
    expect(cutoff?.selectedOptions[0].textContent).toContain('Exam · 2026-12-08 11:45');
    expect(host.textContent).toContain('Daily at 10:00, 20:00');
    const plan = [...host.querySelectorAll('label')].find(label => label.textContent?.startsWith('Plan time'))!;
    expect(plan.querySelector('input')?.value).toBe('');
    expect(plan.textContent).toContain('HH:MM');
    await act(() => {
      cutoff.value = '';
      cutoff.dispatchEvent(new Event('change', { bubbles: true }));
    });
    expect(saveCapture.mock.lastCall?.[0].rows[1].reminderUntilTask).toBeNull();
  } finally { await act(() => root.unmount()); vi.unstubAllGlobals(); }
});
