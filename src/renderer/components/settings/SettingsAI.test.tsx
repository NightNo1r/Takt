// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { SettingsAI } from './SettingsAI';
import { BONSAI_9B } from './ModelCatalogView';

it('selects and reloads a local model and keeps remote Ollama downloads separate', async () => {
  let provider = 'bonsai';
  let selected = BONSAI_9B;
  let endpoint = 'https://models.example.org';
  const installed = new Set([BONSAI_9B]);
  const installation = (modelId: string) => ({
    modelId, modelPath: `/models/${modelId}.gguf`, runtimePath: '/models/bin/llama-server',
    installed: installed.has(modelId), installing: false,
  });
  const chat = {
    getCompatibleConfig: vi.fn(async () => ({ baseUrl: 'http://localhost:1234/v1', modelId: 'custom/model', hasKey: false })),
    getBonsaiInstallation: async ({ modelId }: { modelId: string }) => installation(modelId),
    installBonsai: vi.fn(async ({ modelId }: { modelId: string }) => {
      installed.add(modelId);
      return installation(modelId);
    }),
    getSelectedModel: vi.fn(async () => ({ modelId: selected })),
    setSelectedModel: vi.fn(async ({ modelId }: { modelId: string }) => {
      selected = modelId;
      if (provider === 'bonsai') { throw new Error('Weights missing'); }
      return { modelId };
    }),
    reloadLocalModel: vi.fn(async () => {}),
    getBonsaiSettings: async () => ({ mtp: false, draftTokens: 2, topK: 20, topP: 0.8, temperature: 0.7 }),
    getAutonomyMode: async () => ({ mode: 'auto' }),
    getRetentionMode: async () => ({ mode: '30d' }),
    onOllamaPullProgress: () => () => {},
    getOllamaStatus: async () => ({ baseUrl: endpoint, status: 'ready',
      models: [{ name: 'qwen3:8b', parameterSize: '8B' }], defaultModelName: 'qwen3:8b' }),
  };
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('untask', { chat, settings: {
    getAiEnabled: async () => ({ enabled: true }),
    get: async (key: string) => key === 'ai_provider' ? provider : endpoint,
    set: async (key: string, value: string) => {
      if (key === 'ai_provider') { provider = value; return; }
      endpoint = value;
      throw new Error('Model startup failed');
    },
  } });
  const host = document.body.appendChild(document.createElement('div'));
  const root = createRoot(host);
  const setError = vi.fn();
  const setNotice = vi.fn();
  try {
    await act(() => root.render(<SettingsAI setError={setError} setNotice={setNotice} />));
    const radios = [...host.querySelectorAll<HTMLInputElement>('[type="radio"]')];
    expect(radios.map(radio => radio.checked)).toEqual([true, false]);
    await act(() => radios[1].click());
    expect(radios[1].checked).toBe(true);
    expect(chat.getSelectedModel).toHaveBeenCalledTimes(2);
    expect(setError.mock.lastCall?.[0]).toContain('Weights missing');
    expect(host.querySelector('[name="draftTokens"]')).toBeNull();
    expect(host.textContent).toContain('2.00 GB');
    expect(host.textContent).toContain('PrismML’s fork of llama.cpp');
    expect(host.textContent).toContain('SHA-256');
    expect(host.textContent).toContain(installation(selected).modelPath);
    expect(chat.installBonsai).not.toHaveBeenCalled();
    const install = [...host.querySelectorAll('button')].find(button => button.textContent === 'Install model')!;
    await act(() => install.click());
    expect(chat.installBonsai).toHaveBeenCalledWith({ modelId: selected });
    expect(host.textContent).toContain('Installation verified');
    expect(setError.mock.lastCall?.[0]).toBeNull();

    const reload = [...host.querySelectorAll('button')].find(button => button.textContent === 'Reload model')!;
    let finish!: () => void;
    chat.reloadLocalModel.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    await act(() => reload.click());
    expect(reload.matches(':disabled')).toBe(true);
    await act(() => finish());
    expect(setNotice.mock.lastCall?.[0]).toBe('Model reloaded.');

    const providerField = host.querySelector<HTMLSelectElement>('[aria-label="AI provider"]')!;
    await act(() => {
      providerField.value = 'ollama';
      providerField.dispatchEvent(new Event('change', { bubbles: true }));
    });
    expect(host.querySelector<HTMLInputElement>('[type="radio"]:checked')?.value).toBe('qwen3:8b');
    expect(host.textContent).not.toContain('Reload model');
    expect(host.querySelector('[aria-label="Download Ollama model"]')).toBeTruthy();
    expect(chat.reloadLocalModel).toHaveBeenCalledTimes(1);

    const buttons = () => [...host.querySelectorAll('button')];
    await act(() => buttons().find(button => button.textContent === 'Custom URL')!.click());
    const url = host.querySelector<HTMLInputElement>('[aria-label="Ollama base URL"]')!;
    await act(() => {
      // Exercise React's native input path so the request uses the edited value.
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(url, 'http://127.0.0.1:11434');
      url.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(() => buttons().find(button => button.textContent === 'Save')!.click());
    expect(setError.mock.lastCall?.[0]).toContain('Model startup failed');
    expect(host.textContent).toContain('Connected to http://127.0.0.1:11434');
    expect(buttons().some(button => button.textContent === 'Reload model')).toBe(true);

    await act(() => {
      providerField.value = 'compatible';
      providerField.dispatchEvent(new Event('change', { bubbles: true }));
    });
    expect(chat.getCompatibleConfig).toHaveBeenCalledOnce();
    expect(host.querySelector<HTMLInputElement>('[aria-label="Model ID"]')?.value).toBe('custom/model');
    expect(host.querySelector<HTMLInputElement>('[aria-label="Base URL"]')?.value).toBe('http://localhost:1234/v1');
  } finally {
    await act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});
