// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { CompatibleServer } from './CompatibleServer';

it('discovers and saves a model, and clears draft credentials when the URL changes', async () => {
  const local = 'http://localhost:1234/v1';
  const remote = 'https://models.example/api/v1';
  const chat = {
    getCompatibleConfig: async () => ({ baseUrl: local, modelId: '', hasKey: false }),
    probeCapture: vi.fn().mockResolvedValue(null),
    discoverModels: vi.fn().mockResolvedValue(['lab/qwen', 'lab/gemma']),
    saveCompatibleConfig: vi.fn().mockResolvedValue({ baseUrl: remote, modelId: 'lab/gemma', hasKey: false }),
  };
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('untask', { chat });
  const host = document.createElement('div');
  const root = createRoot(host);
  const input = (label: string) => host.querySelector<HTMLInputElement>(`[aria-label="${label}"]`)!;
  const button = (label: string) => [...host.querySelectorAll('button')].find(item => item.textContent === label)!;
  async function edit(label: string, value: string) {
    await act(() => {
      const field = input(label);
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(field, value);
      field.dispatchEvent(new Event('input', { bubbles: true }));
    });
  }
  try {
    await act(() => root.render(<CompatibleServer />));
    await edit('API key', 'for-local-only');
    await edit('Base URL', remote);
    expect(input('API key').value).toBe('');
    await act(() => button('Discover models').click());
    expect(chat.discoverModels).toHaveBeenLastCalledWith({ baseUrl: remote });
    expect([...host.querySelectorAll('option')].map(option => option.value)).toContain('lab/gemma');
    await act(() => {
      const field = host.querySelector<HTMLSelectElement>('[aria-label="Discovered models"]')!;
      field.value = 'lab/gemma';
      field.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await act(() => button('Test Quick Capture').click());
    expect(chat.probeCapture).toHaveBeenLastCalledWith({ baseUrl: remote, modelId: 'lab/gemma' });
    expect(host.textContent).toContain('parsed a sample task');
    expect(chat.saveCompatibleConfig).not.toHaveBeenCalled();
    await act(() => button('Save server').click());
    expect(chat.saveCompatibleConfig).toHaveBeenCalledWith({ baseUrl: remote, modelId: 'lab/gemma' });

    chat.discoverModels.mockRejectedValueOnce(new Error('Provider HTTP 401'));
    await act(() => button('Discover models').click());
    expect(host.textContent).toContain('Provider HTTP 401');
    expect(input('Model ID').value).toBe('lab/gemma');
  } finally {
    await act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
