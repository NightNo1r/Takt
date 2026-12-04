import { describe, expect, it } from 'vitest';
import { format } from 'date-fns';
import { previewRow } from './captureDates';

const clock = new Date(2026, 11, 31, 23, 45).toISOString();
function row(duePhrase: string | null) {
  return previewRow({ title: 'Отчёт', evidence: 'Отчёт', duePhrase, reminderOffset: null,
    reminderIntervalMinutes: null, question: null }, clock);
}

describe('capture due dates', () => {
  it('keeps the practice website when the model abbreviates the action', () => {
    const proposal = { title: 'Повторять ПДД', evidence: 'Повторять ПДД на pdd.ru', duePhrase: null,
      question: null, reminderOffset: null, reminderIntervalMinutes: null };
    expect(previewRow(proposal, clock).title).toContain('pdd.ru');
    expect(previewRow({ ...proposal, title: proposal.evidence }, clock).title).toBe(proposal.evidence);
  });
  it.each([
    ['во вторник в 11:45 по мск', '2026-12-04T21:40:56+03:00', '2026-12-08T11:45:00+03:00'],
    ['завтра в 11:45 по московскому времени', '2026-12-07T00:01:00+03:00', '2026-12-08T11:45:00+03:00'],
  ])('resolves %s in Moscow and displays the local date and time', (phrase, anchor, instant) => {
    const result = previewRow({ title: 'Экзамен', evidence: `Экзамен ${phrase}`, duePhrase: phrase,
      question: null, reminderOffset: null, reminderIntervalMinutes: null }, anchor);
    expect(result).toMatchObject({
      date: format(new Date(instant), 'yyyy-MM-dd'), time: format(new Date(instant), 'HH:mm'), question: '',
    });
  });
  it('resolves Russian dates, weekday deadlines and offsets at the saved clock', () => {
    expect(row('завтра')).toMatchObject({ date: '2027-01-01', time: '', question: '' });
    expect(row('завтра в 10:15')).toMatchObject({ date: '2027-01-01', time: '10:15' });
    expect(row('через 30 минут')).toMatchObject({ date: '2027-01-01', time: '00:15' });
    expect(row('до пятницы')).toMatchObject({ date: '2027-01-01', time: '' });
    expect(row(null)).toMatchObject({ date: '', time: '', question: '' });
  });
  it('keeps ambiguity visible when the model quotes only one possible day', () => {
    const row = previewRow({ title: 'Отчёт', evidence: 'Отчёт завтра или послезавтра', duePhrase: 'завтра',
      reminderOffset: null, reminderIntervalMinutes: null, question: null }, clock);
    expect(row.question).toContain('завтра или послезавтра');
    expect(row.date).toBe('');
  });
  it.each(['завтра утром', 'на следующей неделе', 'завтра или в пятницу', 'после обеда', '03/04'])(
    'asks for an explicit choice for %s', phrase => {
      expect(row(phrase)).toMatchObject({ date: '', time: '', question: expect.stringContaining(phrase) });
    },
  );
});

it('separates the intended work date, deadline and existing task reference', () => {
  const proposal = { title: 'Отчёт', evidence: 'Отчёт начать сегодня, сдать завтра', duePhrase: 'завтра',
    planPhrase: 'сегодня', operation: 'update' as const, existingTask: 'Отчёт', reminderOffset: null,
    reminderIntervalMinutes: null, priority: 'high', reminderTimes: ['09:00', '18:00'], question: null };
  expect(previewRow(proposal, clock)).toMatchObject({ date: '2027-01-01', planDate: '2026-12-31',
    priority: 'high', operation: 'update', reference: 'Отчёт', reminderTimes: '09:00, 18:00' });
});

it('resolves a Friday deadline after the following Monday start', () => {
  const proposal = { title: 'Отчёт', evidence: 'с понедельника до пятницы', planPhrase: 'в понедельник в 09:00',
    duePhrase: 'в пятницу в 17:00', reminderOffset: null, reminderIntervalMinutes: 120, question: null };
  expect(previewRow(proposal, new Date(2026, 11, 2, 14).toISOString())).toMatchObject({
    planDate: '2026-12-07', date: '2026-12-11', time: '17:00', interval: '120', question: '',
  });
});
