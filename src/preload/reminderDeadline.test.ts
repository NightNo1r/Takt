import { expect, it } from 'vitest';
import { reminderDeadline } from './reminderDeadline';

it('resolves a direct reminder against the clock at send time', () => {
  const now = new Date(2026, 11, 31, 23, 45, 0);
  expect(reminderDeadline('Напомни через 30 минут позвонить.', now)).toBe(new Date(now.getTime() + 30 * 60_000).toISOString());
  expect(reminderDeadline('Напомни завтра купить хлеб.', now)).toBe('2027-01-01');
  expect(reminderDeadline('Напомни сегодня закрыть отчёт.', now)).toBe('2026-12-31');
  expect(reminderDeadline('Напомни сейчас открыть заметку.', now)).toBe(now.toISOString());
  expect(reminderDeadline('Напомни завтра в 09:15 позвонить.', now)).toBe(new Date(2027, 0, 1, 9, 15).toISOString());
  expect(reminderDeadline('Что у меня завтра?', now)).toBeUndefined();
  expect(reminderDeadline('Напомни завтра или послезавтра позвонить.', now)).toBeUndefined();
});
