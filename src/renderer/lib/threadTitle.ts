import type { ChatConversationSummary } from '../../types/chat';
import { t } from './i18n';

// Translate the native placeholder only while the automatically named thread is empty.
export function getThreadTitle(thread: ChatConversationSummary): string {
  if (thread.isAutoTitle && thread.messageCount === 0 && thread.title === 'New Thread') {
    return t('New Thread');
  }
  return thread.title;
}
