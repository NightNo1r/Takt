import { create } from 'zustand';
import { arrayMove } from '@dnd-kit/sortable';
import { getUntask } from '../lib/untask';
import { useToastStore } from './toastStore';

import { useChatStore } from './chatStore';

export const APP_VIEW_ORDER = ['today', 'tasks', 'inbox', 'notes', 'upcoming', 'overdue'] as const;

const TAB_ORDER_SETTING = 'navigation.tab_order';
export type PrimaryView = (typeof APP_VIEW_ORDER)[number];
export type AppView = PrimaryView | 'settings';

// Keep recognized tabs from older layouts and append tabs introduced by later versions.
function readTabOrder(raw: string | null): PrimaryView[] {
  let saved: unknown;
  try {
    saved = JSON.parse(raw ?? 'null');
  } catch {
    return [...APP_VIEW_ORDER];
  }
  const known = Array.isArray(saved)
    ? saved.filter((view): view is PrimaryView => APP_VIEW_ORDER.some(tab => tab === view))
    : [];
  return [...new Set([...known, ...APP_VIEW_ORDER])];
}
export type ChatOverlayState = 'peek' | 'open';
export type ChatView = 'threads' | 'conversation';

type AppStore = {
  activeView: AppView;
  tabOrder: PrimaryView[];
  tabOrderBusy: boolean;
  loadTabOrder: () => Promise<void>;
  moveTab: (view: PrimaryView, index: number) => Promise<void>;
  focusedTaskId: string | null;
  manualNavigationVersion: number;
  chatOverlayState: ChatOverlayState;
  chatView: ChatView;
  unreadProactive: boolean;
  newTaskTrigger: number;
  aiEnabled: boolean;
  setView: (view: AppView) => void;
  setViewFromAssistant: (view: AppView) => void;
  setFocusedTaskId: (taskId: string | null) => void;
  openChatOverlay: () => void;
  peekChatOverlay: () => void;
  toggleChatOverlay: () => void;
  closeChatOverlayLayer: () => void;
  setChatView: (view: ChatView) => void;
  setUnreadProactive: (value: boolean) => void;
  triggerNewTask: () => void;
  setAiEnabled: (enabled: boolean) => void;
};

export const useAppStore = create<AppStore>((set, get) => ({
  activeView: 'today',
  tabOrder: [...APP_VIEW_ORDER],
  tabOrderBusy: false,
  loadTabOrder: async () => {
    if (get().tabOrderBusy) { return; }
    set({ tabOrderBusy: true });
    try {
      const raw = await getUntask().settings.get(TAB_ORDER_SETTING);
      set({ tabOrder: readTabOrder(raw) });
    } catch {
      useToastStore.getState().showToast('Could not load tab order.');
    } finally {
      set({ tabOrderBusy: false });
    }
  },
  moveTab: async (view, index) => {
    const { tabOrder, tabOrderBusy } = get();
    const from = tabOrder.indexOf(view);
    if (tabOrderBusy || from === index || from < 0 || index < 0 || index >= tabOrder.length) { return; }

    // Publish the new positions once the profile has committed them.
    const next = arrayMove(tabOrder, from, index);
    set({ tabOrderBusy: true });
    try {
      await getUntask().settings.set(TAB_ORDER_SETTING, JSON.stringify(next));
      set({ tabOrder: next });
    } catch {
      useToastStore.getState().showToast('Could not save tab order.');
    } finally {
      set({ tabOrderBusy: false });
    }
  },
  focusedTaskId: null,
  manualNavigationVersion: 0,
  chatOverlayState: 'peek',
  chatView: 'threads',
  unreadProactive: false,
  newTaskTrigger: 0,
  aiEnabled: true,
  setView: (view) =>
    set((state) => {
      if (state.activeView === view && state.focusedTaskId === null) {
        return state;
      }

      return {
        activeView: view,
        focusedTaskId: null,
        manualNavigationVersion: state.manualNavigationVersion + 1,
      };
    }),
  setViewFromAssistant: (view) =>
    set((state) => {
      if (state.activeView === view) {
        return state;
      }

      return {
        activeView: view,
        focusedTaskId: null,
      };
    }),
  setFocusedTaskId: (taskId) => set({ focusedTaskId: taskId }),
  openChatOverlay: () => {
    const hasActiveConversation = useChatStore.getState().activeConversationId !== null;
    set({
      chatOverlayState: 'open',
      unreadProactive: false,
      chatView: hasActiveConversation ? 'conversation' : 'threads',
    });
  },
  peekChatOverlay: () => set({ chatOverlayState: 'peek' }),
  toggleChatOverlay: () =>
    set((state) => {
      if (state.chatOverlayState === 'open') {
        return { chatOverlayState: 'peek' as const, unreadProactive: state.unreadProactive };
      }
      const hasActiveConversation = useChatStore.getState().activeConversationId !== null;
      return {
        chatOverlayState: 'open' as const,
        unreadProactive: false,
        chatView: hasActiveConversation ? 'conversation' : 'threads',
      };
    }),
  closeChatOverlayLayer: () =>
    set((state) => {
      if (state.chatOverlayState === 'open') {
        return { chatOverlayState: 'peek' as const };
      }

      return state;
    }),
  setChatView: (view) => set({ chatView: view }),
  setUnreadProactive: (value) => set({ unreadProactive: value }),
  triggerNewTask: () =>
    set((state) => ({ newTaskTrigger: state.newTaskTrigger + 1 })),
  setAiEnabled: (enabled) => set({ aiEnabled: enabled }),
}));

export const selectActiveView = (state: AppStore) => state.activeView;
export const selectFocusedTaskId = (state: AppStore) => state.focusedTaskId;
export const selectManualNavigationVersion = (state: AppStore) =>
  state.manualNavigationVersion;
export const selectChatOverlayState = (state: AppStore) => state.chatOverlayState;
export const selectIsChatOverlayOpen = (state: AppStore) =>
  state.chatOverlayState === 'open';
export const selectChatView = (state: AppStore) => state.chatView;
export const selectUnreadProactive = (state: AppStore) =>
  state.unreadProactive;
export const selectNewTaskTrigger = (state: AppStore) =>
  state.newTaskTrigger;
export const selectAiEnabled = (state: AppStore) => state.aiEnabled;
