import { isTerminalStatus, type Task } from '../../../types/models';

const ISO_DATE_PATTERN = /^(\d{4})-(\d{2})-(\d{2})(?:$|[T\s])/;
const ISO_TIME_PATTERN = /T(\d{2}):(\d{2})(?:$|[:.Z+-])/;

type DateParts = {
  year: number;
  month: number;
  day: number;
};

const parseDateParts = (iso: string): DateParts | null => {
  const match = ISO_DATE_PATTERN.exec(iso);
  if (!match) {
    return null;
  }

  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);

  if (
    Number.isNaN(year) ||
    Number.isNaN(month) ||
    Number.isNaN(day) ||
    month < 1 ||
    month > 12 ||
    day < 1 ||
    day > 31
  ) {
    return null;
  }

  return { year, month, day };
};

const toLocalDate = ({ year, month, day }: DateParts): Date => {
  return new Date(year, month - 1, day);
};

const isSameDate = (date: Date, { year, month, day }: DateParts): boolean => {
  return (
    date.getFullYear() === year &&
    date.getMonth() === month - 1 &&
    date.getDate() === day
  );
};

export const parseDueDate = (iso?: string | null): Date | undefined => {
  if (!iso) {
    return undefined;
  }

  const parts = parseDateParts(iso);
  if (!parts) {
    return undefined;
  }

  const date = toLocalDate(parts);
  if (!isSameDate(date, parts)) {
    return undefined;
  }

  return date;
};

export const parseDueTime = (iso?: string | null): string | null => {
  if (!iso) {
    return null;
  }

  const match = ISO_TIME_PATTERN.exec(iso);
  if (!match) {
    return null;
  }

  const hours = Number(match[1]);
  const minutes = Number(match[2]);

  if (hours < 0 || hours > 23 || minutes < 0 || minutes > 59) {
    return null;
  }

  return `${String(hours).padStart(2, '0')}:${String(minutes).padStart(2, '0')}`;
};

export const formatDueDateDisplay = (iso: string): string => {
  const parts = parseDateParts(iso);
  if (!parts) {
    return iso;
  }

  const date = toLocalDate(parts);
  if (!isSameDate(date, parts)) {
    return iso;
  }

  const dateStr = `${String(parts.day).padStart(2, '0')}.${String(parts.month).padStart(2, '0')}.${String(parts.year % 100).padStart(2, '0')}`;
  const time = parseDueTime(iso);
  return time ? `${dateStr} ${time}` : dateStr;
};

// Keep date-only values on the local calendar. Timed values honor any stored UTC offset.
export const deadlineValue = (iso: string | null | undefined) => {
  const day = parseDueDate(iso);
  if (!day || !iso) { return undefined; }
  if (iso === toISODate(day)) { return { date: day, timed: false }; }

  const timestamp = iso.replace(' ', 'T');
  if (!parseDueTime(timestamp)) { return undefined; }
  const instant = new Date(timestamp);
  if (!Number.isFinite(instant.getTime())) { return undefined; }
  return { date: instant, timed: true };
};

// Calendar inputs need civil fields from the series zone even after the Mac changes zones.
export const seriesWallClock = (date: Date, zone: string): string => {
  const format = new Intl.DateTimeFormat('en-GB', { timeZone: zone, year: 'numeric', month: '2-digit',
    day: '2-digit', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
  const parts = Object.fromEntries(format.formatToParts(date).map(part => [part.type, part.value]));
  return `${parts.year}-${parts.month}-${parts.day}T${parts.hour}:${parts.minute}`;
};

export const overdueFrom = (iso: string | null | undefined): number | undefined => {
  const due = deadlineValue(iso);
  if (!due) { return undefined; }
  // Calendar arithmetic keeps the full due day on both DST transitions.
  if (!due.timed) { return due.date.setHours(24, 0, 0, 0); }
  return due.date.getTime() + 1;
};

export const isDueDateOverdue = (iso: string | null | undefined, nowMs: number): boolean => {
  const boundary = overdueFrom(iso);
  return boundary !== undefined && nowMs >= boundary;
};

export const toISODate = (date: Date): string => {
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, '0');
  const day = String(date.getDate()).padStart(2, '0');
  return `${year}-${month}-${day}`;
};

export const toISODateTime = (date: Date, time?: string | null): string => {
  const dateStr = toISODate(date);
  if (!time) {
    return dateStr;
  }
  return `${dateStr}T${time}`;
};

export const localClock = (date: Date): string =>
  String(date.getHours()).padStart(2, '0') + ':' + String(date.getMinutes()).padStart(2, '0');

// Manual bookmarks coexist with open tasks planned or due on the current local day.
type TodayFields = Pick<Task, 'status' | 'today' | 'dueDate'> &
  Partial<Pick<Task, 'plannedDate' | 'completedAt' | 'cancelledAt'>>;

export const belongsToToday = (task: TodayFields, day: string): boolean => {
  const localDay = (value: string | undefined | null) => {
    const parsed = deadlineValue(value);
    return parsed && toISODate(parsed.date);
  };
  if (task.status && isTerminalStatus(task.status)) {
    const closed = task.completedAt ?? task.cancelledAt;
    return !!task.today && (!closed || localDay(closed) === day);
  }
  return !!task.today || localDay(task.plannedDate) === day || localDay(task.dueDate) === day;
};
