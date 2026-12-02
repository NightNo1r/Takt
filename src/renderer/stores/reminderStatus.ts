import { t, useLanguage, getLocale } from '../lib/i18n';
import { useEffect } from 'react';
import { create } from 'zustand';
import type { ReminderDiagnostics } from '../../types/ipc';
import type { Task } from '../../types/models';

type Status = { at?: number; observedAt?: number; detail: string; warning: boolean };
const useStatuses = create<{ rows: Record<string, Status> }>(() => ({ rows: {} }));

export const useReminderStatus = (id: string) => useStatuses(state => state.rows[id]);

// One native snapshot serves every visible row. A planned slot can outlive the system queue.
function rowsFor(snapshot: ReminderDiagnostics) {
  const rows: Record<string, Status> = {};
  const pending = new Map<string, number>();
  for (const row of snapshot.pending) {
    if (row.id && row.generation === snapshot.next[row.id]?.generation) {
      pending.set(row.id, Math.min(row.at, pending.get(row.id) ?? Infinity));
    }
  }
  const planned = new Map(snapshot.planned.filter(row => row.id && row.at === snapshot.next[row.id]?.at).map(row => [row.id, row.at]));
  for (const [id, { at }] of Object.entries(snapshot.next)) {
    const problem = snapshot.lastError || (snapshot.permission !== 'granted' ? t('Notification permission: {permission}', { permission: t(snapshot.permission) }) : '');
    const queued = pending.get(id) === at;
    const missing = !queued && planned.has(id);
    rows[id] = { at, warning: !!problem || missing, detail: problem || (queued ? t('Scheduled in macOS') : missing ? t('Registration in macOS is unconfirmed') : t('Outside the current macOS queue')) };
  }
  for (const [id, observedAt] of Object.entries(snapshot.lastObserved)) {
    const row = rows[id];
    const label = new Date(observedAt * 1000).toLocaleString(getLocale());
    rows[id] = { ...row, observedAt, warning: row?.warning ?? false, detail: [row?.detail, t('macOS reported delivery at {date}', { date: label })].filter(Boolean).join('. ') };
  }
  for (const item of snapshot.history) {
    if (!item.generation) { continue; }
    const row = rows[item.taskId];
    rows[item.taskId] = { ...row, warning: true, detail: [row?.detail, t('{count} past signals without delivery confirmation', { count: item.count })].filter(Boolean).join('. ') };
  }
  return rows;
}

export function useReminderSnapshot(tasks: readonly Task[]) {
  const language = useLanguage();
  useEffect(() => {
    let active = true;
    const read = async () => {
      try {
        const snapshot = await window.untask?.notifications.diagnostics?.();
        if (active && snapshot) { useStatuses.setState({ rows: rowsFor(snapshot) }); }
      } catch {
        if (active) { useStatuses.setState({ rows: {} }); }
      }
    };
    const first = window.setTimeout(read, 200);
    const poll = window.setInterval(read, 60_000);
    return () => { active = false; window.clearTimeout(first); window.clearInterval(poll); };
  }, [tasks, language]);
}
