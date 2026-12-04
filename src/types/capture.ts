import type { ReminderRule } from './models';

export type CaptureAction = 'create' | 'update' | 'subtask';
export type CaptureTarget = { id: string; title: string; revision: number };
export type CaptureSource = { id: string; at: string; text: string; cursor: number; tasks: { id: string; title: string | null }[] };

export type CaptureProposal = {
  title: string;
  evidence: string;
  duePhrase: string | null;
  reminderIntervalMinutes: number | null;
  reminderOffset: string | null;
  question: string | null;
  planPhrase?: string | null;
  priority?: string | null;
  recurrence?: string | null;
  reminderTimes?: string[];
  reminderRules?: ReminderRule[];
  reminderUntilTask?: number | null;
  existingTask?: string | null;
  operation?: CaptureAction | null;
};

export type CaptureRow = {
  selected: boolean;
  title: string;
  evidence: string;
  date: string;
  time: string;
  interval: string;
  offset: string;
  question: string;
  planDate?: string;
  planTime?: string;
  priority?: string;
  recurrence?: string;
  reminderTimes?: string;
  reminderRules?: ReminderRule[];
  reminderUntilTask?: number | null;
  operation?: CaptureAction | '';
  reference?: string;
  target?: CaptureTarget | null;
};

export type CaptureDraft = {
  id: string;
  revision: number;
  text: string;
  anchor: string | null;
  rows: CaptureRow[];
  sourceId?: string | null;
  retainSource?: boolean;
  uncovered?: string[];
};

export type CaptureRevision = Pick<CaptureDraft, 'id' | 'revision'>;
