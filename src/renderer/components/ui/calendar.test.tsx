// @vitest-environment jsdom
import { renderToStaticMarkup } from 'react-dom/server';
import { expect, it } from 'vitest';
import { Calendar } from './calendar';

it('shows Monday to Sunday and puts dates under the matching weekdays', () => {
  const template = document.createElement('template');
  template.innerHTML = renderToStaticMarkup(<Calendar defaultMonth={new Date(2026, 10, 1)} />);
  const headers = Array.from(template.content.querySelectorAll('th'), element => element.getAttribute('aria-label'));
  expect(headers).toEqual(['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday']);
  const firstWeek = template.content.querySelector('tbody tr')!;
  expect(firstWeek.lastElementChild?.getAttribute('data-day')).toBe('2026-11-01');
});
