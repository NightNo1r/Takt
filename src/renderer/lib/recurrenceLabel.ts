import { getLocale, t } from './i18n';

// CLI and Apple sync store recurrence in English. Localize only its on-screen description.
export function recurrenceLabel(rule: string): string {
  if (getLocale() === 'en-US') { return rule; }
  const normalized = rule.trim().toLowerCase().replace(/\s+/g, ' ');
  const interval = /^every (\d+) (day|week|month|year)s?$/.exec(normalized);
  if (interval) { return t(`every {count} ${interval[2]}s`, { count: interval[1] }); }
  return t(normalized);
}
