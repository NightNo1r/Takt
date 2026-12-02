import { en, ru } from 'chrono-node';

// Only bind an unambiguous time immediately following a direct reminder command.
// Questions, ranges and multi-date requests stay with the assistant's clock tool.
export function reminderDeadline(text: string, now = new Date()): string | undefined {
  const command = /^\s*(?:напомни(?:те)?(?:\s+мне)?|remind me)\s+/iu.exec(text);
  if (!command) { return; }
  const args = text.slice(command[0].length);
  const parser = /напомни/iu.test(command[0]) ? ru : en;
  const dates = parser.parse(args, now, { forwardDate: true });
  if (dates.length !== 1 || dates[0].index !== 0 || dates[0].end) { return; }
  const start = dates[0].start;
  const date = start.date();
  if (start.isCertain('hour')) { return date.toISOString(); }
  return [date.getFullYear(), String(date.getMonth() + 1).padStart(2, '0'),
    String(date.getDate()).padStart(2, '0')].join('-');
}
