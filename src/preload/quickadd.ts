import { ipcRenderer } from './transport';

import { IPC_CHANNELS, type QuickAddWindowPayload } from '../types/ipc';
import type { CaptureDraft, CaptureProposal, CaptureRevision, CaptureSource, CaptureTarget } from '../types/capture';
import { PREDEFINED_STATUSES } from '../types/models';

export type QuickAddApi = {
  findCaptureTargets: (query: string) => Promise<CaptureTarget[]>;
  getCaptureHistory: (before?: number) => Promise<CaptureSource[]>;
  forgetCaptureSource: (id: string) => Promise<void>;
  loadCapture: () => Promise<CaptureDraft | null>;
  saveCapture: (draft: CaptureDraft) => Promise<void>;
  generateCapture: (draft: CaptureRevision, attempt: string) => Promise<{ tasks: CaptureProposal[]; uncovered?: string[] }>;
  cancelCapture: (attempt: string) => Promise<void>;
  saveSourceOnly: (draft: CaptureRevision) => Promise<string[]>;
  applyCapture: (draft: CaptureRevision) => Promise<string[]>;
  createTask: (input: Record<string, unknown>) => Promise<unknown>;
  hide: () => void;
  resize: (height: number) => void;
  openMain: () => Promise<void>;
  navigateToTask: (taskId: string) => void;
  onPayload: (listener: (payload: QuickAddWindowPayload) => void) => () => void;
  getSetting: (key: string) => Promise<string | null>;
  getTags: () => Promise<{ tag: string; count: number }[]>;
  getStatuses: () => Promise<{ id: string; label: string }[]>;
};

const quickAddApi: QuickAddApi = {
  findCaptureTargets: query => ipcRenderer.invoke(IPC_CHANNELS.CAPTURE_TARGETS, query),
  getCaptureHistory: before => ipcRenderer.invoke(IPC_CHANNELS.CAPTURE_HISTORY, before ?? null),
  forgetCaptureSource: id => ipcRenderer.invoke(IPC_CHANNELS.CAPTURE_FORGET, id),
  loadCapture: () => ipcRenderer.invoke(IPC_CHANNELS.CAPTURE_LOAD),
  saveCapture: (draft) => ipcRenderer.invoke(IPC_CHANNELS.CAPTURE_SAVE, draft),
  generateCapture: (draft, attempt) => ipcRenderer.invoke(IPC_CHANNELS.CAPTURE_GENERATE, { draft, attempt }),
  cancelCapture: (attempt) => ipcRenderer.invoke(IPC_CHANNELS.CAPTURE_CANCEL, attempt),
  saveSourceOnly: draft => ipcRenderer.invoke(IPC_CHANNELS.CAPTURE_SOURCE_ONLY, draft),
  applyCapture: (draft) => ipcRenderer.invoke(IPC_CHANNELS.CAPTURE_APPLY, draft),
  createTask: (input) =>
    ipcRenderer.invoke(IPC_CHANNELS.TASK_CREATE, input),

  hide: () => {
    ipcRenderer.send(IPC_CHANNELS.QUICK_ADD_HIDE);
  },

  resize: (height: number) => {
    ipcRenderer.send(IPC_CHANNELS.QUICK_ADD_RESIZE, height);
  },

  openMain: () => ipcRenderer.invoke(IPC_CHANNELS.QUICK_ADD_OPEN_MAIN),

  navigateToTask: (taskId: string) => {
    ipcRenderer.send(IPC_CHANNELS.QUICK_ADD_NAVIGATE_TASK, taskId);
  },

  onPayload: (listener) => {
    const wrapped = (
      _event: unknown,
      payload: QuickAddWindowPayload,
    ) => listener(payload);

    ipcRenderer.on(IPC_CHANNELS.QUICK_ADD_PAYLOAD, wrapped);

    return () => {
      ipcRenderer.removeListener(IPC_CHANNELS.QUICK_ADD_PAYLOAD, wrapped);
    };
  },

  getSetting: (key: string) =>
    ipcRenderer.invoke(IPC_CHANNELS.SETTINGS_GET, key),

  getTags: () =>
    ipcRenderer.invoke(IPC_CHANNELS.TASK_GET_TAGS),

  getStatuses: () =>
    ipcRenderer.invoke<{ enabled: string[]; order: string[] }>(IPC_CHANNELS.TASK_GET_STATUSES).then(
      (config: { enabled: string[]; order: string[] }) => {
        return config.enabled
          .filter((id: string) => {
            const def = PREDEFINED_STATUSES.find((s) => s.id === id);
            return def && !def.terminal;
          })
          .map((id: string) => {
            const def = PREDEFINED_STATUSES.find((s) => s.id === id);
            return { id, label: def?.label ?? id };
          });
      }
    ),
};

window.quickAdd = quickAddApi;
