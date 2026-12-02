// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { BonsaiInstaller } from './BonsaiInstaller';

it('follows an ongoing install on re-entry and lets the user retry verification', async () => {
  const modelId = 'ternary-bonsai-2-9b';
  const files = { modelId, modelPath: '/profile/9b.gguf', runtimePath: '/profile/bin/llama-server' };
  const ongoing = { ...files, installing: true, installed: false };
  const finished = { ...files, installing: false, installed: true };
  const getBonsaiInstallation = vi.fn().mockResolvedValue(finished).mockResolvedValueOnce(ongoing);
  const installBonsai = vi.fn().mockRejectedValueOnce('Runtime checksum mismatch').mockResolvedValue(finished);
  vi.useFakeTimers();
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('untask', { chat: { getBonsaiInstallation, installBonsai } });
  const host = document.body.appendChild(document.createElement('div'));
  const root = createRoot(host);
  const buttons = () => [...host.querySelectorAll('button')];
  try {
    await act(() => root.render(<BonsaiInstaller modelId={modelId} weightSize="2.68 GB" loading={false}
      onInstall={vi.fn()} onReload={vi.fn()} />));
    expect(host.textContent).toContain(files.runtimePath);
    expect(host.textContent).toContain('2.68 GB');
    expect(host.querySelector('button')?.disabled).toBe(true);
    await act(() => vi.advanceTimersByTimeAsync(1_000));
    expect(host.querySelector('[role="status"]')?.textContent).toBe('Installed');
    expect(installBonsai).not.toHaveBeenCalled();

    const verify = buttons().find(button => button.textContent === 'Verify installation')!;
    await act(() => verify.click());
    expect(host.querySelector('[role="alert"]')?.textContent).toContain('checksum mismatch');
    await act(() => verify.click());
    expect(host.querySelector('[role="status"]')?.textContent).toBe('Installation verified');
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(installBonsai.mock.calls).toEqual([[{ modelId }], [{ modelId }]]);
  } finally {
    await act(() => root.unmount());
    host.remove();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});
