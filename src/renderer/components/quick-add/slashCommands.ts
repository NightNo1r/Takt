import { localClock, toISODateTime } from '../tasks/dueDate';
import { t } from '../../lib/i18n';
import * as chrono from 'chrono-node';

// ─── Types ────────────────────────────────────────────────

export type TokenType = 'tag' | 'status' | 'priority' | 'due' | 'start' | 'interval' | 'today';

export type DetectedToken = {
  type: TokenType | 'slash';  // 'slash' = user typed / for the command menu
  partial: string;            // text after the trigger, e.g. 'per' for '#per'
};

export type ExtractedToken = {
  type: TokenType;
  value: string;
};

export type ParsedInput = {
  choices?: DateChoice[];
  cleanTitle: string;
  tokens: ExtractedToken[];
};

export type HighlightRange = {
  start: number;
  end: number;
  type: TokenType;
};

export type SuggestionItem = {
  label: string;
  value: string;
  type: TokenType | 'slash';
  shorthand?: string;       // symbol alias shown in / menu
  detail?: string;          // e.g. usage count, options list
  isCreate?: boolean;       // "Create #newtag" item
};

export type SuggestionData = {
  tags?: { tag: string; count: number }[];
  statuses?: { id: string; label: string }[];
};

// ─── Slash command definitions (for / menu) ───────────────

type SlashCommandDef = {
  type: TokenType;
  trigger: string;
  label: string;
  shorthand?: string;
  hasValue: boolean;
  options?: string[];
};

const SLASH_COMMANDS: SlashCommandDef[] = [
  { type: 'tag',      trigger: '/tag',    label: 'Tag',      shorthand: '#',  hasValue: true },
  { type: 'status',   trigger: '/status', label: 'Status',   shorthand: '@',  hasValue: true },
  { type: 'priority', trigger: '/p',      label: 'Priority', shorthand: '!!', hasValue: true, options: ['high', 'medium', 'low'] },
  { type: 'due',      trigger: '/due',    label: 'Due date',                  hasValue: true },
  { type: 'start',    trigger: '/start', label: 'Planned start', hasValue: true },
  { type: 'interval', trigger: '/every', label: 'Remind until done', hasValue: true, options: ['30m', '2h', '1d', '1w'] },
  { type: 'today',    trigger: '/today',  label: 'Today',                     hasValue: false },
];

// ─── Status mapping ───────────────────────────────────────

const STATUS_ALIASES: Record<string, string> = {
  inbox: 'inbox',
  backlog: 'active',
  active: 'active',
  'in progress': 'in_progress',
  in_progress: 'in_progress',
  'on hold': 'waiting',
  on_hold: 'waiting',
  waiting: 'waiting',
  review: 'review',
  someday: 'someday',
};

function resolveStatusId(raw: string): string {
  const lower = raw.toLowerCase().replace(/_/g, '_');
  return STATUS_ALIASES[lower] ?? lower;
}

// ─── Priority mapping ─────────────────────────────────────

const BANG_PRIORITY: Record<string, string> = {
  '1': 'high',
  '2': 'medium',
  '3': 'low',
};

function normalizePriority(val: string): string | null {
  const v = val.toLowerCase();
  if (v === 'med') return 'medium';
  if (['high', 'medium', 'low', 'none'].includes(v)) return v;
  return BANG_PRIORITY[v] ?? null;
}

// ─── Date parsing ─────────────────────────────────────────

// A bare weekday deadline can follow a future start. Explicit dates stay anchored to input time.
export function parseQuickDates(input: string, anchor: Date, plan?: string, timezone?: string) {
  const parser = /[а-яё]/iu.test(input) ? chrono.ru : chrono.en;
  const parseAt = (instant: Date) => parser.parse(input, { instant, timezone }, { forwardDate: true });
  const dates = parseAt(anchor);
  const result = dates[0];
  if (!plan || !result?.start.isCertain('weekday') || result.start.isCertain('day') ||
      /this|last|next|эту|этот|этой|прошл|следующ/iu.test(input)) { return dates; }
  const planDay = plan.slice(0, 10);
  if (toISODateTime(result.start.date()) >= planDay) { return dates; }
  return parseAt(new Date(planDay + 'T00:00'));
}

export function parseDate(input: string, anchor = new Date(), plan?: string): string | null {
  const result = parseQuickDates(input, anchor, plan)[0];
  if (!result) { return null; }
  const d = result.start.date();
  return toISODateTime(d, result.start.isCertain('hour') ? localClock(d) : null);
}

// ─── Detection (for popover while typing) ─────────────────

/**
 * Detect if the cursor is inside a token trigger.
 * Returns the token type and partial text, or null.
 */
export function detectToken(text: string, cursorPos: number): DetectedToken | null {
  const before = text.slice(0, cursorPos);

  // Walk backwards to find the start of the current word
  let wordStart = before.length;
  while (wordStart > 0 && before[wordStart - 1] !== ' ') {
    wordStart--;
  }
  const word = before.slice(wordStart);

  // !! priority — show popover for partial input, not for completed tokens
  if (word.startsWith('!!')) {
    const partial = word.slice(2);
    const COMPLETE = ['1', '2', '3', 'high', 'medium', 'med', 'low'];
    if (COMPLETE.includes(partial.toLowerCase())) return null;
    if (!/\s/.test(partial)) {
      return { type: 'priority', partial };
    }
    return null;
  }

  // # tag
  if (word.startsWith('#') && word.length >= 1) {
    return { type: 'tag', partial: word.slice(1) };
  }

  // @ status
  if (word.startsWith('@') && word.length >= 1) {
    return { type: 'status', partial: word.slice(1) };
  }

  // / slash command
  if (word.startsWith('/')) {
    // If there's a space in the word, user is typing the value — don't show command menu
    if (word.includes(' ')) return null;
    return { type: 'slash', partial: word.slice(1) };
  }

  return null;
}

// ─── Extraction (on submit) ──────────────────────────────

const TOKEN_REGEXES: { type: TokenType; regex: RegExp; extract: (match: RegExpMatchArray, anchor?: Date, plan?: string) => ExtractedToken | null }[] = [
  // /today
  {
    type: 'today',
    regex: /(?<=^|\s)\/today(?=\s|$)/g,
    extract: () => ({ type: 'today', value: 'true' }),
  },
  // /p <value>
  {
    type: 'priority',
    regex: /(?<=^|\s)\/p\s+(high|medium|med|low|none)(?=\s|$)/gi,
    extract: (m) => {
      const val = normalizePriority(m[1]);
      return val ? { type: 'priority', value: val } : null;
    },
  },
  {
    type: 'interval',
    regex: /(?<=^|\s)\/every\s+(\d+)\s*(m|h|d|w)(?=\s|$)/gi,
    extract: m => {
      const unit = { m: 1, h: 60, d: 1440, w: 10080 }[m[2].toLowerCase()];
      const minutes = Number(m[1]) * (unit ?? 0);
      return minutes > 0 && minutes <= 10080 ? { type: 'interval', value: String(minutes) } : null;
    },
  },
  // /tag <value>
  {
    type: 'tag',
    regex: /(?<=^|\s)\/tag\s+(\S+)(?=\s|$)/gi,
    extract: (m) => ({ type: 'tag', value: m[1].toLowerCase() }),
  },
  // /status <value>
  {
    type: 'status',
    regex: /(?<=^|\s)\/status\s+(\S+)(?=\s|$)/gi,
    extract: (m) => ({ type: 'status', value: resolveStatusId(m[1]) }),
  },
  // #tag (supports hyphens for multi-word tags like #franko-pizza)
  {
    type: 'tag',
    regex: /(?<=^|\s)#([\p{L}\p{N}_][\p{L}\p{M}\p{N}_-]*)(?=\s|$)/gu,
    extract: (m) => ({ type: 'tag', value: m[1].replace(/-/g, ' ').toLowerCase() }),
  },
  // @status
  {
    type: 'status',
    regex: /(?<=^|\s)@(\w+)(?=\s|$)/g,
    extract: (m) => ({ type: 'status', value: resolveStatusId(m[1]) }),
  },
  // !!N or !!word priority
  {
    type: 'priority',
    regex: /(?<=^|\s)!!([1-3]|high|medium|med|low)(?=\s|$)/gi,
    extract: (m) => {
      const val = normalizePriority(m[1]);
      return val ? { type: 'priority', value: val } : null;
    },
  },
];

type DateChoice = { start: number; end: number; type: 'start' | 'due'; options: string[] };

function dateSpans(text: string, anchor = new Date()) {
  const ranges: HighlightRange[] = [];
  const tokens: ExtractedToken[] = [];
  const choices: DateChoice[] = [];
  let plan: string | undefined;
  // Resolve starts first, even when the deadline appears before the start in the title.
  for (const type of ['start', 'due'] as const) {
    const pattern = new RegExp(`(?<=^|\\s)/${type}\\s+(.+?)(?=\\s+(?:/|#|@|!!)|$)`, 'gi');
    for (const match of text.matchAll(pattern)) {
      const phrase = match[1];
      const offset = match.index! + match[0].length - phrase.length;
      const parser = /^[^a-zа-яё]*[а-яё]/iu.test(phrase) ? chrono.ru : chrono.en;
      const dates = parser.parse(phrase, anchor, { forwardDate: true });
      const first = dates[0];
      if (!first || first.index !== 0 || first.end) { continue; }
      const options = [first.text];
      let end = first.text.length;
      for (const next of dates.slice(1)) {
        if (next.end || !/^\s*(?:(?:or|или)|,)\s*$/iu.test(phrase.slice(end, next.index))) { break; }
        options.push(next.text);
        end = next.index + next.text.length;
      }
      ranges.push({ type, start: match.index!, end: offset + end });
      if (options.length > 1) {
        choices.push({ type, start: offset, end: offset + end, options });
        continue;
      }
      const value = parseDate(first.text, anchor, type === 'due' ? plan : undefined);
      if (value) {
        if (type === 'start') { plan = value; }
        tokens.push({ type, value });
      }
    }
  }
  return { ranges, tokens, choices };
}

export function extractTokens(text: string, anchor?: Date): ParsedInput {
  const { ranges: removals, tokens, choices } = dateSpans(text, anchor);
  let remaining = text;

  for (const pattern of TOKEN_REGEXES) {
    const regex = new RegExp(pattern.regex.source, pattern.regex.flags);
    let match: RegExpExecArray | null;
    while ((match = regex.exec(remaining)) !== null) {
      const token = pattern.extract(match, anchor);
      if (token) {
        removals.push({ type: token.type, start: match.index, end: match.index + match[0].length });
        tokens.push(token);
      }
    }
  }

  // Remove matched regions from title (in reverse order to preserve indices)
  removals.sort((a, b) => b.start - a.start);
  for (const { start, end } of removals) {
    remaining = remaining.slice(0, start) + remaining.slice(end);
  }

  // Deduplicate: tags keep all unique, status/priority last wins
  const uniqueTags = new Set<string>();
  const deduped: ExtractedToken[] = [];
  let lastStatus: ExtractedToken | null = null;
  let lastPriority: ExtractedToken | null = null;

  for (const t of tokens) {
    if (t.type === 'tag') {
      if (!uniqueTags.has(t.value)) {
        uniqueTags.add(t.value);
        deduped.push(t);
      }
    } else if (t.type === 'status') {
      lastStatus = t;
    } else if (t.type === 'priority') {
      lastPriority = t;
    } else {
      deduped.push(t); // today, due — keep all
    }
  }
  if (lastStatus) deduped.push(lastStatus);
  if (lastPriority) deduped.push(lastPriority);

  return {
    ...(choices.length ? { choices } : {}),
    cleanTitle: remaining.replace(/\s{2,}/g, ' ').trim(),
    tokens: deduped,
  };
}

// ─── Highlight ranges (for overlay mirror) ────────────────

/**
 * Return character ranges where tokens appear in the text.
 * Used by the overlay mirror to render highlighted spans.
 */
export function highlightRanges(text: string): HighlightRange[] {
  const { ranges } = dateSpans(text);

  const HIGHLIGHT_PATTERNS: { type: TokenType; regex: RegExp }[] = [
    { type: 'today',    regex: /(?<=^|\s)\/today(?=\s|$)/g },
    { type: 'priority', regex: /(?<=^|\s)\/p\s+(?:high|medium|med|low|none)(?=\s|$)/gi },
    { type: 'interval', regex: /(?<=^|\s)\/every\s+\d+\s*[mhdw](?=\s|$)/gi },
    { type: 'tag',      regex: /(?<=^|\s)\/tag\s+\S+(?=\s|$)/gi },
    { type: 'status',   regex: /(?<=^|\s)\/status\s+\S+(?=\s|$)/gi },
    { type: 'tag',      regex: /(?<=^|\s)#[\p{L}\p{N}_][\p{L}\p{M}\p{N}_-]*(?=\s|$)/gu },
    { type: 'status',   regex: /(?<=^|\s)@\w+(?=\s|$)/g },
    { type: 'priority', regex: /(?<=^|\s)!!(?:[1-3]|high|medium|med|low)(?=\s|$)/gi },
  ];

  for (const pattern of HIGHLIGHT_PATTERNS) {
    const regex = new RegExp(pattern.regex.source, pattern.regex.flags);
    let match: RegExpExecArray | null;
    while ((match = regex.exec(text)) !== null) {
      ranges.push({
        start: match.index,
        end: match.index + match[0].length,
        type: pattern.type,
      });
    }
  }

  return ranges.sort((a, b) => a.start - b.start);
}

// ─── Suggestions (for popover) ────────────────────────────

export function getSuggestions(
  detected: DetectedToken,
  data?: SuggestionData,
): SuggestionItem[] {
  const { type, partial } = detected;

  if (type === 'slash') {
    // Show command menu filtered by partial
    return SLASH_COMMANDS
      .filter((cmd) => {
        const trigger = cmd.trigger.slice(1); // remove leading /
        return trigger.startsWith(partial.toLowerCase()) || t(cmd.label).toLowerCase().startsWith(partial.toLowerCase());
      })
      .map((cmd) => ({
        label: cmd.label,
        value: cmd.trigger,
        type: 'slash' as const,
        shorthand: cmd.shorthand,
        detail: cmd.options?.join(', '),
      }));
  }

  if (type === 'tag') {
    const tags = data?.tags ?? [];
    const lower = partial.toLowerCase();
    const matches: SuggestionItem[] = tags
      .filter((t) => t.tag.startsWith(lower))
      .map((t) => ({
        label: t.tag,
        value: t.tag,
        type: 'tag' as const,
        detail: String(t.count),
      }));

    // If no prefix matches and partial is non-empty, add "Create" option
    if (lower && matches.length === 0) {
      matches.push({
        label: lower,
        value: lower,
        type: 'tag' as const,
        detail: 'create',
        isCreate: true,
      });
    }

    return matches;
  }

  if (type === 'status') {
    const statuses = data?.statuses ?? [];
    const lower = partial.toLowerCase();
    return statuses
      .filter((s) => t(s.label).toLowerCase().startsWith(lower) || s.label.toLowerCase().startsWith(lower) || s.id.startsWith(lower))
      .map((s) => ({
        label: s.label,
        value: s.id,
        type: 'status' as const,
      }));
  }

  if (type === 'priority') {
    const options = [
      { label: 'High', value: 'high', shorthand: '!!1' },
      { label: 'Medium', value: 'medium', shorthand: '!!2' },
      { label: 'Low', value: 'low', shorthand: '!!3' },
    ];
    const lower = partial.toLowerCase();
    if (!lower) return options.map((o) => ({ ...o, type: 'priority' as const }));
    return options
      .filter((o) => o.shorthand.endsWith(lower) || o.value.startsWith(lower) || t(o.label).toLowerCase().startsWith(lower))
      .map((o) => ({ ...o, type: 'priority' as const }));
  }

  return [];
}
