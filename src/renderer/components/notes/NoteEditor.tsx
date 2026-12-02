import { t, getLocale, useT } from "../../lib/i18n";
import { useCallback, useEffect, useRef, useState } from 'react';

import type { BlockNoteEditor } from '@blocknote/core';
import { Archive, ArchiveRestore, ArrowLeft, Sparkles, Trash2 } from 'lucide-react';

import {
  selectActiveNoteId,
  selectActiveNoteUpdatedAt,
  selectIsActiveNoteArchived,
  selectNotesContent,
  selectNotesError,
  selectNotesIsDirty,
  selectNotesIsLoading,
  selectNotesIsProcessing,
  selectNotesIsSaving,
  selectNotesNotice,
  useNotesStore,
} from '../../stores/notesStore';
import { selectAiEnabled, useAppStore } from '../../stores/appStore';
import { Button } from '../ui/button';
import { Popover, PopoverContent } from '../ui/popover';

import { BlockEditor, type BlockEditorSlashMenuItem, type BlockEditorSlashMenuParams } from '../editor/BlockEditor';

// ─── Helpers ────────────────────────────────────────────────

const formatEditedTime = (iso: string | null): string => {
  if (!iso) return '';
  const diff = Date.now() - new Date(iso).getTime();
  const minutes = Math.floor(diff / 60_000);
  if (minutes < 1) return t('Edited just now');
  if (minutes < 60) return t("Edited {n}m ago", { n: minutes });
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return t("Edited {n}h ago", { n: hours });
  const days = Math.floor(hours / 24);
  if (days === 1) return t('Edited yesterday');
  if (days < 7) return t("Edited {n}d ago", { n: days });
  // Fall back to absolute date
  const d = new Date(iso);
  return t("Edited {date}", { date: d.toLocaleString(getLocale(), { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', hour12: false }) });
};

// ─── Slash menu items ──────────────────────────────────────

const createProcessItem = (editor: BlockNoteEditor): BlockEditorSlashMenuItem => ({
  title: t('Send note to AI'),
  onItemClick: () => {
    const markdown = editor.blocksToMarkdownLossy(editor.document);
    void useNotesStore.getState().processWithAI(markdown);
  },
  aliases: ['process', 'ai', 'ии', 'обработать'],
  group: 'Takt',
  icon: <Sparkles size={18} />,
  subtext: t('Start a new AI chat with this note attached'),
});

const getSlashMenuItems = (
  {
    editor,
    defaultItems,
  }: BlockEditorSlashMenuParams,
  aiEnabled: boolean,
): BlockEditorSlashMenuItem[] => [
  ...defaultItems
    .filter((item) => {
      const titleIsEmoji = item.title === editor.dictionary.slash_menu.emoji.title;
      const aliasIsEmoji = (item.aliases ?? []).some((alias) => alias.toLowerCase() === 'emoji');
      return !(titleIsEmoji || aliasIsEmoji);
    })
    .map((item) =>
      item.title === editor.dictionary.slash_menu.check_list.title
        ? { ...item, aliases: [...(item.aliases ?? []), 'todo'] }
        : item,
    ),
  ...(aiEnabled ? [createProcessItem(editor)] : []),
];

type NoteEditorProps = {
  showBackButton?: boolean;
};

type DevLatencyApi = {
  start: (flow: string, key: string | number) => void;
  end: (flow: string, key: string | number) => number | null;
  cancel: (flow: string, key: string | number) => void;
};

const NOOP_DEV_LATENCY: DevLatencyApi = {
  start: () => undefined,
  end: () => null,
  cancel: () => undefined,
};

// ─── Component ─────────────────────────────────────────────

export const NoteEditor = ({ showBackButton = true }: NoteEditorProps) => {
  const t = useT();
  const aiEnabled = useAppStore(selectAiEnabled);
  const activeNoteId = useNotesStore(selectActiveNoteId);
  const updatedAt = useNotesStore(selectActiveNoteUpdatedAt);
  const content = useNotesStore(selectNotesContent);
  const isDirty = useNotesStore(selectNotesIsDirty);
  const isLoading = useNotesStore(selectNotesIsLoading);
  const isSaving = useNotesStore(selectNotesIsSaving);
  const isProcessing = useNotesStore(selectNotesIsProcessing);
  const error = useNotesStore(selectNotesError);
  const notice = useNotesStore(selectNotesNotice);
  const isArchived = useNotesStore(selectIsActiveNoteArchived);
  const setContent = useNotesStore((s) => s.setContent);
  const backToList = useNotesStore((s) => s.backToList);
  const archiveNote = useNotesStore((s) => s.archiveNote);
  const restoreNote = useNotesStore((s) => s.restoreNote);
  const permanentlyDeleteNote = useNotesStore((s) => s.permanentlyDeleteNote);
  const processWithAI = useNotesStore((s) => s.processWithAI);

  const [showDeleteConfirm, setShowDeleteConfirm] = useState(false);

  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const editorHostRef = useRef<HTMLDivElement | null>(null);
  const editorRef = useRef<BlockNoteEditor | null>(null);
  const devLatencyRef = useRef<DevLatencyApi>(NOOP_DEV_LATENCY);
  const openMetricKeyRef = useRef<string | null>(null);
  const hasRecordedOpenLatencyRef = useRef(false);
  const shouldAutoFocusRef = useRef(false);
  const lastAutoFocusedNoteIdRef = useRef<string | null>(null);

  useEffect(() => {
    if (import.meta.env.DEV) {
      let disposed = false;
      void import('../../lib/devLatencyMetrics').then(({ devLatencyMetrics }) => {
        if (!disposed) {
          devLatencyRef.current = devLatencyMetrics;
        }
      });
      return () => {
        disposed = true;
        devLatencyRef.current = NOOP_DEV_LATENCY;
      };
    }
    return undefined;
  }, []);

  useEffect(() => {
    setShowDeleteConfirm(false);
  }, [activeNoteId]);

  // 2s debounced auto-save
  const handleChange = useCallback(
    (json: string) => {
      const metricKey = openMetricKeyRef.current;
      if (!hasRecordedOpenLatencyRef.current && metricKey) {
        hasRecordedOpenLatencyRef.current = true;
        devLatencyRef.current.end('note-editor-open', metricKey);
      }
      setContent(json);
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      saveTimerRef.current = setTimeout(() => {
        void useNotesStore.getState().save();
      }, 2000);
    },
    [setContent],
  );

  // Flush on unmount
  useEffect(() => {
    return () => {
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      const state = useNotesStore.getState();
      if (state.isDirty) void state.save();
    };
  }, []);

  const handleBack = useCallback(() => {
    void backToList();
  }, [backToList]);

  const handleArchive = useCallback(() => {
    if (!activeNoteId) return;
    void archiveNote(activeNoteId);
  }, [activeNoteId, archiveNote]);

  const handleRestore = useCallback(() => {
    if (!activeNoteId) return;
    void restoreNote(activeNoteId);
  }, [activeNoteId, restoreNote]);

  const handlePermanentDelete = useCallback(() => {
    if (!activeNoteId) return;
    void permanentlyDeleteNote(activeNoteId);
  }, [activeNoteId, permanentlyDeleteNote]);

  const handleProcess = useCallback(() => {
    void processWithAI();
  }, [processWithAI]);

  const isEditorSurfaceFocused = useCallback((): boolean => {
    const host = editorHostRef.current;
    if (!host) return false;
    const activeEl = document.activeElement;
    return activeEl instanceof HTMLElement && host.contains(activeEl);
  }, []);

  const focusEditorSurface = useCallback((): boolean => {
    editorRef.current?.focus();
    const host = editorHostRef.current;
    const editable = host?.querySelector<HTMLElement>(
      '.bn-editor [contenteditable="true"], .ProseMirror[contenteditable="true"]',
    );
    editable?.focus();
    return isEditorSurfaceFocused();
  }, [isEditorSurfaceFocused]);

  const attemptAutoFocus = useCallback(() => {
    if (!activeNoteId || !shouldAutoFocusRef.current || lastAutoFocusedNoteIdRef.current === activeNoteId) {
      return;
    }

    const focused = focusEditorSurface();
    if (focused) {
      shouldAutoFocusRef.current = false;
      lastAutoFocusedNoteIdRef.current = activeNoteId;
    }
  }, [activeNoteId, focusEditorSurface]);

  const handleEditorReady = useCallback(() => {
    attemptAutoFocus();
  }, [attemptAutoFocus]);

  useEffect(() => {
    if (!activeNoteId || !shouldAutoFocusRef.current || lastAutoFocusedNoteIdRef.current === activeNoteId) {
      return;
    }

    let attempts = 0;
    let frameId: number | null = null;
    const maxAttempts = 10;

    const tick = () => {
      if (!shouldAutoFocusRef.current || lastAutoFocusedNoteIdRef.current === activeNoteId) {
        return;
      }

      attempts += 1;
      const focused = focusEditorSurface();
      if (focused) {
        shouldAutoFocusRef.current = false;
        lastAutoFocusedNoteIdRef.current = activeNoteId;
        return;
      }

      if (attempts < maxAttempts) {
        frameId = requestAnimationFrame(tick);
      }
    };

    frameId = requestAnimationFrame(tick);
    return () => {
      if (frameId !== null) {
        cancelAnimationFrame(frameId);
      }
    };
  }, [activeNoteId, focusEditorSurface]);

  // Auto-focus editor when note opens
  useEffect(() => {
    if (!isLoading && activeNoteId) {
      if (lastAutoFocusedNoteIdRef.current !== activeNoteId) {
        shouldAutoFocusRef.current = true;
      }
      // Small delay to let BlockNote finish hydration
      const timer = setTimeout(() => {
        attemptAutoFocus();
      }, 50);
      return () => clearTimeout(timer);
    }
    shouldAutoFocusRef.current = false;
    if (!activeNoteId) {
      lastAutoFocusedNoteIdRef.current = null;
    }
    return undefined;
  }, [activeNoteId, attemptAutoFocus, isLoading]);

  // Dev-only latency probe: note opened -> first content change.
  useEffect(() => {
    if (!activeNoteId || isLoading) {
      if (!hasRecordedOpenLatencyRef.current && openMetricKeyRef.current) {
        devLatencyRef.current.cancel('note-editor-open', openMetricKeyRef.current);
      }
      openMetricKeyRef.current = null;
      hasRecordedOpenLatencyRef.current = false;
      return;
    }

    const key = String(activeNoteId);
    openMetricKeyRef.current = key;
    hasRecordedOpenLatencyRef.current = false;
    devLatencyRef.current.start('note-editor-open', key);

    return () => {
      if (!hasRecordedOpenLatencyRef.current) {
        devLatencyRef.current.cancel('note-editor-open', key);
      }
      if (openMetricKeyRef.current === key) {
        openMetricKeyRef.current = null;
      }
    };
  }, [activeNoteId, isLoading]);

  if (isLoading) {
    return null;
  }

  const noticeClassName =
    notice?.kind === 'success'
      ? 'text-emerald-400'
      : notice?.kind === 'error'
        ? 'text-destructive'
        : 'text-muted-foreground';

  return (
    <div className="flex h-full flex-col overflow-hidden">
      <header className="flex items-center gap-2 px-3 py-2">
        {showBackButton ? (
          <Button
            type="button"
            size="icon-xs"
            variant="ghost"
            className="shrink-0 text-muted-foreground hover:text-foreground"
            onClick={handleBack}
            aria-label={t("Back to notes list")}
          >
            <ArrowLeft size={14} />
          </Button>
        ) : null}

        {updatedAt ? (
          <span className="text-[10px] text-muted-foreground/70">
            {formatEditedTime(updatedAt)}
          </span>
        ) : null}

        <div className="min-w-0 flex-1" />

        <div className="flex min-w-0 shrink-0 items-center gap-1.5 transition-opacity duration-[80ms]">
          {notice ? (
            <span className={`truncate text-[11px] ${noticeClassName}`}>{notice.message}</span>
          ) : error ? (
            <span className="truncate text-[11px] text-destructive">{error}</span>
          ) : (
            <span className="text-[10px] tracking-[0.01em] text-muted-foreground">
              {isDirty ? t('unsaved') : isSaving ? t('saving') : ''}
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-1">
          {aiEnabled ? (
            <Button
              type="button"
              size="xs"
              variant="ghost"
              className="h-6 gap-1 px-1.5 text-[11px] text-muted-foreground hover:text-foreground"
              onClick={handleProcess}
              disabled={isProcessing}
              title={t("Send note to AI (⌘↵)")}
            >
              <Sparkles size={12} />
              {isProcessing ? t('sending') : t('send to ai')}
            </Button>
          ) : null}

          {isArchived ? (
            <>
              <Button
                type="button"
                size="xs"
                variant="ghost"
                className="h-6 gap-1 px-1.5 text-[11px] text-muted-foreground hover:text-foreground"
                onClick={handleRestore}
              >
                <ArchiveRestore size={12} />
                {t("restore")}
              </Button>
              <Popover.Root open={showDeleteConfirm} onOpenChange={setShowDeleteConfirm}>
                <Popover.Trigger asChild>
                  <Button
                    type="button"
                    size="xs"
                    variant="ghost"
                    className="h-6 gap-1 px-1.5 text-[11px] text-muted-foreground hover:text-destructive"
                  >
                    <Trash2 size={12} />
                    {t("delete")}
                  </Button>
                </Popover.Trigger>
                <PopoverContent className="w-auto min-w-[200px] p-2" align="end" sideOffset={4}>
                  <div className="flex flex-col gap-1.5 px-1 py-1.5">
                    <p className="text-xs text-muted-foreground">{t("Delete permanently?")}</p>
                    <div className="flex items-center gap-1.5">
                      <button
                        type="button"
                        onClick={() => setShowDeleteConfirm(false)}
                        className="flex flex-1 items-center justify-center rounded-sm px-2 py-1 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                      >
                        {t("Cancel")}
                      </button>
                      <button
                        type="button"
                        onClick={() => { setShowDeleteConfirm(false); handlePermanentDelete(); }}
                        className="flex flex-1 items-center justify-center rounded-sm bg-destructive/10 px-2 py-1 text-xs text-destructive transition-colors hover:bg-destructive/20"
                      >
                        {t("Delete")}
                      </button>
                    </div>
                  </div>
                </PopoverContent>
              </Popover.Root>
            </>
          ) : (
            <Button
              type="button"
              size="xs"
              variant="ghost"
              className="h-6 gap-1 px-1.5 text-[11px] text-muted-foreground hover:text-foreground"
              onClick={handleArchive}
              title={t("Archive (⌘⌫)")}
            >
              <Archive size={12} />
              {t("archive")}
            </Button>
          )}
        </div>
      </header>

      <div ref={editorHostRef} className="min-h-0 flex-1 overflow-x-hidden overflow-y-auto">
        <BlockEditor
          key={activeNoteId}
          content={content}
          onChange={handleChange}
          className="untask-notes-editor"
          preset="notes"
          contextMenuMode="notes_contextual"
          getSlashMenuItems={(params) => getSlashMenuItems(params, aiEnabled)}
          editorRef={editorRef}
          onEditorReady={handleEditorReady}
        />
      </div>
    </div>
  );
};
