// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import type { BonsaiSettings } from '../../../types/ipc';
import { BonsaiGeneration } from './BonsaiGeneration';

it('applies each valid edit, reads back a failed reload and hides unsupported MTP controls', async () => {
  let saved: BonsaiSettings = { mtp: false, draftTokens: 2, temperature: 0.7, topK: 20, topP: 0.8 };
  const setBonsaiSettings = vi.fn(async (next: BonsaiSettings) => (saved = next));
  const getBonsaiSettings = vi.fn(async () => saved);
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('untask', { chat: { getBonsaiSettings, setBonsaiSettings } });
  const host = document.body.appendChild(document.createElement('div'));
  const root = createRoot(host);
  const props = { busy: false, onBusyChange: vi.fn() };
  try {
    await act(() => root.render(<BonsaiGeneration supportsMtp {...props} />));
    const checkbox = host.querySelector<HTMLInputElement>('[type="checkbox"]')!;
    expect(checkbox.checked).toBe(false);
    await act(() => checkbox.click());
    expect(saved.mtp).toBe(true);
    for (const [name, value] of Object.entries({ draftTokens: 3, temperature: 0, topK: 42, topP: 0.87 })) {
      const field = host.querySelector<HTMLInputElement>(`[name="${name}"]`)!;
      await act(() => {
        field.focus();
        field.value = String(value);
        expect(setBonsaiSettings.mock.lastCall?.[0][name as keyof BonsaiSettings]).not.toBe(value);
        field.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      });
    }
    expect(saved).toEqual({ mtp: true, draftTokens: 3, temperature: 0, topK: 42, topP: 0.87 });
    const field = host.querySelector<HTMLInputElement>('[name="topP"]')!;
    await act(() => { field.focus(); field.value = '2'; field.blur(); });
    expect(setBonsaiSettings).toHaveBeenCalledTimes(5);
    expect(field.value).toBe('0.87');

    // The disk write succeeded, but the model process failed to start.
    setBonsaiSettings.mockImplementationOnce(async next => { saved = next; throw new Error('Weights missing'); });
    await act(() => checkbox.click());
    expect(checkbox.checked).toBe(false);
    expect(getBonsaiSettings).toHaveBeenCalledTimes(2);
    expect(host.querySelector('[role="status"]')?.textContent).toContain('Weights missing');

    await act(() => root.render(<BonsaiGeneration supportsMtp={false} {...props} />));
    expect(host.querySelector('[type="checkbox"], [name="draftTokens"]')).toBeNull();
    expect(host.querySelectorAll('[type="number"]')).toHaveLength(3);
  } finally {
    await act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});
