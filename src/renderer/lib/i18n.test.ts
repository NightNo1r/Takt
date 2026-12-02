// @vitest-environment jsdom
import { beforeEach, expect, it, vi } from 'vitest';
import { renderToStaticMarkup } from 'react-dom/server';
import { createElement } from 'react';
import { listen } from '@tauri-apps/api/event';
import { ipcRenderer } from '../../preload/transport';
import { Calendar } from '../components/ui/calendar';
import { getLocale, initializeLanguage, setLanguage, t } from './i18n';

vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }));
vi.mock('../../preload/transport', () => ({ ipcRenderer: { invoke: vi.fn() } }));

beforeEach(async () => {
  vi.clearAllMocks();
  vi.mocked(ipcRenderer.invoke).mockResolvedValue('en');
  await initializeLanguage();
});

it('uses English for a new profile even on a Russian system', async () => {
  vi.spyOn(navigator, 'language', 'get').mockReturnValue('ru-RU');
  vi.mocked(ipcRenderer.invoke).mockResolvedValueOnce(null);
  await initializeLanguage();
  expect(t('Get Started')).toBe('Get Started');
  expect(document.documentElement.lang).toBe('en');
  vi.restoreAllMocks();
});

it('loads the saved language, localizes the Monday-first calendar and preserves interpolated text', async () => {
  vi.mocked(ipcRenderer.invoke).mockResolvedValueOnce('ru');
  await initializeLanguage();
  expect(getLocale()).toBe('ru-RU');
  expect(t('Get Started')).toBe('Начать');
  expect(t('Edit {label}', { label: 'Today $&' })).toContain('Today $&');
  const template = document.createElement('template');
  template.innerHTML = renderToStaticMarkup(createElement(Calendar, { defaultMonth: new Date(2026, 11, 1) }));
  const days = Array.from(template.content.querySelectorAll('th'), th => th.getAttribute('aria-label'));
  expect(days[0]).toBe('понедельник');
  expect(days.at(-1)).toBe('воскресенье');
  expect(template.content.querySelector('[aria-label="Следующий месяц"]')).not.toBeNull();
  vi.mocked(ipcRenderer.invoke).mockRejectedValueOnce(new Error('write failed'));
  await expect(setLanguage('en')).rejects.toThrow();
  expect(document.documentElement.lang).toBe('ru');
  await setLanguage('en');
  expect(ipcRenderer.invoke).toHaveBeenLastCalledWith('app:set-language', 'en');
  expect(getLocale()).toBe('en-US');
});

it('uses the cross-window change if it races the initial profile read', async () => {
  vi.mocked(ipcRenderer.invoke).mockImplementationOnce(async () => {
    const listener = vi.mocked(listen).mock.lastCall![1];
    listener({ event: 'app:language-changed', id: 1, payload: 'ru' });
    return 'en';
  });
  await initializeLanguage();
  expect(document.documentElement.lang).toBe('ru');
});
