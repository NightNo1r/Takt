import { useSyncExternalStore } from 'react';
import { listen } from '@tauri-apps/api/event';
import { ipcRenderer } from '../../preload/transport';
import capture from './locales/capture';
import settings from './locales/settings';
import tasks from './locales/tasks';
import common from './locales/common';

type Language = 'en' | 'ru';
type Variables = Record<string, string | number>;
const russian: Record<string, string> = { ...common, ...settings, ...capture, ...tasks };
const listeners = new Set<() => void>();
let language: Language = 'en';

function applyLanguage(selected: Language) {
  document.documentElement.lang = selected;
  if (language === selected) { return; }
  language = selected;
  for (const listener of listeners) { listener(); }
}

// Subscribe before reading the profile so a concurrent change from Settings wins.
export async function initializeLanguage() {
  let changed = false;
  try {
    await listen<Language>('app:language-changed', ({ payload }) => {
      changed = true;
      applyLanguage(payload === 'ru' ? 'ru' : 'en');
    });
    const saved = await ipcRenderer.invoke<Language>('app:get-language');
    if (!changed) { applyLanguage(saved === 'ru' ? 'ru' : 'en'); }
  } catch (error) {
    console.warn('Could not load the Takt language', error);
  }
}

export async function setLanguage(selected: Language) {
  const saved = await ipcRenderer.invoke<Language>('app:set-language', selected);
  applyLanguage(saved);
}

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
};
export const useLanguage = () => useSyncExternalStore(subscribe, () => language, () => language);
export const getLocale = () => language === 'ru' ? 'ru-RU' : 'en-US';

function translate(locale: Language, english: string, vars?: Variables) {
  const message = locale === 'ru' && Object.hasOwn(russian, english) ? russian[english] : english;
  return vars ? message.replace(/\{(\w+)\}/g, (original, key: string) =>
    Object.hasOwn(vars, key) ? String(vars[key]) : original) : message;
}

export const t = (english: string, vars?: Variables) => translate(language, english, vars);
const englishText = (message: string, vars?: Variables) => translate('en', message, vars);
const russianText = (message: string, vars?: Variables) => translate('ru', message, vars);
export const useT = () => useLanguage() === 'ru' ? russianText : englishText;
