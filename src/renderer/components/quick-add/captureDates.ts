import { parseQuickDates } from './slashCommands';
import { t } from '../../lib/i18n';
import { en, ru } from 'chrono-node';
import { format } from 'date-fns';
import { find } from 'linkifyjs';
import type { CaptureProposal, CaptureRow } from '../../../types/capture';

const VAGUE_TIME = /утром|вечером|ночью|днём|днем|morning|evening|afternoon|tonight|(?<![а-яё])недел|выходны|week(?:end)?|\d\s*\/\s*\d/iu;
const MOSCOW_ZONE = /\s+(?:(?:по\s+)?(?:мск|MSK)|по\s+(?:Москве|московскому\s+времени))$/iu;

// Resolve only the complete quoted phrase. Chrono otherwise guesses an hour for “утром”.
function resolvePhrase(phrase: string, anchor: Date, plan?: string) {
  // Chrono understands “в” and “MSK”. Anchor relative days in the named timezone.
  const clean = phrase.trim().replace(/^(?:до|к|by|on)\s+/iu, '').replace(/^во\s+/iu, 'в ')
    .replace(MOSCOW_ZONE, ' MSK');
  if (VAGUE_TIME.test(clean) && !/\d.*(?:утром|вечером|morning|evening)/iu.test(clean)) {
    return null;
  }
  const dates = parseQuickDates(clean, anchor, plan, clean.endsWith(' MSK') ? 'MSK' : undefined);
  const result = dates[0];
  if (dates.length !== 1 || result.end || result.text.trim().toLowerCase() !== clean.toLowerCase()) {
    return null;
  }
  const start = result.start;
  const date = start.date();
  if (!start.isCertain('day') && !start.isCertain('weekday') && !start.isCertain('hour')) {
    return null;
  }
  const day = format(date, 'yyyy-MM-dd');
  const time = start.isCertain('hour') ? format(date, 'HH:mm') : '';
  if (time ? date.getTime() < anchor.getTime() - 60_000 : day < format(anchor, 'yyyy-MM-dd')) {
    return null;
  }
  return { date: day, time };
}

export function previewRow(proposal: CaptureProposal, anchor: string): CaptureRow {
  const phrase = proposal.duePhrase;
  const reference = new Date(anchor);
  const parser = /[а-яё]/iu.test(proposal.evidence) ? ru : en;
  const alternatives = /(?:\sили\s|\bor\b)/iu.test(proposal.evidence)
    && parser.parse(proposal.evidence, reference).length > 1;
  const omittedTime = VAGUE_TIME.test(proposal.evidence) && !VAGUE_TIME.test(phrase ?? '');
  const plan = proposal.planPhrase ? resolvePhrase(proposal.planPhrase, reference) : null;
  const due = phrase && !alternatives && !omittedTime ? resolvePhrase(phrase, reference, plan?.date) : null;
  const unclear = alternatives || omittedTime ? proposal.evidence : phrase;
  const planQuestion = proposal.planPhrase && !plan ? `Choose the planned date for “${proposal.planPhrase}”.` : '';
  const question = proposal.question || planQuestion || (unclear && !due ? `Choose the date or time for “${unclear}”.` : '');
  // Capture saves the action title; keep source links a shortened title would lose.
  const links = new Set(find(proposal.evidence, 'url').map(link => link.value)
    .filter(url => !proposal.title.includes(url)));
  return {
    planDate: plan?.date ?? '', planTime: plan?.time ?? '', priority: proposal.priority ?? '',
    operation: proposal.operation ?? (proposal.existingTask ? 'update' : 'create'),
    reference: proposal.existingTask ?? '', recurrence: proposal.recurrence ?? '',
    reminderTimes: (proposal.reminderTimes ?? []).join(', '), reminderRules: proposal.reminderRules ?? [],
    reminderUntilTask: proposal.reminderUntilTask,
    selected: true, title: [proposal.title, ...links].join(' '), evidence: proposal.evidence,
    date: due?.date ?? '', time: due?.time ?? '', question,
    interval: proposal.reminderIntervalMinutes?.toString() ?? '', offset: proposal.reminderOffset ?? '',
  };
}

// Old drafts store generated prompts as text. Translate the prompt but preserve its quote.
export function displayQuestion(question: string): string {
  const match = /^(Choose the planned date for|Choose the date or time for) “([\s\S]+)”\.$/.exec(question);
  return match ? t(match[1] + ' “{phrase}”.', { phrase: match[2] }) : question;
}
