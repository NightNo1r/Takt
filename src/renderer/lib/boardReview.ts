import { ipcRenderer } from '../../preload/transport';

type Schedule = {
  enabled: boolean; day: number; time: string; provider: string; base: string; model: string;
  lastAttempt: string | null; error: string | null;
};
type Proposal = { id: string; reason: string; title: string; operation: Record<string, unknown> };

export const boardReview = {
  list: () => ipcRenderer.invoke<Proposal[]>('review:list'),
  schedule: (settings?: Partial<Pick<Schedule, 'enabled' | 'day' | 'time'>>) =>
    ipcRenderer.invoke<Schedule>('review:schedule', settings ?? {}),
  run: () => ipcRenderer.invoke('review:run'),
  apply: (ids: string[]) => ipcRenderer.invoke('review:apply', ids),
  dismiss: (ids: string[]) => ipcRenderer.invoke('review:dismiss', ids),
  onChange(listener: () => void) {
    ipcRenderer.on('review:changed', listener);
    return () => ipcRenderer.removeListener('review:changed', listener);
  },
};

export type { Schedule, Proposal };
