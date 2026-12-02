import { t, useLanguage, getLocale } from '../lib/i18n';
import { useEffect } from 'react';
import { create } from 'zustand';
import type { ReminderCoverage, ReminderDiagnostics } from '../../types/ipc';
import type { Task } from '../../types/models';

type Status = { at?: number; observedAt?: number; detail: string; warning: boolean };
const useStatuses = create<{
  rows: Record<string, Status>;
  coverage?: Map<string, ReminderCoverage> | null;
}>(() => ({ rows: {} }));
export const useReminderCoverage = () => useStatuses(state => state.coverage);

export const useReminderStatus = (id: string) => useStatuses(state => state.rows[id]);

// One native snapshot serves every visible row. A planned slot can outlive the system queue.
function rowsFor(snapshot: ReminderDiagnostics) {
  const rows: Record<string, Status> = {};
  const states = new Map(snapshot.coverage.map(row => [row.taskId, row.state]));
  const planned = new Set(snapshot.planned.filter(row => row.id && row.at === snapshot.next[row.id]?.at
    && row.generation === snapshot.next[row.id].generation).map(row => row.id));
  for (const [id, { at }] of Object.entries(snapshot.next)) {
    const problem = snapshot.lastError || (snapshot.permission !== 'granted' ? t('Notification permission: {permission}', { permission: t(snapshot.permission) }) : '');
    const queued = states.get(id) === 'registered';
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
    let timer: number;
    let reading = false;
    useStatuses.setState({ coverage: undefined });
    const read = async () => {
      if (!active || reading) { return; }
      reading = true;
      window.clearTimeout(timer);
      let delay = 60_000;
      try {
        const snapshot = await window.untask?.notifications.diagnostics?.();
        if (!snapshot) { throw new Error('Missing notification snapshot'); }
        if (active) {
          useStatuses.setState({ rows: rowsFor(snapshot), coverage: new Map(snapshot.coverage.map(row => [row.taskId, row])) });
          // Expiring slots can move tasks into the no-next filter while the board stays open.
          for (const { at } of Object.values(snapshot.next)) {
            delay = Math.min(delay, Math.max(1000, at * 1000 - Date.now() + 100));
          }
        }
      } catch {
        if (active) { useStatuses.setState({ rows: {}, coverage: null }); }
      } finally {
        reading = false;
        if (active) { timer = window.setTimeout(read, delay); }
      }
    };
    timer = window.setTimeout(read, 200);
    window.addEventListener('focus', read);
    return () => { active = false; window.clearTimeout(timer); window.removeEventListener('focus', read); };
  }, [tasks, language]);
}
