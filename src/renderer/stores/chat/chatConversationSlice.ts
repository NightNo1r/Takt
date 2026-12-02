import { t } from "../../lib/i18n";
/**
 * Conversation management slice: list, create, archive, delete, switch threads.
 */
import type { StoreApi } from 'zustand';

import { toErrorMessage } from '../../lib/errors';
import { getUntask } from '../../lib/untask';
import type { ChatStore } from './chatStoreTypes';
import { mapMessageToUi } from './chatStoreTypes';

// ─── Internal helpers (shared with other slices via closure) ─

export const refreshConversationsInternal = async (
  set: StoreApi<ChatStore>['setState'],
  selectedId?: string,
): Promise<void> => {
  const result = await getUntask().chat.listThreads({
    includeArchived: true,
    limit: 100,
    offset: 0,
  });

  // A message search can select a thread outside the first page of the sidebar.
  if (selectedId && !result.conversations.some(thread => thread.id === selectedId)) {
    const match = await getUntask().chat.listThreads({ conversationId: selectedId, includeArchived: true, limit: 1 });
    result.conversations.push(...match.conversations);
  }
  set((state) => ({
    conversations: result.conversations,
    conversationsTotal: result.total,
    activeConversationId:
      state.activeConversationId &&
      result.conversations.some((conversation) => conversation.id === state.activeConversationId)
        ? state.activeConversationId
        : result.conversations.find((conversation) => !conversation.archivedAt)?.id ?? null,
  }));
};

export const ensureActiveConversationId = async (
  set: StoreApi<ChatStore>['setState'],
  get: StoreApi<ChatStore>['getState'],
): Promise<string> => {
  const active = get().activeConversationId;
  if (active) {
    return active;
  }

  const created = await getUntask().chat.createThread();
  set((state) => ({
    activeConversationId: created.conversation.id,
    conversations: [created.conversation, ...state.conversations],
    conversationsTotal: Math.max(state.conversationsTotal + 1, state.conversations.length + 1),
  }));
  return created.conversation.id;
};

export const loadConversationIntoState = async (
  set: StoreApi<ChatStore>['setState'],
  conversationId: string,
): Promise<void> => {
  const history = await getUntask().chat.history({ conversationId });
  set({
    messages: history.map(mapMessageToUi),
    activeConversationId: conversationId,
    inFlightByRequestId: {},
    pendingViewSwitchByRequestId: {},
    requestPayloadByRequestId: {},
    conversationIdByRequestId: {},
    assistantMessageIdByRequestId: {},
    isSending: false,
    error: null,
    focusMessageId: null,
  });
};

// ─── Slice actions ──────────────────────────────────────────

export const createConversationActions = (
  set: StoreApi<ChatStore>['setState'],
  get: StoreApi<ChatStore>['getState'],
) => {
  const resolveNextConversationAfterRemoval = async (conversationId: string) => {
    const nextActive =
      get().conversations.find(
        (conversation) =>
          conversation.id !== conversationId && !conversation.archivedAt,
      )?.id ?? null;

    if (nextActive) {
      await loadConversationIntoState(set, nextActive);
      return;
    }

    const created = await getUntask().chat.createThread();
    await loadConversationIntoState(set, created.conversation.id);
    await refreshConversationsInternal(set);
  };

  const runConversationRemoval = async (
    conversationId: string,
    remove: () => Promise<void>,
  ) => {
    await remove();
    await refreshConversationsInternal(set);

    if (get().activeConversationId === conversationId) {
      await resolveNextConversationAfterRemoval(conversationId);
    }
  };

  return {
    refreshConversations: async () => {
      try {
        set({ isLoadingConversations: true });
        await refreshConversationsInternal(set);
        set({ isLoadingConversations: false, error: null });
      } catch (error) {
        set({ isLoadingConversations: false, error: toErrorMessage(error, t('Unknown chat operation error.')) });
      }
    },

    createConversation: async (title?: string) => {
      try {
        await getUntask().chat.cancel();
      } catch {
        // Ignore cancel failures when no request is active.
      }

      try {
        const created = await getUntask().chat.createThread(
          title?.trim().length ? { title: title.trim() } : undefined,
        );
        await loadConversationIntoState(set, created.conversation.id);
        await refreshConversationsInternal(set);
        set({ error: null });
      } catch (error) {
        set({ error: toErrorMessage(error, t('Unknown chat operation error.')) });
      }
    },

    setActiveConversation: async (conversationId: string) => {
      if (!conversationId || conversationId === get().activeConversationId) {
        return;
      }

      try {
        await getUntask().chat.cancel();
      } catch {
        // Ignore cancel failures when no request is active.
      }

      try {
        await loadConversationIntoState(set, conversationId);
        await refreshConversationsInternal(set, conversationId);
      } catch (error) {
        set({ error: toErrorMessage(error, t('Unknown chat operation error.')) });
      }
    },

    archiveConversation: async (conversationId: string) => {
      try {
        await runConversationRemoval(
          conversationId,
          () => getUntask().chat.archiveThread({ conversationId }),
        );
        set({ error: null });
      } catch (error) {
        set({ error: toErrorMessage(error, t('Unknown chat operation error.')) });
      }
    },

    deleteConversation: async (conversationId: string) => {
      try {
        await runConversationRemoval(
          conversationId,
          () => getUntask().chat.deleteThread({ conversationId }),
        );
        set({ error: null });
      } catch (error) {
        set({ error: toErrorMessage(error, t('Unknown chat operation error.')) });
      }
    },
  };
};
